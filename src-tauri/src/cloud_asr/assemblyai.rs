//! AssemblyAI: upload → submit → poll, then delete the transcript there.
//! <https://www.assemblyai.com/docs/pre-recorded-audio/api-reference/transcripts/submit>

use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use serde_json::{Value, json};

use super::http::{Body, Client};
use super::{Poll, ProviderId, Recognition, Request, Word};
use crate::error::{AppError, AppResult};
use crate::meetings::SpeakerHint;

const BASE: &str = "https://api.assemblyai.com/v2";
/// The current model first; Universal-2 covers languages it does not.
const SPEECH_MODELS: &[&str] = &["assemblyai-stt-3-7", "universal-2"];
/// Universal-2 takes up to 200 key terms (AssemblyAI-STT-3.7: 1000), each
/// at most 6 words.
const MAX_KEYTERMS: usize = 200;
const MAX_KEYTERM_WORDS: usize = 6;

pub struct AssemblyAi {
    client: Client,
}

impl AssemblyAi {
    /// `timeout` bounds each request; uploads need the most.
    pub fn new(key: &str, timeout: Duration) -> AppResult<Self> {
        Ok(AssemblyAi { client: Client::new(ProviderId::AssemblyAi, "authorization", key, timeout)? })
    }

    /// A cheap authenticated request, to check the key.
    pub fn test(&self) -> AppResult<()> {
        self.client.call("GET", &format!("{BASE}/transcript?limit=1"), Body::None, &AtomicBool::new(false)).map(|_| ())
    }

    /// Upload a file; returns the URL AssemblyAI gives for it.
    pub fn upload(&self, file: &Path, cancel: &AtomicBool) -> AppResult<String> {
        let bytes = std::fs::read(file)?;
        let data = self.client.call("POST", &format!("{BASE}/upload"), Body::Bytes(&bytes), cancel)?;
        data.get("upload_url").and_then(Value::as_str).map(str::to_string).ok_or_else(invalid_response)
    }

    /// Start a transcription; returns its id.
    pub fn submit(&self, audio_url: &str, request: &Request, cancel: &AtomicBool) -> AppResult<String> {
        let data = self.client.call("POST", &format!("{BASE}/transcript"), Body::Json(&body(audio_url, request)), cancel)?;
        data.get("id").and_then(Value::as_str).map(str::to_string).ok_or_else(invalid_response)
    }

    pub fn poll(&self, id: &str, cancel: &AtomicBool) -> AppResult<Poll> {
        parse(&self.client.call("GET", &format!("{BASE}/transcript/{}", path_segment(id)?), Body::None, cancel)?)
    }

    /// Remove the transcript (and the uploaded audio) from AssemblyAI.
    pub fn delete(&self, id: &str) -> AppResult<()> {
        self.client
            .call("DELETE", &format!("{BASE}/transcript/{}", path_segment(id)?), Body::None, &AtomicBool::new(false))
            .map(|_| ())
    }
}

/// Ids come back from the API; refuse anything that could change the path.
fn path_segment(id: &str) -> AppResult<&str> {
    if !id.is_empty() && id.len() <= 128 && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
        Ok(id)
    } else {
        Err(invalid_response())
    }
}

fn invalid_response() -> AppError {
    AppError::coded("CLOUD_ASR_RESPONSE", "AssemblyAI 回傳的資料格式不正確")
}

pub fn body(audio_url: &str, request: &Request) -> Value {
    let mut b = json!({
        "audio_url": audio_url,
        "speech_models": SPEECH_MODELS,
        "speaker_labels": true,
        "punctuate": true,
        "format_text": true,
    });
    match request.language.as_str() {
        "auto" | "" => b["language_detection"] = json!(true),
        // Mixed Chinese and English: the Mandarin model reads English terms.
        "zh" | "zh-en" => b["language_code"] = json!("zh"),
        other => b["language_code"] = json!(other),
    }
    match request.speakers {
        SpeakerHint::Auto => {}
        SpeakerHint::Exact { count } => b["speakers_expected"] = json!(count),
        SpeakerHint::Range { min, max } => {
            let mut o = json!({});
            if let Some(min) = min {
                o["min_speakers_expected"] = json!(min);
            }
            if let Some(max) = max {
                o["max_speakers_expected"] = json!(max);
            }
            b["speaker_options"] = o;
        }
    }
    let terms: Vec<&str> = request
        .keyterms
        .iter()
        .map(|t| t.trim())
        .filter(|t| !t.is_empty() && t.split_whitespace().count() <= MAX_KEYTERM_WORDS)
        .take(MAX_KEYTERMS)
        .collect();
    if !terms.is_empty() {
        b["keyterms_prompt"] = json!(terms);
    }
    b
}

pub fn parse(data: &Value) -> AppResult<Poll> {
    match data.get("status").and_then(Value::as_str) {
        Some("queued" | "processing") => Ok(Poll::Pending),
        Some("error") => Ok(Poll::Failed(data.get("error").and_then(Value::as_str).unwrap_or_default().to_string())),
        Some("completed") => {
            let words = data
                .get("words")
                .and_then(Value::as_array)
                .map(|ws| {
                    ws.iter()
                        .filter_map(|w| {
                            let text = w.get("text")?.as_str()?.to_string();
                            let start = w.get("start")?.as_f64()?.max(0.0) as u64;
                            let end = (w.get("end")?.as_f64()?.max(0.0) as u64).max(start);
                            Some(Word {
                                text,
                                start_ms: start,
                                end_ms: end,
                                speaker: w.get("speaker").and_then(Value::as_str).map(str::to_string),
                                confidence: w.get("confidence").and_then(Value::as_f64),
                            })
                        })
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            Ok(Poll::Done(Recognition {
                provider: ProviderId::AssemblyAi,
                model: data.get("speech_model_used").and_then(Value::as_str).map(str::to_string),
                language: data.get("language_code").and_then(Value::as_str).map(str::to_string),
                audio_ms: data.get("audio_duration").and_then(Value::as_f64).map(|s| (s * 1000.0).round() as u64),
                words,
            }))
        }
        _ => Err(invalid_response()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(language: &str, speakers: SpeakerHint, keyterms: &[&str]) -> Request {
        Request { language: language.into(), speakers, keyterms: keyterms.iter().map(|s| s.to_string()).collect() }
    }

    #[test]
    fn body_maps_language_speakers_and_terms() {
        let b = body("https://cdn/x", &request("zh-en", SpeakerHint::Exact { count: 3 }, &["Meeting Studio", "  ", "a b c d e f g"]));
        assert_eq!(b["language_code"], "zh");
        assert_eq!(b["speakers_expected"], 3);
        assert_eq!(b["speaker_labels"], true);
        assert_eq!(b["keyterms_prompt"], json!(["Meeting Studio"]));
        assert!(b.get("language_detection").is_none());

        let b = body("u", &request("auto", SpeakerHint::Range { min: Some(2), max: None }, &[]));
        assert_eq!(b["language_detection"], true);
        assert_eq!(b["speaker_options"], json!({ "min_speakers_expected": 2 }));
        assert!(b.get("keyterms_prompt").is_none());

        assert_eq!(body("u", &request("ja", SpeakerHint::Auto, &[]))["language_code"], "ja");
    }

    #[test]
    fn parses_the_states() {
        assert_eq!(parse(&json!({ "status": "queued" })).unwrap(), Poll::Pending);
        assert_eq!(parse(&json!({ "status": "processing" })).unwrap(), Poll::Pending);
        assert_eq!(parse(&json!({ "status": "error", "error": "bad audio" })).unwrap(), Poll::Failed("bad audio".into()));
        assert!(parse(&json!({ "nope": 1 })).is_err());
    }

    #[test]
    fn parses_a_completed_transcript() {
        let raw = include_str!("../../tests/fixtures/cloud_asr/assemblyai_completed.json");
        let Poll::Done(r) = parse(&serde_json::from_str(raw).unwrap()).unwrap() else { panic!("not done") };
        assert_eq!(r.provider, ProviderId::AssemblyAi);
        assert_eq!(r.model.as_deref(), Some("assemblyai-stt-3-7"));
        assert_eq!(r.language.as_deref(), Some("zh"));
        assert_eq!(r.audio_ms, Some(12_500));
        assert_eq!(r.words.len(), 9);
        assert_eq!(r.words[0], Word { text: "大家".into(), start_ms: 240, end_ms: 560, speaker: Some("A".into()), confidence: Some(0.98) });
        assert_eq!(r.words.last().unwrap().speaker.as_deref(), Some("B"));
    }

    #[test]
    fn ids_cannot_escape_the_path() {
        assert!(path_segment("5551722-f677-48a4").is_ok());
        assert!(path_segment("../upload").is_err());
        assert!(path_segment("").is_err());
    }
}
