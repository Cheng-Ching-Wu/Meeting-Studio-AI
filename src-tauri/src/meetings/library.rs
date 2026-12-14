//! The meeting library behind the history page (F-10): filters, sorting and
//! full-text search over titles, the current transcript version and the
//! current summary.
//!
//! Search uses the trigram FTS index for queries of three characters or
//! more; trigram cannot match anything shorter, so those fall back to LIKE.
//! The segment triggers index every version's segments, so hits are always
//! narrowed to the current version here.

use rusqlite::types::Value;
use rusqlite::{Connection, OptionalExtension, params_from_iter};
use serde::{Deserialize, Serialize};

use super::view::{MeetingSummary, SUMMARY_COLUMN_COUNT, SUMMARY_COLUMNS, summary_from_row};
use crate::error::{AppError, AppResult};

const MAX_QUERY_CHARS: usize = 200;
const DEFAULT_LIMIT: u32 = 200;
const MAX_LIMIT: u32 = 500;
/// Characters of context kept on each side of a match in a snippet.
const SNIPPET_RADIUS: usize = 30;
const PREVIEW_CHARS: usize = 160;
const TRANSCRIPT_STATUSES: &[&str] = &["none", "queued", "processing", "done", "failed"];
const SUMMARY_STATUSES: &[&str] = &["none", "queued", "processing", "done", "failed", "stale"];

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Archived {
    #[default]
    Exclude,
    Only,
    Include,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Sort {
    #[default]
    DateDesc,
    DateAsc,
    Title,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct LibraryQuery {
    pub text: String,
    /// Inclusive, YYYY-MM-DD.
    pub date_from: Option<String>,
    pub date_to: Option<String>,
    /// A meeting must carry every tag listed (case-insensitive).
    pub tags: Vec<String>,
    pub transcript_status: Vec<String>,
    pub summary_status: Vec<String>,
    pub favorite_only: bool,
    pub archived: Archived,
    pub sort: Sort,
    pub limit: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchHit {
    /// 'title', 'segment' or 'summary': where the shown snippet comes from.
    pub source: String,
    /// Matching rows in this meeting (title, segments and summary together).
    pub count: i64,
    pub snippet: String,
    pub segment_id: Option<String>,
    pub start_ms: Option<i64>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LibraryItem {
    #[serde(flatten)]
    pub summary: MeetingSummary,
    /// Speakers with at least one segment in the current version.
    pub speaker_count: i64,
    pub summary_preview: Option<String>,
    pub hit: Option<SearchHit>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LibraryPage {
    pub items: Vec<LibraryItem>,
    /// Meetings matching before the limit was applied.
    pub total: i64,
}

/// What a search compares against: lower-cased so matching ignores ASCII case
/// the way both FTS trigram and LIKE do.
fn needle(text: &str) -> AppResult<Option<String>> {
    let text: String = text.chars().filter(|c| !c.is_control()).collect();
    let text = text.trim();
    if text.is_empty() {
        return Ok(None);
    }
    if text.chars().count() > MAX_QUERY_CHARS {
        return Err(AppError::InvalidInput(format!("搜尋文字最多 {MAX_QUERY_CHARS} 字")));
    }
    Ok(Some(text.to_string()))
}

fn check_date(d: Option<&str>) -> AppResult<Option<String>> {
    match d.map(str::trim).filter(|d| !d.is_empty()) {
        None => Ok(None),
        Some(d) => chrono::NaiveDate::parse_from_str(d, "%Y-%m-%d")
            .map(|_| Some(d.to_string()))
            .map_err(|_| AppError::InvalidInput("日期格式應為 YYYY-MM-DD".into())),
    }
}

fn check_statuses(list: &[String], allowed: &[&str]) -> AppResult<()> {
    match list.iter().find(|s| !allowed.contains(&s.as_str())) {
        Some(s) => Err(AppError::InvalidInput(format!("不認得的狀態：{s}"))),
        None => Ok(()),
    }
}

/// An FTS5 phrase: the whole query as one quoted string, so operators and
/// punctuation in it are matched literally.
fn fts_phrase(text: &str) -> String {
    format!("\"{}\"", text.replace('"', "\"\""))
}

fn like_pattern(text: &str) -> String {
    let mut p = String::with_capacity(text.len() + 2);
    p.push('%');
    for c in text.chars() {
        if matches!(c, '%' | '_' | '\\') {
            p.push('\\');
        }
        p.push(c);
    }
    p.push('%');
    p
}

fn placeholders(n: usize) -> String {
    vec!["?"; n].join(", ")
}

/// Rows that match, one per title / current segment / current summary.
/// `start_ms` is set for segments so the earliest one can be shown.
fn hits_cte(text: &str, args: &mut Vec<Value>) -> &'static str {
    if text.chars().count() >= 3 {
        args.push(Value::Text(fts_phrase(text)));
        "WITH hits AS MATERIALIZED (
           SELECT r.meeting_id, r.source, r.ref_id, s.start_ms
           FROM search_index
           JOIN search_refs r ON r.id = search_index.rowid
           LEFT JOIN transcript_segments s ON r.source = 'segment' AND s.id = r.ref_id
           LEFT JOIN transcript_versions v ON v.id = s.version_id
           LEFT JOIN summaries su ON r.source = 'summary' AND su.id = r.ref_id
           WHERE search_index MATCH ?
             AND (r.source = 'title' OR v.is_current = 1 OR su.is_current = 1)
         )"
    } else {
        let pattern = like_pattern(text);
        args.extend(std::iter::repeat_n(Value::Text(pattern), 3));
        "WITH hits AS MATERIALIZED (
           SELECT m.id AS meeting_id, 'title' AS source, m.id AS ref_id, NULL AS start_ms
             FROM meetings m WHERE m.title LIKE ? ESCAPE '\\'
           UNION ALL
           SELECT v.meeting_id, 'segment', s.id, s.start_ms
             FROM transcript_versions v JOIN transcript_segments s ON s.version_id = v.id
             WHERE v.is_current = 1 AND COALESCE(s.edited_text, s.normalized_text, s.raw_text) LIKE ? ESCAPE '\\'
           UNION ALL
           SELECT su.meeting_id, 'summary', su.id, NULL
             FROM summaries su WHERE su.is_current = 1 AND su.content_text LIKE ? ESCAPE '\\'
         )"
    }
}

/// Meetings matching `q`, with the hit to show for each when searching.
pub fn search(c: &Connection, q: &LibraryQuery) -> AppResult<LibraryPage> {
    let text = needle(&q.text)?;
    let date_from = check_date(q.date_from.as_deref())?;
    let date_to = check_date(q.date_to.as_deref())?;
    check_statuses(&q.transcript_status, TRANSCRIPT_STATUSES)?;
    check_statuses(&q.summary_status, SUMMARY_STATUSES)?;

    let mut args: Vec<Value> = Vec::new();
    let mut sql = String::new();
    if let Some(text) = &text {
        sql.push_str(hits_cte(text, &mut args));
        // One row per meeting: the hit count and the best hit, earliest
        // segment first, then the summary, then the title.
        sql.push_str(
            ", agg AS (
               SELECT meeting_id, COUNT(*) AS n,
                 MIN(printf('%d%015d', CASE source WHEN 'segment' THEN 0 WHEN 'summary' THEN 1 ELSE 2 END,
                                       IFNULL(start_ms, 0))
                     || char(31) || source || char(31) || ref_id || char(31) || IFNULL(start_ms, '')) AS best
               FROM hits GROUP BY meeting_id
             ) ",
        );
    }
    sql.push_str(&format!(
        "SELECT {SUMMARY_COLUMNS},
           (SELECT COUNT(DISTINCT s.speaker_id) FROM transcript_versions v
              JOIN transcript_segments s ON s.version_id = v.id
              WHERE v.meeting_id = m.id AND v.is_current = 1),
           (SELECT substr(su.content_text, 1, 1000) FROM summaries su WHERE su.meeting_id = m.id AND su.is_current = 1),
           COUNT(*) OVER (),
           {}
         FROM meetings m {}
         WHERE 1 = 1",
        if text.is_some() { "agg.n, agg.best" } else { "NULL, NULL" },
        if text.is_some() { "JOIN agg ON agg.meeting_id = m.id" } else { "" },
    ));
    match q.archived {
        Archived::Exclude => sql.push_str(" AND m.is_archived = 0"),
        Archived::Only => sql.push_str(" AND m.is_archived = 1"),
        Archived::Include => {}
    }
    if q.favorite_only {
        sql.push_str(" AND m.is_favorite = 1");
    }
    if let Some(d) = date_from {
        sql.push_str(" AND m.meeting_date >= ?");
        args.push(Value::Text(d));
    }
    if let Some(d) = date_to {
        sql.push_str(" AND m.meeting_date <= ?");
        args.push(Value::Text(d));
    }
    if !q.transcript_status.is_empty() {
        sql.push_str(&format!(" AND m.transcript_status IN ({})", placeholders(q.transcript_status.len())));
        args.extend(q.transcript_status.iter().cloned().map(Value::Text));
    }
    if !q.summary_status.is_empty() {
        sql.push_str(&format!(" AND m.summary_status IN ({})", placeholders(q.summary_status.len())));
        args.extend(q.summary_status.iter().cloned().map(Value::Text));
    }
    let mut tags: Vec<String> = q.tags.iter().map(|t| t.trim().to_lowercase()).filter(|t| !t.is_empty()).collect();
    tags.sort();
    tags.dedup();
    if !tags.is_empty() {
        sql.push_str(&format!(
            " AND (SELECT COUNT(*) FROM meeting_tags mt JOIN tags t ON t.id = mt.tag_id
                   WHERE mt.meeting_id = m.id AND lower(t.name) IN ({})) = ?",
            placeholders(tags.len())
        ));
        let wanted = tags.len() as i64;
        args.extend(tags.into_iter().map(Value::Text));
        args.push(Value::Integer(wanted));
    }
    sql.push_str(match q.sort {
        Sort::DateDesc => " ORDER BY m.meeting_date DESC, m.created_at DESC",
        Sort::DateAsc => " ORDER BY m.meeting_date ASC, m.created_at ASC",
        Sort::Title => " ORDER BY m.title COLLATE NOCASE ASC, m.meeting_date DESC",
    });
    sql.push_str(" LIMIT ?");
    args.push(Value::Integer(q.limit.unwrap_or(DEFAULT_LIMIT).clamp(1, MAX_LIMIT).into()));

    let n = SUMMARY_COLUMN_COUNT;
    let mut stmt = c.prepare(&sql)?;
    let rows = stmt.query_map(params_from_iter(args), |r| {
        Ok((
            summary_from_row(r)?,
            r.get::<_, i64>(n)?,
            r.get::<_, Option<String>>(n + 1)?,
            r.get::<_, i64>(n + 2)?,
            r.get::<_, Option<i64>>(n + 3)?,
            r.get::<_, Option<String>>(n + 4)?,
        ))
    })?;
    let mut items = Vec::new();
    let mut total = 0;
    for row in rows {
        let (summary, speaker_count, summary_text, all, hit_count, best) = row?;
        total = all;
        let hit = match (&text, hit_count, best) {
            (Some(text), Some(count), Some(best)) => Some(hit_for(c, &summary, text, count, &best)?),
            _ => None,
        };
        items.push(LibraryItem { summary_preview: summary_text.as_deref().and_then(preview), speaker_count, hit, summary });
    }
    Ok(LibraryPage { items, total })
}

fn hit_for(c: &Connection, m: &MeetingSummary, text: &str, count: i64, best: &str) -> AppResult<SearchHit> {
    let mut parts = best.split('\u{1f}').skip(1);
    let source = parts.next().unwrap_or("title").to_string();
    let ref_id = parts.next().unwrap_or_default();
    let start_ms = parts.next().and_then(|s| s.parse().ok());
    let body: Option<String> = match source.as_str() {
        "segment" => c
            .query_row(
                "SELECT COALESCE(edited_text, normalized_text, raw_text) FROM transcript_segments WHERE id = ?1",
                [ref_id],
                |r| r.get(0),
            )
            .optional()?,
        "summary" => c.query_row("SELECT content_text FROM summaries WHERE id = ?1", [ref_id], |r| r.get(0)).optional()?,
        _ => Some(m.title.clone()),
    };
    Ok(SearchHit {
        snippet: snippet(body.as_deref().unwrap_or_default(), text, SNIPPET_RADIUS),
        segment_id: (source == "segment").then(|| ref_id.to_string()),
        start_ms,
        source,
        count,
    })
}

fn fold(c: char) -> char {
    c.to_lowercase().next().unwrap_or(c)
}

/// The text around the first case-insensitive occurrence of `needle`, on
/// one line, with an ellipsis where it was cut.
pub fn snippet(text: &str, needle: &str, radius: usize) -> String {
    let chars: Vec<char> = text.chars().map(|c| if c.is_whitespace() { ' ' } else { c }).collect();
    let folded: Vec<char> = chars.iter().copied().map(fold).collect();
    let target: Vec<char> = needle.chars().map(fold).collect();
    let at = if target.is_empty() { None } else { folded.windows(target.len()).position(|w| w == target.as_slice()) };
    let (start, end) = match at {
        Some(at) => (at.saturating_sub(radius), (at + target.len() + radius).min(chars.len())),
        None => (0, (radius * 2).min(chars.len())),
    };
    let mut out = String::new();
    if start > 0 {
        out.push('…');
    }
    out.extend(&chars[start..end]);
    if end < chars.len() {
        out.push('…');
    }
    out
}

/// The first section's body: the summary text starts with that section's
/// title on its own line.
fn preview(content_text: &str) -> Option<String> {
    let first = content_text.split("\n\n").next()?;
    let body = first.split_once('\n').map(|(_, body)| body).unwrap_or(first);
    let flat = body.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.is_empty() {
        return None;
    }
    let mut out: String = flat.chars().take(PREVIEW_CHARS).collect();
    if flat.chars().count() > PREVIEW_CHARS {
        out.push('…');
    }
    Some(out)
}

/// Every tag in use, with how many meetings carry it, for the tag filter.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TagCount {
    pub name: String,
    pub count: i64,
}

pub fn tags(c: &Connection) -> AppResult<Vec<TagCount>> {
    let mut s = c.prepare(
        "SELECT t.name, COUNT(mt.meeting_id) FROM tags t JOIN meeting_tags mt ON mt.tag_id = t.id
         GROUP BY t.id ORDER BY t.name COLLATE NOCASE",
    )?;
    let rows = s.query_map([], |r| Ok(TagCount { name: r.get(0)?, count: r.get(1)? }))?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// Remembers which workspace tab was open, so the history page can reopen it.
pub fn set_last_tab(c: &Connection, meeting_id: &str, tab: &str) -> AppResult<()> {
    if !matches!(tab, "transcript" | "summary") {
        return Err(AppError::InvalidInput("分頁只能是 transcript 或 summary".into()));
    }
    let n = c.execute("UPDATE meetings SET last_tab = ?2 WHERE id = ?1 AND last_tab <> ?2", [meeting_id, tab])?;
    if n == 0 {
        let exists: Option<i64> = c.query_row("SELECT 1 FROM meetings WHERE id = ?1", [meeting_id], |r| r.get(0)).optional()?;
        if exists.is_none() {
            return Err(AppError::NotFound("會議".into()));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
