//! ElevenLabs Scribe: the compressed file goes up as a form and the
//! transcript comes back in the same request; the transcript is then deleted
//! there. <https://elevenlabs.io/docs/api-reference/speech-to-text/convert>

use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use serde_json::Value;

use super::http::{Body, Client, Form};
use super::{ProviderId, Recognition, Request, Word};
use crate::error::{AppError, AppResult};
use crate::meetings::SpeakerHint;

const BASE: &str = "https://api.elevenlabs.io/v1";
const MODEL: &str = "scribe_v3";
/// Up to 1000 key terms, each at most 50 characters and 5 words.
const MAX_KEYTERMS: usize = 1000;
const MAX_KEYTERM_CHARS: usize = 50;
const MAX_KEYTERM_WORDS: usize = 5;
const MAX_SPEAKERS: u32 = 32;

pub struct ElevenLabs {
    client: Client,
}

impl ElevenLabs {
    pub fn new(key: &str, timeout: Duration) -> AppResult<Self> {
        Ok(ElevenLabs { client: Client::new(ProviderId::ElevenLabs, "xi-api-key", key, timeout)? })
    }

    pub fn test(&self) -> AppResult<()> {
        self.client.call("GET", &format!("{BASE}/user"), Body::None, &AtomicBool::new(false)).map(|_| ())
    }

    pub fn max_upload_bytes(&self) -> Option<u64> {
        None
    }

    pub fn transcribe(&self, file: &Path, request: &Request, _duration_ms: u64, cancel: &AtomicBool) -> AppResult<Recognition> {
        let bytes = std::fs::read(file)?;
        let form = form(request).file("file", "audio.ogg", "audio/ogg", &bytes);
        let data = self.client.call("POST", &format!("{BASE}/speech-to-text"), Body::Form(&form), cancel)?;
        let recognition = parse(&data)?;
        // The result is ours now; nothing needs to stay with the provider.
        if let Some(id) = data.get("transcription_id").and_then(Value::as_str)
            && let Err(e) = self.delete(id)
        {
            tracing::warn!(provider = "elevenlabs", code = e.code(), "could not delete the cloud transcript");
        }
        Ok(recognition)
    }

    fn delete(&self, id: &str) -> AppResult<()> {
        if id.is_empty() || id.len() > 128 || !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
            return Err(invalid_response());
        }
        self.client
            .call("DELETE", &format!("{BASE}/speech-to-text/transcripts/{id}"), Body::None, &AtomicBool::new(false))
            .map(|_| ())
    }
}

/// Everything but the file.
pub fn form(request: &Request) -> Form {
    let mut form = Form::default()
        .text("model_id", MODEL)
        .text("diarize", "true")
        .text("timestamps_granularity", "word")
        .text("tag_audio_events", "false");
    match request.language.as_str() {
        "auto" | "" => {}
        "zh-en" => form = form.text("language_code", "zh").text("secondary_language_codes", "en"),
        other => form = form.text("language_code", other),
    }
    let speakers = match request.speakers {
        SpeakerHint::Auto => None,
        SpeakerHint::Exact { count } => Some(count),
        // The setting is a maximum.
        SpeakerHint::Range { max, .. } => max,
    };
    if let Some(n) = speakers {
        form = form.text("num_speakers", &n.clamp(1, MAX_SPEAKERS).to_string());
    }
    for term in request.keyterms.iter().map(|t| t.trim()).filter(|t| keyterm_ok(t)).take(MAX_KEYTERMS) {
        form = form.text("keyterms", term);
    }
    form
}

fn keyterm_ok(term: &str) -> bool {
    !term.is_empty()
        && term.chars().count() <= MAX_KEYTERM_CHARS
        && term.split_whitespace().count() <= MAX_KEYTERM_WORDS
        && !term.contains(['<', '>', '{', '}', '[', ']', '\\'])
}

fn invalid_response() -> AppError {
    AppError::coded("CLOUD_ASR_RESPONSE", "ElevenLabs 回傳的資料格式不正確")
}

pub fn parse(data: &Value) -> AppResult<Recognition> {
    let words = data
        .get("words")
        .and_then(Value::as_array)
        .ok_or_else(invalid_response)?
        .iter()
        // Spacing and sound events (when tagged) are not words.
        .filter(|w| w.get("type").and_then(Value::as_str).is_none_or(|t| t == "word"))
        .filter_map(|w| {
            let text = w.get("text")?.as_str()?.to_string();
            let start = (w.get("start")?.as_f64()?.max(0.0) * 1000.0).round() as u64;
            let end = ((w.get("end")?.as_f64()?.max(0.0) * 1000.0).round() as u64).max(start);
            Some(Word {
                text,
                start_ms: start,
                end_ms: end,
                speaker: w.get("speaker_id").and_then(Value::as_str).map(str::to_string),
                confidence: w.get("logprob").and_then(Value::as_f64).map(|l| l.exp().clamp(0.0, 1.0)),
            })
        })
        .collect();
    Ok(Recognition {
        provider: ProviderId::ElevenLabs,
        model: Some(MODEL.into()),
        language: data.get("language_code").and_then(Value::as_str).map(str::to_string),
        audio_ms: data.get("audio_duration_secs").and_then(Value::as_f64).map(|s| (s * 1000.0).round() as u64),
        words,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn form_maps_language_speakers_and_terms() {
        let request = Request {
            language: "zh-en".into(),
            speakers: SpeakerHint::Range { min: Some(2), max: Some(40) },
            keyterms: vec!["Meeting Studio".into(), "a b c d e f".into(), "[x]".into()],
        };
        let body = String::from_utf8(form(&request).file("file", "a.ogg", "audio/ogg", b"x").bytes_for_test()).unwrap();
        assert!(body.contains("name=\"model_id\"\r\n\r\nscribe_v3\r\n"));
        assert!(body.contains("name=\"language_code\"\r\n\r\nzh\r\n"));
        assert!(body.contains("name=\"secondary_language_codes\"\r\n\r\nen\r\n"));
        assert!(body.contains("name=\"num_speakers\"\r\n\r\n32\r\n"));
        assert_eq!(body.matches("name=\"keyterms\"").count(), 1);
        assert!(body.contains("name=\"keyterms\"\r\n\r\nMeeting Studio\r\n"));
        let auto = Request { language: "auto".into(), ..Default::default() };
        let body = String::from_utf8(form(&auto).bytes_for_test()).unwrap();
        assert!(!body.contains("language_code") && !body.contains("num_speakers"));

        let mandarin = Request { language: "zh".into(), ..Default::default() };
        let body = String::from_utf8(form(&mandarin).bytes_for_test()).unwrap();
        assert!(body.contains("name=\"language_code\"\r\n\r\nzh\r\n"));
        assert!(!body.contains("secondary_language_codes"));
    }

    #[test]
    fn parses_a_response_without_spacing() {
        let raw = include_str!("../../tests/fixtures/cloud_asr/elevenlabs.json");
        let r = parse(&serde_json::from_str(raw).unwrap()).unwrap();
        assert_eq!(r.provider, ProviderId::ElevenLabs);
        assert_eq!(r.language.as_deref(), Some("zho"));
        assert_eq!(super::super::our_language(r.language.as_deref()).as_deref(), Some("zh"));
        assert_eq!(r.audio_ms, Some(3600));
        assert_eq!(r.words.iter().map(|w| w.text.as_str()).collect::<Vec<_>>(), ["大家好，", "開始", "開會。", "好的。"]);
        assert_eq!(r.words[0].speaker.as_deref(), Some("speaker_0"));
        assert_eq!(r.words[3].speaker.as_deref(), Some("speaker_1"));
        assert_eq!((r.words[1].start_ms, r.words[1].end_ms), (900, 1300));
    }
}
