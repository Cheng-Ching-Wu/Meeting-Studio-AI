//! Saving a meeting's audio outside the data folder
//! (docs/AUDIO_DOWNLOAD_PLAN.md): the whole meeting or each track, copied as
//! is or converted to MP3 / M4A. Runs as an `export` job whose parameters
//! are `{"audio": AudioExportRequest}`.

use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use rusqlite::{Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

use crate::db::Db;
use crate::error::{AppError, AppResult};
use crate::export;
use crate::ffmpeg::{self, Ran};
use crate::jobs::JobContext;
use crate::meetings::{SOURCE_AUDIO, SOURCE_AUDIO_ORDER};
use crate::paths::AppPaths;

/// Kilobits per second offered for MP3 and M4A; the first is the default.
pub const BITRATES: [u32; 2] = [128, 192];
/// A track label's share of the file name, so a long title cannot push it out.
const TITLE_CHARS_WITH_LABEL: usize = 80;
const COPY_CHUNK: usize = 1 << 20;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Content {
    /// One file: the meeting's source audio.
    Full,
    /// Each recorded or imported track, into a folder.
    Tracks,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum AudioFormat {
    /// Copied byte for byte.
    Original,
    Mp3,
    M4a,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioExportRequest {
    pub meeting_id: String,
    pub content: Content,
    pub format: AudioFormat,
    /// MP3 and M4A only; one of [`BITRATES`], the first when absent.
    #[serde(default)]
    pub bitrate_kbps: Option<u32>,
    /// `Full`: the file chosen in the save dialog. `Tracks`: the chosen folder.
    pub path: String,
}

impl AudioExportRequest {
    fn bitrate(&self) -> u32 {
        self.bitrate_kbps.unwrap_or(BITRATES[0])
    }
}

/// One file that can be saved, for the dialog.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioFileInfo {
    /// "麥克風", "系統聲音" or "<n>_<original name>"; None for the whole meeting.
    pub label: Option<String>,
    /// Suggested file name, without the extension.
    pub stem: String,
    /// The stored file's extension, lowercase.
    pub extension: String,
    pub codec: Option<String>,
    pub size_bytes: Option<i64>,
    pub duration_ms: Option<i64>,
    /// Not where the database says, e.g. on a drive that is not connected.
    pub missing: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioExportOptions {
    /// None for a meeting kept as separate tracks.
    pub full: Option<AudioFileInfo>,
    pub tracks: Vec<AudioFileInfo>,
}

struct Source {
    info: AudioFileInfo,
    path: PathBuf,
    /// For error messages: the original file name when known.
    display: String,
    sample_rate: Option<i64>,
    channels: Option<i64>,
}

struct Row {
    kind: String,
    path: String,
    original_filename: Option<String>,
    codec: Option<String>,
    size_bytes: Option<i64>,
    duration_ms: Option<i64>,
    sample_rate: Option<i64>,
    channels: Option<i64>,
    part_index: Option<i64>,
}

const ROW_COLUMNS: &str = "kind, path, original_filename, codec, size_bytes, COALESCE(duration_ms, header_duration_ms),
     sample_rate, channels, part_index";

fn rows(c: &Connection, meeting_id: &str, filter: &str) -> AppResult<Vec<Row>> {
    let sql = format!("SELECT {ROW_COLUMNS} FROM audio_files WHERE meeting_id = ?1 AND {filter}");
    let mut stmt = c.prepare(&sql)?;
    let rows = stmt
        .query_map([meeting_id], |r| {
            Ok(Row {
                kind: r.get(0)?,
                path: r.get(1)?,
                original_filename: r.get(2)?,
                codec: r.get(3)?,
                size_bytes: r.get(4)?,
                duration_ms: r.get(5)?,
                sample_rate: r.get(6)?,
                channels: r.get(7)?,
                part_index: r.get(8)?,
            })
        })?
        .collect::<Result<_, _>>()?;
    Ok(rows)
}

fn lower_ext(name: &str) -> Option<String> {
    Path::new(name).extension().and_then(|e| e.to_str()).filter(|e| !e.is_empty()).map(str::to_ascii_lowercase)
}

fn file_stem_of(name: &str) -> String {
    Path::new(name).file_stem().and_then(|s| s.to_str()).unwrap_or(name).to_string()
}

fn source(paths: &AppPaths, base: &str, label: Option<String>, row: Row) -> AppResult<Source> {
    let path = paths.resolve_stored(&row.path)?;
    let display = row.original_filename.clone().unwrap_or_else(|| {
        Path::new(&row.path).file_name().and_then(|n| n.to_str()).unwrap_or(&row.path).to_string()
    });
    let extension = lower_ext(&row.path)
        .or_else(|| row.original_filename.as_deref().and_then(lower_ext))
        .unwrap_or_else(|| "bin".into());
    let stem = match &label {
        None => base.to_string(),
        Some(l) => {
            let title: String = base.chars().take(TITLE_CHARS_WITH_LABEL).collect();
            export::file_stem(&format!("{} {l}", title.trim_end()))
        }
    };
    Ok(Source {
        info: AudioFileInfo {
            label,
            stem,
            extension,
            codec: row.codec,
            size_bytes: row.size_bytes,
            duration_ms: row.duration_ms,
            missing: !path.is_file(),
        },
        path,
        display,
        sample_rate: row.sample_rate,
        channels: row.channels,
    })
}

/// The whole meeting's file and the separate tracks, with their suggested names.
fn sources(paths: &AppPaths, c: &Connection, meeting_id: &str) -> AppResult<(Option<Source>, Vec<Source>)> {
    let (title, date): (String, String) = c
        .query_row("SELECT title, meeting_date FROM meetings WHERE id = ?1", [meeting_id], |r| Ok((r.get(0)?, r.get(1)?)))
        .optional()?
        .ok_or_else(|| AppError::NotFound("會議".into()))?;
    let base = export::file_stem(&format!("{date} {title}"));

    let full = rows(c, meeting_id, &format!("{SOURCE_AUDIO} {SOURCE_AUDIO_ORDER}"))?
        .into_iter()
        .next()
        .map(|r| source(paths, &base, None, r))
        .transpose()?;

    let recorded = rows(c, meeting_id, "kind IN ('recording_mic','recording_system') ORDER BY kind")?;
    let tracks = if recorded.is_empty() {
        rows(c, meeting_id, "kind = 'import_part' ORDER BY part_index")?
            .into_iter()
            .map(|r| {
                let name = file_stem_of(r.original_filename.as_deref().unwrap_or(&r.path));
                let label = format!("{}_{name}", r.part_index.unwrap_or(0));
                source(paths, &base, Some(label), r)
            })
            .collect::<AppResult<Vec<_>>>()?
    } else {
        recorded
            .into_iter()
            .map(|r| {
                let label = if r.kind == "recording_mic" { "麥克風" } else { "系統聲音" };
                source(paths, &base, Some(label.into()), r)
            })
            .collect::<AppResult<Vec<_>>>()?
    };
    Ok((full, tracks))
}

/// What the dialog offers for this meeting.
pub fn options(paths: &AppPaths, c: &Connection, meeting_id: &str) -> AppResult<AudioExportOptions> {
    let (full, tracks) = sources(paths, c, meeting_id)?;
    Ok(AudioExportOptions { full: full.map(|s| s.info), tracks: tracks.into_iter().map(|s| s.info).collect() })
}

fn extension_for(format: AudioFormat, source_ext: &str) -> String {
    match format {
        AudioFormat::Original => source_ext.to_string(),
        AudioFormat::Mp3 => "mp3".into(),
        AudioFormat::M4a => "m4a".into(),
    }
}

/// `folder` is the app's data folder or inside it.
fn inside_data_folder(paths: &AppPaths, folder: &Path) -> bool {
    match (folder.canonicalize(), paths.data_dir.canonicalize()) {
        (Ok(f), Ok(d)) => f.starts_with(d),
        _ => false,
    }
}

/// `<stem>.<ext>`, or `<stem> (2).<ext>` and so on when that is taken in
/// `folder` or by an earlier file of the same export.
fn unique_target(folder: &Path, stem: &str, ext: &str, taken: &mut HashSet<String>) -> PathBuf {
    let mut n = 1;
    loop {
        let name = if n == 1 { format!("{stem}.{ext}") } else { format!("{stem} ({n}).{ext}") };
        if !taken.contains(&name.to_lowercase()) && !folder.join(&name).exists() {
            taken.insert(name.to_lowercase());
            return folder.join(name);
        }
        n += 1;
    }
}

/// The files to write and where, after checking everything the job would
/// otherwise fail on.
fn prepare(paths: &AppPaths, c: &Connection, req: &AudioExportRequest) -> AppResult<Vec<(Source, PathBuf)>> {
    if req.format != AudioFormat::Original && !req.bitrate_kbps.is_none_or(|b| BITRATES.contains(&b)) {
        return Err(AppError::InvalidInput("不支援這個音質設定".into()));
    }
    let (full, tracks) = sources(paths, c, &req.meeting_id)?;
    let chosen: Vec<Source> = match req.content {
        Content::Full => full.into_iter().collect(),
        Content::Tracks => tracks,
    };
    if chosen.is_empty() {
        return Err(AppError::InvalidInput(
            match req.content {
                Content::Full => "這場會議沒有完整的音檔，請改選「各音軌分開」",
                Content::Tracks => "這場會議沒有分開的音軌",
            }
            .into(),
        ));
    }
    if let Some(s) = chosen.iter().find(|s| s.info.missing) {
        return Err(AppError::coded("AUDIO_MISSING", format!("找不到音檔「{}」，請確認資料所在的磁碟已連接", s.display)));
    }

    let dest = PathBuf::from(&req.path);
    if !dest.is_absolute() {
        return Err(AppError::InvalidInput("請選擇要儲存的位置".into()));
    }
    let folder = match req.content {
        Content::Full => match (dest.file_name(), dest.parent()) {
            (Some(_), Some(parent)) => parent.to_path_buf(),
            _ => return Err(AppError::InvalidInput("請選擇要儲存的位置".into())),
        },
        Content::Tracks => dest.clone(),
    };
    if !folder.is_dir() {
        return Err(AppError::InvalidInput("儲存的資料夾不存在".into()));
    }
    if inside_data_folder(paths, &folder) {
        return Err(AppError::InvalidInput("不能存到 Meeting Studio 的資料夾裡，請選擇其他位置".into()));
    }

    match req.content {
        Content::Full => {
            let source = chosen.into_iter().next().expect("checked above");
            let ext = extension_for(req.format, &source.info.extension);
            if lower_ext(&req.path).as_deref() != Some(ext.as_str()) {
                return Err(AppError::InvalidInput(format!("檔名的副檔名應為 .{ext}")));
            }
            Ok(vec![(source, dest)])
        }
        Content::Tracks => {
            let mut taken = HashSet::new();
            Ok(chosen
                .into_iter()
                .map(|s| {
                    let ext = extension_for(req.format, &s.info.extension);
                    let target = unique_target(&folder, &s.info.stem, &ext, &mut taken);
                    (s, target)
                })
                .collect())
        }
    }
}

/// Checks a request before it is queued, so problems show in the dialog.
pub fn check(paths: &AppPaths, c: &Connection, req: &AudioExportRequest) -> AppResult<()> {
    prepare(paths, c, req).map(|_| ())
}

fn partial(target: &Path) -> PathBuf {
    let mut name = target.file_name().unwrap_or_default().to_os_string();
    name.push(".partial");
    target.with_file_name(name)
}

fn finish(tmp: &Path, target: &Path) -> AppResult<()> {
    fs::rename(tmp, target).map_err(|e| {
        let _ = fs::remove_file(tmp);
        AppError::coded("EXPORT_WRITE_FAILED", format!("無法儲存檔案（檔案可能正被其他程式開啟）：{e}"))
    })
}

/// Copy `src` to `target` through a temporary file, in chunks so the job
/// can report progress and stop.
fn copy_file(src: &Path, target: &Path, cancel: &AtomicBool, on_progress: &mut dyn FnMut(f64)) -> AppResult<()> {
    let tmp = partial(target);
    let copied = (|| -> AppResult<()> {
        let mut from = File::open(src)?;
        let total = from.metadata()?.len().max(1);
        let mut to = File::create(&tmp)?;
        let mut buf = vec![0u8; COPY_CHUNK];
        let mut done = 0u64;
        loop {
            if cancel.load(Ordering::Relaxed) {
                return Err(crate::jobs::cancelled());
            }
            let n = from.read(&mut buf)?;
            if n == 0 {
                break;
            }
            to.write_all(&buf[..n])?;
            done += n as u64;
            on_progress((done as f64 / total as f64).min(1.0));
        }
        to.sync_all()?;
        Ok(())
    })();
    if let Err(e) = copied {
        let _ = fs::remove_file(&tmp);
        return Err(e);
    }
    finish(&tmp, target)
}

/// Convert `src` to the request's MP3 or M4A at `target`, through a temporary file.
fn encode(
    dir: &Path,
    source: &Source,
    target: &Path,
    req: &AudioExportRequest,
    title: &str,
    cancel: &AtomicBool,
    on_progress: &mut dyn FnMut(f64),
) -> AppResult<()> {
    let tmp = partial(target);
    let format = req.format;
    let bitrate = format!("{}k", req.bitrate());
    let mut cmd = ffmpeg::ffmpeg_command(dir);
    cmd.arg("-i")
        .arg(&source.path)
        .args(["-map", "0:a:0", "-vn", "-sn", "-dn", "-map_metadata", "-1", "-metadata"])
        .arg(format!("title={title}"));
    if format == AudioFormat::Mp3 {
        // LAME takes at most two channels at 48 kHz.
        if source.channels.is_some_and(|ch| ch > 2) {
            cmd.args(["-ac", "2"]);
        }
        if source.sample_rate.is_some_and(|r| r > 48_000) {
            cmd.args(["-ar", "48000"]);
        }
        cmd.args(["-c:a", "libmp3lame", "-b:a", &bitrate, "-id3v2_version", "3", "-f", "mp3"]);
    } else {
        cmd.args(["-c:a", "aac", "-b:a", &bitrate, "-movflags", "+faststart", "-f", "ipod"]);
    }
    cmd.arg(&tmp);
    let expected = source.info.duration_ms.and_then(|d| u64::try_from(d).ok());
    match ffmpeg::run(cmd, expected, cancel, on_progress) {
        Ok(Ran::Done) => {}
        Ok(Ran::Failed) => {
            let _ = fs::remove_file(&tmp);
            return Err(ffmpeg::failure(
                target,
                AppError::coded("AUDIO_ENCODE_FAILED", "無法轉換這個音檔的格式，檔案可能已損毀"),
            ));
        }
        Err(e) => {
            let _ = fs::remove_file(&tmp);
            return Err(e);
        }
    }
    finish(&tmp, target)
}

/// Runs the audio half of the `export` job.
pub struct AudioExporter {
    pub db: Arc<Db>,
    pub paths: AppPaths,
    pub resource_dir: Option<PathBuf>,
}

impl AudioExporter {
    pub fn run(&self, ctx: &JobContext, req: AudioExportRequest) -> AppResult<()> {
        let (title, files) = self.db.with(|c| {
            let title: String = c
                .query_row("SELECT title FROM meetings WHERE id = ?1", [&req.meeting_id], |r| r.get(0))
                .optional()?
                .ok_or_else(|| AppError::NotFound("會議".into()))?;
            Ok((title, prepare(&self.paths, c, &req)?))
        })?;
        let dir = match req.format {
            AudioFormat::Original => None,
            _ => Some(ffmpeg::require(self.resource_dir.as_deref())?),
        };
        // Copies take as long as the bytes, conversions as the audio.
        let weight = |s: &Source| {
            let w = match req.format {
                AudioFormat::Original => s.info.size_bytes,
                _ => s.info.duration_ms,
            };
            w.filter(|&w| w > 0).map_or(1.0, |w| w as f64)
        };
        let total: f64 = files.iter().map(|(s, _)| weight(s)).sum();
        let stage = if dir.is_some() { "audio_encode" } else { "audio_copy" };
        let mut done = 0.0;
        ctx.progress(stage, Some(0.0));
        for (source, target) in &files {
            ctx.check_cancelled()?;
            let share = weight(source) / total;
            let mut report = |p: f64| ctx.progress(stage, Some(done + share * p));
            match &dir {
                None => copy_file(&source.path, target, ctx.cancel_flag(), &mut report)?,
                Some(dir) => encode(dir, source, target, &req, &title, ctx.cancel_flag(), &mut report)?,
            }
            done += share;
        }
        tracing::info!(format = ?req.format, files = files.len(), "meeting audio exported");
        Ok(())
    }
}

#[cfg(test)]
mod tests;
