//! Cloud transcription (docs/CLOUD_DEFAULT_PLAN.md): the recognition input is
//! compressed, uploaded to the chosen provider and comes back as words with
//! times and speakers, which `assemble` turns into the same transcript
//! segments the local engine produces. No Python engine is involved.
//!
//! Each provider only maps its own API onto [`Recognition`]; segmenting,
//! normalisation and storage are shared, so providers behave alike.

pub mod assemble;
pub mod assemblyai;
pub mod deepgram;
pub mod elevenlabs;
mod http;
pub mod openai_compat;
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
/// Setting: the OpenAI-compatible endpoint ([`CompatConfig`]).
pub const COMPAT_KEY: &str = "cloud_asr.openai_compat";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderId {
    #[serde(rename = "assemblyai")]
    AssemblyAi,
    Deepgram,
    #[serde(rename = "elevenlabs")]
    ElevenLabs,
    OpenaiCompat,
}

impl ProviderId {
    pub const ALL: &[ProviderId] = &[ProviderId::AssemblyAi, ProviderId::Deepgram, ProviderId::ElevenLabs, ProviderId::OpenaiCompat];

    pub fn as_str(self) -> &'static str {
        match self {
            ProviderId::AssemblyAi => "assemblyai",
            ProviderId::Deepgram => "deepgram",
            ProviderId::ElevenLabs => "elevenlabs",
            ProviderId::OpenaiCompat => "openai_compat",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            ProviderId::AssemblyAi => "AssemblyAI",
            ProviderId::Deepgram => "Deepgram",
            ProviderId::ElevenLabs => "ElevenLabs",
            ProviderId::OpenaiCompat => "OpenAI 相容端點",
        }
    }

    /// Separates speakers. Without it the whole transcript is one speaker.
    pub fn diarization(self) -> bool {
        self != ProviderId::OpenaiCompat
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
/// An OpenAI-compatible `/audio/transcriptions` endpoint the user sets up
/// (OpenAI, Groq, a local Whisper server). No speaker separation.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompatConfig {
    /// The API base, e.g. `https://api.openai.com/v1`.
    pub endpoint: String,
    pub model: String,
    /// Upload limit per request; longer recordings are sent in pieces.
    #[serde(default = "default_max_mb")]
    pub max_mb: u64,
    /// What an hour costs, for the estimate; unknown when absent.
    #[serde(default)]
    pub per_hour: Option<f64>,
}

fn default_max_mb() -> u64 {
    25
}

impl CompatConfig {
    pub fn validate(&self) -> AppResult<()> {
        let url = url::Url::parse(self.endpoint.trim()).map_err(|_| AppError::InvalidInput("端點網址格式不正確".into()))?;
        let local = matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"));
        if !(url.scheme() == "https" || (url.scheme() == "http" && local)) {
            return Err(AppError::InvalidInput("端點網址需要使用 https（本機伺服器可用 http）".into()));
        }
        if url.query().is_some() || url.fragment().is_some() || !url.username().is_empty() {
            return Err(AppError::InvalidInput("端點網址只能包含主機與路徑".into()));
        }
        let model = self.model.trim();
        if model.is_empty() || model.len() > 128 || model.chars().any(char::is_control) {
            return Err(AppError::InvalidInput("請填寫模型名稱".into()));
        }
        if !(1..=1000).contains(&self.max_mb) {
            return Err(AppError::InvalidInput("單檔上限需在 1–1000 MB 之間".into()));
        }
        if self.per_hour.is_some_and(|p| !(0.0..=100.0).contains(&p)) {
            return Err(AppError::InvalidInput("每小時價格需在 0–100 美元之間".into()));
        }
        Ok(())
    }

    /// The base without a trailing slash.
    pub fn base(&self) -> String {
        self.endpoint.trim().trim_end_matches('/').to_string()
    }
}

pub fn compat_config(c: &Connection) -> AppResult<Option<CompatConfig>> {
    Ok(settings::get(c, COMPAT_KEY)?.and_then(|v| serde_json::from_value(v).ok()))
}

pub trait Provider {
    /// Answers in the request that sends the audio (`transcribe`), instead
    /// of upload → submit → poll.
    fn synchronous(&self) -> bool {
        false
    }
    /// Recognise a compressed file in one request (synchronous providers).
    /// `duration_ms` times a result that comes back without times.
    fn transcribe(&self, _file: &Path, _request: &Request, _duration_ms: u64, _cancel: &AtomicBool) -> AppResult<Recognition> {
        Err(AppError::Internal("這個服務需要先上傳再查詢結果".into()))
    }
    /// Bytes one request may carry; larger inputs are sent in pieces.
    fn max_upload_bytes(&self) -> Option<u64> {
        None
    }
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

/// Providers that answer in one request implement only `transcribe`.
macro_rules! synchronous_provider {
    ($t:ty) => {
        impl Provider for $t {
            fn synchronous(&self) -> bool {
                true
            }
            fn transcribe(&self, file: &Path, request: &Request, duration_ms: u64, cancel: &AtomicBool) -> AppResult<Recognition> {
                <$t>::transcribe(self, file, request, duration_ms, cancel)
            }
            fn max_upload_bytes(&self) -> Option<u64> {
                <$t>::max_upload_bytes(self)
            }
            fn upload(&self, _: &Path, _: &AtomicBool) -> AppResult<String> {
                Err(AppError::Internal("這個服務不需要先上傳".into()))
            }
            fn submit(&self, _: &str, _: &Request, _: &AtomicBool) -> AppResult<String> {
                Err(AppError::Internal("這個服務不需要先上傳".into()))
            }
            fn poll(&self, _: &str, _: &AtomicBool) -> AppResult<Poll> {
                Err(AppError::Internal("這個服務不需要查詢結果".into()))
            }
            fn delete(&self, _: &str) -> AppResult<()> {
                Ok(())
            }
            fn test(&self) -> AppResult<()> {
                <$t>::test(self)
            }
        }
    };
}
synchronous_provider!(deepgram::Deepgram);
synchronous_provider!(elevenlabs::ElevenLabs);
synchronous_provider!(openai_compat::OpenaiCompat);

/// A client with `key`; `timeout` bounds each request (uploads need most).
/// The OpenAI-compatible endpoint also needs its settings.
pub fn open_with_key(provider: ProviderId, key: &str, timeout: Duration, compat: Option<&CompatConfig>) -> AppResult<Box<dyn Provider>> {
    let key = key.trim();
    if key.is_empty() || key.len() > 512 || key.chars().any(char::is_control) {
        return Err(http::auth_error(provider));
    }
    Ok(match provider {
        ProviderId::AssemblyAi => Box::new(assemblyai::AssemblyAi::new(key, timeout)?),
        ProviderId::Deepgram => Box::new(deepgram::Deepgram::new(key, timeout)?),
        ProviderId::ElevenLabs => Box::new(elevenlabs::ElevenLabs::new(key, timeout)?),
        ProviderId::OpenaiCompat => {
            let config = compat.ok_or_else(compat_missing)?;
            config.validate()?;
            Box::new(openai_compat::OpenaiCompat::new(key, timeout, config)?)
        }
    })
}

fn compat_missing() -> AppError {
    AppError::coded("CLOUD_ASR_SETUP", "請先在「AI 處理方式」填寫 OpenAI 相容端點的網址與模型")
}

/// A client with the key stored in Windows Credential Manager.
pub fn open(provider: ProviderId, timeout: Duration, compat: Option<&CompatConfig>) -> AppResult<Box<dyn Provider>> {
    let key = crate::credentials::asr_key(provider.as_str())?.ok_or_else(|| http::auth_error(provider))?;
    open_with_key(provider, &key, timeout, compat)
}

/// Recognise a compressed recording with a synchronous provider. Split
/// oversized uploads near quiet intervals and restore the global timestamps.
pub fn transcribe_file(
    provider: &dyn Provider,
    ffmpeg_dir: &Path,
    compressed: &Path,
    duration_ms: u64,
    request: &Request,
    cancel: &AtomicBool,
) -> AppResult<Recognition> {
    let bytes = std::fs::metadata(compressed)?.len();
    let limit = provider.max_upload_bytes().unwrap_or(u64::MAX);
    if bytes <= limit {
        return provider.transcribe(compressed, request, duration_ms, cancel);
    }
    let too_large = || AppError::coded("CLOUD_ASR_TOO_LARGE", "無法將音訊切到雲端服務允許的大小");
    if duration_ms == 0 || limit == 0 {
        return Err(too_large());
    }

    http::check_cancelled(cancel)?;
    let silence = match crate::ffmpeg::silence_ranges(ffmpeg_dir, compressed, duration_ms, cancel) {
        Ok(ranges) => ranges,
        Err(e) if e.code() == "CANCELLED" => return Err(e),
        Err(e) => {
            tracing::warn!(code = e.code(), "falling back to equal cloud upload pieces");
            Vec::new()
        }
    };
    let mut pending = pieces(duration_ms, bytes, limit, &silence);
    tracing::info!(pieces = pending.len(), bytes, limit, "cloud transcription in pieces");
    pending.reverse();
    let piece = compressed.with_extension("piece.ogg");
    let mut merged: Option<Recognition> = None;
    while let Some((start, end)) = pending.pop() {
        http::check_cancelled(cancel)?;
        let result = (|| {
            crate::ffmpeg::encode_range_for_upload(ffmpeg_dir, compressed, &piece, start as i64, end as i64, cancel)?;
            if std::fs::metadata(&piece)?.len() > limit {
                return Ok(None);
            }
            provider.transcribe(&piece, request, end - start, cancel).map(Some)
        })();
        let _ = std::fs::remove_file(&piece);
        let Some(mut part) = result? else {
            // Opus encoding and container overhead can exceed the estimate.
            // Stop once the range is down to one default Opus frame.
            if end - start <= 20 {
                return Err(too_large());
            }
            let mid = quiet_cut(start, start.midpoint(end), end, &silence);
            pending.push((mid, end));
            pending.push((start, mid));
            continue;
        };
        for w in &mut part.words {
            w.start_ms += start;
            w.end_ms += start;
        }
        match merged.as_mut() {
            None => merged = Some(Recognition { audio_ms: Some(duration_ms), ..part }),
            Some(all) => all.words.extend(part.words),
        }
    }
    merged.ok_or_else(|| AppError::Internal("沒有可上傳的音訊".into()))
}

/// Start from equal stretches with 10% size headroom, then shift the
/// internal cut points without dropping or repeating any input.
fn pieces(duration_ms: u64, bytes: u64, limit: u64, silence: &[(u64, u64)]) -> Vec<(u64, u64)> {
    let count = (bytes as f64 / (limit as f64 * 0.9)).ceil().max(1.0) as u64;
    let length = duration_ms.div_ceil(count);
    let mut start = 0;
    let mut ranges = Vec::new();
    for target in (length..duration_ms).step_by(length as usize) {
        let end = quiet_cut(target - length, target, (target + length).min(duration_ms), silence);
        ranges.push((start, end));
        start = end;
    }
    ranges.push((start, duration_ms));
    ranges
}

fn quiet_cut(start: u64, target: u64, end: u64, silence: &[(u64, u64)]) -> u64 {
    // Keep the cut within five seconds and a quarter of each adjacent piece.
    let radius = 5000.min((target - start).min(end - target) / 4);
    if radius == 0 {
        return target;
    }
    let low = target - radius;
    let high = target + radius;
    silence.iter()
        .filter_map(|&(a, b)| {
            let a = a.max(low);
            let b = b.min(high);
            (a < b).then(|| a.midpoint(b))
        })
        .min_by_key(|&cut| cut.abs_diff(target))
        .unwrap_or(target)
}

pub fn has_key(provider: ProviderId) -> AppResult<bool> {
    Ok(crate::credentials::asr_key(provider.as_str())?.is_some())
}

pub use http::wait;

/// Language code to store with the transcript: ours, from the provider's.
pub fn our_language(code: Option<&str>) -> Option<String> {
    let code = code?.to_ascii_lowercase();
    let base = code.split(['_', '-']).next().unwrap_or_default();
    // ISO 639-1, 639-3 (ElevenLabs) and English names (Whisper's verbose_json).
    Some(match base {
        "zh" | "yue" | "cmn" | "zho" | "chinese" | "mandarin" | "cantonese" => "zh",
        "en" | "eng" | "english" => "en",
        "ja" | "jpn" | "japanese" => "ja",
        "ko" | "kor" | "korean" => "ko",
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
        assert_eq!(our_language(Some("zho")).as_deref(), Some("zh"));
        assert_eq!(our_language(Some("Chinese")).as_deref(), Some("zh"));
        assert_eq!(our_language(Some("japanese")).as_deref(), Some("ja"));
        assert_eq!(our_language(Some("kor")).as_deref(), Some("ko"));
        assert_eq!(our_language(None), None);
    }

    #[test]
    fn long_inputs_split_into_equal_pieces_under_the_limit() {
        assert_eq!(pieces(60_000, 10, 100, &[]), vec![(0, 60_000)]);
        // 50 MB against 25 MB (22.5 usable): three pieces.
        let p = pieces(7_200_000, 50_000_000, 25_000_000, &[]);
        assert_eq!(p, vec![(0, 2_400_000), (2_400_000, 4_800_000), (4_800_000, 7_200_000)]);
        assert_eq!(pieces(10_001, 300, 100, &[]).last().unwrap().1, 10_001);
    }

    #[test]
    fn cuts_at_nearby_silence_and_keeps_the_entire_timeline() {
        let silence = [(10_000, 12_000), (18_000, 18_800), (20_200, 21_000), (50_000, 52_000)];
        assert_eq!(
            pieces(60_000, 250, 100, &silence),
            vec![(0, 20_600), (20_600, 40_000), (40_000, 60_000)]
        );
        // Also use a pause that extends beyond the search window.
        assert_eq!(quiet_cut(0, 20_000, 40_000, &[(7_000, 19_000)]), 17_000);
    }

    #[test]
    fn compat_settings_are_checked() {
        let ok = CompatConfig { endpoint: "https://api.openai.com/v1/".into(), model: "whisper-1".into(), max_mb: 25, per_hour: Some(0.36) };
        ok.validate().unwrap();
        assert_eq!(ok.base(), "https://api.openai.com/v1");
        let local = CompatConfig { endpoint: "http://127.0.0.1:8000/v1".into(), ..ok.clone() };
        local.validate().unwrap();
        for bad in [
            CompatConfig { endpoint: "http://example.com/v1".into(), ..ok.clone() },
            CompatConfig { endpoint: "https://a.test/v1?x=1".into(), ..ok.clone() },
            CompatConfig { model: " ".into(), ..ok.clone() },
            CompatConfig { max_mb: 0, ..ok.clone() },
            CompatConfig { per_hour: Some(-1.0), ..ok.clone() },
        ] {
            assert!(bad.validate().is_err(), "{bad:?}");
        }
        let defaults: CompatConfig = serde_json::from_value(serde_json::json!({ "endpoint": "https://x.test/v1", "model": "m" })).unwrap();
        assert_eq!((defaults.max_mb, defaults.per_hour), (25, None));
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
