//! The transcription job (GPU lane): original audio → transcript version.
//!
//! | stage        | where   | output (in `meetings/<id>/work/`)              |
//! |--------------|---------|-----------------------------------------------|
//! | `prepare`    | FFmpeg  | `asr_input.wav` (16 kHz mono, loudnorm)        |
//! | `transcribe` | engine  | `asr.json` (+ `asr.checkpoint.json` while running) |
//! | `align`      | engine  | `aligned.json` (skipped without a model)       |
//! | `diarize`    | engine  | `diarization.json` (skipped without a model)   |
//! | `assemble`   | engine  | `transcript.json`                              |
//! | `save`       | SQLite  | new transcript version, speakers, segments     |
//!
//! Finished stages are recorded in the job checkpoint, so a retry continues
//! with the first unfinished one; `transcribe` also resumes inside itself,
//! chunk by chunk. Problems that leave a usable transcript (no alignment
//! model, no diarization model, a suspicious file length) become warnings
//! stored with the version instead of failing the job.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use super::store::{self, TranscriptFile};
use super::{SpeakerHint, TranscribeOptions};
use crate::cloud_asr::{self, Poll, Recognition};
use crate::db::{Db, settings};
use crate::engine::{EngineManager, EngineState, ProbeReport};
use crate::error::{AppError, AppResult};
use crate::ffmpeg;
use crate::jobs::{self, JobContext, JobHandler, JobKind, JobQueue, JobView};
use crate::models::ModelManager;
use crate::paths::AppPaths;
use crate::summaries::{SummaryOptions, SummaryRequest};
use crate::vocabulary::Dictionary;

/// Share of the whole job each stage takes, from Phase 0 timings on a GPU
/// (AISHELL-4, 33.5 min: ASR 196 s, diarization ~90 s, alignment ~80 s).
const STAGES: &[(&str, f64)] = &[
    ("prepare", 0.04),
    ("transcribe", 0.56),
    ("align", 0.12),
    ("diarize", 0.22),
    ("assemble", 0.03),
    ("save", 0.03),
];
/// Bumped when the stage outputs change shape.
const PIPELINE_VERSION: u32 = 1;
const DURATION_MISMATCH: f64 = 0.02;

fn span(stage: &str) -> (f64, f64) {
    let mut offset = 0.0;
    for (name, weight) in STAGES {
        if *name == stage {
            return (offset, *weight);
        }
        offset += weight;
    }
    (offset, 0.0)
}

/// The same for cloud transcription, where waiting on the provider is most
/// of the time.
const CLOUD_STAGES: &[(&str, f64)] = &[
    ("prepare", 0.04),
    ("cloud_upload", 0.12),
    ("cloud_wait", 0.76),
    ("assemble", 0.04),
    ("save", 0.04),
];

fn cloud_span(stage: &str) -> (f64, f64) {
    let mut offset = 0.0;
    for (name, weight) in CLOUD_STAGES {
        if *name == stage {
            return (offset, *weight);
        }
        offset += weight;
    }
    (offset, 0.0)
}

/// `asrModel` of a cloud transcript: `provider:model`.
pub(super) fn cloud_model_id(r: &Recognition) -> String {
    format!("{}:{}", r.provider.as_str(), r.model.as_deref().unwrap_or("default"))
}

/// Where an engine sub-step sits inside its stage: (start, width), 0..1.
fn sub_span(stage: &str, step: &str) -> Option<(f64, f64)> {
    Some(match (stage, step) {
        ("transcribe", "vad") => (0.0, 0.12),
        ("transcribe", "transcribe") => (0.12, 0.88),
        ("align", "align") => (0.05, 0.95),
        ("diarize", "segmentation") => (0.0, 0.35),
        ("diarize", "embeddings") => (0.35, 0.6),
        ("diarize", "speaker_counting" | "discrete_diarization") => (0.95, 0.05),
        _ => return None,
    })
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Device {
    pub kind: String,
    pub index: u32,
    pub compute_type: String,
}

impl Device {
    fn cpu() -> Self {
        Device { kind: "cpu".into(), index: 0, compute_type: "int8".into() }
    }

    fn cuda(index: u32) -> Self {
        // Phase 0: int8_float16 keeps Large-v3 inside a 6 GB card.
        Device { kind: "cuda".into(), index, compute_type: "int8_float16".into() }
    }
}

/// Pick the device from the compatibility probe. Same rule as the UI
/// (src/lib/engine.ts): a GPU counts only if its verified matmul passed and
/// CTranslate2 can see it; the one with the most free memory wins.
pub fn pick_device(strategy: &str, probe: Option<&ProbeReport>) -> AppResult<Device> {
    if strategy == "cpu" {
        return Ok(Device::cpu());
    }
    let best = probe.and_then(|p| {
        let ct2 = p.ctranslate2.cuda_device_count.unwrap_or(0);
        p.cuda_devices
            .iter()
            .filter(|d| d.matmul.ok && d.index < ct2)
            .max_by_key(|d| d.free_memory.unwrap_or(d.total_memory))
            .map(|d| d.index)
    });
    match (strategy, best) {
        (_, Some(i)) => Ok(Device::cuda(i)),
        ("gpu", None) => Err(AppError::coded(
            "COMPUTE_UNAVAILABLE",
            "設定為使用 GPU，但相容性測試沒有找到可用的顯示卡。請到「模型管理」重新測試，或在設定改用自動或 CPU",
        )),
        _ if probe.is_none_or(|p| p.cpu.matmul.ok) => Ok(Device::cpu()),
        _ => Err(AppError::coded("COMPUTE_UNAVAILABLE", "相容性測試顯示這台電腦無法執行 AI 運算，請查看記錄檔")),
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Warning {
    pub code: String,
    pub message: String,
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Checkpoint {
    #[serde(default)]
    pub(super) done: Vec<String>,
    #[serde(default)]
    pub(super) warnings: Vec<Warning>,
    /// What each engine stage reported (counts, timings, memory).
    #[serde(default)]
    pub(super) stages: Map<String, Value>,
    #[serde(default)]
    pub(super) duration_ms: Option<u64>,
    /// The ASR model `transcribe` ran with.
    #[serde(default)]
    pub(super) asr_model: Option<String>,
    /// "local" or "cloud", fixed when the job first runs so a retry does not
    /// switch halfway (absent in checkpoints from before cloud transcription).
    #[serde(default)]
    pub(super) engine: Option<String>,
    /// The provider job of a cloud transcription, so a retry or restart
    /// continues it instead of uploading (and paying) again.
    #[serde(default)]
    pub(super) cloud: Option<CloudState>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct CloudState {
    pub(super) provider: cloud_asr::ProviderId,
    #[serde(default)]
    pub(super) upload: Option<String>,
    #[serde(default)]
    pub(super) job_id: Option<String>,
}

impl Checkpoint {
    fn is_done(&self, stage: &str) -> bool {
        self.done.iter().any(|s| s == stage)
    }

    fn warn(&mut self, code: &str, message: impl Into<String>) {
        if !self.warnings.iter().any(|w| w.code == code) {
            self.warnings.push(Warning { code: code.into(), message: message.into() });
        }
    }
}

pub(super) struct Files {
    pub(super) input: PathBuf,
    asr: PathBuf,
    asr_checkpoint: PathBuf,
    aligned: PathBuf,
    diarization: PathBuf,
    transcript: PathBuf,
    /// Cloud: the compressed upload, and the provider's result in our terms.
    cloud_audio: PathBuf,
    cloud: PathBuf,
}

impl Files {
    pub(super) fn new(work: &Path) -> Self {
        Files {
            input: work.join("asr_input.wav"),
            asr: work.join("asr.json"),
            asr_checkpoint: work.join("asr.checkpoint.json"),
            aligned: work.join("aligned.json"),
            diarization: work.join("diarization.json"),
            transcript: work.join("transcript.json"),
            cloud_audio: work.join("cloud_input.ogg"),
            cloud: work.join("cloud.json"),
        }
    }
}

pub struct Pipeline {
    pub db: Arc<Db>,
    pub paths: AppPaths,
    pub engine: Arc<EngineManager>,
    pub models: Arc<ModelManager>,
    pub resource_dir: Option<PathBuf>,
    /// Opens cloud providers; `None` uses the stored keys (tests pass a fake).
    pub cloud: Option<Arc<CloudFactory>>,
}

pub type CloudFactory = dyn Fn(cloud_asr::ProviderId) -> AppResult<Box<dyn cloud_asr::Provider>> + Send + Sync;

/// Runs transcription jobs on the job queue.
pub struct TranscribeJob(pub Arc<Pipeline>);

impl JobHandler for TranscribeJob {
    fn run(&self, ctx: &JobContext) -> AppResult<()> {
        let meeting_id = ctx.meeting_id.as_deref().ok_or_else(|| AppError::InvalidInput("作業缺少會議".into()))?;
        let opts: TranscribeOptions = serde_json::from_value(ctx.params.clone())
            .map_err(|_| AppError::InvalidInput("辨識設定格式不正確".into()))?;
        opts.validate(None)?;
        let mut cp: Checkpoint =
            ctx.checkpoint.clone().and_then(|v| serde_json::from_value(v).ok()).unwrap_or_default();
        // The transcript and successor were already committed before the worker stopped.
        if cp.is_done("save") {
            return Ok(());
        }
        if opts.rediarize && cp.done.is_empty() {
            cp = self.0.db.with(|c| rediarize_checkpoint(c, meeting_id))?;
        }
        self.0.db.with(|c| store::set_status(c, meeting_id, "processing"))?;
        self.0.run(ctx, meeting_id, &opts, &mut cp)
    }

    fn finished(&self, ctx: &JobContext, result: &AppResult<()>) {
        let (Some(meeting_id), Err(e)) = (ctx.meeting_id.as_deref(), result) else { return };
        let failed = e.code() != "CANCELLED";
        let _ = self.0.db.with(|c| store::settle_status(c, meeting_id, failed));
    }

    fn dropped(&self, _model_id: Option<&str>, meeting_id: Option<&str>) {
        if let Some(meeting_id) = meeting_id {
            let _ = self.0.db.with(|c| store::settle_status(c, meeting_id, false));
        }
    }
}

impl Pipeline {
    fn run(&self, ctx: &JobContext, meeting_id: &str, opts: &TranscribeOptions, cp: &mut Checkpoint) -> AppResult<()> {
        let work = super::work_dir(&self.paths, meeting_id);
        std::fs::create_dir_all(&work)?;
        let f = Files::new(&work);
        let save = |cp: &Checkpoint| ctx.save_checkpoint(&serde_json::to_value(cp).unwrap_or(Value::Null));

        // Everything downstream is derived from the input file.
        if opts.rediarize && !(f.input.is_file() && f.asr.is_file()) {
            return Err(rediarize_files_missing());
        }
        if !f.input.is_file() {
            cp.done.clear();
        }
        if !cp.is_done("prepare") {
            self.prepare(ctx, meeting_id, opts, &f, cp)?;
            cp.done.push("prepare".into());
            save(cp)?;
        }
        // Re-running diarization reuses local results, so it stays local.
        let cloud = match cp.engine.as_deref() {
            Some(engine) => engine == "cloud",
            None => {
                let cloud = !opts.rediarize
                    && match opts.engine.as_deref() {
                        Some(engine) => engine == "cloud",
                        None => self.db.with(|c| cloud_asr::cloud_selected(c))?,
                    };
                cp.engine = Some(if cloud { "cloud" } else { "local" }.into());
                save(cp)?;
                cloud
            }
        };
        if cloud {
            return self.run_cloud(ctx, meeting_id, opts, &f, cp);
        }

        let duration_ms = cp.duration_ms.unwrap_or(0);
        // Generous: hangs, not slow machines, are what this guards against
        // (CPU-only ASR runs at ~0.3 x real time, PHASE0 4.14).
        let timeout = Duration::from_secs(1800 + duration_ms / 1000 * 3);

        self.ensure_engine(ctx)?;
        let device = self.choose_device(opts.device.as_deref(), &|| ctx.progress("probe", Some(span("transcribe").0)))?;
        let dev = json!({ "device": device.kind, "deviceIndex": device.index });

        if !(cp.is_done("transcribe") && f.asr.is_file()) {
            let (asr_id, asr_dir) = self.pick_asr(opts, &device)?;
            cp.asr_model = Some(asr_id.to_string());
            let (prompt, _) = self.db.with(|c| Dictionary::load(c))?.prompt();
            let result = self.engine_stage(
                ctx,
                "transcribe",
                json!({
                    "audio": f.input, "out": f.asr, "checkpoint": f.asr_checkpoint,
                    "model": asr_dir, "computeType": device.compute_type,
                    "language": opts.language, "prompt": prompt,
                    "device": dev["device"], "deviceIndex": dev["deviceIndex"],
                }),
                timeout,
            )?;
            if result.get("segments").and_then(Value::as_u64) == Some(0) {
                cp.warn("NO_SPEECH", "沒有偵測到可辨識的語音");
            }
            cp.stages.insert("transcribe".into(), result);
            cp.done.retain(|s| !matches!(s.as_str(), "align" | "assemble" | "save"));
            cp.done.push("transcribe".into());
            save(cp)?;
        }
        // Checkpoints from before the model was recorded fall back to the pick.
        let asr_id = match cp.asr_model.clone() {
            Some(id) => id,
            None => self.pick_asr(opts, &device)?.0.to_string(),
        };
        let detected = cp.stages.get("transcribe").and_then(|t| t.get("language")).and_then(Value::as_str).map(str::to_string);

        if !cp.is_done("align") {
            self.align(ctx, opts, detected.as_deref(), &f, &dev, timeout, cp)?;
            cp.done.retain(|s| !matches!(s.as_str(), "assemble" | "save"));
            cp.done.push("align".into());
            save(cp)?;
        }

        if !cp.is_done("diarize") {
            self.diarize(ctx, opts, &f, &dev, timeout, cp)?;
            cp.done.retain(|s| !matches!(s.as_str(), "assemble" | "save"));
            cp.done.push("diarize".into());
            save(cp)?;
        }

        if !(cp.is_done("assemble") && f.transcript.is_file()) {
            let dictionary = self.db.with(|c| Dictionary::load(c))?.rules;
            let asr_in = if f.aligned.is_file() && cp.stages.get("align").is_some_and(|a| a.get("skipped").is_none()) {
                &f.aligned
            } else {
                &f.asr
            };
            let diar = (f.diarization.is_file() && cp.stages.get("diarize").is_some_and(|d| d.get("skipped").is_none()))
                .then_some(&f.diarization);
            let result = self.engine_stage(
                ctx,
                "assemble",
                json!({ "audio": f.input, "asr": asr_in, "diarization": diar, "out": f.transcript, "dictionary": dictionary }),
                Duration::from_secs(600),
            )?;
            if result.get("missedRegions").and_then(Value::as_u64).unwrap_or(0) > 0 {
                cp.warn("POSSIBLE_MISSED", "部分有聲音的區段沒有辨識出文字，已在逐字稿中標示為「可能漏辨識」");
            }
            cp.stages.insert("assemble".into(), result);
            cp.done.retain(|s| s != "save");
            cp.done.push("assemble".into());
            save(cp)?;
        }

        ctx.check_cancelled()?;
        let (offset, _) = span("save");
        self.commit(ctx, meeting_id, opts, &f, cp, detected, asr_id, json!({ "device": device }), offset)
    }

    /// The last stage of both engines: `transcript.json` becomes a new
    /// version. `extra` adds engine-specific fields to the stored settings.
    #[allow(clippy::too_many_arguments)]
    fn commit(
        &self,
        ctx: &JobContext,
        meeting_id: &str,
        opts: &TranscribeOptions,
        f: &Files,
        cp: &mut Checkpoint,
        detected: Option<String>,
        asr_id: String,
        extra: Value,
        progress: f64,
    ) -> AppResult<()> {
        ctx.progress("save", Some(progress));
        let transcript: TranscriptFile = serde_json::from_slice(&std::fs::read(&f.transcript)?).map_err(|e| {
            tracing::error!(line = e.line(), column = e.column(), category = ?e.classify(), "transcript.json has an unexpected shape");
            AppError::Internal("逐字稿資料格式不正確，請重新執行辨識".into())
        })?;
        let mut settings = json!({
            "pipeline": PIPELINE_VERSION,
            "language": { "requested": opts.language, "detected": detected },
            "asrModel": asr_id,
            "speakers": opts.speakers,
            "channel": opts.channel,
            "durationMs": cp.duration_ms,
            "mode": if opts.rediarize { "rediarize" } else { "full" },
            "warnings": cp.warnings,
            "stages": cp.stages,
        });
        if let (Some(s), Value::Object(extra)) = (settings.as_object_mut(), extra) {
            s.extend(extra);
        }
        // The version links to a catalog model; a cloud model is only named
        // in the settings.
        cp.asr_model = crate::models::catalog::find(&asr_id).map(|e| e.id.to_string());
        let auto_summary = if opts.rediarize { None } else { opts.auto_summary.as_ref() };
        let (version, summary) = self.db.with(|c| {
            ctx.check_cancelled()?;
            commit_transcript(c, &ctx.id, meeting_id, &transcript, &settings, cp, auto_summary)
        })?;
        if let Some(job) = summary.as_ref() {
            ctx.announce_queued(job);
        }
        tracing::info!(
            meeting = %meeting_id, version = %version, segments = transcript.segments.len(),
            speakers = transcript.speakers.len(), warnings = cp.warnings.len(), "transcript saved"
        );
        Ok(())
    }

    /// Cloud transcription after `prepare`: compress → upload → submit →
    /// poll → assemble in Rust → save. No engine and no models are needed.
    fn run_cloud(&self, ctx: &JobContext, meeting_id: &str, opts: &TranscribeOptions, f: &Files, cp: &mut Checkpoint) -> AppResult<()> {
        let save = |cp: &Checkpoint| ctx.save_checkpoint(&serde_json::to_value(cp).unwrap_or(Value::Null));
        let duration_ms = cp.duration_ms.unwrap_or(0);
        let provider_id = match &cp.cloud {
            Some(state) => state.provider,
            None => self.db.with(|c| cloud_asr::selected_provider(c))?,
        };
        let name = provider_id.name();

        if !(cp.is_done("transcribe") && f.cloud.is_file()) {
            // Uploads are the slowest request: allow ~20 KB/s plus a margin.
            let provider = match &self.cloud {
                Some(open) => open(provider_id)?,
                None => {
                    let compat = self.db.with(|c| cloud_asr::compat_config(c))?;
                    cloud_asr::open(provider_id, Duration::from_secs(300 + duration_ms / 1000 / 5), compat.as_ref())?
                }
            };
            let started = Instant::now();
            let recognition = if provider.synchronous() {
                // One request carries the audio and brings the transcript back;
                // an interrupted job simply sends it again.
                cp.cloud = Some(CloudState { provider: provider_id, upload: None, job_id: None });
                save(cp)?;
                let (offset, weight) = cloud_span("cloud_upload");
                ctx.progress("cloud_compress", Some(offset));
                let dir = ffmpeg::require(self.resource_dir.as_deref())?;
                let mut progress = |p: f64| ctx.progress("cloud_compress", Some(offset + weight * 0.3 * p));
                ffmpeg::encode_for_upload(&dir, &f.input, &f.cloud_audio, cp.duration_ms, ctx.cancel_flag(), &mut progress)?;
                ctx.progress("cloud_wait", Some(cloud_span("cloud_wait").0));
                let keyterms = self.db.with(|c| Dictionary::load(c))?.prompt_terms;
                let request = cloud_asr::Request { language: opts.language.clone(), speakers: opts.speakers, keyterms };
                let result = cloud_asr::transcribe_file(provider.as_ref(), &dir, &f.cloud_audio, duration_ms, &request, ctx.cancel_flag());
                let _ = std::fs::remove_file(&f.cloud_audio);
                if result.is_err() {
                    cp.cloud = None;
                    let _ = save(cp);
                }
                result?
            } else {
                let state = cp.cloud.get_or_insert(CloudState { provider: provider_id, upload: None, job_id: None }).clone();
                let job_id = match state.job_id {
                    Some(id) => id,
                    None => {
                        let upload = match state.upload {
                            Some(upload) => upload,
                            None => {
                                let (offset, weight) = cloud_span("cloud_upload");
                                ctx.progress("cloud_compress", Some(offset));
                                let dir = ffmpeg::require(self.resource_dir.as_deref())?;
                                let mut progress = |p: f64| ctx.progress("cloud_compress", Some(offset + weight * 0.3 * p));
                                ffmpeg::encode_for_upload(&dir, &f.input, &f.cloud_audio, cp.duration_ms, ctx.cancel_flag(), &mut progress)?;
                                ctx.progress("cloud_upload", Some(offset + weight * 0.3));
                                let bytes = std::fs::metadata(&f.cloud_audio)?.len();
                                let upload = provider.upload(&f.cloud_audio, ctx.cancel_flag())?;
                                tracing::info!(provider = provider_id.as_str(), bytes, "cloud transcription upload done");
                                let _ = std::fs::remove_file(&f.cloud_audio);
                                if let Some(s) = cp.cloud.as_mut() {
                                    s.upload = Some(upload.clone());
                                }
                                save(cp)?;
                                upload
                            }
                        };
                        let keyterms = self.db.with(|c| Dictionary::load(c))?.prompt_terms;
                        let request = cloud_asr::Request { language: opts.language.clone(), speakers: opts.speakers, keyterms };
                        let id = match provider.submit(&upload, &request, ctx.cancel_flag()) {
                            Ok(id) => id,
                            Err(e) => {
                                // An upload the provider no longer accepts (expired,
                                // another project's key) is uploaded again next time.
                                if e.code() == "CLOUD_ASR_REJECTED" {
                                    cp.cloud = None;
                                    save(cp)?;
                                }
                                return Err(e);
                            }
                        };
                        if let Some(s) = cp.cloud.as_mut() {
                            s.job_id = Some(id.clone());
                        }
                        save(cp)?;
                        id
                    }
                };

                let (offset, weight) = cloud_span("cloud_wait");
                ctx.progress("cloud_wait", Some(offset));
                let started_wait = Instant::now();
                // Providers take a fraction of real time; the bar creeps toward
                // 95 % of that estimate and the deadline only catches a stuck job.
                let expected = Duration::from_secs((duration_ms / 1000 / 5).max(30));
                let deadline = started_wait + Duration::from_secs(1800 + duration_ms / 1000 * 3);
                let recognition = loop {
                    let polled = provider.poll(&job_id, ctx.cancel_flag());
                    match polled {
                        Ok(Poll::Pending) => {}
                        Ok(Poll::Done(r)) => break r,
                        Ok(Poll::Failed(message)) => {
                            tracing::warn!(provider = provider_id.as_str(), message_len = message.len(), "cloud transcription failed");
                            cp.cloud = None;
                            save(cp)?;
                            return Err(AppError::coded("CLOUD_ASR_FAILED", format!("{name} 無法辨識這個音檔，請確認檔案有人聲，或稍後再試")));
                        }
                        Err(e) if e.code() == "CANCELLED" => {
                            let _ = provider.delete(&job_id);
                            cp.cloud = None;
                            let _ = save(cp);
                            return Err(e);
                        }
                        Err(e) => return Err(e),
                    }
                    if Instant::now() > deadline {
                        return Err(AppError::coded("CLOUD_ASR_TIMEOUT", format!("{name} 處理時間過長，請稍後按「重試」繼續等待結果")));
                    }
                    let frac = (started_wait.elapsed().as_secs_f64() / expected.as_secs_f64()).min(0.95);
                    ctx.progress("cloud_wait", Some(offset + weight * frac));
                    let interval = if started_wait.elapsed() < Duration::from_secs(60) { 3 } else { 10 };
                    if let Err(e) = cloud_asr::wait(Duration::from_secs(interval), ctx.cancel_flag()) {
                        let _ = provider.delete(&job_id);
                        cp.cloud = None;
                        let _ = save(cp);
                        return Err(e);
                    }
                };
                // The result is ours now; nothing needs to stay with the provider.
                if let Err(e) = provider.delete(&job_id) {
                    tracing::warn!(provider = provider_id.as_str(), code = e.code(), "could not delete the cloud transcript");
                }
                recognition
            };
            std::fs::write(&f.cloud, serde_json::to_vec(&recognition).map_err(|e| AppError::Internal(e.to_string()))?)?;
            if recognition.words.is_empty() {
                cp.warn("NO_SPEECH", "沒有偵測到可辨識的語音");
            }
            cp.asr_model = Some(cloud_model_id(&recognition));
            cp.stages.insert(
                "transcribe".into(),
                json!({
                    "provider": provider_id.as_str(), "model": recognition.model, "language": recognition.language,
                    "words": recognition.words.len(), "waitMs": started.elapsed().as_millis() as u64,
                }),
            );
            cp.done.retain(|s| !matches!(s.as_str(), "assemble" | "save"));
            cp.done.push("transcribe".into());
            save(cp)?;
        }

        let recognition: Recognition = serde_json::from_slice(&std::fs::read(&f.cloud)?)
            .map_err(|_| AppError::Internal("雲端辨識結果格式不正確，請重新執行辨識".into()))?;
        if !(cp.is_done("assemble") && f.transcript.is_file()) {
            ctx.check_cancelled()?;
            ctx.progress("assemble", Some(cloud_span("assemble").0));
            let rules = self.db.with(|c| Dictionary::load(c))?.rules;
            let (transcript, stats) = cloud_asr::assemble::assemble(&recognition, &crate::textnorm::Dictionary::from_rules(&rules));
            std::fs::write(&f.transcript, serde_json::to_vec(&transcript).map_err(|e| AppError::Internal(e.to_string()))?)?;
            cp.stages.insert("assemble".into(), stats);
            cp.done.retain(|s| s != "save");
            cp.done.push("assemble".into());
            save(cp)?;
        }

        ctx.check_cancelled()?;
        let detected = cloud_asr::our_language(recognition.language.as_deref());
        let asr_id = cloud_model_id(&recognition);
        // What the job cost by the built-in table; the provider's bill decides.
        let keyterms = !self.db.with(|c| Dictionary::load(c))?.prompt_terms.is_empty();
        let audio_ms = recognition.audio_ms.or(cp.duration_ms).unwrap_or(0);
        let price = self.db.with(|c| cloud_asr::pricing::price_for(c, provider_id))?;
        let estimated_usd = cloud_asr::pricing::estimate(&price, audio_ms, keyterms, &opts.language)
            .map(|usd| (usd * 10_000.0).round() / 10_000.0);
        let estimated_cost = estimated_usd.map(|usd| json!({ "usd": usd, "asOf": price.as_of }));
        let extra = json!({
            "engine": "cloud", "provider": provider_id.as_str(), "device": Value::Null,
            "cloud": { "estimatedUsd": estimated_usd },
            "estimatedCost": estimated_cost,
        });
        self.commit(ctx, meeting_id, opts, f, cp, detected, asr_id, extra, cloud_span("save").0)
    }

    fn prepare(
        &self,
        ctx: &JobContext,
        meeting_id: &str,
        opts: &TranscribeOptions,
        f: &Files,
        cp: &mut Checkpoint,
    ) -> AppResult<()> {
        let (offset, weight) = span("prepare");
        ctx.progress("prepare", Some(offset));
        let dir = ffmpeg::require(self.resource_dir.as_deref())?;
        // A merged import is recognised from its parts; a meeting kept as
        // tracks has no single source file at all.
        let parts = self.db.with(|c| super::import_parts::asr_parts(&self.paths, c, meeting_id))?;
        let source = if parts.is_empty() {
            let (src, header_ms) = self.db.with(|c| super::original_audio(&self.paths, c, meeting_id))?;
            if !src.is_file() {
                return Err(AppError::coded("AUDIO_MISSING", "找不到這場會議的原始音訊檔，可能已被移動或刪除"));
            }
            Some((src, header_ms))
        } else {
            if let Some(index) = parts.iter().position(|p| !p.path.is_file()) {
                return Err(AppError::coded("AUDIO_MISSING", format!("找不到第 {} 段音檔，可能已被移動或刪除", index + 1)));
            }
            None
        };
        let header_ms = match &source {
            Some((_, header_ms)) => *header_ms,
            None => parts.iter().map(|p| p.header_ms).sum::<Option<u64>>(),
        };
        let started = Instant::now();
        let mut progress = |p| ctx.progress("prepare", Some(offset + weight * p));
        let timings = match &source {
            Some((src, header_ms)) => {
                ffmpeg::decode_for_asr(&dir, src, &f.input, opts.channel, *header_ms, ctx.cancel_flag(), &mut progress)?;
                Vec::new()
            }
            None => super::import_parts::prepare_asr(ctx, &dir, &parts, opts.channel, &f.input, &mut progress)?,
        };
        let decoded = ffmpeg::wav_duration_ms(&f.input, ffmpeg::ASR_SAMPLE_RATE)?;
        if decoded == 0 {
            return Err(AppError::coded("AUDIO_EMPTY", "這個檔案解碼後沒有任何音訊"));
        }
        // The container's claim can be far off for truncated files (PHASE0 4.9).
        if let Some(h) = header_ms.filter(|h| *h > 0) {
            if (decoded as f64 - h as f64).abs() / h as f64 > DURATION_MISMATCH {
                cp.warn(
                    "DURATION_MISMATCH",
                    format!(
                        "檔案標示的長度（{}）與實際解碼的長度（{}）不同，檔案可能不完整",
                        clock(h),
                        clock(decoded)
                    ),
                );
            }
        }
        cp.duration_ms = Some(decoded);
        cp.stages.insert("prepare".into(), json!({ "ms": started.elapsed().as_millis() as u64, "decodedMs": decoded }));
        let input_size = std::fs::metadata(&f.input)?.len();
        let stored = format!("meetings/{meeting_id}/work/asr_input.wav");
        self.db.with(|c| {
            let tx = c.transaction()?;
            tx.execute(
                "UPDATE meetings SET duration_ms = ?2, updated_at = strftime('%Y-%m-%dT%H:%M:%fZ','now') WHERE id = ?1",
                rusqlite::params![meeting_id, decoded as i64],
            )?;
            tx.execute(
                &format!("UPDATE audio_files SET duration_ms = ?2 WHERE meeting_id = ?1 AND {}", super::SOURCE_AUDIO),
                rusqlite::params![meeting_id, decoded as i64],
            )?;
            for (part, (start_ms, duration_ms)) in parts.iter().zip(timings) {
                tx.execute(
                    "UPDATE audio_files SET offset_ms = ?2, duration_ms = ?3 WHERE id = ?1",
                    rusqlite::params![part.id, start_ms as i64, duration_ms as i64],
                )?;
            }
            tx.execute("DELETE FROM audio_files WHERE meeting_id = ?1 AND kind = 'asr_input'", [meeting_id])?;
            tx.execute(
                "INSERT INTO audio_files (id, meeting_id, kind, path, container, codec, sample_rate, channels, duration_ms, size_bytes)
                 VALUES (?1, ?2, 'asr_input', ?3, 'wav', 'pcm_s16le', ?4, 1, ?5, ?6)",
                rusqlite::params![
                    crate::db::new_id(),
                    meeting_id,
                    stored,
                    ffmpeg::ASR_SAMPLE_RATE,
                    decoded as i64,
                    input_size as i64
                ],
            )?;
            tx.commit()?;
            Ok(())
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn align(
        &self,
        ctx: &JobContext,
        opts: &TranscribeOptions,
        detected: Option<&str>,
        f: &Files,
        dev: &Value,
        timeout: Duration,
        cp: &mut Checkpoint,
    ) -> AppResult<()> {
        let language = if opts.language == "auto" { detected } else { Some(opts.language.as_str()) };
        if matches!(language, Some(l) if !matches!(l, "zh" | "en" | "zh-en")) {
            cp.warn("ALIGNMENT_UNAVAILABLE", "這個語言沒有對齊模型，字詞時間點以語音辨識模型為準");
            cp.stages.insert("align".into(), json!({ "skipped": "language" }));
            return Ok(());
        }
        let mut models = Map::new();
        for (lang, id) in [("zh", "align-zh"), ("en", "align-en")] {
            if let Ok(dir) = self.models.ready_dir(id) {
                models.insert(lang.into(), json!(dir));
            }
        }
        if models.is_empty() {
            cp.warn("ALIGNMENT_SKIPPED", "尚未下載對齊模型，字詞時間點以語音辨識模型為準（較不精確）");
            cp.stages.insert("align".into(), json!({ "skipped": "no_model" }));
            return Ok(());
        }
        let params = json!({ "audio": f.input, "asr": f.asr, "out": f.aligned, "models": models,
                             "device": dev["device"], "deviceIndex": dev["deviceIndex"] });
        match self.engine_stage(ctx, "align", params, timeout) {
            Ok(result) => {
                cp.stages.insert("align".into(), result);
                Ok(())
            }
            Err(e) if matches!(e.code(), "CANCELLED" | "ENGINE_EXITED" | "ENGINE_NOT_RUNNING") => Err(e),
            // Alignment only sharpens timestamps; the transcript is fine without it.
            Err(e) => {
                tracing::warn!(code = e.code(), "alignment failed; keeping recognition timestamps");
                cp.warn("ALIGNMENT_FAILED", format!("字詞時間對齊失敗，改用語音辨識模型的時間點（{e}）"));
                let _ = std::fs::remove_file(&f.aligned);
                cp.stages.insert("align".into(), json!({ "skipped": "failed", "code": e.code() }));
                Ok(())
            }
        }
    }

    fn diarize(
        &self,
        ctx: &JobContext,
        opts: &TranscribeOptions,
        f: &Files,
        dev: &Value,
        timeout: Duration,
        cp: &mut Checkpoint,
    ) -> AppResult<()> {
        let Ok(model) = self.models.ready_dir("diarization-community-1") else {
            cp.warn("DIARIZATION_SKIPPED", "尚未下載講者分離模型，逐字稿以單一講者呈現");
            cp.stages.insert("diarize".into(), json!({ "skipped": "no_model" }));
            return Ok(());
        };
        let mut params = json!({ "audio": f.input, "out": f.diarization, "model": model,
                                 "device": dev["device"], "deviceIndex": dev["deviceIndex"] });
        match opts.speakers {
            SpeakerHint::Auto => {}
            SpeakerHint::Exact { count } => params["numSpeakers"] = json!(count),
            SpeakerHint::Range { min, max } => {
                params["minSpeakers"] = json!(min);
                params["maxSpeakers"] = json!(max);
            }
        }
        let result = self.engine_stage(ctx, "diarize", params, timeout)?;
        cp.stages.insert("diarize".into(), result);
        Ok(())
    }

    /// One engine request for `stage`, with its progress mapped onto the
    /// whole job's bar (never moving backwards).
    fn engine_stage(&self, ctx: &JobContext, stage: &str, params: Value, timeout: Duration) -> AppResult<Value> {
        ctx.check_cancelled()?;
        let (offset, weight) = span(stage);
        let mut overall = offset;
        ctx.progress(stage, Some(overall));
        self.engine.request_cancellable(stage, params, timeout, ctx.cancel_flag(), &mut |name, data| {
            if name != "progress" {
                return;
            }
            let step = data.get("stage").and_then(Value::as_str).unwrap_or(stage);
            if let Some((start, width)) = sub_span(stage, step) {
                let num = |k: &str| data.get(k).and_then(Value::as_f64);
                let frac = match (num("done"), num("total")) {
                    (Some(d), Some(t)) if t > 0.0 => (d / t).clamp(0.0, 1.0),
                    _ => 0.0,
                };
                overall = overall.max(offset + weight * (start + width * frac));
            }
            ctx.progress(step, Some(overall));
        })
    }

    /// Wait for the engine (it starts in the background with the app), or
    /// start it if it is down.
    fn ensure_engine(&self, ctx: &JobContext) -> AppResult<()> {
        let deadline = Instant::now() + Duration::from_secs(90);
        loop {
            ctx.check_cancelled()?;
            match self.engine.state() {
                EngineState::Ready { .. } => return Ok(()),
                EngineState::Starting if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(250)),
                EngineState::Starting => {
                    return Err(AppError::coded("ENGINE_NOT_RUNNING", "AI 引擎啟動逾時，請到「模型管理」重新啟動 AI 引擎"));
                }
                EngineState::NotInstalled { message } => return Err(AppError::coded("ENGINE_NOT_INSTALLED", message)),
                EngineState::Stopped | EngineState::Failed { .. } => {
                    ctx.progress("engine_start", Some(span("transcribe").0));
                    self.engine.start()?;
                }
            }
        }
    }

    /// `device` overrides the compute strategy setting; `on_probe` runs
    /// before a compatibility probe that has not been done yet.
    pub(super) fn choose_device(&self, device: Option<&str>, on_probe: &dyn Fn()) -> AppResult<Device> {
        let strategy = match device {
            Some("cuda") => "gpu".to_string(),
            Some(_) => "cpu".to_string(),
            None => self
                .db
                .with(|c| settings::get(c, "compute.strategy"))?
                .and_then(|v| v.as_str().map(str::to_string))
                .unwrap_or_else(|| "auto".into()),
        };
        if strategy == "cpu" {
            return Ok(Device::cpu());
        }
        let probe = match self.engine.last_probe() {
            Some(p) => p,
            None => {
                // No probe yet: measure instead of guessing (seconds).
                on_probe();
                self.engine.probe()?
            }
        };
        let device = pick_device(&strategy, Some(&probe))?;
        tracing::info!(device = %device.kind, index = device.index, strategy, "transcription device");
        Ok(device)
    }

    pub(super) fn pick_asr(&self, opts: &TranscribeOptions, device: &Device) -> AppResult<(&'static str, PathBuf)> {
        if let Some(id) = &opts.asr_model {
            let entry = crate::models::catalog::find(id).ok_or_else(|| AppError::NotFound("此語音辨識模型".into()))?;
            let dir = self
                .models
                .ready_dir(entry.id)
                .map_err(|_| AppError::coded("NO_ASR_MODEL", format!("{} 尚未下載，請到「模型管理」下載", entry.name)))?;
            return Ok((entry.id, dir));
        }
        let default: Option<String> = self.db.with(|c| {
            Ok(rusqlite::OptionalExtension::optional(c.query_row(
                "SELECT id FROM models WHERE kind = 'asr' AND is_default = 1",
                [],
                |r| r.get(0),
            ))?)
        })?;
        // Without a choice: Large-v3 reads real Chinese best on a GPU; on a
        // CPU it is ~2.5 x slower than Turbo (PHASE0 4.15 C).
        let preference: &[&str] = if device.kind == "cpu" {
            &["asr-large-v3-turbo", "asr-large-v3", "asr-small"]
        } else {
            &["asr-large-v3", "asr-large-v3-turbo", "asr-small"]
        };
        let candidates = default.iter().map(String::as_str).chain(preference.iter().copied());
        for id in candidates {
            if let (Some(entry), Ok(dir)) = (crate::models::catalog::find(id), self.models.ready_dir(id)) {
                return Ok((entry.id, dir));
            }
        }
        Err(AppError::coded("NO_ASR_MODEL", "尚未下載語音辨識模型，請到「模型管理」下載"))
    }
}

impl Pipeline {
    /// Options for re-running speaker diarization on a meeting (F-06): the
    /// current version's recognition settings with a new speaker hint.
    /// A meeting recognised in the cloud keeps no local recognition to reuse:
    /// its speakers are found again by recognising the whole meeting in the
    /// cloud with the new hint, which the provider bills again.
    pub fn rediarize_options(&self, meeting_id: &str, speakers: SpeakerHint) -> AppResult<TranscribeOptions> {
        speakers.validate()?;
        let (busy, settings): (i64, Option<String>) = self.db.with(|c| {
            let busy = c.query_row(
                "SELECT count(*) FROM processing_jobs
                 WHERE meeting_id = ?1 AND kind = 'transcribe' AND status IN ('queued','running','paused','interrupted')",
                [meeting_id],
                |r| r.get(0),
            )?;
            let settings = rusqlite::OptionalExtension::optional(c.query_row(
                "SELECT settings_json FROM transcript_versions WHERE meeting_id = ?1 AND is_current = 1",
                [meeting_id],
                |r| r.get::<_, Option<String>>(0),
            ))?
            .ok_or_else(|| AppError::NotFound("這場會議的逐字稿".into()))?;
            Ok((busy, settings))
        })?;
        if busy > 0 {
            return Err(AppError::coded("BUSY", "這場會議已有辨識作業，請等它結束"));
        }
        let settings: Value = settings.and_then(|s| serde_json::from_str(&s).ok()).unwrap_or(Value::Null);
        let language = settings.pointer("/language/requested").and_then(Value::as_str).unwrap_or("auto").to_string();
        let channel = settings.get("channel").and_then(|v| serde_json::from_value(v.clone()).ok()).flatten();
        if settings.get("engine").and_then(Value::as_str) == Some("cloud") {
            if settings.get("provider").and_then(Value::as_str) == Some(cloud_asr::ProviderId::OpenaiCompat.as_str()) {
                return Err(AppError::coded("NO_DIARIZATION", "這場會議用 OpenAI 相容端點辨識，那個服務沒有講者分離"));
            }
            let opts = TranscribeOptions {
                language,
                speakers,
                channel,
                engine: Some("cloud".into()),
                ..Default::default()
            };
            opts.validate(None)?;
            return Ok(opts);
        }
        if self.models.ready_dir("diarization-community-1").is_err() {
            return Err(AppError::coded("NO_DIARIZATION_MODEL", "尚未下載講者分離模型，請到「模型管理」下載"));
        }
        let f = Files::new(&super::work_dir(&self.paths, meeting_id));
        if !(f.input.is_file() && f.asr.is_file()) {
            return Err(rediarize_files_missing());
        }
        let opts = TranscribeOptions {
            language,
            asr_model: settings.get("asrModel").and_then(Value::as_str).map(str::to_string),
            speakers,
            channel,
            device: None,
            rediarize: true,
            auto_summary: None,
            engine: Some("local".into()),
        };
        opts.validate(None)?;
        Ok(opts)
    }
}

pub(super) fn commit_transcript(
    c: &mut Connection,
    job_id: &str,
    meeting_id: &str,
    transcript: &TranscriptFile,
    settings: &Value,
    checkpoint: &mut Checkpoint,
    auto_summary: Option<&SummaryOptions>,
) -> AppResult<(String, Option<JobView>)> {
    let tx = c.transaction()?;
    let version_id = store::write_transcript(&tx, meeting_id, transcript, checkpoint.asr_model.as_deref(), settings)?;
    let has_text = transcript.segments.iter().any(|row| {
        let effective_text = if row.normalized_text.is_empty() { &row.raw_text } else { &row.normalized_text };
        !effective_text.trim().is_empty()
    });
    let summary = match auto_summary.filter(|_| has_text) {
        Some(options) if options.is_local() => {
            let request = SummaryRequest { meeting_id: meeting_id.into(), version_id: version_id.clone(), options: options.clone() };
            Some(JobQueue::insert_queued(&tx, JobKind::Summarize, Some(meeting_id), Some(&options.model_id), &json!(request))?)
        }
        // A cloud model: queued only while the automatic-summary consent stands
        // (it may have been withdrawn since the transcription was queued). The
        // job confirms what it sends when it runs (`summaries::cloud::auto_approval`).
        Some(options) => match crate::summaries::cloud::check_auto(&tx, &options.model_id) {
            Ok(()) => {
                let request = SummaryRequest { meeting_id: meeting_id.into(), version_id: version_id.clone(), options: options.clone() };
                let mut params = json!(request);
                params["cloudAuto"] = json!(true);
                Some(JobQueue::insert_queued(&tx, JobKind::Summarize, Some(meeting_id), None, &params)?)
            }
            Err(e) => {
                tracing::warn!(meeting = %meeting_id, error = %e, "automatic cloud summary skipped");
                None
            }
        },
        None => None,
    };
    // Commit the checkpoint with the outputs so resuming cannot enqueue them again.
    checkpoint.done.push("save".into());
    jobs::write_checkpoint(&tx, job_id, &json!(checkpoint))?;
    tx.commit()?;
    Ok((version_id, summary))
}

fn rediarize_files_missing() -> AppError {
    AppError::coded("REDIARIZE_UNAVAILABLE", "這場會議的辨識中間檔已不存在，無法只重跑講者分離，請重新辨識整場")
}

/// The starting point of a diarization re-run: recognition and alignment
/// count as done, with what the current version recorded about them.
pub(super) fn rediarize_checkpoint(c: &rusqlite::Connection, meeting_id: &str) -> AppResult<Checkpoint> {
    let settings: Option<String> = rusqlite::OptionalExtension::optional(c.query_row(
        "SELECT settings_json FROM transcript_versions WHERE meeting_id = ?1 AND is_current = 1",
        [meeting_id],
        |r| r.get(0),
    ))?
    .flatten();
    let settings: Value = settings.and_then(|s| serde_json::from_str(&s).ok()).unwrap_or(Value::Null);
    let Some(transcribe) = settings.pointer("/stages/transcribe").cloned() else {
        return Err(rediarize_files_missing());
    };
    let mut cp = Checkpoint {
        done: vec!["prepare".into(), "transcribe".into(), "align".into()],
        duration_ms: settings.get("durationMs").and_then(Value::as_u64),
        asr_model: settings.get("asrModel").and_then(Value::as_str).map(str::to_string),
        ..Default::default()
    };
    cp.stages.insert("transcribe".into(), transcribe);
    if let Some(align) = settings.pointer("/stages/align") {
        cp.stages.insert("align".into(), align.clone());
    }
    // Warnings about recognition still hold; diarization and assembly
    // make their own again.
    if let Some(ws) = settings.get("warnings").and_then(|w| serde_json::from_value::<Vec<Warning>>(w.clone()).ok()) {
        cp.warnings = ws.into_iter().filter(|w| !matches!(w.code.as_str(), "DIARIZATION_SKIPPED" | "POSSIBLE_MISSED")).collect();
    }
    Ok(cp)
}

fn clock(ms: u64) -> String {
    let s = ms / 1000;
    if s >= 3600 { format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60) } else { format!("{}:{:02}", s / 60, s % 60) }
}

#[cfg(test)]
mod unit {
    use super::*;

    #[test]
    fn stages_cover_the_bar() {
        let total: f64 = STAGES.iter().map(|(_, w)| w).sum();
        assert!((total - 1.0).abs() < 1e-9);
        assert_eq!(span("prepare"), (0.0, 0.04));
        let (o, w) = span("save");
        assert!((o + w - 1.0).abs() < 1e-9);
    }

    #[test]
    fn clock_format() {
        assert_eq!(clock(39_680), "0:39");
        assert_eq!(clock(7_265_000), "2:01:05");
    }
}
