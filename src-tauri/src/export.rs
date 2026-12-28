//! Exporting a meeting (F-11): Word, Markdown, plain text, SRT subtitles
//! and JSON, from the current transcript version and the current summary.
//!
//! Rendering is pure (data in, bytes out) so the preview and the file come
//! from the same code. Word, Markdown and plain text share one layout step
//! (`layout`), which decides what appears and in which order; each format
//! only decides how a block looks. SRT and JSON have fixed structures of
//! their own. Writing runs as an `export` job on the IO lane and
//! goes through a temporary file, so a failed export never leaves half a
//! file under the chosen name.

use std::fs;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use docx_rs::{
    AlignmentType, BorderType, Docx, Footer, LineSpacing, NumPages, PageNum, Paragraph, ParagraphBorder, ParagraphBorderPosition,
    ParagraphBorders, Run, RunFonts, Shading, Style, StyleType, Table, TableBorder, TableBorderPosition, TableCell, TableCellMargins,
    TableLayoutType, TableRow, VAlignType, WidthType,
};
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::db::Db;
use crate::error::{AppError, AppResult};
use crate::jobs::{JobContext, JobHandler};
use crate::meetings::speakers::display_name;
use crate::meetings::view;
use crate::summaries::{self, ExportSection, ExportSummary};

mod sample;
pub mod template;

use template::{BlockKind, LineStyle, ListStyle, Look, TemplateInput};

/// Bumped when the JSON layout changes in a way readers must notice.
pub const JSON_SCHEMA_VERSION: u32 = 1;
const PREVIEW_CHARS: usize = 20_000;
const MAX_FILE_STEM_CHARS: usize = 120;
const CJK_FONT: &str = "Microsoft JhengHei";
/// A joined turn starts a new paragraph past this length, so a long talk stays readable.
const MERGED_CHARS: usize = 400;
/// The summary templates' key for confirmed decisions.
const DECISION_KEY: &str = "decision";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Format {
    Docx,
    Md,
    Txt,
    Srt,
    Json,
}

impl Format {
    pub fn extension(self) -> &'static str {
        match self {
            Format::Docx => "docx",
            Format::Md => "md",
            Format::Txt => "txt",
            Format::Srt => "srt",
            Format::Json => "json",
        }
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ExportOptions {
    pub format: Format,
    /// Title, date, length, speakers, tags and notes.
    pub include_info: bool,
    pub include_summary: bool,
    pub include_transcript: bool,
    pub timestamps: bool,
    pub speakers: bool,
    /// The cited times after each summary item.
    pub citations: bool,
    /// SRT: characters per subtitle line; a cue holds two lines.
    pub srt_line_chars: u32,
    /// The template as it was when chosen, so later edits do not reach a
    /// queued export. Missing in older jobs: the standard layout.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub template: Option<TemplateInput>,
}

impl Default for ExportOptions {
    fn default() -> Self {
        Self {
            format: Format::Docx,
            include_info: true,
            include_summary: true,
            include_transcript: true,
            timestamps: true,
            speakers: true,
            citations: false,
            srt_line_chars: 20,
            template: None,
        }
    }
}

impl ExportOptions {
    pub fn validate(&self) -> AppResult<()> {
        if !(8..=60).contains(&self.srt_line_chars) {
            return Err(AppError::InvalidInput("字幕每行字數請設定在 8 到 60 之間".into()));
        }
        let empty = match self.format {
            Format::Srt => false,
            Format::Json => !self.include_info && !self.include_summary && !self.include_transcript,
            _ => {
                let t = self.template();
                t.check()?;
                !t.blocks.iter().any(|b| self.includes(b.kind))
            }
        };
        if empty {
            return Err(AppError::InvalidInput("請至少選一項要匯出的內容".into()));
        }
        Ok(())
    }

    fn template(&self) -> TemplateInput {
        self.template.clone().unwrap_or_else(template::standard)
    }

    fn includes(&self, kind: BlockKind) -> bool {
        match kind {
            BlockKind::Info | BlockKind::Notes => self.include_info,
            BlockKind::Decisions | BlockKind::Summary => self.include_summary,
            BlockKind::Transcript => self.include_transcript,
            BlockKind::Text => true,
        }
    }
}

/// One file of a meeting made from several, on the meeting's timeline.
#[derive(Debug, Clone)]
pub struct Part {
    /// From 1, in play order.
    pub index: i64,
    pub file_name: String,
    /// Known once recognition has prepared the audio.
    pub start_ms: Option<i64>,
    pub duration_ms: Option<i64>,
}

#[derive(Debug, Clone)]
pub struct Line {
    pub start_ms: i64,
    pub end_ms: i64,
    pub speaker_id: Option<String>,
    pub speaker: Option<String>,
    pub text: String,
}

#[derive(Debug, Clone)]
pub struct Doc {
    pub title: String,
    pub meeting_date: String,
    pub duration_ms: Option<i64>,
    pub tags: Vec<String>,
    pub notes: Option<String>,
    /// (id, display name), in label order, only those with segments.
    pub speakers: Vec<(String, String)>,
    pub lines: Vec<Line>,
    pub summary: Option<ExportSummary>,
    /// `single`, `merged` or `tracks`.
    pub audio_layout: String,
    /// The files of a merged or tracks meeting (empty for one file).
    pub parts: Vec<Part>,
}

pub fn load(c: &Connection, meeting_id: &str) -> AppResult<Doc> {
    let (title, meeting_date, duration_ms, notes, audio_layout): (String, String, Option<i64>, Option<String>, String) = c
        .query_row(
            "SELECT title, meeting_date, duration_ms, notes, audio_layout FROM meetings WHERE id = ?1",
            [meeting_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )
        .map_err(|e| match e {
            rusqlite::Error::QueryReturnedNoRows => AppError::NotFound("會議".into()),
            e => e.into(),
        })?;
    let mut tags: Vec<String> = c
        .prepare("SELECT t.name FROM meeting_tags mt JOIN tags t ON t.id = mt.tag_id WHERE mt.meeting_id = ?1")?
        .query_map([meeting_id], |r| r.get(0))?
        .collect::<Result<_, _>>()?;
    tags.sort();

    let mut speakers = Vec::new();
    let mut lines = Vec::new();
    if let Some(t) = view::transcript(c, meeting_id)? {
        let names: std::collections::HashMap<&str, String> =
            t.speakers.iter().map(|s| (s.id.as_str(), display_name(&s.label, s.display_name.as_deref()))).collect();
        for s in &t.segments {
            let text = s.edited_text.as_deref().or(s.normalized_text.as_deref()).unwrap_or(&s.raw_text).trim();
            if text.is_empty() {
                continue;
            }
            lines.push(Line {
                start_ms: s.start_ms,
                end_ms: s.end_ms,
                speaker_id: s.speaker_id.clone(),
                speaker: s.speaker_id.as_deref().and_then(|id| names.get(id).cloned()),
                text: text.to_string(),
            });
        }
        for s in &t.speakers {
            if lines.iter().any(|l| l.speaker_id.as_deref() == Some(s.id.as_str())) {
                speakers.push((s.id.clone(), names[s.id.as_str()].clone()));
            }
        }
    }
    let parts = c
        .prepare(
            "SELECT part_index, original_filename, offset_ms, coalesce(duration_ms, header_duration_ms)
             FROM audio_files WHERE meeting_id = ?1 AND kind = 'import_part' ORDER BY part_index",
        )?
        .query_map([meeting_id], |r| Ok(Part { index: r.get(0)?, file_name: r.get(1)?, start_ms: r.get(2)?, duration_ms: r.get(3)? }))?
        .collect::<Result<_, _>>()?;
    Ok(Doc {
        title, meeting_date, duration_ms, tags, notes, speakers, lines,
        summary: summaries::for_export(c, meeting_id)?, audio_layout, parts,
    })
}

// -- formatting helpers ------------------------------------------------------

/// 01:02:03 (always with hours, so columns line up in long meetings).
pub fn clock(ms: i64) -> String {
    let s = ms.max(0) / 1000;
    format!("{:02}:{:02}:{:02}", s / 3600, s % 3600 / 60, s % 60)
}

/// SRT time: HH:MM:SS,mmm.
pub fn srt_time(ms: i64) -> String {
    let ms = ms.max(0);
    format!("{},{:03}", clock(ms), ms % 1000)
}

fn duration_text(ms: i64) -> String {
    let min = (ms.max(0) as f64 / 60_000.0).round() as i64;
    match (min / 60, min % 60) {
        (0, m) => format!("{m} 分鐘"),
        (h, 0) => format!("{h} 小時"),
        (h, m) => format!("{h} 小時 {m} 分"),
    }
}

/// A file name for the save dialog: 「2026-12-14 週會.docx」, without
/// characters Windows refuses and without reserved device names.
pub fn file_name(doc_title: &str, date: &str, format: Format) -> String {
    format!("{}.{}", file_stem(&format!("{date} {doc_title}")), format.extension())
}

/// `raw` made safe as a Windows file name without its extension: no
/// reserved characters or device names, at most 120 characters.
pub fn file_stem(raw: &str) -> String {
    let mut stem: String = raw
        .chars()
        .map(|c| if c.is_control() || matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') { '_' } else { c })
        .take(MAX_FILE_STEM_CHARS)
        .collect();
    stem = stem.trim().trim_end_matches(['.', ' ']).to_string();
    let upper = stem.to_ascii_uppercase();
    let base = upper.split('.').next().unwrap_or_default();
    let reserved = matches!(base, "CON" | "PRN" | "AUX" | "NUL")
        || (base.len() == 4 && (base.starts_with("COM") || base.starts_with("LPT")) && base.as_bytes()[3].is_ascii_digit());
    if stem.is_empty() || reserved {
        stem = format!("會議_{stem}");
    }
    stem
}

fn info_rows(doc: &Doc) -> Vec<(&'static str, String)> {
    let mut rows = vec![("日期", doc.meeting_date.clone())];
    if let Some(d) = doc.duration_ms {
        rows.push(("長度", duration_text(d)));
    }
    if !doc.speakers.is_empty() {
        rows.push(("講者", doc.speakers.iter().map(|(_, n)| n.as_str()).collect::<Vec<_>>().join("、")));
    }
    if !doc.tags.is_empty() {
        rows.push(("標籤", doc.tags.join("、")));
    }
    rows
}

const STALE_NOTE: &str = "注意：摘要產生後逐字稿又有修改，內容可能需要更新。";

fn item_suffix(item: &summaries::ExportItem, o: &ExportOptions) -> String {
    let mut parts = Vec::new();
    if o.speakers && !item.speakers.is_empty() {
        parts.push(format!("講者：{}", item.speakers.join("、")));
    }
    if o.citations && !item.cited_ms.is_empty() {
        parts.push(item.cited_ms.iter().map(|ms| clock(*ms)).collect::<Vec<_>>().join("、"));
    }
    if parts.is_empty() { String::new() } else { format!("（{}）", parts.join("；")) }
}

// -- layout ------------------------------------------------------------------

/// One piece of the document, before any format is applied. Also what the
/// layout preview draws.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "kind", content = "value", rename_all = "camelCase")]
pub enum Block {
    Title(String),
    /// Level 1 for a part of the document, 2 for a section inside it.
    Heading { level: u8, text: String },
    /// Label and value, one per line.
    Fields(Vec<(&'static str, String)>),
    Warning(&'static str),
    /// Text that may hold line breaks, and a remark on its own line.
    Text { text: String, remark: Option<String> },
    /// Each item's text and the suffix that says where it came from.
    Items(Vec<(String, String)>),
    /// Each line's time and speaker (empty when neither is shown), and its text.
    Lines(Vec<(String, String)>),
    Table(Grid),
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Grid {
    pub head: Vec<&'static str>,
    /// The first column names its row; the header row is then only shown
    /// where the format needs one (Markdown).
    pub row_names: bool,
    /// Short cells sit in the middle of their row; long text starts at the top.
    pub middle: bool,
    /// Column widths in percent.
    pub widths: Vec<usize>,
    pub rows: Vec<Vec<String>>,
}

fn section_block(sec: &ExportSection, o: &ExportOptions) -> Block {
    match &sec.edited_text {
        Some(t) => Block::Text {
            text: t.clone(),
            remark: (o.speakers && !sec.speakers.is_empty()).then(|| format!("（來源講者：{}）", sec.speakers.join("、"))),
        },
        None => Block::Items(sec.items.iter().map(|i| (i.text.clone(), item_suffix(i, o))).collect()),
    }
}

fn decision_grid(sec: &ExportSection, o: &ExportOptions) -> Grid {
    let mut head = vec!["編號", "決議"];
    if o.speakers {
        head.push("講者");
    }
    if o.citations {
        head.push("引用時間");
    }
    let rows = sec
        .items
        .iter()
        .enumerate()
        .map(|(i, item)| {
            let mut row = vec![(i + 1).to_string(), item.text.clone()];
            if o.speakers {
                row.push(item.speakers.join("、"));
            }
            if o.citations {
                row.push(item.cited_ms.iter().map(|ms| clock(*ms)).collect::<Vec<_>>().join("、"));
            }
            row
        })
        .collect();
    let side = (head.len() - 2) * 20;
    let mut widths = vec![10, 90 - side];
    widths.resize(head.len(), 20);
    Grid { head, row_names: false, middle: true, widths, rows }
}

fn line_grid(lines: &[Line], o: &ExportOptions) -> Grid {
    let (mut head, mut widths, mut rest) = (vec![], vec![], 100);
    for (on, name, width) in [(o.timestamps, "時間", 16), (o.speakers, "講者", 18)] {
        if on {
            head.push(name);
            widths.push(width);
            rest -= width;
        }
    }
    head.push("內容");
    widths.push(rest);
    let rows = lines
        .iter()
        .map(|l| {
            let mut row = vec![];
            if o.timestamps {
                row.push(clock(l.start_ms));
            }
            if o.speakers {
                row.push(speaker_name(l));
            }
            row.push(l.text.clone());
            row
        })
        .collect();
    Grid { head, row_names: false, middle: false, widths, rows }
}

/// Joins consecutive lines of one speaker. Lines without a speaker stay
/// apart: they may come from different people.
fn merge_lines(lines: &[Line]) -> Vec<Line> {
    let mut out: Vec<Line> = Vec::new();
    for l in lines {
        if let Some(last) = out.last_mut().filter(|p| {
            p.speaker_id.is_some() && p.speaker_id == l.speaker_id && p.text.chars().count() + l.text.chars().count() <= MERGED_CHARS
        }) {
            // Words need a space between them, Chinese does not.
            if last.text.chars().last().is_some_and(|c| c.is_ascii()) && l.text.starts_with(|c: char| c.is_ascii_alphanumeric()) {
                last.text.push(' ');
            }
            last.text.push_str(&l.text);
            last.end_ms = l.end_ms;
        } else {
            out.push(l.clone());
        }
    }
    out
}

/// The confirmed decisions, unless the summary has none.
fn decisions(doc: &Doc) -> Option<&ExportSection> {
    doc.summary.as_ref()?.sections.iter().find(|s| {
        s.key == DECISION_KEY && (!s.items.is_empty() || s.edited_text.as_deref().is_some_and(|t| !t.trim().is_empty()))
    })
}

fn layout(doc: &Doc, o: &ExportOptions) -> Vec<Block> {
    let t = o.template();
    // Columns do not line up in plain text, so it always gets lists.
    let tables = o.format != Format::Txt;
    let heading = |level, text: &str| Block::Heading { level, text: text.into() };
    let mut warned = false;
    let mut warn = |out: &mut Vec<Block>| {
        if doc.summary.as_ref().is_some_and(|s| s.stale) && !warned {
            warned = true;
            out.push(Block::Warning(STALE_NOTE));
        }
    };
    let mut out = vec![Block::Title(doc.title.clone())];
    for b in t.blocks.iter().filter(|b| o.includes(b.kind)) {
        match b.kind {
            BlockKind::Info => {
                let rows = info_rows(doc);
                out.push(if tables && t.info_style == ListStyle::Table {
                    let rows = rows.into_iter().map(|(k, v)| vec![k.to_string(), v]).collect();
                    Block::Table(Grid { head: vec!["項目", "內容"], row_names: true, middle: true, widths: vec![20, 80], rows })
                } else {
                    Block::Fields(rows)
                });
            }
            BlockKind::Notes => {
                if let Some(n) = doc.notes.as_deref().filter(|n| !n.trim().is_empty()) {
                    out.push(heading(1, &b.title));
                    out.push(Block::Text { text: n.into(), remark: None });
                }
            }
            BlockKind::Text => {
                out.push(heading(1, &b.title));
                out.push(Block::Text { text: b.text.clone(), remark: None });
            }
            BlockKind::Decisions => {
                if let Some(sec) = decisions(doc) {
                    out.push(heading(1, &b.title));
                    warn(&mut out);
                    out.push(if tables && t.decision_style == ListStyle::Table && sec.edited_text.is_none() {
                        Block::Table(decision_grid(sec, o))
                    } else {
                        section_block(sec, o)
                    });
                }
            }
            BlockKind::Summary => {
                let Some(s) = &doc.summary else { continue };
                let apart = t.has(BlockKind::Decisions);
                let sections: Vec<_> = s.sections.iter().filter(|s| !(apart && s.key == DECISION_KEY)).collect();
                if apart && sections.is_empty() {
                    continue;
                }
                out.push(heading(1, &b.title));
                warn(&mut out);
                for sec in sections {
                    out.push(heading(2, &sec.title));
                    out.push(section_block(sec, o));
                }
            }
            BlockKind::Transcript => {
                if doc.lines.is_empty() {
                    continue;
                }
                out.push(heading(1, &b.title));
                let merged;
                let lines = if t.line_style == LineStyle::Merged {
                    merged = merge_lines(&doc.lines);
                    &merged
                } else {
                    &doc.lines
                };
                out.push(if tables && t.line_style == LineStyle::Table {
                    Block::Table(line_grid(lines, o))
                } else {
                    Block::Lines(lines.iter().map(|l| (line_head(l, o), l.text.clone())).collect())
                });
            }
        }
    }
    out
}

fn speaker_name(l: &Line) -> String {
    l.speaker.clone().unwrap_or_else(|| "未指定講者".into())
}

fn line_head(l: &Line, o: &ExportOptions) -> String {
    let mut head = Vec::new();
    if o.timestamps {
        head.push(format!("[{}]", clock(l.start_ms)));
    }
    if o.speakers {
        head.push(speaker_name(l));
    }
    head.join(" ")
}

// -- Markdown and plain text -------------------------------------------------

fn md_escape(text: &str) -> String {
    // Keep the text readable: escape only what would turn a line into markup.
    text.lines()
        .map(|l| {
            let t = l.trim_start();
            if t.starts_with('#') || t.starts_with('>') || t.starts_with("- ") || t.starts_with("* ") || t.starts_with("```") {
                format!("\\{l}")
            } else {
                l.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join("  \n")
}

fn md_row<'a>(cells: impl Iterator<Item = &'a str>) -> String {
    let cells: Vec<String> = cells.map(|c| c.replace('|', "\\|").lines().collect::<Vec<_>>().join("<br>")).collect();
    format!("| {} |\n", cells.join(" | "))
}

pub fn markdown(doc: &Doc, o: &ExportOptions) -> String {
    let mut out = String::new();
    for block in layout(doc, o) {
        match block {
            Block::Title(t) => out.push_str(&format!("# {}\n\n", md_escape(&t))),
            Block::Heading { level, text } => {
                out.push_str(&format!("{} {}\n\n", if level == 1 { "##" } else { "###" }, md_escape(&text)));
            }
            Block::Fields(rows) => {
                for (k, v) in rows {
                    out.push_str(&format!("- {k}：{v}\n"));
                }
                out.push('\n');
            }
            Block::Warning(t) => out.push_str(&format!("> {t}\n\n")),
            Block::Text { text, remark } => {
                out.push_str(&md_escape(&text));
                if let Some(r) = remark {
                    out.push_str(&format!("  \n{r}"));
                }
                out.push_str("\n\n");
            }
            Block::Items(items) => {
                for (text, suffix) in items {
                    out.push_str(&format!("- {}{suffix}\n", md_escape(&text)));
                }
                out.push('\n');
            }
            Block::Lines(lines) => {
                for (head, text) in lines {
                    if !head.is_empty() {
                        out.push_str(&format!("**{head}**："));
                    }
                    out.push_str(&format!("{}\n\n", md_escape(&text)));
                }
            }
            Block::Table(g) => {
                out.push_str(&md_row(g.head.iter().copied()));
                out.push_str(&md_row(g.head.iter().map(|_| "---")));
                for row in &g.rows {
                    out.push_str(&md_row(row.iter().map(String::as_str)));
                }
                out.push('\n');
            }
        }
    }
    format!("{}\n", out.trim_end())
}

pub fn plain_text(doc: &Doc, o: &ExportOptions) -> String {
    let mut out = String::new();
    for block in layout(doc, o) {
        match block {
            Block::Title(t) => out.push_str(&format!("{t}\n")),
            Block::Heading { level: 1, text } => out.push_str(&format!("\n【{text}】\n")),
            Block::Heading { text, .. } => out.push_str(&format!("\n{text}\n")),
            Block::Fields(rows) => {
                for (k, v) in rows {
                    out.push_str(&format!("{k}：{v}\n"));
                }
            }
            Block::Warning(t) => out.push_str(&format!("{t}\n")),
            Block::Text { text, remark } => {
                out.push_str(&format!("{text}\n"));
                if let Some(r) = remark {
                    out.push_str(&format!("{r}\n"));
                }
            }
            Block::Items(items) => {
                for (text, suffix) in items {
                    out.push_str(&format!("・{text}{suffix}\n"));
                }
            }
            Block::Lines(lines) => {
                for (head, text) in lines {
                    if !head.is_empty() {
                        out.push_str(&format!("{head}："));
                    }
                    out.push_str(&format!("{text}\n"));
                }
            }
            // `layout` gives plain text lists instead.
            Block::Table(g) => {
                for row in &g.rows {
                    out.push_str(&format!("{}\n", row.join("　")));
                }
            }
        }
    }
    out.replace('\n', "\r\n")
}

// -- SRT ---------------------------------------------------------------------

const BREAK_AFTER: &[char] = &['。', '，', '、', '？', '！', '；', '：', ',', '.', '?', '!', ';', ':', ' '];

/// Splits `text` into pieces of at most `max` characters, preferring to
/// break after punctuation or a space in the second half of a piece.
fn split_text(text: &str, max: usize) -> Vec<String> {
    let chars: Vec<char> = text.chars().collect();
    let mut out = Vec::new();
    let mut start = 0;
    while start < chars.len() {
        let mut end = (start + max).min(chars.len());
        if let Some(p) = (start + max / 2..end).rev().find(|&i| BREAK_AFTER.contains(&chars[i])).filter(|_| end < chars.len()) {
            end = p + 1;
        }
        let piece: String = chars[start..end].iter().collect::<String>().trim().to_string();
        if !piece.is_empty() {
            out.push(piece);
        }
        start = end;
    }
    out
}

/// Two lines of at most `line` characters each.
fn wrap_cue(text: &str, line: usize) -> String {
    let chars: Vec<char> = text.chars().collect();
    if chars.len() <= line {
        return text.to_string();
    }
    let parts = split_text(text, line);
    if parts.len() <= 2 {
        return parts.join("\n");
    }
    // Rare (break points fell badly): balance the two lines instead.
    let half = chars.len().div_ceil(2);
    format!("{}\n{}", chars[..half].iter().collect::<String>(), chars[half..].iter().collect::<String>().trim())
}

pub fn srt(doc: &Doc, o: &ExportOptions) -> String {
    let line = o.srt_line_chars as usize;
    let mut out = String::new();
    let mut n = 0;
    for l in &doc.lines {
        let text = match (&l.speaker, o.speakers) {
            (Some(s), true) => format!("{s}：{}", l.text),
            _ => l.text.clone(),
        };
        let pieces = split_text(&text, line * 2);
        let total: usize = pieces.iter().map(|p| p.chars().count()).sum::<usize>().max(1);
        let span = (l.end_ms - l.start_ms).max(1);
        let mut at = l.start_ms;
        let mut used = 0;
        for (i, piece) in pieces.iter().enumerate() {
            used += piece.chars().count();
            // Time shared by character count; the last piece ends with the segment.
            let end = if i + 1 == pieces.len() { l.end_ms } else { l.start_ms + span * used as i64 / total as i64 };
            n += 1;
            out.push_str(&format!("{n}\n{} --> {}\n{}\n\n", srt_time(at), srt_time(end.max(at)), wrap_cue(piece, line)));
            at = end;
        }
    }
    out.replace('\n', "\r\n")
}

// -- JSON --------------------------------------------------------------------

pub fn json_value(doc: &Doc, o: &ExportOptions) -> Value {
    let mut v = json!({
        "schemaVersion": JSON_SCHEMA_VERSION,
        "generator": "Meeting Studio AI",
        "meeting": { "title": doc.title, "meetingDate": doc.meeting_date },
    });
    if o.include_info {
        v["meeting"]["durationMs"] = json!(doc.duration_ms);
        v["meeting"]["tags"] = json!(doc.tags);
        v["meeting"]["notes"] = json!(doc.notes);
        // Which file each stretch of the timeline came from (timestamps are meeting time).
        if !doc.parts.is_empty() {
            v["meeting"]["audioLayout"] = json!(doc.audio_layout);
            v["parts"] = json!(doc
                .parts
                .iter()
                .map(|p| json!({ "index": p.index, "fileName": p.file_name, "startMs": p.start_ms, "durationMs": p.duration_ms }))
                .collect::<Vec<_>>());
        }
    }
    if o.speakers {
        v["speakers"] = json!(doc.speakers.iter().map(|(id, name)| json!({ "id": id, "name": name })).collect::<Vec<_>>());
    }
    if o.include_summary {
        v["summary"] = json!(doc.summary);
    }
    if o.include_transcript {
        v["transcript"] = json!(doc
            .lines
            .iter()
            .map(|l| {
                let mut seg = json!({ "text": l.text });
                if o.timestamps {
                    seg["startMs"] = json!(l.start_ms);
                    seg["endMs"] = json!(l.end_ms);
                }
                if o.speakers {
                    seg["speakerId"] = json!(l.speaker_id);
                }
                seg
            })
            .collect::<Vec<_>>());
    }
    v
}

// -- Word --------------------------------------------------------------------

fn fonts() -> RunFonts {
    RunFonts::new().east_asia(CJK_FONT).ascii("Calibri").hi_ansi("Calibri")
}

fn heading_style(id: &str, name: &str, level: usize, size: usize) -> Style {
    Style::new(id, StyleType::Paragraph).name(name).based_on("Normal").next("Normal").outline_lvl(level).bold().size(size).fonts(fonts())
}

fn para(text: &str) -> Paragraph {
    // Line breaks inside a paragraph become Word line breaks.
    let mut p = Paragraph::new();
    for (i, l) in text.lines().enumerate() {
        let mut run = Run::new().fonts(fonts());
        if i > 0 {
            run = run.add_break(docx_rs::BreakType::TextWrapping);
        }
        p = p.add_run(run.add_text(l));
    }
    p
}

fn heading(text: &str, style: &str) -> Paragraph {
    Paragraph::new().style(style).add_run(Run::new().add_text(text))
}

/// Between the default margins of an A4 page, in twentieths of a point.
const TEXT_WIDTH: usize = 8504;
const NAVY: &str = "1F3A5F";
const BLUE: &str = "2F5C8F";

/// `p` with one line under it.
fn underlined(mut p: Paragraph, kind: BorderType, size: usize, space: usize) -> Paragraph {
    let line = ParagraphBorder::new(ParagraphBorderPosition::Bottom).val(kind).size(size).space(space).color(NAVY);
    p.property = p.property.set_borders(ParagraphBorders::with_empty().set(line));
    p
}

fn spaced(p: Paragraph, before: u32, after: u32) -> Paragraph {
    p.line_spacing(LineSpacing::new().before(before).after(after))
}

fn docx_table(g: &Grid, look: Look) -> Table {
    let formal = look == Look::Formal;
    let (line, head_fill, name_fill) = if formal { ("A9B8CC", NAVY, "E6ECF4") } else { ("C9CED9", "EEF0F4", "EEF0F4") };
    let widths: Vec<usize> = g.widths.iter().map(|w| TEXT_WIDTH * w / 100).collect();
    let cell = |text: &str, i: usize, fill: Option<&str>, color: Option<&str>| {
        let mut p = Paragraph::new();
        for (n, l) in text.lines().enumerate() {
            let mut run = Run::new().fonts(fonts());
            if n > 0 {
                run = run.add_break(docx_rs::BreakType::TextWrapping);
            }
            if fill.is_some() {
                run = run.bold();
            }
            if let Some(c) = color {
                run = run.color(c);
            }
            p = p.add_run(run.add_text(l));
        }
        let mut c = TableCell::new().width(widths[i], WidthType::Dxa).add_paragraph(p);
        if g.middle {
            c = c.vertical_align(VAlignType::Center);
        }
        match fill {
            Some(f) => c.shading(Shading::new().fill(f)),
            None => c,
        }
    };
    let mut rows = vec![];
    if !g.row_names {
        let color = formal.then_some("FFFFFF");
        rows.push(TableRow::new(g.head.iter().enumerate().map(|(i, h)| cell(h, i, Some(head_fill), color)).collect()));
    }
    for r in &g.rows {
        let named = |i: usize| g.row_names && i == 0;
        rows.push(TableRow::new(
            r.iter()
                .enumerate()
                .map(|(i, t)| cell(t, i, named(i).then_some(name_fill), (formal && named(i)).then_some(NAVY)))
                .collect(),
        ));
    }
    let mut table = Table::new(rows)
        .set_grid(widths.clone())
        .width(widths.iter().sum(), WidthType::Dxa)
        .layout(TableLayoutType::Fixed)
        .margins(TableCellMargins::new().margin(60, 110, 60, 110));
    for side in [
        TableBorderPosition::Top,
        TableBorderPosition::Bottom,
        TableBorderPosition::Left,
        TableBorderPosition::Right,
        TableBorderPosition::InsideH,
        TableBorderPosition::InsideV,
    ] {
        table = table.set_border(TableBorder::new(side).size(4).color(line));
    }
    table
}

fn page_footer() -> Footer {
    // Size and colour come from the style: the page number fields take no run formatting.
    let run = |t: &str| Run::new().add_text(t);
    Footer::new().add_paragraph(
        Paragraph::new()
            .style("Footer")
            .align(AlignmentType::Center)
            .add_run(run("第 "))
            .add_page_num(PageNum::new())
            .add_run(run(" 頁，共 "))
            .add_num_pages(NumPages::new())
            .add_run(run(" 頁")),
    )
}

pub fn docx(doc: &Doc, o: &ExportOptions) -> AppResult<Vec<u8>> {
    let t = o.template();
    let formal = t.look == Look::Formal;
    let run = |text: String| Run::new().fonts(fonts()).add_text(text);
    // Body text of the formal look gets air below it; the plain look never had any.
    let body = |p: Paragraph| if formal { spaced(p, 0, 80) } else { p };
    let size = t.font_pt as usize * 2;
    let style = |id, name, level, size, color: &str| {
        let s = heading_style(id, name, level, size);
        if formal { s.color(color) } else { s }
    };
    let mut d = Docx::new()
        .default_fonts(fonts())
        .default_size(size)
        .add_style(style("Title", "Title", 0, size + 14, NAVY))
        .add_style(style("Heading1", "heading 1", 0, size + 8, NAVY))
        .add_style(style("Heading2", "heading 2", 1, size + 4, BLUE));
    if t.page_numbers {
        let footer = Style::new("Footer", StyleType::Paragraph).name("footer").based_on("Normal").size(18).color("586174").fonts(fonts());
        d = d.add_style(footer).footer(page_footer());
    }
    for block in layout(doc, o) {
        match block {
            Block::Title(text) => {
                let p = heading(&text, "Title");
                d = d.add_paragraph(if formal {
                    spaced(underlined(p.align(AlignmentType::Center), BorderType::Double, 6, 6), 0, 240)
                } else {
                    p.align(AlignmentType::Left)
                });
            }
            Block::Heading { level, text } => {
                let p = heading(&text, if level == 1 { "Heading1" } else { "Heading2" });
                d = d.add_paragraph(match (formal, level) {
                    (false, _) => p,
                    (true, 1) => spaced(underlined(p, BorderType::Single, 6, 3), 280, 120).keep_next(true),
                    (true, _) => spaced(p, 160, 60).keep_next(true),
                });
            }
            Block::Fields(rows) => {
                for (k, v) in rows {
                    d = d.add_paragraph(body(Paragraph::new().add_run(run(format!("{k}：")).bold()).add_run(run(v))));
                }
            }
            Block::Warning(text) => d = d.add_paragraph(body(Paragraph::new().add_run(run(text.into()).color("B45309")))),
            Block::Text { text, remark } => {
                d = d.add_paragraph(body(para(&text)));
                if let Some(r) = remark {
                    d = d.add_paragraph(body(para(&r)));
                }
            }
            Block::Items(items) => {
                for (text, suffix) in items {
                    d = d.add_paragraph(body(para(&format!("・{text}{suffix}"))));
                }
            }
            Block::Lines(lines) => {
                for (head, text) in lines {
                    let mut p = Paragraph::new();
                    if !head.is_empty() {
                        p = p.add_run(run(format!("{head}　")).bold().color("4B5563"));
                    }
                    d = d.add_paragraph(body(p.add_run(run(text))));
                }
            }
            // The paragraph after it keeps two tables from joining, and Word wants one at the end.
            Block::Table(g) => d = d.add_table(docx_table(&g, t.look)).add_paragraph(Paragraph::new()),
        }
    }
    let mut buf = Cursor::new(Vec::new());
    d.build().pack(&mut buf).map_err(|e| AppError::Internal(format!("Word 檔產生失敗：{e}")))?;
    Ok(buf.into_inner())
}

// -- preview and writing -----------------------------------------------------

pub fn render(doc: &Doc, o: &ExportOptions) -> AppResult<Vec<u8>> {
    Ok(match o.format {
        Format::Docx => docx(doc, o)?,
        Format::Md => markdown(doc, o).into_bytes(),
        // BOM: Notepad and Excel then read the file as UTF-8.
        Format::Txt => [b"\xEF\xBB\xBF".as_slice(), plain_text(doc, o).as_bytes()].concat(),
        Format::Srt => [b"\xEF\xBB\xBF".as_slice(), srt(doc, o).as_bytes()].concat(),
        Format::Json => {
            let mut s = serde_json::to_string_pretty(&json_value(doc, o)).map_err(|e| AppError::Internal(e.to_string()))?;
            s.push('\n');
            s.into_bytes()
        }
    })
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportPreview {
    /// What the file will say; empty for Word.
    pub text: String,
    /// The layout, for the formats that have one (Word and Markdown).
    pub blocks: Vec<Block>,
    pub truncated: bool,
    pub file_name: String,
    /// Things worth knowing before saving (no summary yet, stale summary…).
    pub notes: Vec<String>,
    pub has_summary: bool,
    pub has_transcript: bool,
}

/// The first blocks holding about `max` characters, and whether any were left out.
fn clip(blocks: Vec<Block>, max: usize) -> (Vec<Block>, bool) {
    fn take<T>(rows: &mut Vec<T>, left: &mut usize, size: impl Fn(&T) -> usize) -> bool {
        let all = rows.len();
        let mut keep = 0;
        while keep < all && *left > 0 {
            *left = left.saturating_sub(size(&rows[keep]));
            keep += 1;
        }
        rows.truncate(keep);
        keep < all
    }
    let chars = |s: &str| s.chars().count();
    let pair = |(a, b): &(String, String)| chars(a) + chars(b);
    let mut left = max;
    let mut out = Vec::new();
    for mut b in blocks {
        if left == 0 {
            return (out, true);
        }
        let cut = match &mut b {
            Block::Items(rows) | Block::Lines(rows) => take(rows, &mut left, pair),
            Block::Table(g) => take(&mut g.rows, &mut left, |r| r.iter().map(|c| chars(c)).sum()),
            Block::Text { text, .. } => {
                let n = chars(text);
                let cut = n > left;
                if cut {
                    *text = text.chars().take(left).collect();
                }
                left = left.saturating_sub(n);
                cut
            }
            _ => false,
        };
        out.push(b);
        if cut {
            return (out, true);
        }
    }
    (out, false)
}

/// Without a meeting, the preview shows a made-up one.
pub fn preview(c: &Connection, meeting_id: Option<&str>, o: &ExportOptions) -> AppResult<ExportPreview> {
    o.validate()?;
    let doc = match meeting_id {
        Some(id) => load(c, id)?,
        None => sample::doc(),
    };
    let (blocks, clipped) = match o.format {
        Format::Docx | Format::Md => clip(layout(&doc, o), PREVIEW_CHARS),
        _ => (vec![], false),
    };
    let full = match o.format {
        Format::Docx => String::new(),
        Format::Md => markdown(&doc, o),
        Format::Txt => plain_text(&doc, o).replace("\r\n", "\n"),
        Format::Srt => srt(&doc, o).replace("\r\n", "\n"),
        Format::Json => serde_json::to_string_pretty(&json_value(&doc, o)).map_err(|e| AppError::Internal(e.to_string()))?,
    };
    let mut notes = Vec::new();
    let t = o.template();
    let has = |k| o.format == Format::Json || t.has(k);
    let wants_summary = o.include_summary && o.format != Format::Srt && (has(BlockKind::Summary) || has(BlockKind::Decisions));
    let wants_transcript = o.format == Format::Srt || (o.include_transcript && has(BlockKind::Transcript));
    if wants_summary && doc.summary.is_none() {
        notes.push("這場會議還沒有摘要，檔案裡不會有摘要。".into());
    }
    if doc.summary.as_ref().is_some_and(|s| s.stale) && wants_summary {
        notes.push("摘要產生後逐字稿又有修改，摘要可能需要更新。".into());
    }
    let wants_decisions = wants_summary && o.format != Format::Json && t.has(BlockKind::Decisions);
    if wants_decisions && doc.summary.is_some() && decisions(&doc).is_none() {
        notes.push("這場會議的摘要沒有「決議」，檔案會略過這個區塊。".into());
    }
    if wants_transcript && doc.lines.is_empty() {
        notes.push("這場會議還沒有逐字稿。".into());
    }
    if o.format == Format::Srt {
        notes.push("字幕檔只包含逐字稿。".into());
    }
    let long = full.chars().count() > PREVIEW_CHARS;
    Ok(ExportPreview {
        text: if long { full.chars().take(PREVIEW_CHARS).collect() } else { full },
        blocks,
        truncated: long || clipped,
        file_name: file_name(&doc.title, &doc.meeting_date, o.format),
        notes,
        has_summary: doc.summary.is_some(),
        has_transcript: !doc.lines.is_empty(),
    })
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportRequest {
    pub meeting_id: String,
    pub options: ExportOptions,
    /// Chosen in the save dialog.
    pub path: String,
}

impl ExportRequest {
    /// An absolute path whose extension matches the format, in a folder that exists.
    pub fn validate(&self) -> AppResult<PathBuf> {
        self.options.validate()?;
        let path = PathBuf::from(&self.path);
        if !path.is_absolute() || path.file_name().is_none() {
            return Err(AppError::InvalidInput("請選擇要儲存的位置".into()));
        }
        let ext = path.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase);
        if ext.as_deref() != Some(self.options.format.extension()) {
            return Err(AppError::InvalidInput(format!("檔名的副檔名應為 .{}", self.options.format.extension())));
        }
        if !path.parent().is_some_and(Path::is_dir) {
            return Err(AppError::InvalidInput("儲存的資料夾不存在".into()));
        }
        Ok(path)
    }
}

/// Writes next to the target first, then replaces it.
pub fn write_file(path: &Path, bytes: &[u8]) -> AppResult<()> {
    let tmp = path.with_extension(format!("{}.partial", path.extension().and_then(|e| e.to_str()).unwrap_or("tmp")));
    fs::write(&tmp, bytes).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        AppError::coded("EXPORT_WRITE_FAILED", format!("無法寫入檔案：{e}"))
    })?;
    fs::rename(&tmp, path).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        AppError::coded("EXPORT_WRITE_FAILED", format!("無法儲存檔案（檔案可能正被其他程式開啟）：{e}"))
    })
}

/// Text exports, and audio downloads (`{"audio": …}` parameters).
pub struct ExportJob {
    pub db: Arc<Db>,
    pub audio: crate::audio_export::AudioExporter,
}

impl JobHandler for ExportJob {
    fn run(&self, ctx: &JobContext) -> AppResult<()> {
        if let Some(audio) = ctx.params.get("audio") {
            let request = serde_json::from_value(audio.clone())
                .map_err(|_| AppError::InvalidInput("下載音檔的設定無法讀取".into()))?;
            return self.audio.run(ctx, request);
        }
        let request: ExportRequest =
            serde_json::from_value(ctx.params.clone()).map_err(|_| AppError::InvalidInput("匯出設定無法讀取".into()))?;
        let path = request.validate()?;
        ctx.progress("讀取會議", Some(0.1));
        let doc = self.db.with(|c| load(c, &request.meeting_id))?;
        ctx.check_cancelled()?;
        ctx.progress("產生檔案", Some(0.4));
        let bytes = render(&doc, &request.options)?;
        ctx.check_cancelled()?;
        ctx.progress("寫入檔案", Some(0.8));
        write_file(&path, &bytes)?;
        tracing::info!(format = request.options.format.extension(), bytes = bytes.len(), "meeting exported");
        Ok(())
    }
}

#[cfg(test)]
mod tests;
