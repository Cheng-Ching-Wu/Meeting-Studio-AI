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
            diarization_per_hour: 0.02,
            keyterms_per_hour: 0.05,
            as_of: "2026-12-16",
            source: "https://www.assemblyai.com/pricing",
            known: true,
        },
        // Nova-3 monolingual pay-as-you-go $0.0043/min; diarization and smart
        // formatting are included, key terms $0.0013/min. Mixed Chinese and
        // English (multilingual, $0.0052/min) costs more than this estimate.
        ProviderId::Deepgram => Price {
            model: "nova-3",
            per_hour: 0.258,
            diarization_per_hour: 0.0,
            keyterms_per_hour: 0.078,
            as_of: "2026-12-16",
            source: "https://deepgram.com/pricing",
            known: true,
        },
        ProviderId::ElevenLabs => Price {
            model: "scribe_v3",
            per_hour: 0.20,
            diarization_per_hour: 0.0,
            keyterms_per_hour: 0.05,
            as_of: "2026-12-16",
            source: "https://elevenlabs.io/pricing/api",
            known: true,
        },
        ProviderId::OpenaiCompat => Price {
            model: "",
            per_hour: 0.0,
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
pub fn estimate(p: &Price, duration_ms: u64, keyterms: bool) -> Option<f64> {
    if !p.known {
        return None;
    }
    let per_hour = p.per_hour + p.diarization_per_hour + if keyterms { p.keyterms_per_hour } else { 0.0 };
    Some(per_hour * duration_ms as f64 / 3_600_000.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_hour_with_key_terms_adds_every_part() {
        let hour = 3_600_000;
        let a = price(ProviderId::AssemblyAi);
        assert!((estimate(&a, hour, false).unwrap() - 0.23).abs() < 1e-9);
        assert!((estimate(&a, hour, true).unwrap() - 0.28).abs() < 1e-9);
        assert!((estimate(&a, hour / 2, false).unwrap() - 0.115).abs() < 1e-9);
        assert!((estimate(&price(ProviderId::Deepgram), hour, true).unwrap() - 0.336).abs() < 1e-9);
        assert!((estimate(&price(ProviderId::ElevenLabs), hour, false).unwrap() - 0.20).abs() < 1e-9);
    }

    #[test]
    fn the_compatible_endpoint_uses_the_entered_price() {
        let db = crate::db::Db::open_in_memory().unwrap();
        db.with(|c| {
            assert_eq!(estimate(&price_for(c, ProviderId::OpenaiCompat)?, 3_600_000, false), None);
            crate::db::settings::set(
                c,
                super::super::COMPAT_KEY,
                &serde_json::json!({ "endpoint": "https://x.test/v1", "model": "m", "perHour": 0.36 }),
            )?;
            assert_eq!(estimate(&price_for(c, ProviderId::OpenaiCompat)?, 3_600_000, true), Some(0.36));
            Ok(())
        })
        .unwrap();
    }
}
