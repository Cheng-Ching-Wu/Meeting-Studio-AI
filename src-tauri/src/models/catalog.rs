//! Models the app knows how to download and run. Status lives in the
//! `models` table; everything static lives here.
//!
//! Resource figures are measured in Phase 0 (docs/PHASE0_REPORT.md) on an
//! RTX 4050 Laptop 6 GB / i7-13620H unless `measured` is false. They are the
//! extra memory the model adds while loaded, not the whole card.

use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ModelKind {
    Asr,
    Diarization,
    Alignment,
    Vad,
    Summary,
}

impl ModelKind {
    pub fn as_db(self) -> &'static str {
        match self {
            ModelKind::Asr => "asr",
            ModelKind::Diarization => "diarization",
            ModelKind::Alignment => "alignment",
            ModelKind::Vad => "vad",
            ModelKind::Summary => "summary",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Provider {
    /// Downloaded by the app from huggingface.co into the models folder.
    Huggingface,
    /// Managed by the local Ollama server (pull / delete through its API).
    Ollama,
    /// Ships inside the engine's Python packages; nothing to download.
    Bundled,
}

impl Provider {
    pub fn as_db(self) -> &'static str {
        match self {
            Provider::Huggingface => "huggingface",
            Provider::Ollama => "ollama",
            Provider::Bundled => "local",
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Requirements {
    /// Extra VRAM while loaded on the GPU (bytes).
    pub vram_bytes: u64,
    /// Extra RAM while running (bytes).
    pub ram_bytes: u64,
    /// False when the figures are estimates still waiting for a measurement.
    pub measured: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogEntry {
    pub id: &'static str,
    pub kind: ModelKind,
    pub name: &'static str,
    pub description: &'static str,
    pub provider: Provider,
    /// Hugging Face repo id or Ollama tag.
    pub source: &'static str,
    pub license: &'static str,
    /// Needs a Hugging Face token and accepted terms on the model page.
    pub gated: bool,
    /// Files to fetch from the repo. Everything else (READMEs, images,
    /// weights in other frameworks) is skipped.
    #[serde(skip)]
    pub files: &'static [&'static str],
    /// Alignment models are per language.
    pub language: Option<&'static str>,
    pub requirements: Requirements,
}

impl CatalogEntry {
    pub fn page_url(&self) -> Option<String> {
        match self.provider {
            Provider::Huggingface => Some(format!("https://huggingface.co/{}", self.source)),
            Provider::Ollama => Some(format!("https://ollama.com/library/{}", self.source)),
            Provider::Bundled => None,
        }
    }
}

const GB: u64 = 1_000_000_000;
const MB: u64 = 1_000_000;

const WHISPER_CT2_FILES: &[&str] = &["config.json", "model.bin", "tokenizer.json", "vocabulary.json", "preprocessor_config.json"];

pub static CATALOG: &[CatalogEntry] = &[
    CatalogEntry {
        id: "asr-large-v3-turbo",
        kind: ModelKind::Asr,
        name: "Whisper Large-v3 Turbo",
        description: "速度快，中英混合表現較好；真實中文會議的用字精準度略低於 Large-v3。",
        provider: Provider::Huggingface,
        source: "dropbox-dash/faster-whisper-large-v3-turbo",
        license: "MIT",
        gated: false,
        files: WHISPER_CT2_FILES,
        language: None,
        // 4.7: +1.8 GB (int8_float16). 4.10: process RAM peak 4.5 GB on 2 h audio (GPU), 1.7 GB on CPU.
        requirements: Requirements { vram_bytes: 1_800 * MB, ram_bytes: 4_500 * MB, measured: true },
    },
    CatalogEntry {
        id: "asr-large-v3",
        kind: ModelKind::Asr,
        name: "Whisper Large-v3",
        description: "辨識品質最好，真實中文會議用字與標點明顯較佳；速度約為 Turbo 的 2.5 倍時間。",
        provider: Provider::Huggingface,
        source: "Systran/faster-whisper-large-v3",
        license: "MIT",
        gated: false,
        files: WHISPER_CT2_FILES,
        language: None,
        // 4.7: +2.3–2.6 GB; 4.15 C: whole-card peak 4.8 GB with ~1.5 GB used by other programs.
        requirements: Requirements { vram_bytes: 3_300 * MB, ram_bytes: 4_500 * MB, measured: true },
    },
    CatalogEntry {
        id: "asr-small",
        kind: ModelKind::Asr,
        name: "Whisper Small",
        description: "體積小、速度最快，適合效能較低的電腦；辨識品質明顯低於 Large 系列。",
        provider: Provider::Huggingface,
        source: "Systran/faster-whisper-small",
        license: "MIT",
        gated: false,
        files: &["config.json", "model.bin", "tokenizer.json", "vocabulary.txt"],
        language: None,
        requirements: Requirements { vram_bytes: 800 * MB, ram_bytes: 2 * GB, measured: false },
    },
    CatalogEntry {
        id: "diarization-community-1",
        kind: ModelKind::Diarization,
        name: "pyannote Community-1",
        description: "講者分離：判斷每段話是誰說的。需要 Hugging Face Token，並在模型頁面接受使用條款。",
        provider: Provider::Huggingface,
        source: "pyannote/speaker-diarization-community-1",
        license: "CC-BY-4.0",
        gated: true,
        files: &[
            "config.yaml",
            "embedding/pytorch_model.bin",
            "plda/plda.npz",
            "plda/xvec_transform.npz",
            "segmentation/pytorch_model.bin",
        ],
        language: None,
        // Results 11 and 20: +1.9–2.2 GB VRAM, 1.6–2.2 GB RAM.
        requirements: Requirements { vram_bytes: 2_200 * MB, ram_bytes: 2_200 * MB, measured: true },
    },
    CatalogEntry {
        id: "align-zh",
        kind: ModelKind::Alignment,
        name: "wav2vec2 中文對齊",
        description: "把逐字稿對齊到每個字的時間點，用於點字跳播與精確的講者切分。",
        provider: Provider::Huggingface,
        source: "jonatasgrosman/wav2vec2-large-xlsr-53-chinese-zh-cn",
        license: "Apache-2.0",
        gated: false,
        files: &["config.json", "preprocessor_config.json", "pytorch_model.bin", "special_tokens_map.json", "vocab.json"],
        language: Some("zh"),
        // 4.7: +0.8–1.7 GB.
        requirements: Requirements { vram_bytes: 1_700 * MB, ram_bytes: 1_500 * MB, measured: true },
    },
    CatalogEntry {
        id: "align-en",
        kind: ModelKind::Alignment,
        name: "wav2vec2 英文對齊",
        description: "英文逐字稿的字詞時間對齊。",
        provider: Provider::Huggingface,
        source: "facebook/wav2vec2-base-960h",
        license: "Apache-2.0",
        gated: false,
        files: &[
            "config.json",
            "feature_extractor_config.json",
            "model.safetensors",
            "preprocessor_config.json",
            "special_tokens_map.json",
            "tokenizer_config.json",
            "vocab.json",
        ],
        language: Some("en"),
        requirements: Requirements { vram_bytes: 500 * MB, ram_bytes: 800 * MB, measured: false },
    },
    CatalogEntry {
        id: "vad-silero",
        kind: ModelKind::Vad,
        name: "Silero VAD",
        description: "偵測哪些時段有人說話，避免在靜音與雜音上產生錯誤文字。已內建於 AI 引擎。",
        provider: Provider::Bundled,
        source: "silero-vad",
        license: "MIT",
        gated: false,
        files: &[],
        language: None,
        requirements: Requirements { vram_bytes: 0, ram_bytes: 100 * MB, measured: false },
    },
    CatalogEntry {
        id: "summary-qwen3-4b",
        kind: ModelKind::Summary,
        name: "Qwen3 4B",
        description: "摘要模型，約 2.4 GB。顯示記憶體 6 GB 左右的電腦建議使用。",
        provider: Provider::Ollama,
        source: "qwen3:4b",
        license: "Apache-2.0",
        gated: false,
        files: &[],
        language: None,
        // 4.12: whole-card peak 5.4–5.7 GB on a 6 GB card with ~1.5 GB in use elsewhere.
        requirements: Requirements { vram_bytes: 4 * GB, ram_bytes: 4 * GB, measured: true },
    },
    CatalogEntry {
        id: "summary-qwen3-8b",
        kind: ModelKind::Summary,
        name: "Qwen3 8B",
        description: "摘要品質較好，約 5 GB。需要約 6.5 GB 以上可用顯示記憶體才能全部放進 GPU，否則速度會大幅下降。",
        provider: Provider::Ollama,
        source: "qwen3:8b",
        license: "Apache-2.0",
        gated: false,
        files: &[],
        language: None,
        // 4.12: did not fit in ~4.5 GB free VRAM; partial CPU offload ran at 1/4 the speed of 4B.
        requirements: Requirements { vram_bytes: 6_500 * MB, ram_bytes: 6 * GB, measured: false },
    },
];

pub fn find(id: &str) -> Option<&'static CatalogEntry> {
    CATALOG.iter().find(|e| e.id == id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_unique_and_files_safe() {
        let mut ids: Vec<_> = CATALOG.iter().map(|e| e.id).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), CATALOG.len());
        for e in CATALOG {
            assert!(e.id.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-'), "{}", e.id);
            for f in e.files {
                assert!(!f.contains("..") && !f.starts_with('/') && !f.contains('\\'), "{f}");
            }
            assert_eq!(e.provider == Provider::Huggingface, !e.files.is_empty(), "{}", e.id);
        }
    }
}
