//! Deepgram pre-recorded audio: the compressed file is the request body and
//! the transcript is the response, in one request. Requests opt out of the
//! Model Improvement Program, so Deepgram keeps the audio only while it
//! processes it; there is nothing to delete afterwards.
//! <https://developers.deepgram.com/reference/speech-to-text/listen-pre-recorded>

use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use serde_json::Value;

use super::http::{Body, Client};
use super::{ProviderId, Recognition, Request, Word};
use crate::error::{AppError, AppResult};

const BASE: &str = "https://api.deepgram.com/v1";
const MODEL: &str = "nova-3";
/// Key terms share a 500-token budget per request; Deepgram suggests 20–50.
const MAX_KEYTERMS: usize = 50;
const MAX_KEYTERM_CHARS: usize = 50;

pub struct Deepgram {
    client: Client,
}

impl Deepgram {
    pub fn new(key: &str, timeout: Duration) -> AppResult<Self> {
        Ok(Deepgram { client: Client::new(ProviderId::Deepgram, "authorization", &format!("Token {key}"), timeout)? })
    }

    /// Listing the key's projects is free and needs a valid key.
    pub fn test(&self) -> AppResult<()> {
        self.client.call("GET", &format!("{BASE}/projects"), Body::None, &AtomicBool::new(false)).map(|_| ())
    }

    pub fn max_upload_bytes(&self) -> Option<u64> {
        None
    }

    pub fn transcribe(&self, file: &Path, request: &Request, _duration_ms: u64, cancel: &AtomicBool) -> AppResult<Recognition> {
        let bytes = std::fs::read(file)?;
        let data = self.client.call("POST", &url(request), Body::Typed(&bytes, "audio/ogg"), cancel)?;
        parse(&data, request)
    }
}

/// Our language setting as Deepgram's: Taiwan Mandarin is a Nova-3 language
/// of its own, and mixed Chinese and English uses code-switching (`multi`).
fn language(setting: &str) -> Option<&str> {
    match setting {
        "auto" | "" => None,
        "zh" => Some("zh-TW"),
        "zh-en" => Some("multi"),
        other => Some(other),
    }
}

pub fn url(request: &Request) -> String {
    let mut url = url::Url::parse(&format!("{BASE}/listen")).expect("static URL");
    {
        let mut q = url.query_pairs_mut();
        q.append_pair("model", MODEL)
            .append_pair("smart_format", "true")
            .append_pair("punctuate", "true")
            .append_pair("diarize_model", "latest")
            .append_pair("mip_opt_out", "true");
        match language(&request.language) {
            Some(code) => q.append_pair("language", code),
            None => q.append_pair("detect_language", "true"),
        };
        for term in request
            .keyterms
            .iter()
            .map(|t| t.trim())
            .filter(|t| !t.is_empty() && t.chars().count() <= MAX_KEYTERM_CHARS)
            .take(MAX_KEYTERMS)
        {
            q.append_pair("keyterm", term);
        }
    }
    url.into()
}

fn invalid_response() -> AppError {
    AppError::coded("CLOUD_ASR_RESPONSE", "Deepgram 回傳的資料格式不正確")
}

pub fn parse(data: &Value, request: &Request) -> AppResult<Recognition> {
    let channel = data.pointer("/results/channels/0").ok_or_else(invalid_response)?;
    let alternative = channel.pointer("/alternatives/0").ok_or_else(invalid_response)?;
    let words = alternative
        .get("words")
        .and_then(Value::as_array)
        .ok_or_else(invalid_response)?
        .iter()
        .filter_map(|w| {
            let text = w.get("punctuated_word").or_else(|| w.get("word"))?.as_str()?.to_string();
            let start = (w.get("start")?.as_f64()?.max(0.0) * 1000.0).round() as u64;
            let end = ((w.get("end")?.as_f64()?.max(0.0) * 1000.0).round() as u64).max(start);
            Some(Word {
                text,
                start_ms: start,
                end_ms: end,
                speaker: w.get("speaker").and_then(Value::as_u64).map(|s| s.to_string()),
                confidence: w.get("confidence").and_then(Value::as_f64),
            })
        })
        .collect();
    let detected = channel
        .get("detected_language")
        .or_else(|| alternative.pointer("/languages/0"))
        .and_then(Value::as_str)
        .map(str::to_string);
    let requested = language(&request.language).filter(|l| *l != "multi").map(str::to_string);
    let model = data
        .pointer("/metadata/model_info")
        .and_then(Value::as_object)
        .and_then(|info| info.values().find_map(|m| m.get("name").and_then(Value::as_str)))
        .map(str::to_string);
    Ok(Recognition {
        provider: ProviderId::Deepgram,
        model: model.or_else(|| Some(MODEL.into())),
        language: detected.or(requested),
        audio_ms: data.pointer("/metadata/duration").and_then(Value::as_f64).map(|s| (s * 1000.0).round() as u64),
        words,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::meetings::SpeakerHint;
    use serde_json::json;

    fn request(language: &str, keyterms: &[&str]) -> Request {
        Request { language: language.into(), speakers: SpeakerHint::Auto, keyterms: keyterms.iter().map(|s| s.to_string()).collect() }
    }

    #[test]
    fn url_maps_language_and_terms_and_opts_out() {
        let u = url(&request("zh", &["Meeting Studio", " ", &"x".repeat(60)]));
        assert!(u.starts_with("https://api.deepgram.com/v1/listen?model=nova-3&"));
        assert!(u.contains("language=zh-TW"));
        assert!(u.contains("diarize_model=latest"));
        assert!(u.contains("mip_opt_out=true"));
        assert_eq!(u.matches("keyterm=").count(), 1);
        assert!(u.contains("keyterm=Meeting+Studio"));
        assert!(url(&request("auto", &[])).contains("detect_language=true"));
        assert!(url(&request("zh-en", &[])).contains("language=multi"));
        assert!(url(&request("ja", &[])).contains("language=ja"));
    }

    #[test]
    fn parses_a_response() {
        let raw = include_str!("../../tests/fixtures/cloud_asr/deepgram.json");
        let r = parse(&serde_json::from_str(raw).unwrap(), &request("zh", &[])).unwrap();
        assert_eq!(r.provider, ProviderId::Deepgram);
        assert_eq!(r.model.as_deref(), Some("general-nova-3"));
        assert_eq!(r.language.as_deref(), Some("zh-TW"));
        assert_eq!(r.audio_ms, Some(4200));
        assert_eq!(r.words.len(), 4);
        assert_eq!(r.words[0], Word { text: "大家好，".into(), start_ms: 240, end_ms: 800, speaker: Some("0".into()), confidence: Some(0.97) });
        assert_eq!(r.words[3].speaker.as_deref(), Some("1"));
        assert!(parse(&json!({ "metadata": {} }), &request("zh", &[])).is_err());
    }
}
