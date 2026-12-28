//! Export templates: what a document contains, in which order and in which
//! style. The file format is chosen separately; SRT and JSON ignore templates.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};

use crate::error::{AppError, AppResult};

pub const STANDARD_ID: &str = "standard";
const MAX_BLOCKS: usize = 12;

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

    pub fn validate(&self) -> AppResult<()> {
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
