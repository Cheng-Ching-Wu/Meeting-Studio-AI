use std::time::{Duration, Instant};

use super::*;
use crate::jobs::{JobEvent, JobView};
use crate::recording::wav::WavWriter;
use crate::recording::writer::{ChunkEvent, chunk_file};

fn chunk(track: Track, seq: u32, rate: u32, channels: u16, frames: Option<u64>) -> ChunkRow {
    ChunkRow {
        track,
        seq,
        path: format!("meetings/m/recording/{}", chunk_file(track, seq)),
        sample_rate: rate,
        channels,
        start_frame: 0,
        frames,
    }
}

#[test]
fn stretch_rates_restore_the_wall_clock_length() {
    // Below 5 ms of difference nothing is done.
    assert_eq!(stretch(3_600_000_000_000, 3_600_004_000_000), None);
    // +50 ppm over two hours (the device ran fast): 360 ms too long.
    let file = 7_200_000_000_000u64;
    let rec = (file as f64 / (1.0 + 50e-6)) as u64;
    let (label, target) = stretch(file, rec).unwrap();
    assert_eq!(label, STRETCH_BASE);
    let frames_out = 345_600_000f64 * target as f64 / label as f64;
    let want = rec as f64 * 48_000.0 / 1e9;
    // Within 20 ms after two hours.
    assert!((frames_out - want).abs() < 960.0, "{frames_out} vs {want}");
    // A slow clock stretches the other way.
    assert!(stretch(1_000_000_000_000, 1_000_100_000_000).unwrap().1 > STRETCH_BASE);
    // 2% off is not a clock: left alone.
    assert_eq!(stretch(102_000_000_000, 100_000_000_000), None);
    assert_eq!(stretch(1_000_000_000, 0), None);
}

#[test]
fn the_stop_report_counts_only_when_it_matches_the_chunks() {
    let events = vec![
        json!({ "type": "pause" }),
        json!({ "type": "stop", "tracks": [
            { "track": "mic", "frames": 1000, "recordedNs": 5_000 },
            { "track": "system", "frames": null, "recordedNs": null }
        ]}),
    ];
    assert_eq!(reported_ns(&events, Track::Mic, 1000), Some(5_000));
    assert_eq!(reported_ns(&events, Track::Mic, 999), None);
    assert_eq!(reported_ns(&events, Track::System, 0), None);
    assert_eq!(reported_ns(&[], Track::Mic, 1000), None);
}

#[test]
fn chunks_are_grouped_by_format_and_measured() {
    let rows = [
        chunk(Track::Mic, 1, 48_000, 2, Some(96_000)),
        chunk(Track::Mic, 2, 48_000, 2, Some(48_000)),
        chunk(Track::Mic, 3, 16_000, 1, Some(16_000)),
        chunk(Track::Mic, 4, 48_000, 2, Some(4_800)),
    ];
    let refs: Vec<&ChunkRow> = rows.iter().collect();
    let r = runs(&refs, |p| Ok(PathBuf::from(p))).unwrap();
    assert_eq!(r.iter().map(|r| (r.sample_rate, r.files.len())).collect::<Vec<_>>(), [(48_000, 2), (16_000, 1), (48_000, 1)]);
    assert_eq!(file_ns(&refs), 4_100_000_000);
}

#[test]
fn filter_graph_joins_corrects_and_mixes() {
    let run = |rate, channels| Run { sample_rate: rate, channels, files: vec![PathBuf::from("x")] };
    let mic = TrackPlan {
        track: Track::Mic,
        runs: vec![run(48_000, 2), run(16_000, 1)],
        file_ns: 1,
        recorded_ns: Some(1),
        stretch: Some((960_000, 959_952)),
    };
    let sys = TrackPlan { track: Track::System, runs: vec![run(44_100, 2)], file_ns: 1, recorded_ns: None, stretch: None };
    let g = filter_graph(&[mic.clone(), sys]);
    assert_eq!(
        g,
        "[0:a]aresample=48000,aformat=sample_fmts=s16:channel_layouts=stereo[mic0];\
         [1:a]aresample=48000,aformat=sample_fmts=s16:channel_layouts=stereo[mic1];\
         [mic0][mic1]concat=n=2:v=0:a=1[miccat];\
         [miccat]asplit=2[raw_mic][micm];\
         [micm]aformat=channel_layouts=mono,aresample=48000,asetrate=960000,aresample=959952,asetrate=48000[micx];\
         [2:a]aresample=44100,aformat=sample_fmts=s16:channel_layouts=stereo[sys0];\
         [sys0]asplit=2[raw_sys][sysm];\
         [sysm]aformat=channel_layouts=mono,aresample=48000[sysx];\
         [micx][sysx]amix=inputs=2:duration=longest:normalize=0,alimiter=limit=0.95:level=0:latency=1,aformat=sample_fmts=s16[mix]"
    );
    let alone = TrackPlan { runs: vec![run(48_000, 1)], stretch: None, ..mic };
    assert_eq!(
        filter_graph(&[alone]),
        "[0:a]aresample=48000,aformat=sample_fmts=s16:channel_layouts=mono[mic0];\
         [mic0]asplit=2[raw_mic][micm];\
         [micm]aformat=channel_layouts=mono,aresample=48000[micx];\
         [micx]aformat=sample_fmts=s16[mix]"
    );
}

#[test]
fn concat_lists_quote_paths() {
    let list = concat_list(&[PathBuf::from(r"C:\data\it's\chunk-0001.wav")]);
    assert_eq!(list, "ffconcat version 1.0\nfile 'C:/data/it'\\''s/chunk-0001.wav'\n");
}

#[test]
fn titles_use_local_time() {
    let (title, date) = default_title("2026-12-14T06:30:00.000Z");
    let local = chrono::DateTime::parse_from_rfc3339("2026-12-14T06:30:00Z").unwrap().with_timezone(&chrono::Local);
    assert_eq!(title, format!("錄音 {}", local.format("%Y-%m-%d %H:%M")));
    assert_eq!(date, local.format("%Y-%m-%d").to_string());
}

// -- the whole job, with the development FFmpeg --------------------------

struct Fixture {
    _dir: tempfile::TempDir,
    paths: AppPaths,
    db: Arc<Db>,
    queue: Arc<JobQueue>,
}

fn fixture() -> Option<Fixture> {
    ffmpeg::locate(None)?;
    let dir = tempfile::tempdir().unwrap();
    let paths = AppPaths::new(dir.path().to_path_buf());
    paths.ensure().unwrap();
    let db = Arc::new(Db::open(&dir.path().join("t.db")).unwrap());
    let queue = JobQueue::new(db.clone(), Box::new(|_: &JobEvent| {})).unwrap();
    queue.register(JobKind::Import, Arc::new(FinalizeJob { db: db.clone(), paths: paths.clone(), resource_dir: None }));
    queue.start();
    Some(Fixture { _dir: dir, paths, db, queue })
}

/// A closed chunk of a 440 Hz tone, with its row.
fn write_chunk(f: &Fixture, session: &str, meeting: &str, track: Track, seq: u32, (rate, channels): (u32, u16), secs: f64) -> u64 {
    let rel = chunk_file(track, seq);
    let path = store::recording_dir(&f.paths, meeting).join(&rel);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mut w = WavWriter::create(&path, rate, channels).unwrap();
    let frames = (rate as f64 * secs) as u64;
    let samples: Vec<i16> = (0..frames)
        .flat_map(|i| {
            let v = ((i as f64 * 440.0 * std::f64::consts::TAU / rate as f64).sin() * 8000.0) as i16;
            std::iter::repeat_n(v, channels as usize)
        })
        .collect();
    w.write(&samples).unwrap();
    assert_eq!(w.finish().unwrap(), frames);
    let ev = ChunkEvent { track, seq, file: rel, sample_rate: rate, channels, start_frame: 0, frames: Some(frames) };
    f.db.with(|c| store::record_chunk(c, session, meeting, &ev)).unwrap();
    frames
}

fn wait(q: &JobQueue, id: &str) -> JobView {
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        let j = q.get(id).unwrap();
        if matches!(j.status.as_str(), "succeeded" | "failed" | "cancelled") {
            return j;
        }
        assert!(Instant::now() < deadline, "finalize stuck in {}", j.status);
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn count(db: &Db, sql: &str) -> i64 {
    db.with(|c| Ok(c.query_row(sql, [], |r| r.get(0))?)).unwrap()
}

#[test]
fn finalize_creates_the_meeting_and_removes_the_chunks() {
    let Some(f) = fixture() else { return };
    f.db.with(|c| {
        store::create(c, "s1", "m1", None, None)?;
        settings::set(c, "recording.auto_transcribe", &json!(true))?;
        // A new database defaults to cloud, which needs consent to upload on its own.
        settings::set(c, crate::cloud_asr::MODE_KEY, &json!("local"))
    })
    .unwrap();
    // The mic changed format halfway (a Bluetooth headset switching mode)
    // and its clock ran 1000 ppm fast; the system track is shorter.
    let a = write_chunk(&f, "s1", "m1", Track::Mic, 1, (48_000, 2), 2.0);
    let b = write_chunk(&f, "s1", "m1", Track::Mic, 2, (16_000, 1), 1.0);
    let s = write_chunk(&f, "s1", "m1", Track::System, 1, (44_100, 2), 2.5);
    f.db.with(|c| {
        store::add_event(c, "s1", &json!({ "type": "stop", "tracks": [
            { "track": "mic", "frames": a + b, "recordedNs": 2_997_000_000u64 },
            { "track": "system", "frames": s, "recordedNs": 2_500_000_000u64 }
        ]}))?;
        store::set_status(c, "s1", Status::Interrupted, None)
    })
    .unwrap();

    let job = f.queue.enqueue(JobKind::Import, None, None, &json!({ "sessionId": "s1" })).unwrap();
    let done = wait(&f.queue, &job.id);
    assert_eq!(done.status, "succeeded", "{:?}", done.error_message);
    assert_eq!(done.meeting_id.as_deref(), Some("m1"));

    let session = f.db.with(|c| store::get(c, "s1")).unwrap();
    assert_eq!(session.status, "done");
    let (title, duration, status): (String, i64, String) = f
        .db
        .with(|c| {
            Ok(c.query_row("SELECT title, duration_ms, transcript_status FROM meetings WHERE id = 'm1'", [], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?))
            })?)
        })
        .unwrap();
    assert!(title.starts_with("錄音 "));
    // The mic, stretched to its wall-clock 2.997 s, is the longer track.
    assert!((2990..=3004).contains(&duration), "{duration}");
    assert_eq!(status, "queued");
    assert_eq!(count(&f.db, "SELECT count(*) FROM processing_jobs WHERE kind = 'transcribe' AND meeting_id = 'm1'"), 1);
    assert_eq!(count(&f.db, "SELECT count(*) FROM audio_files WHERE meeting_id = 'm1'"), 3);

    let dir = ffmpeg::locate(None).unwrap().0;
    let audio = crate::meetings::meeting_dir(&f.paths, "m1").join("audio");
    let mix = ffmpeg::probe(&dir, &audio.join("recording_mix.flac")).unwrap();
    assert_eq!((mix.sample_rate, mix.channels), (Some(48_000), Some(1)));
    let mic = ffmpeg::probe(&dir, &audio.join("recording_mic.flac")).unwrap();
    assert_eq!((mic.sample_rate, mic.channels), (Some(48_000), Some(2)));
    // Raw tracks are kept as recorded: 2 s + 1 s, no drift correction.
    assert!((2990..=3010).contains(&mic.duration_ms.unwrap()), "{:?}", mic.duration_ms);
    assert!(!store::recording_dir(&f.paths, "m1").exists());
    assert!(!audio.join("recording_mix.flac.partial").exists());

    // The recorded meeting plays and transcribes from the mix.
    let (src, _) = f.db.with(|c| crate::meetings::original_audio(&f.paths, c, "m1")).unwrap();
    assert!(src.ends_with("recording_mix.flac"));
}

#[test]
fn a_failed_finalize_keeps_the_chunks_for_a_retry() {
    let Some(f) = fixture() else { return };
    f.db.with(|c| store::create(c, "s2", "m2", None, None)).unwrap();
    write_chunk(&f, "s2", "m2", Track::Mic, 1, (48_000, 1), 0.5);
    let missing = ChunkEvent {
        track: Track::Mic,
        seq: 2,
        file: chunk_file(Track::Mic, 2),
        sample_rate: 48_000,
        channels: 1,
        start_frame: 24_000,
        frames: Some(100),
    };
    f.db.with(|c| {
        store::record_chunk(c, "s2", "m2", &missing)?;
        store::set_status(c, "s2", Status::Interrupted, None)
    })
    .unwrap();

    let job = f.queue.enqueue(JobKind::Import, None, None, &json!({ "sessionId": "s2" })).unwrap();
    let done = wait(&f.queue, &job.id);
    assert_eq!(done.status, "failed");
    assert_eq!(done.error_code.as_deref(), Some("RECORDING_CHUNK_MISSING"));
    let s = f.db.with(|c| store::get(c, "s2")).unwrap();
    assert_eq!(s.status, "interrupted");
    assert!(s.error_message.is_some());
    assert_eq!(count(&f.db, "SELECT count(*) FROM meetings"), 0);
    assert!(store::recording_dir(&f.paths, "m2").join("mic/chunk-0001.wav").exists());

    // Restore the missing chunk: the next attempt goes through.
    write_chunk(&f, "s2", "m2", Track::Mic, 2, (48_000, 1), 0.5);
    f.queue.retry(&job.id).unwrap();
    let again = wait(&f.queue, &job.id);
    assert_eq!(again.status, "succeeded", "{:?}", again.error_message);
    assert_eq!(f.db.with(|c| store::get(c, "s2")).unwrap().status, "done");
    // Without the setting nothing is transcribed automatically.
    assert_eq!(count(&f.db, "SELECT count(*) FROM processing_jobs WHERE kind = 'transcribe'"), 0);
}

#[test]
fn a_session_is_finalized_once() {
    let Some(f) = fixture() else { return };
    f.db.with(|c| {
        store::create(c, "s3", "m3", None, None)?;
        store::set_status(c, "s3", Status::Finalizing, None)
    })
    .unwrap();
    let job = f.queue.enqueue(JobKind::Import, None, None, &json!({ "sessionId": "s3" })).unwrap();
    let done = wait(&f.queue, &job.id);
    assert_eq!(done.error_code.as_deref(), Some(BUSY));
    // The run that owns it is not disturbed.
    assert_eq!(f.db.with(|c| store::get(c, "s3")).unwrap().status, "finalizing");
}
