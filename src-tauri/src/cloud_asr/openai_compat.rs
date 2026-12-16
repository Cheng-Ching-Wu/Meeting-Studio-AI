//! An OpenAI-compatible `POST /audio/transcriptions` endpoint (OpenAI,
//! Groq, a local Whisper server). There is no speaker separation, so the
//! whole transcript is one speaker. What comes back depends on the server:
//!
//! - `verbose_json` with segments: each segment becomes one timed unit (its
//!   text has the punctuation the sentence split needs);
//! - words only: the words are used as they are;
//! - a server that refuses `verbose_json` is asked again for plain `json`,
//!   whose text gets the piece's whole length as its time.
//!
//! <https://developers.openai.com/api/reference/resources/audio/subresources/transcriptions/methods/create>

use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use serde_json::Value;

use super::http::{Body, Client, Form};
use super::{CompatConfig, ProviderId, Recognition, Request, Word};
use crate::error::{AppError, AppResult};

/// Whisper reads at most 224 tokens of prompt.
const MAX_PROMPT_CHARS: usize = 200;

pub struct OpenaiCompat {
    client: Client,
    base: String,
    model: String,
    max_bytes: u64,
}

impl OpenaiCompat {
    pub fn new(key: &str, timeout: Duration, config: &CompatConfig) -> AppResult<Self> {
        Ok(OpenaiCompat {
            client: Client::new(ProviderId::OpenaiCompat, "authorization", &format!("Bearer {key}"), timeout)?,
            base: config.base(),
            model: config.model.trim().to_string(),
            max_bytes: config.max_mb * 1_000_000,
        })
    }

    pub fn test(&self) -> AppResult<()> {
        self.client.call("GET", &format!("{}/models", self.base), Body::None, &AtomicBool::new(false)).map(|_| ())
    }

    pub fn max_upload_bytes(&self) -> Option<u64> {
        Some(self.max_bytes)
    }

    pub fn transcribe(&self, file: &Path, request: &Request, duration_ms: u64, cancel: &AtomicBool) -> AppResult<Recognition> {
        let bytes = std::fs::read(file)?;
        let url = format!("{}/audio/transcriptions", self.base);
        let verbose = form(&self.model, request, true).file("file", "audio.ogg", "audio/ogg", &bytes);
        let data = match self.client.call("POST", &url, Body::Form(&verbose), cancel) {
            Ok(data) => data,
            Err(e) if e.code() == "CLOUD_ASR_REJECTED" => {
                tracing::info!(provider = "openai_compat", "verbose_json refused; asking for plain text");
                let plain = form(&self.model, request, false).file("file", "audio.ogg", "audio/ogg", &bytes);
                self.client.call("POST", &url, Body::Form(&plain), cancel)?
            }
            Err(e) => return Err(e),
        };
        parse(&data, &self.model, duration_ms)
    }
}

/// Everything but the file; `verbose` asks for times.
pub fn form(model: &str, request: &Request, verbose: bool) -> Form {
    let mut form = Form::default().text("model", model).text("temperature", "0");
    if verbose {
        form = form
            .text("response_format", "verbose_json")
            .text("timestamp_granularities[]", "segment")
            .text("timestamp_granularities[]", "word");
    } else {
        form = form.text("response_format", "json");
    }
    match request.language.as_str() {
        "auto" | "" => {}
        "zh" | "zh-en" => form = form.text("language", "zh"),
        other => form = form.text("language", other),
    }
    // Dictionary terms as a prompt, the way Whisper is biased locally.
    let mut prompt = String::new();
    for term in request.keyterms.iter().map(|t| t.trim()).filter(|t| !t.is_empty()) {
        if prompt.chars().count() + term.chars().count() + 1 > MAX_PROMPT_CHARS {
            break;
        }
        if !prompt.is_empty() {
            prompt.push('、');
        }
        prompt.push_str(term);
    }
    if !prompt.is_empty() {
        form = form.text("prompt", &prompt);
    }
    form
}

fn invalid_response() -> AppError {
    AppError::coded("CLOUD_ASR_RESPONSE", "OpenAI 相容端點回傳的資料格式不正確")
}

fn timed(items: Option<&Value>, text_key: &str) -> Vec<Word> {
    let ms = |v: &Value| (v.as_f64().unwrap_or(0.0).max(0.0) * 1000.0).round() as u64;
    items
        .and_then(Value::as_array)
        .map(|list| {
            list.iter()
                .filter_map(|item| {
                    let text = item.get(text_key)?.as_str()?.trim().to_string();
                    let start = ms(item.get("start")?);
                    let end = ms(item.get("end")?).max(start);
                    (!text.is_empty()).then_some(Word { text, start_ms: start, end_ms: end, speaker: None, confidence: None })
                })
                .collect()
        })
        .unwrap_or_default()
}

pub fn parse(data: &Value, model: &str, duration_ms: u64) -> AppResult<Recognition> {
    let text = data.get("text").and_then(Value::as_str).ok_or_else(invalid_response)?.trim();
    let mut words = timed(data.get("segments"), "text");
    if words.is_empty() {
        words = timed(data.get("words"), "word");
    }
    if words.is_empty() && !text.is_empty() {
        words.push(Word { text: text.to_string(), start_ms: 0, end_ms: duration_ms, speaker: None, confidence: None });
    }
    let duration = data.get("duration").and_then(Value::as_f64).map(|s| (s * 1000.0).round() as u64);
    let language = data
        .get("language")
        .and_then(Value::as_str)
        .map(str::to_string)
        .or_else(|| data.pointer("/languages/0/code").and_then(Value::as_str).map(str::to_string));
    Ok(Recognition { provider: ProviderId::OpenaiCompat, model: Some(model.to_string()), language, audio_ms: duration, words })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn form_asks_for_times_and_passes_terms_as_a_prompt() {
        let request = Request { language: "zh-en".into(), keyterms: vec!["Meeting Studio".into(), "逐字稿".into()], ..Default::default() };
        let body = String::from_utf8(form("whisper-1", &request, true).bytes_for_test()).unwrap();
        assert!(body.contains("name=\"response_format\"\r\n\r\nverbose_json\r\n"));
        assert_eq!(body.matches("name=\"timestamp_granularities[]\"").count(), 2);
        assert!(body.contains("name=\"language\"\r\n\r\nzh\r\n"));
        assert!(body.contains("name=\"prompt\"\r\n\r\nMeeting Studio、逐字稿\r\n"));
        let plain = String::from_utf8(form("m", &Request { language: "auto".into(), ..Default::default() }, false).bytes_for_test()).unwrap();
        assert!(plain.contains("\r\n\r\njson\r\n") && !plain.contains("timestamp_granularities") && !plain.contains("name=\"language\""));
    }

    #[test]
    fn prefers_segments_then_words_then_text() {
        let raw = include_str!("../../tests/fixtures/cloud_asr/openai_verbose.json");
        let r = parse(&serde_json::from_str(raw).unwrap(), "whisper-1", 0).unwrap();
        assert_eq!(r.language.as_deref(), Some("chinese"));
        assert_eq!(super::super::our_language(r.language.as_deref()).as_deref(), Some("zh"));
        assert_eq!(r.audio_ms, Some(5200));
        assert_eq!(r.words.iter().map(|w| w.text.as_str()).collect::<Vec<_>>(), ["大家好，我們開始開會。", "好的。"]);
        assert_eq!((r.words[1].start_ms, r.words[1].end_ms), (3100, 4000));
        assert!(r.words.iter().all(|w| w.speaker.is_none()));

        let words = parse(&json!({ "text": "a b", "words": [{ "word": "a", "start": 0.5, "end": 0.9 }, { "word": "b", "start": 1.0, "end": 1.2 }] }), "m", 0).unwrap();
        assert_eq!(words.words.len(), 2);
        let plain = parse(&json!({ "text": " 只有文字。 " }), "m", 8000).unwrap();
        assert_eq!(plain.words, vec![Word { text: "只有文字。".into(), start_ms: 0, end_ms: 8000, speaker: None, confidence: None }]);
        assert!(parse(&json!({ "text": "" }), "m", 10).unwrap().words.is_empty());
        assert!(parse(&json!({}), "m", 10).is_err());
    }
}
