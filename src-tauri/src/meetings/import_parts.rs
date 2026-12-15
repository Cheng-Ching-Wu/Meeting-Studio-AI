use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::{TranscribeOptions, check_date, clean_title, inspect, link_tags, meeting_dir};
use crate::db::{self, Db};
use crate::error::{AppError, AppResult};
use crate::ffmpeg::{self, ASR_SAMPLE_RATE, Ran};
use crate::jobs::{JobContext, JobKind, JobQueue, JobView};
use crate::paths::AppPaths;

const MAX_PARTS: usize = 50;
const MERGED_NAME: &str = "merged.flac";
const MERGED_RATE: u32 = 48_000;
/// Job `mode` for an import that writes one merged file.
pub const MODE_MERGE: &str = "merge";
/// Job `mode` for an import that keeps each file as its own track.
pub const MODE_TRACKS: &str = "tracks";

/// How the files of one meeting are stored (`meetings.audio_layout`).
#[derive(Deserialize, Default, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "lowercase")]
pub enum ImportLayout {
    #[default]
    Merged,
    Tracks,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportPartsRequest {
    pub paths: Vec<String>,
    pub title: Option<String>,
    pub meeting_date: Option<String>,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub layout: ImportLayout,
    #[serde(flatten)]
    pub options: TranscribeOptions,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct Source {
    path: String,
    name: String,
    extension: String,
    sha256: String,
    bytes: u64,
    container: String,
    codec: Option<String>,
    sample_rate: Option<u32>,
    channels: Option<u32>,
    header_ms: Option<u64>,
}

impl Source {
    fn stored_name(&self, index: usize) -> String {
        format!("part-{:02}.{}", index + 1, self.extension)
    }
}

#[derive(Deserialize, Serialize)]
struct Merge {
    mode: String,
    title: String,
    date: String,
    tags: Vec<String>,
    options: TranscribeOptions,
    sources: Vec<Source>,
}

impl Merge {
    fn tracks(&self) -> bool {
        self.mode == MODE_TRACKS
    }

    fn expected_ms(&self) -> u64 {
        self.sources.iter().map(|s| s.header_ms.unwrap_or(0)).sum()
    }

    fn check_space(&self, paths: &AppPaths) -> AppResult<()> {
        let raw: u64 = self.sources.iter().map(|s| s.bytes).sum();
        // Budget the FLAC at its uncompressed size, plus the output ASR WAV
        // and its largest temporary segment.
        let largest = self.sources.iter().filter_map(|s| s.header_ms).max().unwrap_or(0);
        // Tracks need no merged file: the copies, then the ASR WAV.
        let merged = if self.tracks() { 0 } else { self.expected_ms() * 96 };
        let needed = raw + merged + self.expected_ms() * 32 + largest * 32 + 200_000_000;
        if crate::hardware::free_space(&paths.meetings_dir).is_some_and(|free| free < needed) {
            return Err(AppError::coded("DISK_FULL", format!("磁碟空間不足：需要約 {:.1} GB", needed as f64 / 1e9)));
        }
        Ok(())
    }
}

pub fn enqueue(paths: &AppPaths, ffmpeg_dir: &Path, db: &Db, jobs: &JobQueue, req: ImportPartsRequest) -> AppResult<JobView> {
    if !(2..=MAX_PARTS).contains(&req.paths.len()) {
        return Err(AppError::InvalidInput(format!("合併需要 2 到 {MAX_PARTS} 個音檔")));
    }
    if req.tags.len() > super::MAX_TAGS {
        return Err(AppError::InvalidInput(format!("標籤最多 {} 個", super::MAX_TAGS)));
    }
    let date = check_date(req.meeting_date.as_deref())?;
    let mut sources = Vec::with_capacity(req.paths.len());
    let mut hashes = std::collections::HashSet::new();
    for path in req.paths {
        let i = inspect(ffmpeg_dir, db, Path::new(&path))?;
        if !hashes.insert(i.sha256.clone()) {
            return Err(AppError::InvalidInput(format!("同一批音檔中有重複內容：{}", i.file_name)));
        }
        sources.push(Source {
            path, name: i.file_name, extension: i.extension, sha256: i.sha256, bytes: i.size_bytes,
            container: i.probe.format_name, codec: i.probe.codec, sample_rate: i.probe.sample_rate,
            channels: i.probe.channels, header_ms: i.probe.duration_ms,
        });
    }
    let channels = sources[0].channels.filter(|n| sources.iter().all(|s| s.channels == Some(*n)));
    if req.options.channel.is_some() && channels.is_none() {
        return Err(AppError::InvalidInput("各檔案聲道數相同時才能指定聲道".into()));
    }
    req.options.validate(channels)?;
    let merge = Merge {
        mode: match req.layout { ImportLayout::Merged => MODE_MERGE, ImportLayout::Tracks => MODE_TRACKS }.into(), title: clean_title(req.title.as_deref(), &sources[0].name),
        date, tags: req.tags, options: req.options, sources,
    };
    merge.check_space(paths)?;
    jobs.enqueue(JobKind::Import, None, None, &serde_json::to_value(merge).map_err(|e| AppError::Internal(e.to_string()))?)
}

fn copy_cancelled(src: &Path, dst: &Path, expected_hash: &str, ctx: &JobContext) -> AppResult<()> {
    let mut src = File::open(src)?;
    let mut dst = File::create(dst)?;
    let mut buffer = vec![0; 1 << 20];
    let mut hash = Sha256::new();
    loop {
        ctx.check_cancelled()?;
        let count = src.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        hash.update(&buffer[..count]);
        dst.write_all(&buffer[..count])?;
    }
    if hex::encode(hash.finalize()) != expected_hash {
        return Err(AppError::coded("AUDIO_CHANGED", "來源音檔已變更，請重新選取檔案"));
    }
    Ok(())
}

fn merge_flac(ffmpeg_dir: &Path, audio_dir: &Path, merge: &Merge, ctx: &JobContext) -> AppResult<()> {
    let mut command = ffmpeg::ffmpeg_command(ffmpeg_dir);
    command.current_dir(audio_dir).arg("-xerror");
    let mut filters = Vec::new();
    let mut pads = String::new();
    for (index, source) in merge.sources.iter().enumerate() {
        command.arg("-i").arg(source.stored_name(index));
        let pan = merge.options.channel.map(|c| format!("pan=mono|c0=c{c},")).unwrap_or_default();
        filters.push(format!("[{index}:a:0]{pan}aresample={MERGED_RATE},aformat=sample_fmts=s16:channel_layouts=mono,asetpts=N/SR/TB[p{index}]"));
        pads.push_str(&format!("[p{index}]"));
    }
    filters.push(format!("{pads}concat=n={}:v=0:a=1[out]", merge.sources.len()));
    command.args(["-filter_complex", &filters.join(";"), "-map", "[out]", "-map_metadata", "-1", "-c:a", "flac", MERGED_NAME]);
    let outcome = ffmpeg::run(command, Some(merge.expected_ms()), ctx.cancel_flag(), &mut |p| {
        ctx.progress("import_merge", Some(0.2 + p * 0.75));
    })?;
    if outcome == Ran::Failed {
        return Err(ffmpeg::failure(&audio_dir.join(MERGED_NAME), AppError::coded("IMPORT_MERGE_FAILED", "FFmpeg 無法合併音檔")));
    }
    Ok(())
}

fn exists(c: &Connection, id: &str) -> AppResult<bool> {
    Ok(c.query_row("SELECT EXISTS(SELECT 1 FROM meetings WHERE id = ?1)", [id], |r| r.get(0))?)
}

pub fn run(paths: &AppPaths, db: &Db, resources: Option<&Path>, ctx: &JobContext) -> AppResult<()> {
    let id = &ctx.id;
    if db.with(|c| exists(c, id))? {
        return Ok(());
    }
    let merge: Merge = serde_json::from_value(ctx.params.clone()).map_err(|e| AppError::Internal(e.to_string()))?;
    let ffmpeg_dir = ffmpeg::require(resources)?;
    cleanup(paths, db, id);
    merge.check_space(paths)?;
    let audio_dir = meeting_dir(paths, id).join("audio");
    fs::create_dir_all(&audio_dir)?;
    ctx.progress("import_copy", Some(0.0));
    for (index, source) in merge.sources.iter().enumerate() {
        copy_cancelled(Path::new(&source.path), &audio_dir.join(source.stored_name(index)), &source.sha256, ctx)?;
        ctx.progress("import_copy", Some((index + 1) as f64 / merge.sources.len() as f64 * 0.2));
    }
    // Tracks: nothing to merge; recognition fixes the real length and offsets.
    let merged = if merge.tracks() {
        None
    } else {
        ctx.progress("import_merge", Some(0.2));
        merge_flac(&ffmpeg_dir, &audio_dir, &merge, ctx)?;
        let output = audio_dir.join(MERGED_NAME);
        let ms = ffmpeg::probe(&ffmpeg_dir, &output)?.duration_ms.filter(|d| *d > 0)
            .ok_or_else(|| AppError::coded("AUDIO_EMPTY", "合併後的檔案沒有音訊"))?;
        Some((ms, fs::metadata(&output)?.len()))
    };
    let ms = merged.map_or_else(|| merge.expected_ms(), |(ms, _)| ms);
    let layout = if merge.tracks() { "tracks" } else { "merged" };
    let transcribe = serde_json::to_value(&merge.options).map_err(|e| AppError::Internal(e.to_string()))?;
    let job = db.with(|c| {
        let tx = c.transaction()?;
        tx.execute(
            "INSERT INTO meetings (id, title, meeting_date, duration_ms, language, transcript_status, audio_layout)
             VALUES (?1, ?2, ?3, ?4, ?5, 'queued', ?6)",
            params![id, merge.title, merge.date, ms as i64, merge.options.language, layout],
        )?;
        for (index, src) in merge.sources.iter().enumerate() {
            let stored = format!("meetings/{id}/audio/{}", src.stored_name(index));
            tx.execute(
                "INSERT INTO audio_files (id, meeting_id, kind, path, original_filename, sha256, container, codec,
                    sample_rate, channels, header_duration_ms, size_bytes, part_index)
                 VALUES (?1, ?2, 'import_part', ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
                params![db::new_id(), id, stored, src.name, src.sha256, src.container, src.codec,
                        src.sample_rate, src.channels, src.header_ms.map(|ms| ms as i64), src.bytes as i64, index as i64 + 1],
            )?;
        }
        if let Some((ms, bytes)) = merged {
            tx.execute(
                "INSERT INTO audio_files (id, meeting_id, kind, path, original_filename, container, codec,
                    sample_rate, channels, header_duration_ms, size_bytes)
                 VALUES (?1, ?2, 'import_merged', ?3, ?4, 'flac', 'flac', ?5, 1, ?6, ?7)",
                params![db::new_id(), id, format!("meetings/{id}/audio/{MERGED_NAME}"), MERGED_NAME, MERGED_RATE, ms as i64, bytes as i64],
            )?;
        }
        link_tags(&tx, id, &merge.tags)?;
        tx.execute("UPDATE processing_jobs SET meeting_id = ?1 WHERE id = ?1", [id])?;
        let job = JobQueue::insert_queued(&tx, JobKind::Transcribe, Some(id), None, &transcribe)?;
        ctx.check_cancelled()?;
        tx.commit()?;
        Ok(job)
    })?;
    ctx.announce_queued(&job);
    Ok(())
}

/// A failed or cancelled job can be retried from its original source paths.
pub fn cleanup(paths: &AppPaths, db: &Db, id: &str) {
    if matches!(db.with(|c| exists(c, id)), Ok(false))
        && let Err(error) = fs::remove_dir_all(meeting_dir(paths, id))
        && error.kind() != io::ErrorKind::NotFound
    {
        tracing::warn!(job = id, kind = ?error.kind(), "could not remove incomplete import");
    }
}

pub(super) struct AsrPart {
    pub id: String,
    pub path: PathBuf,
    pub header_ms: Option<u64>,
}

pub(super) fn asr_parts(paths: &AppPaths, c: &Connection, id: &str) -> AppResult<Vec<AsrPart>> {
    let mut statement = c.prepare(
        "SELECT id, path, header_duration_ms FROM audio_files WHERE meeting_id = ?1 AND kind = 'import_part' ORDER BY part_index",
    )?;
    let rows = statement.query_map([id], |r| Ok((r.get(0)?, r.get::<_, String>(1)?, r.get::<_, Option<i64>>(2)?)))?;
    rows.map(|row| {
        let (id, stored, header_ms) = row?;
        Ok(AsrPart { id, path: paths.resolve_stored(&stored)?, header_ms: header_ms.map(|ms| ms as u64) })
    }).collect()
}

fn sample_ms(samples: u64) -> u64 {
    samples * 1000 / u64::from(ASR_SAMPLE_RATE)
}

// Write the same PCM16 mono WAV format consumed by the recognizer and peak generator.
fn wav_header(output: &mut File, data_bytes: u64) -> AppResult<()> {
    let length = u32::try_from(data_bytes).ok().filter(|n| *n <= u32::MAX - 36)
        .ok_or_else(|| AppError::coded("AUDIO_TOO_LONG", "音訊超過 WAV 格式支援的長度"))?;
    output.seek(SeekFrom::Start(0))?;
    output.write_all(b"RIFF")?;
    output.write_all(&(length + 36).to_le_bytes())?;
    output.write_all(b"WAVEfmt ")?;
    output.write_all(&16u32.to_le_bytes())?;
    output.write_all(&[1, 0, 1, 0])?; // PCM, mono
    output.write_all(&ASR_SAMPLE_RATE.to_le_bytes())?;
    output.write_all(&(ASR_SAMPLE_RATE * 2).to_le_bytes())?;
    output.write_all(&[2, 0, 16, 0])?; // block alignment, bits per sample
    output.write_all(b"data")?;
    output.write_all(&length.to_le_bytes())?;
    Ok(())
}

pub(super) fn prepare_asr(
    ctx: &JobContext, ffmpeg_dir: &Path, parts: &[AsrPart], channel: Option<u32>, dst: &Path,
    progress: &mut dyn FnMut(f64),
) -> AppResult<Vec<(u64, u64)>> {
    let partial = dst.with_extension("wav.partial");
    let part_wav = dst.with_file_name("asr_part.wav");
    let result = (|| {
        let mut output = File::create(&partial)?;
        wav_header(&mut output, 0)?;
        let mut samples = 0;
        let mut timings = Vec::with_capacity(parts.len());
        let mut buffer = vec![0; 1 << 20];
        for (index, part) in parts.iter().enumerate() {
            ctx.check_cancelled()?;
            ffmpeg::decode_for_asr(ffmpeg_dir, &part.path, &part_wav, channel, part.header_ms, ctx.cancel_flag(),
                &mut |p| progress((index as f64 + p) / parts.len() as f64))?;
            let (offset, bytes) = ffmpeg::wav_data(&part_wav)?;
            if bytes < 2 || bytes % 2 != 0 {
                return Err(AppError::coded("AUDIO_EMPTY", format!("第 {} 段沒有可用的音訊", index + 1)));
            }
            let mut input = File::open(&part_wav)?;
            input.seek(SeekFrom::Start(offset))?;
            let mut remaining = bytes;
            while remaining != 0 {
                ctx.check_cancelled()?;
                let limit = remaining.min(buffer.len() as u64) as usize;
                input.read_exact(&mut buffer[..limit])?;
                output.write_all(&buffer[..limit])?;
                remaining -= limit as u64;
            }
            drop(input);
            fs::remove_file(&part_wav)?;
            let start = sample_ms(samples);
            samples += bytes / 2;
            timings.push((start, sample_ms(samples) - start));
        }
        wav_header(&mut output, samples * 2)?;
        output.sync_all()?;
        drop(output);
        ctx.check_cancelled()?;
        fs::rename(&partial, dst)?;
        Ok(timings)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&part_wav);
        let _ = fs::remove_file(&partial);
    }
    result
}
