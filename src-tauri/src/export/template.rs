//! Export templates: what a document contains, in which order and in which
//! style. The file format is chosen separately; SRT and JSON ignore templates.

use std::collections::HashSet;
use std::io::Read;
use std::path::Path;

use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};

use crate::db::{self, settings};
use crate::error::{AppError, AppResult};

pub const STANDARD_ID: &str = "standard";
/// The setting that holds the default template's id.
pub const DEFAULT_KEY: &str = "export.default_template";
const MAX_BLOCKS: usize = 12;
const FILE_VERSION: u32 = 1;
const MAX_FILE_BYTES: u64 = 256 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum BlockKind {
    /// Date, length, speakers and tags; has no heading.
    Info,
    Notes,
    /// The summary section with the key `decision`.
    Decisions,
    /// Every summary section, except decisions when they have their own block.
    Summary,
    Transcript,
    /// The same words in every export.
    Text,
}

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TemplateBlock {
    pub kind: BlockKind,
    pub title: String,
    /// Only for `Text`.
    #[serde(default)]
    pub text: String,
}

/// Colours and lines, in Word and in the layout preview.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Look {
    Plain,
    Formal,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ListStyle {
    List,
    Table,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum LineStyle {
    /// One paragraph per transcript segment.
    Segments,
    /// Consecutive segments of one speaker joined.
    Merged,
    Table,
}

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TemplateInput {
    pub name: String,
    pub description: String,
    pub blocks: Vec<TemplateBlock>,
    pub look: Look,
    pub info_style: ListStyle,
    pub decision_style: ListStyle,
    pub line_style: LineStyle,
    /// What the export dialog starts with; the export follows its own options.
    pub speakers: bool,
    pub timestamps: bool,
    pub citations: bool,
    /// Word body text, in points.
    pub font_pt: u32,
    /// Word footer with page numbers.
    pub page_numbers: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Template {
    pub id: String,
    pub is_builtin: bool,
    pub is_default: bool,
    #[serde(flatten)]
    pub definition: TemplateInput,
}

impl TemplateInput {
    pub fn has(&self, kind: BlockKind) -> bool {
        self.blocks.iter().any(|b| b.kind == kind)
    }

    pub fn check(&self) -> AppResult<()> {
        let invalid = |m: &str| Err(AppError::InvalidInput(m.into()));
        if self.name.trim().is_empty() || self.name.chars().count() > 80 || self.description.chars().count() > 400 {
            return invalid("範本名稱需為 1 至 80 字，描述最多 400 字");
        }
        if self.blocks.is_empty() || self.blocks.len() > MAX_BLOCKS {
            return invalid("範本可有 1 至 12 個區塊");
        }
        let mut seen = HashSet::new();
        for b in &self.blocks {
            if b.kind != BlockKind::Text && !seen.insert(b.kind) {
                return invalid("同一種區塊只能放一個（固定文字除外）");
            }
            if b.kind != BlockKind::Info && b.title.trim().is_empty() || b.title.chars().count() > 60 || b.text.chars().count() > 2000 {
                return invalid("區塊標題需為 1 至 60 字，固定文字最多 2000 字");
            }
        }
        if !(8..=20).contains(&self.font_pt) {
            return invalid("字級請設定在 8 到 20 pt 之間");
        }
        Ok(())
    }
}

fn block(kind: BlockKind, title: &str) -> TemplateBlock {
    TemplateBlock { kind, title: title.into(), text: String::new() }
}

/// The layout used before templates existed, and by exports without one.
pub fn standard() -> TemplateInput {
    TemplateInput {
        name: "標準".into(),
        description: "會議資訊、備註、摘要與逐字稿".into(),
        blocks: vec![
            block(BlockKind::Info, "會議資訊"),
            block(BlockKind::Notes, "備註"),
            block(BlockKind::Summary, "摘要"),
            block(BlockKind::Transcript, "逐字稿"),
        ],
        look: Look::Plain,
        info_style: ListStyle::List,
        decision_style: ListStyle::List,
        line_style: LineStyle::Segments,
        speakers: true,
        timestamps: true,
        citations: false,
        font_pt: 11,
        page_numbers: false,
    }
}

pub fn builtins() -> Vec<Template> {
    let formal = TemplateInput {
        name: "正式會議紀錄".into(),
        description: "決議在前，不含逐字稿".into(),
        blocks: vec![
            block(BlockKind::Info, "會議資訊"),
            block(BlockKind::Decisions, "決議事項"),
            block(BlockKind::Summary, "討論摘要"),
            block(BlockKind::Notes, "備註"),
        ],
        look: Look::Formal,
        info_style: ListStyle::Table,
        decision_style: ListStyle::Table,
        page_numbers: true,
        ..standard()
    };
    let brief = TemplateInput {
        name: "摘要速覽".into(),
        description: "只有摘要，適合快速閱讀".into(),
        blocks: vec![block(BlockKind::Summary, "摘要")],
        speakers: false,
        ..standard()
    };
    let transcript = TemplateInput {
        name: "完整逐字稿".into(),
        description: "合併同一講者的連續發言".into(),
        blocks: vec![block(BlockKind::Info, "會議資訊"), block(BlockKind::Transcript, "逐字稿")],
        line_style: LineStyle::Merged,
        page_numbers: true,
        ..standard()
    };
    [(STANDARD_ID, standard()), ("formal", formal), ("brief", brief), ("transcript", transcript)]
        .into_iter()
        .map(|(id, definition)| Template { id: id.into(), is_builtin: true, is_default: id == STANDARD_ID, definition })
        .collect()
}

// -- saved templates ---------------------------------------------------------

/// The built-in templates, then the custom ones, oldest first.
pub fn list(c: &Connection) -> AppResult<Vec<Template>> {
    let mut all = builtins();
    let rows: Vec<(String, String)> = c
        .prepare("SELECT id, definition_json FROM export_templates ORDER BY rowid")?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<Result<_, _>>()?;
    for (id, json) in rows {
        // One unreadable template must not take the export dialog down with it.
        match serde_json::from_str(&json) {
            Ok(definition) => all.push(Template { id, is_builtin: false, is_default: false, definition }),
            Err(e) => tracing::warn!(id, line = e.line(), column = e.column(), "export template skipped"),
        }
    }
    let wanted = settings::get(c, DEFAULT_KEY)?.and_then(|v| v.as_str().map(str::to_owned));
    let default = wanted.filter(|w| all.iter().any(|t| t.id == *w)).unwrap_or_else(|| STANDARD_ID.into());
    for t in &mut all {
        t.is_default = t.id == default;
    }
    Ok(all)
}

pub fn get(c: &Connection, id: &str) -> AppResult<Template> {
    list(c)?.into_iter().find(|t| t.id == id).ok_or_else(|| AppError::NotFound("匯出範本".into()))
}

fn ensure_custom(c: &Connection, id: &str) -> AppResult<()> {
    if builtins().iter().any(|t| t.id == id) {
        return Err(AppError::coded("TEMPLATE_BUILTIN", "內建範本為唯讀，可複製後再編輯"));
    }
    let found = c.query_row("SELECT 1 FROM export_templates WHERE id = ?1", [id], |_| Ok(())).optional()?;
    found.ok_or_else(|| AppError::NotFound("匯出範本".into()))
}

/// Updates the custom template `id`, or adds one.
pub fn save(c: &Connection, id: Option<&str>, mut input: TemplateInput) -> AppResult<Template> {
    input.name = input.name.trim().to_owned();
    input.description = input.description.trim().to_owned();
    for b in &mut input.blocks {
        b.title = b.title.trim().to_owned();
    }
    input.check()?;
    let json = serde_json::to_string(&input).map_err(|e| AppError::Internal(e.to_string()))?;
    let id = match id {
        Some(id) => {
            ensure_custom(c, id)?;
            c.execute(
                "UPDATE export_templates SET definition_json = ?2, updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now') WHERE id = ?1",
                params![id, json],
            )?;
            id.to_owned()
        }
        None => {
            let id = db::new_id();
            c.execute("INSERT INTO export_templates(id, definition_json) VALUES (?1, ?2)", params![id, json])?;
            id
        }
    };
    get(c, &id)
}

/// A deleted default falls back to the standard template (see `list`).
pub fn delete(c: &Connection, id: &str) -> AppResult<()> {
    ensure_custom(c, id)?;
    c.execute("DELETE FROM export_templates WHERE id = ?1", [id])?;
    Ok(())
}

pub fn set_default(c: &Connection, id: &str) -> AppResult<()> {
    get(c, id)?;
    settings::set(c, DEFAULT_KEY, &serde_json::json!(id))
}

// -- JSON files --------------------------------------------------------------

/// `exportTemplate` rather than `template`, so a summary template's file is not mistaken for one.
#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct TemplateFile {
    schema_version: u32,
    export_template: TemplateInput,
}

pub fn read_file(path: &Path) -> AppResult<TemplateInput> {
    let invalid = |m: &str| AppError::InvalidInput(m.into());
    let mut bytes = Vec::new();
    std::fs::File::open(path)?.take(MAX_FILE_BYTES + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_FILE_BYTES {
        return Err(invalid("匯出範本檔案太大"));
    }
    let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&bytes);
    let file: TemplateFile = serde_json::from_slice(bytes).map_err(|_| invalid("這不是匯出範本的 JSON 檔，或內容不完整"))?;
    if file.schema_version != FILE_VERSION {
        return Err(invalid("不支援這個匯出範本檔案版本"));
    }
    file.export_template.check()?;
    Ok(file.export_template)
}

/// `path` comes from the save dialog: an absolute `.json` path.
pub fn write_template(path: &Path, template: &TemplateInput) -> AppResult<()> {
    let ext = path.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase);
    if !path.is_absolute() || ext.as_deref() != Some("json") {
        return Err(AppError::InvalidInput("請選擇 .json 的儲存位置".into()));
    }
    let file = TemplateFile { schema_version: FILE_VERSION, export_template: template.clone() };
    let bytes = serde_json::to_vec_pretty(&file).map_err(|e| AppError::Internal(e.to_string()))?;
    super::write_file(path, &bytes)
}
