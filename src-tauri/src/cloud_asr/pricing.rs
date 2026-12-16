//! Built-in price table for the cost estimate shown before an upload
//! (docs/CLOUD_DEFAULT_PLAN.md 4.3). Prices change; each entry says when it
//! was read and from where, and the interface always labels the result an
//! estimate. Update the table with each release.

use serde::Serialize;

use super::ProviderId;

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
}

pub fn price(provider: ProviderId) -> Price {
    match provider {
        ProviderId::AssemblyAi => Price {
            model: "assemblyai-stt-3-7",
            per_hour: 0.21,
            diarization_per_hour: 0.02,
            keyterms_per_hour: 0.05,
            as_of: "2026-12-16",
            source: "https://www.assemblyai.com/pricing",
        },
    }
}

/// Estimated cost of `duration_ms` of audio, in US dollars.
pub fn estimate(provider: ProviderId, duration_ms: u64, keyterms: bool) -> f64 {
    let p = price(provider);
    let per_hour = p.per_hour + p.diarization_per_hour + if keyterms { p.keyterms_per_hour } else { 0.0 };
    per_hour * duration_ms as f64 / 3_600_000.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_hour_with_key_terms_adds_every_part() {
        let hour = 3_600_000;
        assert!((estimate(ProviderId::AssemblyAi, hour, false) - 0.23).abs() < 1e-9);
        assert!((estimate(ProviderId::AssemblyAi, hour, true) - 0.28).abs() < 1e-9);
        assert!((estimate(ProviderId::AssemblyAi, hour / 2, false) - 0.115).abs() < 1e-9);
    }
}
