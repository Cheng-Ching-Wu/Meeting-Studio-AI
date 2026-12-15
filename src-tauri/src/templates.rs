//! Saved summary templates and the versioned JSON interchange format.

use std::collections::HashSet;
use std::io::Read;
use std::path::Path;

use rusqlite::{Connection, OptionalExtension, Row, params};
use serde::{Deserialize, Serialize};

use crate::db;
use crate::error::{AppError, AppResult};
use crate::summaries::DetailLevel;

const GENERAL_ID: &str = "general";
const SCHEMA_VERSION: u32 = 1;
const MAX_FILE_BYTES: usize = 64 * 1024;

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct TemplateSection {
    pub key: String,
    pub title: String,
    pub instruction: String,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TemplateInput {
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub detail_level: DetailLevel,
    pub sections: Vec<TemplateSection>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Template {
    pub id: String,
    pub is_builtin: bool,
    pub is_default: bool,
    #[serde(flatten)]
    pub definition: TemplateInput,
}

fn invalid(message: &str) -> AppError {
    AppError::InvalidInput(message.into())
}

pub fn validate(mut input: TemplateInput) -> AppResult<TemplateInput> {
    input.name = input.name.trim().to_owned();
    input.description = input.description.trim().to_owned();
    if input.name.is_empty() || input.name.chars().count() > 80 {
        return Err(invalid("範本名稱需為 1 至 80 字"));
    }
    if input.description.chars().count() > 400 || input.sections.is_empty() || input.sections.len() > 12 {
        return Err(invalid("範本可有 1 至 12 個區塊，描述最多 400 字"));
    }
    let mut keys = HashSet::new();
    let mut directive_bytes = 0;
    for section in &mut input.sections {
        if section.key.is_empty() || section.key.len() > 32
            || !section.key.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
            || !keys.insert(&section.key)
        {
            return Err(invalid("區塊代碼需唯一，並使用英文字母小寫、數字或底線"));
        }
        section.title = section.title.trim().to_owned();
        section.instruction = section.instruction.trim().to_owned();
        if section.title.is_empty() || section.title.chars().count() > 60 || section.instruction.is_empty() {
            return Err(invalid("每個區塊需要標題和生成指令，標題最多 60 字"));
        }
        directive_bytes += section.key.len() + section.title.len() + section.instruction.len();
    }
    if directive_bytes > 2500 {
        return Err(invalid("區塊標題與指令太長，請縮短文字以保留逐字稿處理空間"));
    }
    Ok(input)
}

const COLUMNS: &str = "id, name, COALESCE(description, ''), is_builtin, is_default, detail_level, sections_json";

fn from_row(row: &Row<'_>) -> rusqlite::Result<Template> {
    let level: String = row.get(5)?;
    let detail_level = match level.as_str() {
        "brief" => DetailLevel::Brief,
        "detailed" => DetailLevel::Detailed,
        _ => DetailLevel::Standard,
    };
    let sections: String = row.get(6)?;
    Ok(Template {
        id: row.get(0)?, is_builtin: row.get(3)?, is_default: row.get(4)?,
        definition: TemplateInput {
            name: row.get(1)?, description: row.get(2)?, detail_level,
            sections: serde_json::from_str(&sections).map_err(|_| {
                rusqlite::Error::InvalidColumnType(6, "sections_json".into(), rusqlite::types::Type::Text)
            })?,
        },
    })
}

pub fn list(c: &Connection) -> AppResult<Vec<Template>> {
    let mut stmt = c.prepare(&format!(
        "SELECT {COLUMNS} FROM summary_templates ORDER BY is_default DESC, is_builtin DESC, rowid",
    ))?;
    Ok(stmt.query_map([], from_row)?.collect::<Result<_, _>>()?)
}

pub fn get(c: &Connection, id: Option<&str>) -> AppResult<Template> {
    c.query_row(
        &format!("SELECT {COLUMNS} FROM summary_templates
                  WHERE id = ?1 OR (?1 IS NULL AND (is_default = 1 OR id = ?2))
                  ORDER BY is_default DESC LIMIT 1"),
        params![id, GENERAL_ID], from_row,
    ).optional()?.ok_or_else(|| AppError::NotFound("摘要範本".into()))
}

pub fn save(c: &Connection, id: Option<&str>, input: TemplateInput) -> AppResult<Template> {
    let input = validate(input)?;
    let sections = serde_json::json!(input.sections).to_string();
    let id = if let Some(id) = id {
        ensure_custom(c, id)?;
        c.execute(
            "UPDATE summary_templates SET name = ?2, description = ?3, detail_level = ?4, sections_json = ?5,
                updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now') WHERE id = ?1 AND is_builtin = 0",
            params![id, input.name, input.description, input.detail_level.as_db(), sections],
        )?;
        id.to_owned()
    } else {
        let id = db::new_id();
        c.execute(
            "INSERT INTO summary_templates(id, name, description, detail_level, sections_json) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![id, input.name, input.description, input.detail_level.as_db(), sections],
        )?;
        id
    };
    get(c, Some(&id))
}

fn ensure_custom(c: &Connection, id: &str) -> AppResult<Template> {
    let template = get(c, Some(id))?;
    if template.is_builtin {
        return Err(AppError::coded("TEMPLATE_BUILTIN", "內建範本為唯讀，可複製後再編輯"));
    }
    Ok(template)
}

pub fn delete(c: &mut Connection, id: &str) -> AppResult<()> {
    let tx = c.transaction()?;
    let template = ensure_custom(&tx, id)?;
    tx.execute("DELETE FROM summary_templates WHERE id = ?1 AND is_builtin = 0", [id])?;
    if template.is_default {
        tx.execute("UPDATE summary_templates SET is_default = 1 WHERE id = ?1", [GENERAL_ID])?;
    }
    tx.commit()?;
    Ok(())
}

pub fn set_default(c: &mut Connection, id: &str) -> AppResult<()> {
    let tx = c.transaction()?;
    get(&tx, Some(id))?;
    tx.execute("UPDATE summary_templates SET is_default = 0 WHERE is_default = 1 AND id <> ?1", [id])?;
    tx.execute("UPDATE summary_templates SET is_default = 1 WHERE id = ?1", [id])?;
    tx.commit()?;
    Ok(())
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct TemplateFile {
    schema_version: u32,
    template: TemplateInput,
}

pub fn read_file(path: &Path) -> AppResult<TemplateInput> {
    let mut bytes = Vec::new();
    std::fs::File::open(path)?.take((MAX_FILE_BYTES + 1) as u64).read_to_end(&mut bytes)?;
    if bytes.len() > MAX_FILE_BYTES {
        return Err(invalid("摘要範本檔案太大"));
    }
    let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&bytes);
    let file: TemplateFile = serde_json::from_slice(bytes).map_err(|_| invalid("無法讀取摘要範本 JSON"))?;
    if file.schema_version != SCHEMA_VERSION {
        return Err(invalid("不支援這個摘要範本檔案版本"));
    }
    validate(file.template)
}

/// `path` comes from the save-file dialog: an absolute `.json` path.
pub fn write_file(path: &Path, template: TemplateInput) -> AppResult<()> {
    let ext = path.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase);
    if !path.is_absolute() || ext.as_deref() != Some("json") {
        return Err(invalid("請選擇 .json 的儲存位置"));
    }
    let bytes = serde_json::to_vec_pretty(&TemplateFile { schema_version: SCHEMA_VERSION, template })
        .map_err(|_| AppError::Internal("無法匯出摘要範本".into()))?;
    std::fs::write(path, bytes)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Db;

    #[test]
    fn migrated_templates_are_read_only_and_default_remains_unique() {
        let db = Db::open_in_memory().unwrap();
        db.with(|c| {
            let builtins = list(c)?;
            assert_eq!(builtins.len(), 6);
            let general = get(c, None)?;
            assert_eq!(general.id, GENERAL_ID);
            assert_eq!(save(c, Some(GENERAL_ID), general.definition.clone()).unwrap_err().code(), "TEMPLATE_BUILTIN");
            assert_eq!(delete(c, GENERAL_ID).unwrap_err().code(), "TEMPLATE_BUILTIN");

            let mut copy = general.definition;
            copy.name = "團隊範本".into();
            copy.sections.reverse();
            let custom = save(c, None, copy.clone())?;
            assert_eq!(custom.definition.sections, copy.sections);
            set_default(c, &custom.id)?;
            assert_eq!(get(c, None)?.id, custom.id);
            assert_eq!(list(c)?.iter().filter(|item| item.is_default).count(), 1);
            delete(c, &custom.id)?;
            assert_eq!(get(c, None)?.id, GENERAL_ID);
            Ok(())
        }).unwrap();
    }

    #[test]
    fn json_round_trip_keeps_order_and_rejects_duplicate_keys() {
        let db = Db::open_in_memory().unwrap();
        let mut custom = db.with(|c| get(c, Some("technical"))).unwrap().definition;
        custom.sections.reverse();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("template.json");
        write_file(&path, custom.clone()).unwrap();
        assert_eq!(read_file(&path).unwrap(), custom);
        custom.sections.push(custom.sections[0].clone());
        write_file(&path, custom).unwrap();
        assert_eq!(read_file(&path).unwrap_err().code(), "INVALID_INPUT");
    }
}
