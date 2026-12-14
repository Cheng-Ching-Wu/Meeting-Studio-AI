//! Dictionary of terms (F-07), managed on the vocabulary page.
//!
//! Three kinds, kept apart:
//! - `prompt`: words the recogniser should expect, sent as Whisper's prompt;
//! - `replace`: corrections applied after recognition (term → replacement);
//! - `protect`: words left exactly as written (no Simplified→Traditional).
//!
//! The pipeline and the live preview read the same `Dictionary`, so the
//! preview shows what a transcription will do.

use std::path::Path;

use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::db;
use crate::error::{AppError, AppResult};

pub const KINDS: &[&str] = &["prompt", "replace", "protect"];
const MAX_TERM_CHARS: usize = 100;
const MAX_REPLACEMENT_CHARS: usize = 200;
const MAX_CATEGORY_CHARS: usize = 30;
const MAX_NOTE_CHARS: usize = 200;
const MAX_IMPORT_BYTES: u64 = 5 * 1024 * 1024;
/// Whisper's prompt is short: terms past this are not sent (pipeline.rs).
pub const MAX_PROMPT_CHARS: usize = 400;
const NOW: &str = "strftime('%Y-%m-%dT%H:%M:%fZ','now')";

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Entry {
    pub id: String,
    pub kind: String,
    pub term: String,
    pub replacement: Option<String>,
    pub category: Option<String>,
    pub case_sensitive: bool,
    pub whole_word: bool,
    pub enabled: bool,
    pub note: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

/// What the user fills in; no id means a new entry.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EntryInput {
    #[serde(default, skip_serializing)]
    pub id: Option<String>,
    pub kind: String,
    pub term: String,
    #[serde(default)]
    pub replacement: Option<String>,
    #[serde(default)]
    pub category: Option<String>,
    #[serde(default)]
    pub case_sensitive: bool,
    #[serde(default)]
    pub whole_word: bool,
    #[serde(default = "yes")]
    pub enabled: bool,
    #[serde(default)]
    pub note: Option<String>,
}

fn yes() -> bool {
    true
}

const COLUMNS: &str =
    "id, kind, term, replacement, category, case_sensitive, whole_word, enabled, note, created_at, updated_at";

fn from_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<Entry> {
    Ok(Entry {
        id: r.get(0)?,
        kind: r.get(1)?,
        term: r.get(2)?,
        replacement: r.get(3)?,
        category: r.get(4)?,
        case_sensitive: r.get::<_, i64>(5)? != 0,
        whole_word: r.get::<_, i64>(6)? != 0,
        enabled: r.get::<_, i64>(7)? != 0,
        note: r.get(8)?,
        created_at: r.get(9)?,
        updated_at: r.get(10)?,
    })
}

pub fn list(c: &Connection) -> AppResult<Vec<Entry>> {
    let mut s = c.prepare(&format!("SELECT {COLUMNS} FROM vocabulary ORDER BY kind, term COLLATE NOCASE"))?;
    let rows = s.query_map([], from_row)?;
    Ok(rows.collect::<Result<_, _>>()?)
}

fn clean(raw: Option<&str>, max: usize) -> Option<String> {
    raw.map(str::trim)
        .filter(|t| !t.is_empty())
        .map(|t| t.chars().filter(|c| !c.is_control()).take(max).collect::<String>())
}

/// Check and tidy an entry. Errors say which field is wrong.
fn validate(e: &EntryInput) -> AppResult<EntryInput> {
    if !KINDS.contains(&e.kind.as_str()) {
        return Err(AppError::InvalidInput("詞的類型不正確".into()));
    }
    let term = e.term.trim();
    if term.is_empty() {
        return Err(AppError::InvalidInput("請填寫詞".into()));
    }
    if term.chars().count() > MAX_TERM_CHARS {
        return Err(AppError::InvalidInput(format!("詞最多 {MAX_TERM_CHARS} 字")));
    }
    if term.chars().any(char::is_control) {
        return Err(AppError::InvalidInput("詞不能包含換行或控制字元".into()));
    }
    let replacement = if e.kind == "replace" {
        // An empty replacement deletes the term (e.g. a filler word).
        let r = e.replacement.as_deref().map(str::trim).unwrap_or("");
        if r.chars().count() > MAX_REPLACEMENT_CHARS {
            return Err(AppError::InvalidInput(format!("替換文字最多 {MAX_REPLACEMENT_CHARS} 字")));
        }
        if r == term {
            return Err(AppError::InvalidInput("替換文字和原文相同".into()));
        }
        Some(r.to_string())
    } else {
        None
    };
    Ok(EntryInput {
        id: e.id.clone(),
        kind: e.kind.clone(),
        term: term.to_string(),
        replacement,
        category: clean(e.category.as_deref(), MAX_CATEGORY_CHARS),
        // Only replace rules match by case / whole word.
        case_sensitive: e.kind == "replace" && e.case_sensitive,
        whole_word: e.kind == "replace" && e.whole_word,
        enabled: e.enabled,
        note: clean(e.note.as_deref(), MAX_NOTE_CHARS),
    })
}

/// The entry with the same kind and term (ignoring case), if any.
fn duplicate_of(c: &Connection, e: &EntryInput) -> AppResult<Option<String>> {
    Ok(c
        .query_row(
            "SELECT id FROM vocabulary WHERE kind = ?1 AND term = ?2 COLLATE NOCASE AND id <> COALESCE(?3, '')",
            params![e.kind, e.term, e.id],
            |r| r.get(0),
        )
        .optional()?)
}

pub fn save(c: &mut Connection, input: &EntryInput) -> AppResult<Entry> {
    let e = validate(input)?;
    let tx = c.transaction()?;
    if duplicate_of(&tx, &e)?.is_some() {
        return Err(AppError::coded("DUPLICATE", format!("「{}」已經在清單裡", e.term)));
    }
    let id = match &e.id {
        Some(id) => {
            let n = tx.execute(
                &format!(
                    "UPDATE vocabulary SET kind = ?2, term = ?3, replacement = ?4, category = ?5, case_sensitive = ?6,
                       whole_word = ?7, enabled = ?8, note = ?9, updated_at = {NOW} WHERE id = ?1"
                ),
                params![id, e.kind, e.term, e.replacement, e.category, e.case_sensitive, e.whole_word, e.enabled, e.note],
            )?;
            if n == 0 {
                return Err(AppError::NotFound("這個詞（可能已被刪除）".into()));
            }
            id.clone()
        }
        None => {
            let id = db::new_id();
            insert(&tx, &id, &e)?;
            id
        }
    };
    let entry = tx.query_row(&format!("SELECT {COLUMNS} FROM vocabulary WHERE id = ?1"), [&id], from_row)?;
    tx.commit()?;
    Ok(entry)
}

fn insert(c: &Connection, id: &str, e: &EntryInput) -> AppResult<()> {
    c.execute(
        "INSERT INTO vocabulary (id, kind, term, replacement, category, case_sensitive, whole_word, enabled, note)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
        params![id, e.kind, e.term, e.replacement, e.category, e.case_sensitive, e.whole_word, e.enabled, e.note],
    )?;
    Ok(())
}

pub fn delete(c: &mut Connection, ids: &[String]) -> AppResult<usize> {
    let tx = c.transaction()?;
    let mut n = 0;
    for id in ids {
        n += tx.execute("DELETE FROM vocabulary WHERE id = ?1", [id])?;
    }
    tx.commit()?;
    Ok(n)
}

/// What a transcription uses: the prompt text (cut to fit) and the rules
/// for normalisation, in the engine's `dictionary` format.
pub struct Dictionary {
    pub prompt_terms: Vec<String>,
    pub rules: Value,
}

impl Dictionary {
    pub fn load(c: &Connection) -> AppResult<Self> {
        let mut st = c.prepare(
            "SELECT kind, term, replacement, case_sensitive, whole_word FROM vocabulary
             WHERE enabled = 1 ORDER BY kind, created_at, term",
        )?;
        let rows = st.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, Option<String>>(2)?,
                r.get::<_, bool>(3)?,
                r.get::<_, bool>(4)?,
            ))
        })?;
        let (mut prompt, mut protect, mut replace) = (Vec::new(), Vec::new(), Vec::new());
        for row in rows {
            let (kind, term, replacement, case_sensitive, whole_word) = row?;
            match kind.as_str() {
                "prompt" => prompt.push(term),
                "protect" => protect.push(term),
                "replace" => replace.push(json!({
                    "term": term, "replacement": replacement.unwrap_or_default(),
                    "caseSensitive": case_sensitive, "wholeWord": whole_word,
                })),
                _ => {}
            }
        }
        Ok(Self { prompt_terms: prompt, rules: json!({ "protect": protect, "replace": replace }) })
    }

    /// The prompt Whisper gets, cut at a term boundary, and how many terms fit.
    pub fn prompt(&self) -> (Option<String>, usize) {
        prompt_text(&self.prompt_terms)
    }
}

/// Prompt terms joined with 「、」, cut at a term boundary.
pub fn prompt_text(terms: &[String]) -> (Option<String>, usize) {
    let mut out = String::new();
    let mut used = 0;
    for t in terms {
        let extra = if out.is_empty() { 0 } else { 1 } + t.chars().count();
        if out.chars().count() + extra > MAX_PROMPT_CHARS {
            break;
        }
        if !out.is_empty() {
            out.push('、');
        }
        out.push_str(t);
        used += 1;
    }
    ((!out.is_empty()).then_some(out), used)
}

// -- import / export -------------------------------------------------------

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportReport {
    pub added: usize,
    /// Already in the list (same kind and term).
    pub duplicates: usize,
    /// Rows that could not be read, with their line or item number.
    pub invalid: Vec<InvalidRow>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InvalidRow {
    pub row: usize,
    pub reason: String,
}

const CSV_HEADER: &[&str] = &["kind", "term", "replacement", "category", "case_sensitive", "whole_word", "enabled", "note"];
const SCHEMA_VERSION: u32 = 1;

fn csv_field(s: &str) -> String {
    if s.contains([',', '"', '\n', '\r']) || s.starts_with([' ', '=', '+', '-', '@']) {
        // Quote; a leading formula character is neutralised for spreadsheets.
        let body = s.replace('"', "\"\"");
        let body = if s.starts_with(['=', '+', '-', '@']) { format!("'{body}") } else { body };
        format!("\"{body}\"")
    } else {
        s.to_string()
    }
}

pub fn export(c: &Connection, path: &Path) -> AppResult<usize> {
    let entries = list(c)?;
    let ext = path.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase);
    let bytes = match ext.as_deref() {
        Some("csv") => {
            // BOM: Excel opens UTF-8 CSV as Big5 without it.
            let mut out = String::from("\u{feff}");
            out.push_str(&CSV_HEADER.join(","));
            out.push_str("\r\n");
            for e in &entries {
                let fields = [
                    e.kind.clone(),
                    e.term.clone(),
                    e.replacement.clone().unwrap_or_default(),
                    e.category.clone().unwrap_or_default(),
                    (e.case_sensitive as u8).to_string(),
                    (e.whole_word as u8).to_string(),
                    (e.enabled as u8).to_string(),
                    e.note.clone().unwrap_or_default(),
                ];
                out.push_str(&fields.iter().map(|f| csv_field(f)).collect::<Vec<_>>().join(","));
                out.push_str("\r\n");
            }
            out.into_bytes()
        }
        Some("json") => {
            let items: Vec<EntryInput> = entries
                .iter()
                .map(|e| EntryInput {
                    id: None,
                    kind: e.kind.clone(),
                    term: e.term.clone(),
                    replacement: e.replacement.clone(),
                    category: e.category.clone(),
                    case_sensitive: e.case_sensitive,
                    whole_word: e.whole_word,
                    enabled: e.enabled,
                    note: e.note.clone(),
                })
                .collect();
            serde_json::to_vec_pretty(&json!({ "schemaVersion": SCHEMA_VERSION, "entries": items }))
                .map_err(|e| AppError::Internal(e.to_string()))?
        }
        _ => return Err(AppError::InvalidInput("請選擇 .csv 或 .json 檔".into())),
    };
    let tmp = path.with_extension("partial");
    std::fs::write(&tmp, bytes)?;
    std::fs::rename(&tmp, path)?;
    Ok(entries.len())
}

/// Split CSV text into records (RFC 4180 quoting, CRLF or LF).
pub fn parse_csv(text: &str) -> Vec<Vec<String>> {
    let mut rows = Vec::new();
    let mut row = Vec::new();
    let mut field = String::new();
    let mut quoted = false;
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        if quoted {
            if ch == '"' {
                if chars.peek() == Some(&'"') {
                    field.push('"');
                    chars.next();
                } else {
                    quoted = false;
                }
            } else {
                field.push(ch);
            }
            continue;
        }
        match ch {
            '"' if field.is_empty() => quoted = true,
            ',' => row.push(std::mem::take(&mut field)),
            '\r' => {}
            '\n' => {
                row.push(std::mem::take(&mut field));
                rows.push(std::mem::take(&mut row));
            }
            _ => field.push(ch),
        }
    }
    if !field.is_empty() || !row.is_empty() {
        row.push(field);
        rows.push(row);
    }
    rows.retain(|r| !(r.len() == 1 && r[0].trim().is_empty()));
    rows
}

fn flag(s: &str) -> bool {
    matches!(s.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes" | "是" | "y")
}

/// Kind names users may write in a spreadsheet.
fn kind_of(s: &str) -> String {
    match s.trim() {
        "辨識提示詞" | "提示詞" => "prompt".into(),
        "替換規則" | "替換" => "replace".into(),
        "保留詞" | "保護詞" => "protect".into(),
        k => k.to_ascii_lowercase(),
    }
}

fn read_entries(path: &Path) -> AppResult<Vec<(usize, Result<EntryInput, String>)>> {
    let size = std::fs::metadata(path)?.len();
    if size > MAX_IMPORT_BYTES {
        return Err(AppError::InvalidInput("檔案太大（上限 5 MB）".into()));
    }
    let raw = std::fs::read(path)?;
    let text = String::from_utf8(raw).map_err(|_| AppError::InvalidInput("檔案不是 UTF-8 編碼。請在 Excel 另存為「CSV UTF-8」".into()))?;
    let text = text.trim_start_matches('\u{feff}');
    let ext = path.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase);
    match ext.as_deref() {
        Some("json") => {
            let v: Value = serde_json::from_str(text).map_err(|_| AppError::InvalidInput("JSON 格式不正確".into()))?;
            let items = v.get("entries").cloned().or_else(|| v.is_array().then(|| v.clone()));
            let Some(Value::Array(items)) = items else {
                return Err(AppError::InvalidInput("JSON 裡找不到 entries 清單".into()));
            };
            Ok(items
                .into_iter()
                .enumerate()
                .map(|(i, item)| {
                    let parsed = serde_json::from_value::<EntryInput>(item)
                        .map(|mut e| {
                            e.kind = kind_of(&e.kind);
                            e
                        })
                        .map_err(|_| "欄位不完整".to_string());
                    (i + 1, parsed)
                })
                .collect())
        }
        Some("csv") => {
            let rows = parse_csv(text);
            let Some((header, body)) = rows.split_first() else {
                return Ok(Vec::new());
            };
            let col = |name: &str| header.iter().position(|h| h.trim().eq_ignore_ascii_case(name));
            let (Some(k), Some(t)) = (col("kind"), col("term")) else {
                return Err(AppError::InvalidInput("CSV 第一列需要欄位名稱，至少有 kind 和 term".into()));
            };
            // Undo the quote export puts before =, +, - and @ (formula guard).
            let get = |r: &Vec<String>, i: Option<usize>| {
                let v = i.and_then(|i| r.get(i)).cloned().unwrap_or_default();
                match v.strip_prefix('\'') {
                    Some(rest) if rest.starts_with(['=', '+', '-', '@']) => rest.to_string(),
                    _ => v,
                }
            };
            Ok(body
                .iter()
                .enumerate()
                .map(|(i, r)| {
                    let enabled = get(r, col("enabled"));
                    let e = EntryInput {
                        id: None,
                        kind: kind_of(&get(r, Some(k))),
                        term: get(r, Some(t)),
                        replacement: Some(get(r, col("replacement"))),
                        category: Some(get(r, col("category"))),
                        case_sensitive: flag(&get(r, col("case_sensitive"))),
                        whole_word: flag(&get(r, col("whole_word"))),
                        enabled: enabled.trim().is_empty() || flag(&enabled),
                        note: Some(get(r, col("note"))),
                    };
                    (i + 2, Ok(e))
                })
                .collect())
        }
        _ => Err(AppError::InvalidInput("請選擇 .csv 或 .json 檔".into())),
    }
}

/// Add the entries of a file; ones already in the list are skipped.
pub fn import(c: &mut Connection, path: &Path) -> AppResult<ImportReport> {
    let entries = read_entries(path)?;
    let tx = c.transaction()?;
    let mut report = ImportReport { added: 0, duplicates: 0, invalid: Vec::new() };
    for (row, parsed) in entries {
        let e = match parsed.and_then(|e| validate(&e).map_err(|err| err.to_string())) {
            Ok(e) => e,
            Err(reason) => {
                report.invalid.push(InvalidRow { row, reason });
                continue;
            }
        };
        if duplicate_of(&tx, &e)?.is_some() {
            report.duplicates += 1;
            continue;
        }
        insert(&tx, &db::new_id(), &e)?;
        report.added += 1;
    }
    tx.commit()?;
    Ok(report)
}

#[cfg(test)]
mod tests;
