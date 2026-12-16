//! Cloud transcription (docs/CLOUD_DEFAULT_PLAN.md): the recognition input is
//! compressed, uploaded to the chosen provider and comes back as words with
//! times and speakers, which `assemble` turns into the same transcript
//! segments the local engine produces. No Python engine is involved.
//!
//! Each provider only maps its own API onto [`Recognition`]; segmenting,
//! normalisation and storage are shared, so providers behave alike.

pub mod assemble;
pub mod assemblyai;
mod http;
pub mod pricing;

use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::db::settings;
use crate::error::{AppError, AppResult};
use crate::meetings::SpeakerHint;

/// Setting: `"cloud"` (the default for a new install) or `"local"` (the engine).
pub const MODE_KEY: &str = "processing.mode";
/// Setting: `"first"` (confirm the first upload, then only show a notice) or
/// `"always"` (confirm every upload).
pub const CONFIRM_KEY: &str = "cloud_asr.confirm";
/// Setting: the user has confirmed an upload once.
pub const CONFIRMED_KEY: &str = "cloud_asr.confirmed";
/// Setting: the user agreed that finished recordings upload on their own.
pub const AUTO_CONSENT_KEY: &str = "cloud_asr.auto_consent";
/// Setting: queue recognition when a recording is finalized.
pub const AUTO_TRANSCRIBE_KEY: &str = "recording.auto_transcribe";
const ONBOARDED_KEY: &str = "onboarding.completed";
/// Setting: which provider cloud transcription uses.
pub const PROVIDER_KEY: &str = "cloud_asr.provider";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderId {
    #[serde(rename = "assemblyai")]
    AssemblyAi,
}

impl ProviderId {
    pub const ALL: &[ProviderId] = &[ProviderId::AssemblyAi];

    pub fn as_str(self) -> &'static str {
        match self {
            ProviderId::AssemblyAi => "assemblyai",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            ProviderId::AssemblyAi => "AssemblyAI",
        }
    }

    pub fn parse(s: &str) -> AppResult<Self> {
        Self::ALL
            .iter()
            .copied()
            .find(|p| p.as_str() == s)
            .ok_or_else(|| AppError::InvalidInput("不支援的雲端語音辨識服務".into()))
    }
}

/// Whether new transcriptions run in the cloud. Unset means a new install,
/// which defaults to the cloud; see [`settle_mode`] for existing users.
pub fn cloud_selected(c: &Connection) -> AppResult<bool> {
    Ok(settings::get(c, MODE_KEY)?.and_then(|v| v.as_str().map(|s| s != "local")).unwrap_or(true))
}

/// Run at start. A user who finished (or skipped) setup before cloud mode
/// existed keeps working locally: nothing starts uploading after an update.
/// Returns whether the mode was written.
pub fn settle_mode(c: &Connection) -> AppResult<bool> {
    if settings::get(c, MODE_KEY)?.is_some() {
        return Ok(false);
    }
    let onboarded = settings::get(c, ONBOARDED_KEY)?.and_then(|v| v.as_bool()).unwrap_or(false);
    if onboarded {
        settings::set(c, MODE_KEY, &Value::from("local"))?;
    }
    Ok(onboarded)
}

pub fn selected_provider(c: &Connection) -> AppResult<ProviderId> {
    match settings::get(c, PROVIDER_KEY)?.as_ref().and_then(Value::as_str) {
        Some(s) => ProviderId::parse(s),
        None => Ok(ProviderId::AssemblyAi),
    }
}

/// Where a finished recording is transcribed on its own: `None` when
/// automatic recognition is off, or when it would upload without the user
/// having agreed to automatic uploads (a setting restored from a backup, or
/// turned on before cloud mode). Such a recording waits for "開始辨識".
pub fn auto_transcribe_engine(c: &Connection) -> AppResult<Option<&'static str>> {
    let flag = |key| Ok::<_, AppError>(settings::get(c, key)?.and_then(|v| v.as_bool()).unwrap_or(false));
    if !flag(AUTO_TRANSCRIBE_KEY)? {
        return Ok(None);
    }
    if !cloud_selected(c)? {
        return Ok(Some("local"));
    }
    Ok(flag(AUTO_CONSENT_KEY)?.then_some("cloud"))
}

/// What to ask the provider for.
#[derive(Debug, Clone, Default)]
pub struct Request {
    /// Our language setting: auto, zh, en, ja, ko, zh-en.
    pub language: String,
    pub speakers: SpeakerHint,
    /// Dictionary terms to bias recognition toward.
    pub keyterms: Vec<String>,
}

/// One recognised word. Times in milliseconds from the start of the input.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Word {
    pub text: String,
    pub start_ms: u64,
    pub end_ms: u64,
    /// The provider's speaker label; `None` without diarization.
    pub speaker: Option<String>,
    /// 0..1, when the provider gives one.
    pub confidence: Option<f64>,
}

/// A finished recognition, in our terms (stored as `work/cloud.json`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Recognition {
    pub provider: ProviderId,
    /// The provider's model that actually ran.
    pub model: Option<String>,
    /// Detected or requested language code, as the provider reports it.
    pub language: Option<String>,
    pub audio_ms: Option<u64>,
    pub words: Vec<Word>,
}

/// Where a provider job stands.
#[derive(Debug, Clone, PartialEq)]
pub enum Poll {
    Pending,
    Done(Recognition),
    /// The provider gave up on the file; its message, for the log only.
    Failed(String),
}

/// What every provider can do; the pipeline only talks to this.
pub trait Provider {
    /// Upload the compressed input; returns a handle for `submit`.
    fn upload(&self, file: &Path, cancel: &AtomicBool) -> AppResult<String>;
    /// Start recognising an upload; returns the provider's job id.
    fn submit(&self, upload: &str, request: &Request, cancel: &AtomicBool) -> AppResult<String>;
    fn poll(&self, id: &str, cancel: &AtomicBool) -> AppResult<Poll>;
    /// Remove the job and its audio from the provider.
    fn delete(&self, id: &str) -> AppResult<()>;
    /// A cheap authenticated request, to check the key.
    fn test(&self) -> AppResult<()>;
}

impl Provider for assemblyai::AssemblyAi {
    fn upload(&self, file: &Path, cancel: &AtomicBool) -> AppResult<String> {
        assemblyai::AssemblyAi::upload(self, file, cancel)
    }
    fn submit(&self, upload: &str, request: &Request, cancel: &AtomicBool) -> AppResult<String> {
        assemblyai::AssemblyAi::submit(self, upload, request, cancel)
    }
    fn poll(&self, id: &str, cancel: &AtomicBool) -> AppResult<Poll> {
        assemblyai::AssemblyAi::poll(self, id, cancel)
    }
    fn delete(&self, id: &str) -> AppResult<()> {
        assemblyai::AssemblyAi::delete(self, id)
    }
    fn test(&self) -> AppResult<()> {
        assemblyai::AssemblyAi::test(self)
    }
}

/// A client with `key`; `timeout` bounds each request (uploads need most).
pub fn open_with_key(provider: ProviderId, key: &str, timeout: Duration) -> AppResult<Box<dyn Provider>> {
    let key = key.trim();
    if key.is_empty() || key.len() > 512 || key.chars().any(char::is_control) {
        return Err(http::auth_error(provider));
    }
    Ok(match provider {
        ProviderId::AssemblyAi => Box::new(assemblyai::AssemblyAi::new(key, timeout)?),
    })
}

/// A client with the key stored in Windows Credential Manager.
pub fn open(provider: ProviderId, timeout: Duration) -> AppResult<Box<dyn Provider>> {
    let key = crate::credentials::asr_key(provider.as_str())?.ok_or_else(|| http::auth_error(provider))?;
    open_with_key(provider, &key, timeout)
}

pub fn has_key(provider: ProviderId) -> AppResult<bool> {
    Ok(crate::credentials::asr_key(provider.as_str())?.is_some())
}

pub use http::wait;

/// Language code to store with the transcript: ours, from the provider's.
pub fn our_language(code: Option<&str>) -> Option<String> {
    let code = code?.to_ascii_lowercase();
    let base = code.split(['_', '-']).next().unwrap_or_default();
    Some(match base {
        "zh" | "yue" | "cmn" => "zh",
        "en" | "ja" | "ko" => base,
        _ => return Some(code),
    }
    .to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn languages_map_back_to_ours() {
        assert_eq!(our_language(Some("zh")).as_deref(), Some("zh"));
        assert_eq!(our_language(Some("en_us")).as_deref(), Some("en"));
        assert_eq!(our_language(Some("yue")).as_deref(), Some("zh"));
        assert_eq!(our_language(Some("de")).as_deref(), Some("de"));
        assert_eq!(our_language(None), None);
    }

    #[test]
    fn provider_ids_round_trip() {
        for p in ProviderId::ALL {
            assert_eq!(ProviderId::parse(p.as_str()).unwrap(), *p);
            assert_eq!(serde_json::to_value(p).unwrap(), serde_json::json!(p.as_str()));
        }
        assert!(ProviderId::parse("nope").is_err());
    }

    #[test]
    fn recordings_upload_on_their_own_only_with_consent() {
        let db = crate::db::Db::open_in_memory().unwrap();
        db.with(|c| {
            assert_eq!(auto_transcribe_engine(c)?, None);
            settings::set(c, AUTO_TRANSCRIBE_KEY, &Value::from(true))?;
            // Cloud (the new-install default) without consent: wait for the user.
            assert_eq!(auto_transcribe_engine(c)?, None);
            settings::set(c, AUTO_CONSENT_KEY, &Value::from(true))?;
            assert_eq!(auto_transcribe_engine(c)?, Some("cloud"));
            settings::set(c, MODE_KEY, &Value::from("local"))?;
            assert_eq!(auto_transcribe_engine(c)?, Some("local"));
            Ok(())
        })
        .unwrap();
    }

    #[test]
    fn new_installs_default_to_cloud_and_existing_users_stay_local() {
        let db = crate::db::Db::open_in_memory().unwrap();
        db.with(|c| {
            // New install: nothing set, nothing written.
            assert!(!settle_mode(c)?);
            assert!(cloud_selected(c)?);
            // Set up before cloud mode existed: pinned to local.
            settings::set(c, ONBOARDED_KEY, &Value::from(true))?;
            assert!(settle_mode(c)?);
            assert!(!cloud_selected(c)?);
            // A choice the user made is never changed.
            settings::set(c, MODE_KEY, &Value::from("cloud"))?;
            assert!(!settle_mode(c)?);
            assert!(cloud_selected(c)?);
            Ok(())
        })
        .unwrap();
    }
}
