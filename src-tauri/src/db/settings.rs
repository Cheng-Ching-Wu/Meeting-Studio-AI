//! Key/value app settings stored as JSON. Only an allow-listed set of keys can
//! be written from the UI, and none of them may hold a credential.

use rusqlite::{Connection, OptionalExtension};
use serde_json::Value;

use crate::error::{AppError, AppResult};

/// Keys the frontend may read and write.
pub const ALLOWED_KEYS: &[&str] = &[
    // The export template the export dialog starts with (an id).
    crate::export::template::DEFAULT_KEY,
    "appearance.theme",        // "dark" | "light" | "system"
    "appearance.locale",       // "zh-TW"
    "onboarding.completed",    // bool
    "compute.strategy",        // "auto" | "gpu" | "cpu"
    "compute.gpu_luid",        // selected adapter, when several are compatible
    "asr.default_model",
    "asr.default_language",
    "summary.default_model",
    "summary.auto_generate",
    "recording.consent_reminder",
    "recording.mic_device",     // DeviceChoice JSON, or null = do not record
    "recording.system_device",  // DeviceChoice JSON, or null = do not record
    "recording.auto_transcribe", // bool: queue recognition when a recording is finalized
    "updates.auto_check",       // bool: look for a new version on GitHub at start (default true)
    "processing.mode",          // "cloud" (new installs) | "local": where new transcriptions run
    "cloud_asr.provider",       // cloud transcription provider id, e.g. "assemblyai"
    "cloud_asr.openai_compat",  // {endpoint, model, maxMb, perHour?}: the OpenAI-compatible endpoint
    "cloud_asr.confirm",        // "first" (default) | "always": when to ask before an upload
    "cloud_asr.confirmed",      // bool: the first upload has been confirmed
    "cloud_asr.auto_consent",   // bool: finished recordings may upload on their own
    "cloud_summary.auto_consent", // bool: automatic summaries may send transcripts to a cloud model
    "window.mini_on_minimize",  // bool: show the mini window when minimized while something runs (default true)
];

fn check_key(key: &str) -> AppResult<()> {
    if ALLOWED_KEYS.contains(&key) {
        Ok(())
    } else {
        Err(AppError::InvalidInput(format!("不支援的設定項目：{key}")))
    }
}

pub fn get(conn: &Connection, key: &str) -> AppResult<Option<Value>> {
    check_key(key)?;
    let raw: Option<String> =
        conn.query_row("SELECT value_json FROM app_settings WHERE key = ?1", [key], |r| r.get(0)).optional()?;
    raw.map(|s| serde_json::from_str(&s).map_err(|e| AppError::Internal(format!("設定值格式錯誤：{e}")))).transpose()
}

pub fn get_all(conn: &Connection) -> AppResult<serde_json::Map<String, Value>> {
    let mut st = conn.prepare("SELECT key, value_json FROM app_settings")?;
    let rows = st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
    let mut out = serde_json::Map::new();
    for row in rows {
        let (k, v) = row?;
        if ALLOWED_KEYS.contains(&k.as_str())
            && let Ok(v) = serde_json::from_str(&v)
        {
            out.insert(k, v);
        }
    }
    Ok(out)
}

pub fn set(conn: &Connection, key: &str, value: &Value) -> AppResult<()> {
    check_key(key)?;
    conn.execute(
        "INSERT INTO app_settings(key, value_json, updated_at) VALUES (?1, ?2, strftime('%Y-%m-%dT%H:%M:%fZ','now'))
         ON CONFLICT(key) DO UPDATE SET value_json = excluded.value_json, updated_at = excluded.updated_at",
        (key, value.to_string()),
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Db;
    use serde_json::json;

    #[test]
    fn roundtrip_and_allow_list() {
        let db = Db::open_in_memory().unwrap();
        db.with(|c| {
            set(c, "appearance.theme", &json!("light"))?;
            assert_eq!(get(c, "appearance.theme")?, Some(json!("light")));
            set(c, "appearance.theme", &json!("dark"))?;
            assert_eq!(get_all(c)?.get("appearance.theme"), Some(&json!("dark")));
            assert!(set(c, "hf.token", &json!("hf_x")).is_err());
            Ok(())
        })
        .unwrap();
    }
}
