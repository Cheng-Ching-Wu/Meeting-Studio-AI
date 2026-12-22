//! Built-in price table for the cost estimate shown before an upload
//! (docs/CLOUD_DEFAULT_PLAN.md 4.3). Prices change; each entry says when it
//! was read and from where, and the interface always labels the result an
//! estimate. Update the table with each release.

use rusqlite::Connection;
use serde::Serialize;

use super::ProviderId;
use crate::error::AppResult;

/// What one hour of batch audio costs, in US dollars.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Price {
    /// The model the estimate assumes (the one requested first).
    pub model: &'static str,
    pub per_hour: f64,
    pub multilingual_per_hour: Option<f64>,
    /// Added when speakers are separated, which every job asks for.
    pub diarization_per_hour: f64,
    /// Added when dictionary terms are sent as key terms.
    pub keyterms_per_hour: f64,
    /// When the price was read (YYYY-MM-DD).
    pub as_of: &'static str,
    pub source: &'static str,
    /// False for an OpenAI-compatible endpoint without a price: only the
    /// duration is shown.
    pub known: bool,
}

/// The built-in price. The OpenAI-compatible endpoint has none; see [`price_for`].
pub fn price(provider: ProviderId) -> Price {
    match provider {
        ProviderId::AssemblyAi => Price {
            model: "assemblyai-stt-3-7",
            per_hour: 0.21,
            multilingual_per_hour: None,
            diarization_per_hour: 0.02,
            keyterms_per_hour: 0.05,
            as_of: "2026-12-16",
            source: "https://www.assemblyai.com/pricing",
            known: true,
        },
        // Nova-3 pre-recorded pay-as-you-go: monolingual $0.0043/min,
        // multilingual $0.0052/min, key terms $0.0013/min.
        ProviderId::Deepgram => Price {
            model: "nova-3",
            per_hour: 0.258,
            multilingual_per_hour: Some(0.312),
            diarization_per_hour: 0.0,
            keyterms_per_hour: 0.078,
            as_of: "2026-12-16",
            source: "https://deepgram.com/pricing",
            known: true,
        },
        ProviderId::ElevenLabs => Price {
            model: "scribe_v3",
            per_hour: 0.20,
            multilingual_per_hour: None,
            diarization_per_hour: 0.0,
            keyterms_per_hour: 0.05,
            as_of: "2026-12-16",
            source: "https://elevenlabs.io/pricing/api",
            known: true,
        },
        // Gemini Transcribe 1 paid tier: audio in $0.0019/min, text out
        // $0.0013/min, about $0.19 an hour together. The free tier costs
        // nothing but Google may use the audio; which applies depends on the
        // key's project. Pieces repeat a minute each (about 7% more audio).
        ProviderId::Gemini => Price {
            model: super::gemini::MODEL,
            per_hour: 0.19,
            multilingual_per_hour: None,
            diarization_per_hour: 0.0,
            keyterms_per_hour: 0.0,
            as_of: "2026-12-22",
            source: "https://aistudio.google.com/docs/pricing",
            known: true,
        },
        ProviderId::OpenaiCompat => Price {
            model: "",
            per_hour: 0.0,
            multilingual_per_hour: None,
            diarization_per_hour: 0.0,
            keyterms_per_hour: 0.0,
            as_of: "",
            source: "",
            known: false,
        },
    }
}

/// The price with what the user entered for the OpenAI-compatible endpoint.
pub fn price_for(c: &Connection, provider: ProviderId) -> AppResult<Price> {
    let mut p = price(provider);
    if provider == ProviderId::OpenaiCompat
        && let Some(per_hour) = super::compat_config(c)?.and_then(|cfg| cfg.per_hour)
    {
        p.per_hour = per_hour;
        p.known = true;
    }
    Ok(p)
}

/// Estimated cost of `duration_ms` of audio, in US dollars; `None` without a price.
pub fn estimate(p: &Price, duration_ms: u64, keyterms: bool, language: &str) -> Option<f64> {
    if !p.known {
        return None;
    }
    let base = if language == "zh-en" { p.multilingual_per_hour.unwrap_or(p.per_hour) } else { p.per_hour };
    let per_hour = base + p.diarization_per_hour + if keyterms { p.keyterms_per_hour } else { 0.0 };
    Some(per_hour * duration_ms as f64 / 3_600_000.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_hour_with_key_terms_adds_every_part() {
        let hour = 3_600_000;
        let a = price(ProviderId::AssemblyAi);
        assert!((estimate(&a, hour, false, "zh-en").unwrap() - 0.23).abs() < 1e-9);
        assert!((estimate(&a, hour, true, "zh").unwrap() - 0.28).abs() < 1e-9);
        assert!((estimate(&a, hour / 2, false, "auto").unwrap() - 0.115).abs() < 1e-9);
        assert!((estimate(&price(ProviderId::ElevenLabs), hour, false, "zh-en").unwrap() - 0.20).abs() < 1e-9);
    }

    #[test]
    fn deepgram_uses_the_multilingual_rate_only_for_mixed_chinese_and_english() {
        let hour = 3_600_000;
        let p = price(ProviderId::Deepgram);
        assert!((estimate(&p, hour, false, "zh-en").unwrap() - 0.312).abs() < 1e-9);
        assert!((estimate(&p, hour / 2, true, "zh-en").unwrap() - 0.195).abs() < 1e-9);
        assert!((estimate(&p, hour, true, "zh").unwrap() - 0.336).abs() < 1e-9);
        assert!((estimate(&p, hour, false, "auto").unwrap() - 0.258).abs() < 1e-9);
    }

    #[test]
    fn the_compatible_endpoint_uses_the_entered_price() {
        let db = crate::db::Db::open_in_memory().unwrap();
        db.with(|c| {
            assert_eq!(estimate(&price_for(c, ProviderId::OpenaiCompat)?, 3_600_000, false, "zh-en"), None);
            crate::db::settings::set(
                c,
                super::super::COMPAT_KEY,
                &serde_json::json!({ "endpoint": "https://x.test/v1", "model": "m", "perHour": 0.36 }),
            )?;
            assert_eq!(estimate(&price_for(c, ProviderId::OpenaiCompat)?, 3_600_000, true, "zh-en"), Some(0.36));
            Ok(())
        })
        .unwrap();
    }
}
