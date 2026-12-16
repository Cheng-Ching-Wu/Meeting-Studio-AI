//! Meetings: audio import (F-03) and the transcription pipeline (F-05–F-07).
//!
//! Every imported file becomes its own meeting. The original is copied into
//! `meetings/<id>/audio/` and never modified; everything derived from it
//! (the recognition input, intermediate results) lives in
//! `meetings/<id>/work/` and can be rebuilt.

pub mod library;
pub mod manage;
pub mod import_parts;
pub mod pipeline;
pub mod retranscribe;
pub mod segments;
pub mod speakers;
pub mod store;
pub mod versions;
pub mod view;

use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::db::{self, Db};
use crate::error::{AppError, AppResult};
use crate::ffmpeg::{self, AudioProbe};
use crate::paths::AppPaths;

/// The formats the plan promises (F-03). The real format comes from
/// ffprobe; the extension only filters what users pick.
pub const SUPPORTED_EXTENSIONS: &[&str] = &["mp3", "wav", "m4a", "aac", "flac", "ogg", "opus", "webm", "mp4"];
pub const LANGUAGES: &[&str] = &["auto", "zh", "en", "ja", "ko", "zh-en"];
const MAX_TITLE_CHARS: usize = 200;
const MAX_TAGS: usize = 20;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DuplicateRef {
    pub meeting_id: String,
    pub title: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioInspection {
    pub file_name: String,
    pub extension: String,
    pub size_bytes: u64,
    pub modified_at: Option<String>,
    pub sha256: String,
    #[serde(flatten)]
    pub probe: AudioProbe,
    /// Meetings already holding a byte-identical original.
    pub duplicates: Vec<DuplicateRef>,
}

/// How many speakers to expect. Diarization guesses when not told.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "camelCase")]
pub enum SpeakerHint {
    #[default]
    Auto,
    Exact {
        count: u32,
    },
    Range {
        min: Option<u32>,
        max: Option<u32>,
    },
}

impl SpeakerHint {
    pub fn validate(&self) -> AppResult<()> {
        let ok = |n: u32| (1..=50).contains(&n);
        let valid = match *self {
            SpeakerHint::Auto => true,
            SpeakerHint::Exact { count } => ok(count),
            SpeakerHint::Range { min, max } => {
                min.is_none_or(ok) && max.is_none_or(ok) && !matches!((min, max), (Some(a), Some(b)) if a > b)
            }
        };
        if valid { Ok(()) } else { Err(AppError::InvalidInput("講者人數需介於 1 到 50，且最少不能大於最多".into())) }
    }
}

/// Recognition settings chosen at import (and stored with the job).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TranscribeOptions {
    pub language: String,
    /// Catalog id; the default ASR model when absent.
    #[serde(default)]
    pub asr_model: Option<String>,
    #[serde(default)]
    pub speakers: SpeakerHint,
    /// Use one channel of a multichannel file (0-based) instead of the mix.
    /// Array recordings are better from a single channel (PHASE0 4.15).
    #[serde(default)]
    pub channel: Option<u32>,
    /// "cuda" or "cpu": overrides the compute strategy setting.
    #[serde(default)]
    pub device: Option<String>,
    /// Run speaker diarization again on the recognition already done (F-06):
    /// the ASR and alignment results in `work/` are reused.
    #[serde(default)]
    pub rediarize: bool,
    /// Schedule one summary when the imported transcript is committed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_summary: Option<crate::summaries::SummaryOptions>,
    /// "cloud" or "local" for this meeting only; the global setting when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub engine: Option<String>,
}

impl TranscribeOptions {
    pub fn validate(&self, channels: Option<u32>) -> AppResult<()> {
        if !LANGUAGES.contains(&self.language.as_str()) {
            return Err(AppError::InvalidInput("不支援的語言設定".into()));
        }
        if let Some(id) = &self.asr_model {
            if crate::models::catalog::find(id).is_none_or(|e| e.kind != crate::models::catalog::ModelKind::Asr) {
                return Err(AppError::InvalidInput("不是語音辨識模型".into()));
            }
        }
        if let (Some(c), Some(n)) = (self.channel, channels) {
            if c >= n {
                return Err(AppError::InvalidInput(format!("這個檔案只有 {n} 個聲道")));
            }
        }
        if self.device.as_deref().is_some_and(|d| !matches!(d, "cuda" | "cpu")) {
            return Err(AppError::InvalidInput("不支援的運算裝置".into()));
        }
        if self.engine.as_deref().is_some_and(|e| !matches!(e, "cloud" | "local")) {
            return Err(AppError::InvalidInput("不支援的辨識方式".into()));
        }
        // A catalog id must be an Ollama summary model; any other id names a cloud
        // model, which `SummaryOptions::prepare_auto` checks against the database.
        if let Some(summary) = &self.auto_summary
            && (summary.model_id.trim().is_empty() || crate::models::catalog::find(&summary.model_id).is_some())
        {
            crate::ollama::summary_model(&summary.model_id)?;
        }
        self.speakers.validate()
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportRequest {
    pub path: String,
    #[serde(default)]
    pub title: Option<String>,
    /// YYYY-MM-DD; today when absent.
    #[serde(default)]
    pub meeting_date: Option<String>,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(flatten)]
    pub options: TranscribeOptions,
}

fn extension(path: &Path) -> String {
    path.extension().and_then(|e| e.to_str()).unwrap_or_default().to_ascii_lowercase()
}

fn check_source(path: &Path) -> AppResult<String> {
    if !path.is_file() {
        return Err(AppError::NotFound("這個檔案".into()));
    }
    let ext = extension(path);
    if !SUPPORTED_EXTENSIONS.contains(&ext.as_str()) {
        return Err(AppError::coded(
            "UNSUPPORTED_FORMAT",
            format!("不支援 .{ext} 檔案。支援 MP3、WAV、M4A、AAC、FLAC、OGG、Opus、WebM、MP4"),
        ));
    }
    Ok(ext)
}

pub fn sha256_file(path: &Path) -> AppResult<String> {
    let mut f = fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hex::encode(hasher.finalize()))
}

fn duplicates(c: &Connection, sha: &str) -> AppResult<Vec<DuplicateRef>> {
    let mut st = c.prepare(
        "SELECT DISTINCT m.id, m.title FROM audio_files a JOIN meetings m ON m.id = a.meeting_id
         WHERE a.sha256 = ?1 AND a.kind IN ('original','import_part') ORDER BY m.created_at",
    )?;
    let rows = st.query_map([sha], |r| Ok(DuplicateRef { meeting_id: r.get(0)?, title: r.get(1)? }))?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// Read a file the user picked: format, length, hash, duplicates. Reads
/// only; nothing is copied or created.
pub fn inspect(ffmpeg_dir: &Path, db: &Db, path: &Path) -> AppResult<AudioInspection> {
    let ext = check_source(path)?;
    let probe = ffmpeg::probe(ffmpeg_dir, path)?;
    let metadata = fs::metadata(path)?;
    let size_bytes = metadata.len();
    let modified_at = metadata.modified().ok().map(|t| chrono::DateTime::<chrono::Utc>::from(t).to_rfc3339());
    let sha256 = sha256_file(path)?;
    let duplicates = db.with(|c| duplicates(c, &sha256))?;
    Ok(AudioInspection {
        file_name: path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
        extension: ext,
        size_bytes,
        modified_at,
        sha256,
        probe,
        duplicates,
    })
}

pub fn meeting_dir(paths: &AppPaths, meeting_id: &str) -> PathBuf {
    paths.meetings_dir.join(meeting_id)
}

pub fn work_dir(paths: &AppPaths, meeting_id: &str) -> PathBuf {
    meeting_dir(paths, meeting_id).join("work")
}

fn clean_title(raw: Option<&str>, file_name: &str) -> String {
    let fallback = Path::new(file_name).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let t = raw.map(str::trim).filter(|t| !t.is_empty()).map(str::to_string).unwrap_or(fallback);
    let t: String = t.chars().filter(|c| !c.is_control()).take(MAX_TITLE_CHARS).collect();
    if t.trim().is_empty() { "未命名會議".to_string() } else { t }
}

fn check_date(raw: Option<&str>) -> AppResult<String> {
    match raw.map(str::trim).filter(|d| !d.is_empty()) {
        None => Ok(chrono::Local::now().format("%Y-%m-%d").to_string()),
        Some(d) => chrono::NaiveDate::parse_from_str(d, "%Y-%m-%d")
            .map(|_| d.to_string())
            .map_err(|_| AppError::InvalidInput("會議日期格式應為 YYYY-MM-DD".into())),
    }
}

fn link_tags(c: &Connection, meeting_id: &str, tags: &[String]) -> AppResult<()> {
    let mut seen = std::collections::HashSet::new();
    for name in tags.iter().map(|t| t.trim()).filter(|t| !t.is_empty()) {
        let name: String = name.chars().take(50).collect();
        if !seen.insert(name.to_lowercase()) {
            continue;
        }
        c.execute("INSERT INTO tags(id, name) VALUES (?1, ?2) ON CONFLICT(name) DO NOTHING", params![db::new_id(), name])?;
        c.execute(
            "INSERT OR IGNORE INTO meeting_tags(meeting_id, tag_id) SELECT ?1, id FROM tags WHERE name = ?2",
            params![meeting_id, name],
        )?;
    }
    Ok(())
}

/// Create a meeting from a file: copy the original in, record it, and
/// leave it ready for a transcription job (the caller queues it). Returns
/// the meeting id. Duplicates are the caller's call (the UI warns first,
/// from `inspect`).
pub fn import(paths: &AppPaths, ffmpeg_dir: &Path, db: &Db, req: &ImportRequest) -> AppResult<String> {
    let src = PathBuf::from(&req.path);
    let inspection = inspect(ffmpeg_dir, db, &src)?;
    req.options.validate(inspection.probe.channels)?;
    if req.tags.len() > MAX_TAGS {
        return Err(AppError::InvalidInput(format!("標籤最多 {MAX_TAGS} 個")));
    }
    let title = clean_title(req.title.as_deref(), &inspection.file_name);
    let date = check_date(req.meeting_date.as_deref())?;
    if let Some(free) = crate::hardware::free_space(&paths.meetings_dir) {
        // The copy, plus the 16 kHz recognition input (~115 MB per hour).
        let needed = inspection.size_bytes + inspection.probe.duration_ms.unwrap_or(0) * 32 + 200_000_000;
        if free < needed {
            return Err(AppError::coded(
                "DISK_FULL",
                format!("磁碟空間不足：需要約 {:.1} GB，目前可用 {:.1} GB", needed as f64 / 1e9, free as f64 / 1e9),
            ));
        }
    }

    let meeting_id = db::new_id();
    let dir = meeting_dir(paths, &meeting_id);
    let audio_dir = dir.join("audio");
    let file_name = format!("original.{}", inspection.extension);
    let stored = format!("meetings/{meeting_id}/audio/{file_name}");
    let created = (|| -> AppResult<()> {
        fs::create_dir_all(&audio_dir)?;
        fs::copy(&src, audio_dir.join(&file_name))?;
        db.with(|c| {
            let tx = c.transaction()?;
            tx.execute(
                "INSERT INTO meetings (id, title, meeting_date, duration_ms, language, transcript_status)
                 VALUES (?1, ?2, ?3, ?4, ?5, 'queued')",
                params![
                    meeting_id,
                    title,
                    date,
                    inspection.probe.duration_ms.map(|d| d as i64),
                    req.options.language
                ],
            )?;
            tx.execute(
                "INSERT INTO audio_files (id, meeting_id, kind, path, original_filename, sha256, container, codec,
                   sample_rate, channels, header_duration_ms, size_bytes)
                 VALUES (?1, ?2, 'original', ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
                params![
                    db::new_id(),
                    meeting_id,
                    stored,
                    inspection.file_name,
                    inspection.sha256,
                    inspection.probe.format_name,
                    inspection.probe.codec,
                    inspection.probe.sample_rate,
                    inspection.probe.channels,
                    inspection.probe.duration_ms.map(|d| d as i64),
                    inspection.size_bytes as i64
                ],
            )?;
            link_tags(&tx, &meeting_id, &req.tags)?;
            tx.commit()?;
            Ok(())
        })
    })();
    if let Err(e) = created {
        let _ = fs::remove_dir_all(&dir);
        return Err(e);
    }
    tracing::info!(meeting = %meeting_id, size = inspection.size_bytes, "meeting imported");
    Ok(meeting_id)
}

/// The audio a meeting is played and recognised from: an imported file's
/// original, a merged import, or a recording's mix. Use in `WHERE ... AND {SOURCE_AUDIO}`.
pub const SOURCE_AUDIO: &str = "kind IN ('original','recording_mix','import_merged')";
/// Order for [`SOURCE_AUDIO`] rows: the original wins.
pub const SOURCE_AUDIO_ORDER: &str = "ORDER BY kind = 'original' DESC, created_at LIMIT 1";

/// The meeting's source audio (see [`SOURCE_AUDIO`]), resolved inside the data folder.
pub fn original_audio(paths: &AppPaths, c: &Connection, meeting_id: &str) -> AppResult<(PathBuf, Option<u64>)> {
    let (stored, header): (String, Option<i64>) = c
        .query_row(
            &format!("SELECT path, header_duration_ms FROM audio_files WHERE meeting_id = ?1 AND {SOURCE_AUDIO} {SOURCE_AUDIO_ORDER}"),
            [meeting_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .map_err(|e| match e {
            rusqlite::Error::QueryReturnedNoRows => AppError::NotFound("會議的原始音訊".into()),
            e => e.into(),
        })?;
    Ok((paths.resolve_stored(&stored)?, header.map(|h| h as u64)))
}

#[cfg(test)]
mod tests;
