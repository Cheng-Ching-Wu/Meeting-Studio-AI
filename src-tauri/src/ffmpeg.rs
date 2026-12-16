//! FFmpeg: finding it, reading what an audio file contains, and decoding it
//! for recognition. Audio is decoded with the FFmpeg command-line tools
//! (Phase 0 4.5), so all that matters is a working `ffmpeg.exe` and
//! `ffprobe.exe` side by side. Nothing here downloads anything.

use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::Duration;

use serde::Serialize;
use serde_json::Value;

use crate::error::{AppError, AppResult};

/// Recognition input: 16 kHz mono 16-bit PCM.
pub const ASR_SAMPLE_RATE: u32 = 16_000;
/// Far-field recordings are too quiet for the VAD without this (PHASE0 4.15 A).
const ASR_FILTERS: &str = "highpass=f=80,loudnorm=I=-20";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum FfmpegSource {
    /// `MEETING_STUDIO_FFMPEG_DIR`.
    Override,
    /// Shipped with the installer.
    Bundled,
    /// The repository's `.tools/ffmpeg` (debug builds only).
    Development,
    /// Found on `PATH`.
    SystemPath,
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "state", rename_all = "camelCase")]
pub enum FfmpegStatus {
    #[serde(rename_all = "camelCase")]
    Ready { version: String, dir: String, source: FfmpegSource },
    #[serde(rename_all = "camelCase")]
    NotFound { message: String },
    /// Found, but it does not run.
    #[serde(rename_all = "camelCase")]
    Broken { dir: String, source: FfmpegSource, message: String },
}

fn has_tools(dir: &Path) -> bool {
    dir.join("ffmpeg.exe").is_file() && dir.join("ffprobe.exe").is_file()
}

/// Folders to look in, best first.
fn candidates(resource_dir: Option<&Path>) -> Vec<(PathBuf, FfmpegSource)> {
    let mut out = Vec::new();
    if let Some(dir) = std::env::var_os("MEETING_STUDIO_FFMPEG_DIR") {
        out.push((PathBuf::from(dir), FfmpegSource::Override));
    }
    if let Some(res) = resource_dir {
        out.push((res.join("ffmpeg"), FfmpegSource::Bundled));
    }
    if cfg!(debug_assertions) {
        // .tools/ffmpeg/<release name>/bin
        let tools = Path::new(env!("CARGO_MANIFEST_DIR")).join("../.tools/ffmpeg");
        if let Ok(entries) = std::fs::read_dir(&tools) {
            let mut dirs: Vec<PathBuf> = entries.flatten().map(|e| e.path().join("bin")).collect();
            dirs.sort();
            out.extend(dirs.into_iter().rev().map(|d| (d, FfmpegSource::Development)));
        }
    }
    if let Some(path) = std::env::var_os("PATH") {
        out.extend(std::env::split_paths(&path).map(|d| (d, FfmpegSource::SystemPath)));
    }
    out
}

pub fn locate(resource_dir: Option<&Path>) -> Option<(PathBuf, FfmpegSource)> {
    candidates(resource_dir).into_iter().find(|(dir, _)| has_tools(dir)).map(|(dir, src)| {
        let dir = std::path::absolute(&dir).unwrap_or(dir);
        (dir, src)
    })
}

fn command(exe: &Path) -> Command {
    let mut cmd = Command::new(exe);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

/// "ffmpeg version n8.1.4-20-g... Copyright (c) ..." → "n8.1.4-20-g...".
pub fn parse_version(first_line: &str) -> Option<String> {
    let rest = first_line.split_once(" version ")?.1;
    let v = rest.split_whitespace().next()?;
    (!v.is_empty()).then(|| v.to_string())
}

fn run_version(exe: &Path) -> Result<String, String> {
    let out = command(exe).args(["-hide_banner", "-version"]).output().map_err(|e| format!("無法執行：{e}"))?;
    if !out.status.success() {
        return Err(format!("執行失敗（結束代碼 {}）", out.status.code().unwrap_or(-1)));
    }
    let text = String::from_utf8_lossy(&out.stdout);
    parse_version(text.lines().next().unwrap_or_default()).ok_or_else(|| "無法讀取版本".to_string())
}

/// The FFmpeg folder, or a clear error when there is none.
pub fn require(resource_dir: Option<&Path>) -> AppResult<PathBuf> {
    locate(resource_dir)
        .map(|(dir, _)| dir)
        .ok_or_else(|| AppError::coded("FFMPEG_MISSING", "找不到 FFmpeg，請到「系統設定」完成 FFmpeg 設定"))
}

/// What a file says about itself. The duration is the container's claim and
/// can be wrong (PHASE0 4.9); the decoded length is measured later.
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AudioProbe {
    /// e.g. "mov,mp4,m4a,3gp,3g2,mj2"; decides the real format, not the extension.
    pub format_name: String,
    pub codec: Option<String>,
    pub sample_rate: Option<u32>,
    pub channels: Option<u32>,
    pub duration_ms: Option<u64>,
}

fn unreadable() -> AppError {
    AppError::coded("AUDIO_UNREADABLE", "無法讀取這個檔案的音訊，檔案可能已損毀或不是支援的格式")
}

pub fn parse_probe(json: &[u8]) -> AppResult<AudioProbe> {
    let v: Value = serde_json::from_slice(json).map_err(|_| unreadable())?;
    let stream = v
        .get("streams")
        .and_then(Value::as_array)
        .and_then(|s| s.iter().find(|st| st.get("codec_type").and_then(Value::as_str) == Some("audio")))
        .ok_or_else(|| AppError::coded("AUDIO_NO_STREAM", "這個檔案沒有音訊"))?;
    let num = |x: Option<&Value>| -> Option<f64> {
        x.and_then(|x| x.as_str().and_then(|s| s.parse().ok()).or_else(|| x.as_f64()))
    };
    let duration = num(stream.get("duration")).or_else(|| num(v.pointer("/format/duration")));
    Ok(AudioProbe {
        format_name: v.pointer("/format/format_name").and_then(Value::as_str).unwrap_or_default().to_string(),
        codec: stream.get("codec_name").and_then(Value::as_str).map(str::to_string),
        sample_rate: num(stream.get("sample_rate")).map(|r| r as u32),
        channels: stream.get("channels").and_then(Value::as_u64).map(|c| c as u32),
        duration_ms: duration.filter(|d| d.is_finite() && *d > 0.0).map(|d| (d * 1000.0).round() as u64),
    })
}

pub fn probe(dir: &Path, file: &Path) -> AppResult<AudioProbe> {
    let out = command(&dir.join("ffprobe.exe"))
        .args(["-v", "error", "-print_format", "json", "-show_format", "-show_streams"])
        .arg(file)
        .output()?;
    if !out.status.success() {
        // stderr names the file; log only the exit code.
        tracing::info!(code = out.status.code(), "ffprobe could not read a file");
        return Err(unreadable());
    }
    parse_probe(&out.stdout)
}

/// `ffmpeg` with the options every run here shares: quiet, no prompts,
/// overwrite, machine-readable progress on stdout.
pub fn ffmpeg_command(dir: &Path) -> Command {
    let mut cmd = command(&dir.join("ffmpeg.exe"));
    cmd.args(["-hide_banner", "-nostdin", "-v", "error", "-y", "-progress", "pipe:1", "-nostats"]);
    cmd
}

/// How an FFmpeg run ended, when it was not cancelled.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ran {
    Done,
    /// FFmpeg exited with an error; the caller chooses the message.
    Failed,
}

/// Run a command from [`ffmpeg_command`], reporting 0..1 progress against
/// `expected_ms` and killing it when `cancel` is set (then `cancelled()`).
/// FFmpeg's error text can name files, so only its length is logged.
pub fn run(
    cmd: Command,
    expected_ms: Option<u64>,
    cancel: &AtomicBool,
    on_progress: &mut dyn FnMut(f64),
) -> AppResult<Ran> {
    run_with_output(cmd, cancel, |line| {
        if let Some(total) = expected_ms.filter(|&ms| ms > 0)
            && let Some(us) = line.strip_prefix("out_time_us=").and_then(|n| n.trim().parse::<u64>().ok())
        {
            on_progress((us as f64 / 1000.0 / total as f64).min(1.0));
        }
    })
}

fn run_with_output(mut cmd: Command, cancel: &AtomicBool, mut on_line: impl FnMut(&str)) -> AppResult<Ran> {
    let mut child = cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn()?;

    // Lines arrive on a reader thread so the cancel flag can be checked
    // while FFmpeg is quiet.
    let stdout = child.stdout.take().ok_or_else(|| AppError::Internal("無法讀取 FFmpeg 輸出".into()))?;
    let mut stderr = child.stderr.take().ok_or_else(|| AppError::Internal("無法讀取 FFmpeg 輸出".into()))?;
    let (tx, rx) = mpsc::channel::<String>();
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            if tx.send(line).is_err() {
                break;
            }
        }
    });
    let err_reader = std::thread::spawn(move || {
        let mut s = String::new();
        let _ = stderr.read_to_string(&mut s);
        s.len()
    });

    let status = loop {
        if cancel.load(Ordering::Relaxed) {
            let _ = child.kill();
            let _ = child.wait();
            return Err(crate::jobs::cancelled());
        }
        match rx.recv_timeout(Duration::from_millis(200)) {
            Ok(line) => on_line(&line),
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => break child.wait()?,
        }
    };
    let err_len = err_reader.join().unwrap_or(0);
    if status.success() {
        Ok(Ran::Done)
    } else {
        tracing::warn!(code = status.code(), stderr_len = err_len, "ffmpeg run failed");
        Ok(Ran::Failed)
    }
}

/// Quiet intervals on the actual upload audio, in milliseconds.
pub(crate) fn silence_ranges(
    dir: &Path,
    src: &Path,
    duration_ms: u64,
    cancel: &AtomicBool,
) -> AppResult<Vec<(u64, u64)>> {
    let mut cmd = command(&dir.join("ffmpeg.exe"));
    cmd.args(["-hide_banner", "-nostdin", "-v", "error", "-i"])
        .arg(src)
        .args([
            "-map", "0:a:0", "-af", "silencedetect=noise=-35dB:d=0.3,ametadata=mode=print:file=-", "-f", "null", "-",
        ]);
    let mut ranges = Vec::new();
    let mut start = None;
    let parse_ms = |value: &str| {
        value.trim().parse::<f64>().ok().filter(|s| s.is_finite())
            .map(|s| ((s * 1000.0).round() as u64).min(duration_ms))
    };
    let outcome = run_with_output(cmd, cancel, |line| {
        if let Some(value) = line.strip_prefix("lavfi.silence_start=") {
            start = parse_ms(value);
        } else if let Some(value) = line.strip_prefix("lavfi.silence_end=")
            && let (Some(start), Some(end)) = (start.take(), parse_ms(value))
            && start < end
        {
            ranges.push((start, end));
        }
    })?;
    if outcome == Ran::Failed {
        return Err(AppError::coded("SILENCE_DETECTION_FAILED", "無法偵測音訊的靜音區間"));
    }
    // FFmpeg emits end metadata on the first frame after a silence.
    if let Some(start) = start.filter(|&start| start < duration_ms) {
        ranges.push((start, duration_ms));
    }
    Ok(ranges)
}

/// Below this much free space where FFmpeg was writing, a failed run is
/// put down to the disk rather than the input.
const LOW_SPACE_BYTES: u64 = 64 << 20;

/// The error for a failed run that wrote to `output`: a full disk if that is
/// the likely reason, otherwise `otherwise`.
pub fn failure(output: &Path, otherwise: AppError) -> AppError {
    let dir = output.parent().unwrap_or(output);
    match crate::hardware::free_space(dir) {
        Some(free) if free < LOW_SPACE_BYTES => AppError::disk_full(),
        _ => otherwise,
    }
}

/// Decode `src` into the recognition input at `dst`: first audio stream (or
/// one channel of it), high-pass + loudness normalisation, 16 kHz mono
/// PCM16 WAV. `on_progress` gets 0..1 when the length is known. Written to a
/// temporary name first, so `dst` is either complete or absent.
pub fn decode_for_asr(
    dir: &Path,
    src: &Path,
    dst: &Path,
    channel: Option<u32>,
    expected_ms: Option<u64>,
    cancel: &AtomicBool,
    on_progress: &mut dyn FnMut(f64),
) -> AppResult<()> {
    let tmp = dst.with_extension("wav.partial");
    let filters = match channel {
        Some(c) => format!("pan=mono|c0=c{c},{ASR_FILTERS}"),
        None => ASR_FILTERS.to_string(),
    };
    let mut cmd = ffmpeg_command(dir);
    cmd.args(["-i"])
        .arg(src)
        .args(["-map", "0:a:0", "-vn", "-sn", "-dn", "-af", &filters, "-ac", "1", "-ar"])
        .arg(ASR_SAMPLE_RATE.to_string())
        .args(["-c:a", "pcm_s16le", "-map_metadata", "-1", "-fflags", "+bitexact"])
        .args(["-f", "wav"])
        .arg(&tmp);
    let outcome = run(cmd, expected_ms, cancel, on_progress);
    match outcome {
        Ok(Ran::Done) => {}
        Ok(Ran::Failed) => {
            let _ = std::fs::remove_file(&tmp);
            return Err(failure(dst, AppError::coded("DECODE_FAILED", "FFmpeg 無法解碼這個檔案，檔案可能已損毀")));
        }
        Err(e) => {
            let _ = std::fs::remove_file(&tmp);
            return Err(e);
        }
    }
    std::fs::rename(&tmp, dst)?;
    Ok(())
}

/// The recognition input as 16 kHz mono Opus for cloud transcription: about
/// 14 MB an hour, far under every provider's upload limit.
pub fn encode_for_upload(
    dir: &Path,
    src: &Path,
    dst: &Path,
    expected_ms: Option<u64>,
    cancel: &AtomicBool,
    on_progress: &mut dyn FnMut(f64),
) -> AppResult<()> {
    encode_upload(dir, src, dst, None, expected_ms, cancel, on_progress)
}

/// One stretch of the recognition input, encoded like `encode_for_upload`
/// (re-recognising a single segment in the cloud).
pub fn encode_range_for_upload(dir: &Path, src: &Path, dst: &Path, start_ms: i64, end_ms: i64, cancel: &AtomicBool) -> AppResult<()> {
    let length = (end_ms - start_ms).max(0) as u64;
    encode_upload(dir, src, dst, Some((start_ms.max(0) as u64, length)), Some(length), cancel, &mut |_| {})
}

fn encode_upload(
    dir: &Path,
    src: &Path,
    dst: &Path,
    range: Option<(u64, u64)>,
    expected_ms: Option<u64>,
    cancel: &AtomicBool,
    on_progress: &mut dyn FnMut(f64),
) -> AppResult<()> {
    let tmp = dst.with_extension("ogg.partial");
    let mut cmd = ffmpeg_command(dir);
    if let Some((start, length)) = range {
        let seconds = |ms: u64| format!("{}.{:03}", ms / 1000, ms % 1000);
        cmd.args(["-ss", &seconds(start), "-t", &seconds(length)]);
    }
    cmd.args(["-i"])
        .arg(src)
        .args(["-map", "0:a:0", "-vn", "-ac", "1", "-ar"])
        .arg(ASR_SAMPLE_RATE.to_string())
        .args(["-c:a", "libopus", "-b:a", "32k", "-application", "voip", "-map_metadata", "-1", "-f", "ogg"])
        .arg(&tmp);
    let outcome = run(cmd, expected_ms, cancel, on_progress);
    match outcome {
        Ok(Ran::Done) => {}
        Ok(Ran::Failed) => {
            let _ = std::fs::remove_file(&tmp);
            return Err(failure(dst, AppError::coded("ENCODE_FAILED", "無法壓縮要上傳的音訊")));
        }
        Err(e) => {
            let _ = std::fs::remove_file(&tmp);
            return Err(e);
        }
    }
    std::fs::rename(&tmp, dst)?;
    Ok(())
}

/// Where the samples of a WAV file are: (byte offset, byte length) of its
/// data chunk. FFmpeg leaves the size unset when it writes to a pipe; the
/// rest of the file is the data then.
pub fn wav_data(path: &Path) -> AppResult<(u64, u64)> {
    let bytes_total = std::fs::metadata(path)?.len();
    let mut f = std::fs::File::open(path)?;
    let mut head = [0u8; 12];
    f.read_exact(&mut head)?;
    if &head[0..4] != b"RIFF" || &head[8..12] != b"WAVE" {
        return Err(AppError::Internal("辨識用音訊格式錯誤".into()));
    }
    let mut pos: u64 = 12;
    loop {
        let mut chunk = [0u8; 8];
        f.read_exact(&mut chunk)?;
        let size = u32::from_le_bytes([chunk[4], chunk[5], chunk[6], chunk[7]]) as u64;
        pos += 8;
        if &chunk[0..4] == b"data" {
            let available = bytes_total.saturating_sub(pos);
            let data = if size == 0xFFFF_FFFF { available } else { size.min(available) };
            return Ok((pos, data));
        }
        let skip = size + (size & 1);
        std::io::copy(&mut (&mut f).take(skip), &mut std::io::sink())?;
        pos += skip;
    }
}

/// Length of a PCM16 mono WAV in milliseconds, from its data chunk.
pub fn wav_duration_ms(path: &Path, sample_rate: u32) -> AppResult<u64> {
    let (_, data) = wav_data(path)?;
    Ok(data / 2 * 1000 / sample_rate as u64)
}

/// Locate FFmpeg and check that both tools actually run.
pub fn status(resource_dir: Option<&Path>) -> FfmpegStatus {
    let Some((dir, source)) = locate(resource_dir) else {
        return FfmpegStatus::NotFound { message: "找不到 FFmpeg（需要 ffmpeg.exe 與 ffprobe.exe）".into() };
    };
    let shown = dir.display().to_string();
    let checked = run_version(&dir.join("ffmpeg.exe")).and_then(|v| run_version(&dir.join("ffprobe.exe")).map(|_| v));
    match checked {
        Ok(version) => FfmpegStatus::Ready { version, dir: shown, source },
        Err(message) => {
            tracing::warn!(?source, "ffmpeg found but does not run: {message}");
            FfmpegStatus::Broken { dir: shown, source, message }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_line() {
        assert_eq!(
            parse_version("ffmpeg version n8.1-latest-win64-lgpl-shared-8.1 Copyright (c) 2000-2025").as_deref(),
            Some("n8.1-latest-win64-lgpl-shared-8.1")
        );
        assert_eq!(parse_version("ffprobe version 7.1 Copyright").as_deref(), Some("7.1"));
        assert_eq!(parse_version("garbage"), None);
    }

    #[test]
    fn needs_both_tools() {
        let dir = tempfile::tempdir().unwrap();
        assert!(!has_tools(dir.path()));
        std::fs::write(dir.path().join("ffmpeg.exe"), b"").unwrap();
        assert!(!has_tools(dir.path()));
        std::fs::write(dir.path().join("ffprobe.exe"), b"").unwrap();
        assert!(has_tools(dir.path()));
    }

    #[test]
    fn probe_output() {
        let json = br#"{"streams":[{"codec_type":"video","codec_name":"h264"},
            {"codec_type":"audio","codec_name":"aac","sample_rate":"48000","channels":2,"duration":"39.680000"}],
            "format":{"format_name":"mov,mp4,m4a,3gp,3g2,mj2","duration":"40.1"}}"#;
        let p = parse_probe(json).unwrap();
        assert_eq!(p.codec.as_deref(), Some("aac"));
        assert_eq!((p.sample_rate, p.channels, p.duration_ms), (Some(48000), Some(2), Some(39680)));
        assert!(p.format_name.starts_with("mov"));

        let no_audio = br#"{"streams":[{"codec_type":"video"}],"format":{"format_name":"mp4"}}"#;
        assert_eq!(parse_probe(no_audio).unwrap_err().code(), "AUDIO_NO_STREAM");
        // stream without duration: fall back to the container
        let fmt_only = br#"{"streams":[{"codec_type":"audio","codec_name":"mp3"}],"format":{"format_name":"mp3","duration":"1.5"}}"#;
        assert_eq!(parse_probe(fmt_only).unwrap().duration_ms, Some(1500));
        assert_eq!(parse_probe(b"garbage").unwrap_err().code(), "AUDIO_UNREADABLE");
    }

    #[test]
    fn wav_length_from_data_chunk() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("a.wav");
        let samples = 16_000 * 3 / 2; // 1.5 s
        let mut b = Vec::new();
        b.extend_from_slice(b"RIFF");
        b.extend_from_slice(&0u32.to_le_bytes());
        b.extend_from_slice(b"WAVEfmt ");
        b.extend_from_slice(&16u32.to_le_bytes());
        b.extend_from_slice(&[1, 0, 1, 0]);
        b.extend_from_slice(&16_000u32.to_le_bytes());
        b.extend_from_slice(&32_000u32.to_le_bytes());
        b.extend_from_slice(&[2, 0, 16, 0]);
        b.extend_from_slice(b"LIST");
        b.extend_from_slice(&3u32.to_le_bytes());
        b.extend_from_slice(&[0, 0, 0, 0]); // odd size + pad byte
        b.extend_from_slice(b"data");
        b.extend_from_slice(&0xFFFF_FFFFu32.to_le_bytes()); // unset by a streaming writer
        b.extend(std::iter::repeat_n(0u8, samples * 2));
        std::fs::write(&p, b).unwrap();
        assert_eq!(wav_duration_ms(&p, 16_000).unwrap(), 1500);
    }

    /// Real decode of a generated tone, when the development FFmpeg is present.
    #[test]
    fn decodes_and_cancels_if_present() {
        let Some((dir, _)) = locate(None) else { return };
        let tmp = tempfile::tempdir().unwrap();
        let src = tmp.path().join("tone.m4a");
        let ok = command(&dir.join("ffmpeg.exe"))
            .args(["-v", "error", "-f", "lavfi", "-i", "sine=frequency=440:duration=3", "-ac", "2"])
            .arg(&src)
            .status()
            .unwrap();
        assert!(ok.success());
        let probe = probe(&dir, &src).unwrap();
        assert_eq!(probe.channels, Some(2));
        let dst = tmp.path().join("in.wav");
        let mut last = 0.0;
        decode_for_asr(&dir, &src, &dst, Some(1), probe.duration_ms, &AtomicBool::new(false), &mut |p| last = p).unwrap();
        let ms = wav_duration_ms(&dst, ASR_SAMPLE_RATE).unwrap();
        assert!((2900..=3100).contains(&ms), "{ms}");
        assert!(last > 0.5);
        let cancelled = decode_for_asr(&dir, &src, &tmp.path().join("x.wav"), None, None, &AtomicBool::new(true), &mut |_| {});
        assert_eq!(cancelled.unwrap_err().code(), "CANCELLED");
        assert!(!tmp.path().join("x.wav").exists() && !tmp.path().join("x.wav.partial").exists());
    }

    #[test]
    fn finds_internal_and_trailing_silence_if_ffmpeg_is_present() {
        let Some((dir, _)) = locate(None) else { return };
        let tmp = tempfile::tempdir().unwrap();
        let src = tmp.path().join("pauses.wav");
        let signal = r"aevalsrc=if(between(t\,0.5\,1.2)+gte(t\,1.5)\,0\,0.1*sin(2*PI*440*t)):s=16000:d=2";
        let status = command(&dir.join("ffmpeg.exe"))
            .args(["-v", "error", "-f", "lavfi", "-i", signal])
            .arg(&src)
            .status()
            .unwrap();
        assert!(status.success());
        let ranges = silence_ranges(&dir, &src, 2000, &AtomicBool::new(false)).unwrap();
        assert_eq!(ranges, [(500, 1200), (1500, 2000)]);
    }

    /// In a debug build on a machine with `.tools/ffmpeg`, the real tools run.
    #[test]
    fn development_copy_runs_if_present() {
        if let Some((_, FfmpegSource::Development)) = locate(None) {
            assert!(matches!(status(None), FfmpegStatus::Ready { .. }));
        }
    }
}
