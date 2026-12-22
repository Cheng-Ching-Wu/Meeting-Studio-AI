//! Google Gemini Transcribe 1 through the Interactions API: the compressed
//! audio goes inline in the request and words with times and speakers come
//! back in the answer; the interaction is then deleted there.
//! <https://aistudio.google.com/docs/transcribe>
//!
//! Speaker separation is limited to 15 minutes per request, so longer
//! recordings go in overlapping pieces (`max_piece_ms`, `piece_overlap_ms`)
//! that `cloud_asr::transcribe_file` joins and matches speakers across.
//!
//! Whether Google may use the audio to improve its products depends on the
//! key's project: the free tier may, a project with billing may not. Nothing
//! in the request changes that.

use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Value, json};

use super::http::{Body, Client, check_cancelled, wait};
use super::{ProviderId, Recognition, Request, Word};
use crate::error::{AppError, AppResult};

const BASE: &str = "https://generativelanguage.googleapis.com/v1beta";
pub const MODEL: &str = "gemini-transcribe-1";
/// Up to 1000 vocabulary terms.
const MAX_VOCABULARY: usize = 1000;
const MAX_TERM_CHARS: usize = 100;
/// Speaker separation accepts 15 minutes; a minute of room for the cut
/// moving to a quiet moment.
pub const MAX_PIECE_MS: u64 = 14 * 60_000;
/// Each later piece repeats the minute before its cut, to match speakers.
pub const OVERLAP_MS: u64 = 60_000;
/// Inline requests are capped at 100 MB; base64 adds a third.
const MAX_UPLOAD_BYTES: u64 = 60 * 1024 * 1024;
/// How long to wait for an interaction that answered `in_progress`.
const POLL_LIMIT: Duration = Duration::from_secs(30 * 60);

pub struct Gemini {
    client: Client,
}

impl Gemini {
    pub fn new(key: &str, timeout: Duration) -> AppResult<Self> {
        Ok(Gemini { client: Client::new(ProviderId::Gemini, "x-goog-api-key", key, timeout)? })
    }

    pub fn test(&self) -> AppResult<()> {
        self.client.call("GET", &format!("{BASE}/models?pageSize=1"), Body::None, &AtomicBool::new(false)).map(|_| ())
    }

    /// An interaction that ends `incomplete` is asked again once.
    pub fn transcribe(&self, file: &Path, request: &Request, duration_ms: u64, cancel: &AtomicBool) -> AppResult<Recognition> {
        let bytes = std::fs::read(file)?;
        let body = body(&STANDARD.encode(&bytes), request);
        match self.attempt(&body, duration_ms, cancel) {
            Err(e) if e.code() == INCOMPLETE => {
                tracing::info!(provider = "gemini", "asking again after an incomplete interaction");
                self.attempt(&body, duration_ms, cancel)
            }
            other => other,
        }
    }

    fn attempt(&self, body: &Value, duration_ms: u64, cancel: &AtomicBool) -> AppResult<Recognition> {
        let mut data = self.client.call("POST", &format!("{BASE}/interactions"), Body::Json(body), cancel)?;
        let id = data.get("id").and_then(Value::as_str).filter(|id| id_ok(id)).map(str::to_string);
        let started = Instant::now();
        while status(&data) == Some("in_progress") {
            let id = id.as_deref().ok_or_else(invalid_response)?;
            if started.elapsed() > POLL_LIMIT {
                return Err(AppError::coded("CLOUD_ASR_TIMEOUT", "Google Gemini 處理太久沒有完成，請稍後再試"));
            }
            wait(Duration::from_secs(3), cancel)?;
            data = self.client.call("GET", &format!("{BASE}/interactions/{id}"), Body::None, cancel)?;
        }
        check_cancelled(cancel)?;
        let result = parse(&data, duration_ms);
        // The result is ours now; nothing needs to stay with the provider.
        if let Some(id) = &id
            && let Err(e) = self.client.call("DELETE", &format!("{BASE}/interactions/{id}"), Body::None, &AtomicBool::new(false))
        {
            tracing::warn!(provider = "gemini", code = e.code(), "could not delete the cloud interaction");
        }
        result
    }
}

impl super::Provider for Gemini {
    fn synchronous(&self) -> bool {
        true
    }
    fn transcribe(&self, file: &Path, request: &Request, duration_ms: u64, cancel: &AtomicBool) -> AppResult<Recognition> {
        Gemini::transcribe(self, file, request, duration_ms, cancel)
    }
    fn max_upload_bytes(&self) -> Option<u64> {
        Some(MAX_UPLOAD_BYTES)
    }
    fn max_piece_ms(&self) -> Option<u64> {
        Some(MAX_PIECE_MS)
    }
    fn piece_overlap_ms(&self) -> u64 {
        OVERLAP_MS
    }
    fn upload(&self, _: &Path, _: &AtomicBool) -> AppResult<String> {
        Err(AppError::Internal("這個服務不需要先上傳".into()))
    }
    fn submit(&self, _: &str, _: &Request, _: &AtomicBool) -> AppResult<String> {
        Err(AppError::Internal("這個服務不需要先上傳".into()))
    }
    fn poll(&self, _: &str, _: &AtomicBool) -> AppResult<super::Poll> {
        Err(AppError::Internal("這個服務不需要查詢結果".into()))
    }
    fn delete(&self, _: &str) -> AppResult<()> {
        Ok(())
    }
    fn test(&self) -> AppResult<()> {
        Gemini::test(self)
    }
}

/// The request for one piece; `audio` is the base64 Ogg Opus file.
pub fn body(audio: &str, request: &Request) -> Value {
    let mut config = json!({
        "mode": { "type": "verbatim", "diarization_mode": "speaker", "timestamp_granularities": ["word"] },
    });
    // Only Mandarin is pinned (Taiwanese Mandarin has no code of its own; the
    // text is converted to Traditional later). Everything else, mixed
    // Chinese and English included, is detected, which allows switching.
    if request.language == "zh" {
        config["language_codes"] = json!(["cmn-Hans-CN"]);
    }
    let terms: Vec<&str> = request
        .keyterms
        .iter()
        .map(|t| t.trim())
        .filter(|t| !t.is_empty() && t.chars().count() <= MAX_TERM_CHARS)
        .take(MAX_VOCABULARY)
        .collect();
    if !terms.is_empty() {
        config["custom_vocabulary"] = json!(terms);
    }
    // There is no speaker count hint; up to 8 speakers are separated.
    json!({
        "model": MODEL,
        "input": [{ "type": "audio", "data": audio, "mime_type": "audio/ogg" }],
        "generation_config": { "transcription_config": config },
    })
}

const INCOMPLETE: &str = "CLOUD_ASR_INCOMPLETE";

/// The top-level field names, for the log (no values).
fn keys(data: &Value) -> String {
    data.as_object().map(|o| o.keys().cloned().collect::<Vec<_>>().join(",")).unwrap_or_default()
}

/// Why an interaction stopped, for the log: every `reason` / `finish_reason`
/// / `code` / `status` found anywhere in the answer, outside the text and
/// its annotations, kept only when it looks like an identifier (so no
/// transcript or message text reaches the log).
fn reasons(data: &Value) -> String {
    fn walk(v: &Value, path: &str, out: &mut Vec<String>) {
        match v {
            Value::Object(o) => {
                for (k, v) in o {
                    if matches!(k.as_str(), "text" | "annotations" | "data") {
                        continue;
                    }
                    let here = if path.is_empty() { k.clone() } else { format!("{path}.{k}") };
                    if matches!(k.as_str(), "reason" | "finish_reason" | "code" | "status" | "type")
                        && let Some(s) = v.as_str().or_else(|| v.is_number().then_some(""))
                    {
                        let s = if s.is_empty() { v.to_string() } else { s.to_string() };
                        if s.len() <= 64 && s.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | ':' | '/')) {
                            out.push(format!("{here}={s}"));
                        }
                    } else {
                        walk(v, &here, out);
                    }
                }
            }
            Value::Array(a) => a.iter().enumerate().for_each(|(i, v)| walk(v, &format!("{path}[{i}]"), out)),
            _ => {}
        }
    }
    let mut out = Vec::new();
    walk(data, "", &mut out);
    out.truncate(20);
    out.join(" ")
}

fn status(data: &Value) -> Option<&str> {
    data.get("status").and_then(Value::as_str)
}

fn id_ok(id: &str) -> bool {
    !id.is_empty() && id.len() <= 256 && id.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

fn invalid_response() -> AppError {
    AppError::coded("CLOUD_ASR_RESPONSE", "Google Gemini 回傳的資料格式不正確")
}

/// `"1.5s"` (a protobuf duration) or a number of seconds, in milliseconds.
fn offset_ms(v: &Value) -> Option<u64> {
    let seconds = match v {
        Value::String(s) => s.trim().trim_end_matches('s').parse::<f64>().ok()?,
        Value::Number(n) => n.as_f64()?,
        _ => return None,
    };
    seconds.is_finite().then(|| (seconds.max(0.0) * 1000.0).round() as u64)
}

/// The text blocks of a finished interaction: in `steps[].content[]`, or in
/// `outputs[]` as earlier versions of the API answered.
fn text_blocks(data: &Value) -> Vec<&Value> {
    let steps = data.get("steps").and_then(Value::as_array).into_iter().flatten();
    let from_steps = steps.flat_map(|s| s.get("content").and_then(Value::as_array).into_iter().flatten());
    let outputs = data.get("outputs").and_then(Value::as_array).into_iter().flatten();
    from_steps.chain(outputs).filter(|b| b.get("type").and_then(Value::as_str) == Some("text")).collect()
}

pub fn parse(data: &Value, duration_ms: u64) -> AppResult<Recognition> {
    match status(data) {
        None | Some("completed") => {}
        Some(other) => {
            tracing::warn!(
                provider = "gemini",
                status = other,
                reasons = %reasons(data),
                fields = %keys(data),
                "cloud interaction did not complete"
            );
            return Err(if other == "incomplete" {
                AppError::coded(INCOMPLETE, "Google Gemini 沒有完成這段音訊的辨識，請稍後再試")
            } else {
                AppError::coded("CLOUD_ASR_FAILED", "Google Gemini 無法辨識這段音訊")
            });
        }
    }
    let blocks = text_blocks(data);
    if blocks.is_empty() {
        return Err(invalid_response());
    }
    let mut words = Vec::new();
    let mut languages: Vec<(String, usize)> = Vec::new();
    let mut plain = String::new();
    for block in blocks {
        let text = block.get("text").and_then(Value::as_str).unwrap_or_default();
        plain.push_str(text);
        let annotations = block.get("annotations").and_then(Value::as_array).into_iter().flatten();
        for a in annotations.filter(|a| a.get("type").and_then(Value::as_str) == Some("word_info")) {
            let word = a.get("text").and_then(Value::as_str).map(str::to_string).or_else(|| {
                let start = a.get("start_index")?.as_u64()? as usize;
                let end = a.get("end_index")?.as_u64()? as usize;
                text.get(start..end).map(str::to_string)
            });
            let (Some(word), Some(start)) = (word, a.get("start_offset").and_then(offset_ms)) else { continue };
            if word.trim().is_empty() {
                continue;
            }
            let end = a.get("end_offset").and_then(offset_ms).unwrap_or(start).max(start);
            let speaker = match a.get("speaker") {
                Some(Value::String(s)) if !s.is_empty() => Some(s.clone()),
                Some(Value::Number(n)) => Some(n.to_string()),
                _ => None,
            };
            if let Some(code) = a.get("language_code").and_then(Value::as_str) {
                match languages.iter_mut().find(|(c, _)| c == code) {
                    Some((_, n)) => *n += 1,
                    None => languages.push((code.to_string(), 1)),
                }
            }
            words.push(Word { text: word, start_ms: start, end_ms: end, speaker, confidence: None });
        }
    }
    // Without word times (or words) the whole text is one stretch.
    if words.is_empty() && !plain.trim().is_empty() {
        words.push(Word { text: plain.trim().to_string(), start_ms: 0, end_ms: duration_ms, speaker: None, confidence: None });
    }
    languages.sort_by_key(|l| std::cmp::Reverse(l.1));
    Ok(Recognition {
        provider: ProviderId::Gemini,
        model: Some(data.get("model").and_then(Value::as_str).unwrap_or(MODEL).trim_start_matches("models/").to_string()),
        language: languages.into_iter().next().map(|(c, _)| c),
        audio_ms: Some(duration_ms),
        words,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_request_asks_for_speakers_word_times_and_terms() {
        let request = Request {
            language: "zh".into(),
            keyterms: vec!["Meeting Studio".into(), " ".into(), "x".repeat(101)],
            ..Default::default()
        };
        let b = body("QUJD", &request);
        assert_eq!(b["model"], MODEL);
        assert_eq!(b["input"][0], json!({ "type": "audio", "data": "QUJD", "mime_type": "audio/ogg" }));
        let config = &b["generation_config"]["transcription_config"];
        assert_eq!(config["mode"]["type"], "verbatim");
        assert_eq!(config["mode"]["diarization_mode"], "speaker");
        assert_eq!(config["mode"]["timestamp_granularities"], json!(["word"]));
        assert_eq!(config["language_codes"], json!(["cmn-Hans-CN"]));
        assert_eq!(config["custom_vocabulary"], json!(["Meeting Studio"]));

        let mixed = body("", &Request { language: "zh-en".into(), ..Default::default() });
        let config = &mixed["generation_config"]["transcription_config"];
        assert!(config.get("language_codes").is_none() && config.get("custom_vocabulary").is_none());
    }

    #[test]
    fn offsets_read_durations_and_numbers() {
        assert_eq!(offset_ms(&json!("0.100s")), Some(100));
        assert_eq!(offset_ms(&json!("12s")), Some(12_000));
        assert_eq!(offset_ms(&json!(1.25)), Some(1250));
        assert_eq!(offset_ms(&json!("-1s")), Some(0));
        assert_eq!(offset_ms(&json!("abc")), None);
    }

    // The fixture follows the documented schema; it is not a recorded answer
    // yet (docs/CLOUD_DEFAULT_PLAN.md, Google Gemini Transcribe 1).
    #[test]
    fn parses_words_speakers_and_language() {
        let raw = include_str!("../../tests/fixtures/cloud_asr/gemini.json");
        let r = parse(&serde_json::from_str(raw).unwrap(), 5000).unwrap();
        assert_eq!(r.provider, ProviderId::Gemini);
        assert_eq!(r.model.as_deref(), Some(MODEL));
        assert_eq!(super::super::our_language(r.language.as_deref()).as_deref(), Some("zh"));
        assert_eq!(r.words.iter().map(|w| w.text.as_str()).collect::<Vec<_>>(), ["大家好，", "开始", "开会。", "OK。"]);
        assert_eq!(r.words[0].speaker.as_deref(), Some("spk_1"));
        assert_eq!(r.words[3].speaker.as_deref(), Some("spk_2"));
        assert_eq!((r.words[1].start_ms, r.words[1].end_ms), (900, 1300));
        // A word without text takes it from the byte range.
        assert_eq!(r.words[2].text, "开会。");
    }

    #[test]
    fn older_outputs_and_plain_text_still_give_a_transcript() {
        let data = json!({ "status": "completed", "outputs": [{ "type": "text", "text": "只有文字。" }] });
        let r = parse(&data, 8000).unwrap();
        assert_eq!(r.words, vec![Word { text: "只有文字。".into(), start_ms: 0, end_ms: 8000, speaker: None, confidence: None }]);
    }

    #[test]
    fn a_failed_or_empty_interaction_is_an_error() {
        let failed = parse(&json!({ "status": "failed" }), 1000).unwrap_err();
        assert_eq!(failed.code(), "CLOUD_ASR_FAILED");
        let empty = parse(&json!({ "status": "completed", "steps": [] }), 1000).unwrap_err();
        assert_eq!(empty.code(), "CLOUD_ASR_RESPONSE");
        let incomplete = parse(&json!({ "status": "incomplete" }), 1000).unwrap_err();
        assert_eq!(incomplete.code(), INCOMPLETE);
    }

    #[test]
    fn the_log_gets_reasons_but_no_text() {
        let data = json!({
            "status": "incomplete",
            "incomplete_details": { "reason": "max_output_tokens", "message": "long words here" },
            "steps": [{ "type": "model_output", "content": [{ "type": "text", "text": "秘密", "annotations": [{ "type": "word_info", "text": "秘密" }] }] }],
            "error": { "code": 13, "message": "secret detail" },
        });
        let r = reasons(&data);
        assert!(r.contains("incomplete_details.reason=max_output_tokens"), "{r}");
        assert!(r.contains("error.code=13") && r.contains("status=incomplete"), "{r}");
        assert!(!r.contains("秘密") && !r.contains("secret") && !r.contains("long words"), "{r}");
        assert_eq!(keys(&json!({ "b": 1, "a": "x" })).split(',').count(), 2);
    }
}
