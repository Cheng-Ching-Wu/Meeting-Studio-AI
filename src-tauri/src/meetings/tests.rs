use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::pipeline::{Checkpoint, Pipeline, TranscribeJob, commit_transcript, pick_device};
use super::store::{self, TranscriptFile, save_transcript, speaker_label};
use super::*;
use crate::cloud_asr::ProviderId;
use crate::engine::{EngineManager, EngineState, Launch, ProbeReport};
use crate::jobs::{JobEvent, JobKind, JobQueue};
use crate::models::{ModelEvent, ModelManager};
use crate::summaries::{DetailLevel, SummaryOptions, SummaryRequest};

fn db() -> (Db, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    (Db::open(&dir.path().join("t.db")).unwrap(), dir)
}

fn add_meeting(db: &Db, id: &str) {
    db.with(|c| {
        c.execute("INSERT INTO meetings(id, title, meeting_date) VALUES (?1, 't', '2026-12-14')", [id])?;
        Ok(())
    })
    .unwrap();
}

fn transcript(v: Value) -> TranscriptFile {
    serde_json::from_value(v).unwrap()
}

fn sample() -> TranscriptFile {
    transcript(json!({
        "speakers": ["SPEAKER_02", "SPEAKER_00"],
        "segments": [
            {"start": 0.5, "end": 2.25, "speaker": "SPEAKER_02", "rawText": "大家好", "normalizedText": "大家好",
             "avgLogprob": -0.2, "noSpeechProb": 0.01, "overlap": false, "flags": {"aligned": "zh"}},
            {"start": 2.25, "end": 4.0, "speaker": "SPEAKER_00", "rawText": "开始吧", "normalizedText": "開始吧",
             "avgLogprob": -0.3, "noSpeechProb": 0.02, "overlap": true, "flags": {}},
            {"start": 5.0, "end": 9.0, "speaker": null, "rawText": "", "normalizedText": "",
             "avgLogprob": null, "noSpeechProb": null, "overlap": false, "flags": {"possibleMissed": true}}
        ]
    }))
}

#[test]
fn speaker_labels_run_past_z() {
    let labels: Vec<String> = [0, 1, 25, 26, 27, 51, 52, 701, 702].into_iter().map(speaker_label).collect();
    assert_eq!(labels, ["A", "B", "Z", "AA", "AB", "AZ", "BA", "ZZ", "AAA"]);
}

#[test]
fn auto_summary_and_transcription_checkpoint_commit_together() {
    let (db, _dir) = db();
    add_meeting(&db, "with-summary");
    let db = Arc::new(db);
    let queue = JobQueue::new(db.clone(), Box::new(|_| {})).unwrap();
    let options = SummaryOptions { model_id: "summary-qwen3-4b".into(), detail_level: DetailLevel::Brief, ..Default::default() };
    let settings = json!({ "language": { "requested": "zh" } });
    let job = queue.enqueue(JobKind::Transcribe, Some("with-summary"), None, &settings).unwrap();

    db.with(|c| {
        // Force the successor insert to fail, then verify that nothing was published.
        let mut checkpoint = Checkpoint::default();
        let error = commit_transcript(c, &job.id, "with-summary", &sample(), &settings, &mut checkpoint, Some(&options))
            .unwrap_err();
        assert_eq!(error.code(), "DB_ERROR");
        assert_eq!(c.query_row("SELECT count(*) FROM transcript_versions", [], |r| r.get::<_, i64>(0))?, 0);
        assert!(c.query_row(
            "SELECT checkpoint_json IS NULL FROM processing_jobs WHERE id = ?1", [&job.id], |r| r.get::<_, bool>(0),
        )?);

        c.execute(
            "INSERT INTO models(id, kind, name, provider, source) VALUES (?1, 'summary', 'Qwen3 4B', 'ollama', 'qwen3:4b')",
            [&options.model_id],
        )?;
        let (version, summary_job) = commit_transcript(c, &job.id, "with-summary", &sample(), &settings, &mut checkpoint, Some(&options))?;
        let summary_job = summary_job.unwrap();
        assert_eq!(summary_job.kind, JobKind::Summarize);
        assert_eq!(summary_job.status, "queued");
        let request: String = c.query_row("SELECT params_json FROM processing_jobs WHERE id = ?1", [&summary_job.id], |r| r.get(0))?;
        let request: SummaryRequest = serde_json::from_str(&request).unwrap();
        assert_eq!(request.meeting_id, "with-summary");
        assert_eq!(request.version_id, version);
        assert_eq!(request.options, options);
        let saved_checkpoint: String = c.query_row("SELECT checkpoint_json FROM processing_jobs WHERE id = ?1", [&job.id], |r| r.get(0))?;
        assert!(serde_json::from_str::<Checkpoint>(&saved_checkpoint).unwrap().done.iter().any(|stage| stage == "save"));
        Ok(())
    }).unwrap();
}

#[test]
fn cloud_auto_summary_is_queued_only_with_the_consent() {
    let (db, _dir) = db();
    add_meeting(&db, "cloud");
    let db = Arc::new(db);
    let queue = JobQueue::new(db.clone(), Box::new(|_| {})).unwrap();
    let options = SummaryOptions { model_id: "cloud-model".into(), ..Default::default() };
    let settings = json!({ "language": "zh" });
    db.with(|c| {
        c.execute(
            "INSERT INTO cloud_summary_models (id, name, provider, endpoint, model, context, output, revision)
             VALUES ('cloud-model','Cloud','open_ai','https://example.test/v1/chat/completions','m',4096,256,'r')",
            [],
        )?;
        Ok(())
    }).unwrap();
    for consent in [false, true] {
        db.with(|c| crate::db::settings::set(c, crate::summaries::cloud::AUTO_CONSENT_KEY, &json!(consent))).unwrap();
        let job = queue.enqueue(JobKind::Transcribe, Some("cloud"), None, &settings).unwrap();
        let (version, successor) = db
            .with(|c| commit_transcript(c, &job.id, "cloud", &sample(), &settings, &mut Checkpoint::default(), Some(&options)))
            .unwrap();
        assert_eq!(successor.is_some(), consent);
        if let Some(summary) = successor {
            assert_eq!(summary.kind, JobKind::Summarize);
            assert_eq!(summary.model_id, None);
            let params: String = db
                .with(|c| Ok(c.query_row("SELECT params_json FROM processing_jobs WHERE id = ?1", [&summary.id], |r| r.get(0))?))
                .unwrap();
            let params: Value = serde_json::from_str(&params).unwrap();
            assert_eq!(params["cloudAuto"], json!(true));
            assert_eq!(params["versionId"], json!(version));
        }
    }
}

#[test]
fn no_auto_summary_for_opt_out_or_empty_transcript() {
    let (db, _dir) = db();
    add_meeting(&db, "manual");
    add_meeting(&db, "silence");
    let db = Arc::new(db);
    let queue = JobQueue::new(db.clone(), Box::new(|_| {})).unwrap();
    let options = SummaryOptions { model_id: "summary-qwen3-4b".into(), detail_level: DetailLevel::Standard, ..Default::default() };
    let settings = json!({ "language": "zh" });
    let silence = transcript(json!({ "segments": [], "speakers": [] }));
    for (id, file, options) in [("manual", sample(), None), ("silence", silence, Some(&options))] {
        let job = queue.enqueue(JobKind::Transcribe, Some(id), None, &settings).unwrap();
        let (_, successor) = db.with(|c| commit_transcript(c, &job.id, id, &file, &settings, &mut Checkpoint::default(), options)).unwrap();
        assert!(successor.is_none());
    }
    assert!(queue.list().unwrap().iter().all(|job| job.kind == JobKind::Transcribe));
}

#[test]
fn saves_versions_without_touching_earlier_ones() {
    let (db, _dir) = db();
    add_meeting(&db, "m1");
    let v1 = db.with(|c| save_transcript(c, "m1", &sample(), None, &json!({"pipeline": 1}))).unwrap();

    db.with(|c| {
        let rows: Vec<(String, String, Option<String>, i64, i64, Option<String>)> = c
            .prepare(
                "SELECT s.raw_text, COALESCE(sp.label, '-'), s.normalized_text, s.start_ms, s.is_overlap, s.flags_json
                 FROM transcript_segments s LEFT JOIN speakers sp ON sp.id = s.speaker_id ORDER BY s.seq",
            )?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)))?
            .collect::<Result<_, _>>()?;
        assert_eq!(rows[0].1, "A"); // first speaker to talk is A
        assert_eq!(rows[1].1, "B");
        assert_eq!((rows[0].3, rows[1].3, rows[1].4), (500, 2250, 1));
        assert_eq!(rows[2].1, "-");
        assert_eq!(rows[2].2, None); // placeholder: no normalized text
        assert_eq!(rows[2].5.as_deref(), Some(r#"{"possibleMissed":true}"#));
        assert_eq!(rows[1].5, None);
        let status: String = c.query_row("SELECT transcript_status FROM meetings WHERE id = 'm1'", [], |r| r.get(0))?;
        assert_eq!(status, "done");
        Ok(())
    })
    .unwrap();

    // An edit in v1 survives a second run; v2 becomes current, with new speakers.
    db.with(|c| {
        c.execute("UPDATE transcript_segments SET edited_text = '大家早', is_edited = 1 WHERE version_id = ?1 AND seq = 1", [&v1])?;
        // The app inserts catalog rows at startup (ModelManager::sync_catalog).
        c.execute(
            "INSERT INTO models(id, kind, name, provider, source) VALUES ('asr-large-v3', 'asr', 'x', 'huggingface', 'x/y')",
            [],
        )?;
        Ok(())
    })
    .unwrap();
    let v2 = db.with(|c| save_transcript(c, "m1", &sample(), Some("asr-large-v3"), &json!({}))).unwrap();
    db.with(|c| {
        let versions: Vec<(String, i64, String, i64, Option<String>)> = c
            .prepare("SELECT id, version_no, source, is_current, parent_version_id FROM transcript_versions ORDER BY version_no")?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)))?
            .collect::<Result<_, _>>()?;
        assert_eq!(versions[0], (v1.clone(), 1, "asr".into(), 0, None));
        assert_eq!(versions[1], (v2.clone(), 2, "reprocess".into(), 1, Some(v1.clone())));
        let edited: String =
            c.query_row("SELECT edited_text FROM transcript_segments WHERE version_id = ?1 AND seq = 1", [&v1], |r| r.get(0))?;
        assert_eq!(edited, "大家早");
        let labels: Vec<String> =
            c.prepare("SELECT label FROM speakers ORDER BY label")?.query_map([], |r| r.get(0))?.collect::<Result<_, _>>()?;
        assert_eq!(labels, ["A", "B", "C", "D"]);
        Ok(())
    })
    .unwrap();
}

#[test]
fn save_refuses_a_deleted_meeting() {
    let (db, _dir) = db();
    let e = db.with(|c| save_transcript(c, "gone", &sample(), None, &json!({}))).unwrap_err();
    assert_eq!(e.code(), "NOT_FOUND");
}

#[test]
fn status_after_a_run_without_transcript() {
    let (db, _dir) = db();
    add_meeting(&db, "m1");
    let status = |db: &Db| -> String {
        db.with(|c| Ok(c.query_row("SELECT transcript_status FROM meetings WHERE id = 'm1'", [], |r| r.get(0))?)).unwrap()
    };
    db.with(|c| store::settle_status(c, "m1", true)).unwrap();
    assert_eq!(status(&db), "failed");
    db.with(|c| store::settle_status(c, "m1", false)).unwrap();
    assert_eq!(status(&db), "none");
    db.with(|c| save_transcript(c, "m1", &sample(), None, &json!({})).map(|_| ())).unwrap();
    db.with(|c| store::settle_status(c, "m1", true)).unwrap();
    assert_eq!(status(&db), "done"); // the earlier transcript is still there
}

fn probe(devices: Value, ct2: u32, cpu_ok: bool) -> ProbeReport {
    serde_json::from_value(json!({
        "torch": {"version": "2.8.0", "cudaBuild": "12.8", "cudnn": null, "cudaAvailable": true, "archList": []},
        "cudaDevices": devices,
        "cpu": {"threads": 8, "matmul": {"ok": cpu_ok}},
        "ctranslate2": {"version": "4.6", "cudaDeviceCount": ct2},
        "timings": {"importTorchMs": 1, "totalMs": 2}
    }))
    .unwrap()
}

fn gpu(index: u32, ok: bool, free: u64) -> Value {
    json!({"index": index, "name": "x", "uuid": null, "computeCapability": "8.9", "totalMemory": 8_000_000_000u64,
           "freeMemory": free, "binaryCompatible": true, "matmul": {"ok": ok}})
}

#[test]
fn device_follows_the_probe() {
    let two = probe(json!([gpu(0, true, 2_000_000_000), gpu(1, true, 5_000_000_000)]), 2, true);
    assert_eq!(pick_device("auto", Some(&two)).unwrap().index, 1); // most free memory
    assert_eq!(pick_device("auto", Some(&two)).unwrap().compute_type, "int8_float16");
    assert_eq!(pick_device("cpu", Some(&two)).unwrap().kind, "cpu");

    // Failed matmul, or invisible to CTranslate2: not usable.
    let broken = probe(json!([gpu(0, false, 5_000_000_000), gpu(1, true, 5_000_000_000)]), 1, true);
    assert_eq!(pick_device("auto", Some(&broken)).unwrap().kind, "cpu");
    assert_eq!(pick_device("gpu", Some(&broken)).unwrap_err().code(), "COMPUTE_UNAVAILABLE");
    assert_eq!(pick_device("auto", None).unwrap().kind, "cpu");
    let dead = probe(json!([]), 0, false);
    assert_eq!(pick_device("auto", Some(&dead)).unwrap_err().code(), "COMPUTE_UNAVAILABLE");
}

#[test]
fn options_are_checked() {
    let ok = TranscribeOptions { language: "zh-en".into(), ..Default::default() };
    assert!(ok.validate(Some(2)).is_ok());
    for bad in [
        TranscribeOptions { language: "fr".into(), ..Default::default() },
        TranscribeOptions { language: "zh".into(), asr_model: Some("align-zh".into()), ..Default::default() },
        TranscribeOptions { language: "zh".into(), channel: Some(2), ..Default::default() },
        TranscribeOptions { language: "zh".into(), device: Some("tpu".into()), ..Default::default() },
        TranscribeOptions { language: "zh".into(), speakers: SpeakerHint::Exact { count: 0 }, ..Default::default() },
        TranscribeOptions {
            language: "zh".into(),
            speakers: SpeakerHint::Range { min: Some(5), max: Some(2) },
            ..Default::default()
        },
    ] {
        assert!(bad.validate(Some(2)).is_err(), "{bad:?}");
    }
    // Wire format used by the job params.
    let parsed: TranscribeOptions =
        serde_json::from_value(json!({"language": "zh", "speakers": {"mode": "range", "min": 2, "max": 4}})).unwrap();
    assert_eq!(parsed.speakers, SpeakerHint::Range { min: Some(2), max: Some(4) });
}

fn make_tone(ffmpeg: &Path, out: &Path, seconds: u32) {
    let ok = std::process::Command::new(ffmpeg.join("ffmpeg.exe"))
        .args(["-v", "error", "-f", "lavfi", "-i"])
        .arg(format!("sine=frequency=300:duration={seconds}"))
        .arg(out)
        .status()
        .unwrap();
    assert!(ok.success());
}

/// Real FFmpeg (development copy), no engine.
#[test]
fn import_copies_the_original_and_finds_duplicates() {
    let Some((ffmpeg, _)) = crate::ffmpeg::locate(None) else { return };
    let dir = tempfile::tempdir().unwrap();
    let paths = AppPaths::new(dir.path().join("data"));
    paths.ensure().unwrap();
    let db = Db::open(&paths.database).unwrap();
    let src = dir.path().join("週會錄音.mp3");
    make_tone(&ffmpeg, &src, 2);

    let first = inspect(&ffmpeg, &db, &src).unwrap();
    assert_eq!(first.extension, "mp3");
    assert!(first.duplicates.is_empty());
    let req = ImportRequest {
        path: src.display().to_string(),
        title: None,
        meeting_date: Some("2026-12-14".into()),
        tags: vec!["週會".into(), "週會".into(), " ".into()],
        options: TranscribeOptions { language: "zh".into(), ..Default::default() },
    };
    let id = import(&paths, &ffmpeg, &db, &req).unwrap();
    let copied = paths.meetings_dir.join(&id).join("audio").join("original.mp3");
    assert_eq!(std::fs::read(&copied).unwrap(), std::fs::read(&src).unwrap());
    db.with(|c| {
        let (title, status): (String, String) =
            c.query_row("SELECT title, transcript_status FROM meetings WHERE id = ?1", [&id], |r| Ok((r.get(0)?, r.get(1)?)))?;
        assert_eq!((title.as_str(), status.as_str()), ("週會錄音", "queued"));
        let tags: i64 = c.query_row("SELECT count(*) FROM meeting_tags WHERE meeting_id = ?1", [&id], |r| r.get(0))?;
        assert_eq!(tags, 1);
        let (path, _) = original_audio(&paths, c, &id)?;
        assert_eq!(path, copied);
        Ok(())
    })
    .unwrap();

    let again = inspect(&ffmpeg, &db, &src).unwrap();
    assert_eq!(again.duplicates.len(), 1);
    assert_eq!(again.duplicates[0].meeting_id, id);

    let txt = dir.path().join("notes.txt");
    std::fs::write(&txt, "x").unwrap();
    assert_eq!(inspect(&ffmpeg, &db, &txt).unwrap_err().code(), "UNSUPPORTED_FORMAT");
    let fake = dir.path().join("fake.wav");
    std::fs::write(&fake, "not audio").unwrap();
    assert_eq!(inspect(&ffmpeg, &db, &fake).unwrap_err().code(), "AUDIO_UNREADABLE");
}

fn wait_for(queue: &JobQueue, id: &str, limit: Duration, done: impl Fn(&crate::jobs::JobView) -> bool) -> crate::jobs::JobView {
    let deadline = Instant::now() + limit;
    loop {
        let job = queue.get(id).unwrap();
        if done(&job) {
            return job;
        }
        assert!(Instant::now() < deadline, "job stuck at {:?} {:?}", job.stage, job.progress);
        std::thread::sleep(Duration::from_millis(500));
    }
}

#[test]
fn multi_file_import_merges_mixed_audio_and_preserves_order() {
    let Some((ffmpeg, _)) = crate::ffmpeg::locate(None) else { return };
    let dir = tempfile::tempdir().unwrap();
    let paths = AppPaths::new(dir.path().join("data"));
    paths.ensure().unwrap();
    let db = Arc::new(Db::open(&paths.database).unwrap());
    let queue = JobQueue::new(db.clone(), Box::new(|_| {})).unwrap();
    queue.register(JobKind::Import, Arc::new(crate::recording::finalize::FinalizeJob {
        db: db.clone(), paths: paths.clone(), resource_dir: None,
    }));

    let first = dir.path().join("first.wav");
    make_tone(&ffmpeg, &first, 1);
    let second = dir.path().join("second.flac");
    let result = std::process::Command::new(ffmpeg.join("ffmpeg.exe"))
        .args(["-v", "error", "-f", "lavfi", "-i", "sine=frequency=500:duration=2", "-ac", "2", "-ar", "48000"])
        .arg(&second)
        .status()
        .unwrap();
    assert!(result.success());

    let job = import_parts::enqueue(&paths, &ffmpeg, &db, &queue, import_parts::ImportPartsRequest {
        paths: vec![second.display().to_string(), first.display().to_string()],
        title: None, meeting_date: None, tags: vec![], layout: Default::default(),
        options: TranscribeOptions { language: "zh".into(), ..Default::default() },
    }).unwrap();
    queue.start();
    let done = wait_for(&queue, &job.id, Duration::from_secs(15), |j| !matches!(j.status.as_str(), "queued" | "running"));
    queue.shutdown();
    assert_eq!(done.status, "succeeded", "{:?}", done.error_code);

    let (merged, parts) = db.with(|c| {
        let (merged, _) = original_audio(&paths, c, &job.id)?;
        Ok((merged, import_parts::asr_parts(&paths, c, &job.id)?))
    }).unwrap();
    assert_eq!(merged.file_name().unwrap(), "merged.flac");
    assert_eq!(parts.len(), 2);
    assert_eq!(std::fs::read(&parts[0].path).unwrap(), std::fs::read(&second).unwrap());
    assert_eq!(std::fs::read(&parts[1].path).unwrap(), std::fs::read(&first).unwrap());
    let merged_ms = crate::ffmpeg::probe(&ffmpeg, &merged).unwrap().duration_ms.unwrap();
    assert!(merged_ms.abs_diff(3_000) <= 50, "merged duration: {merged_ms} ms");
    assert_eq!(inspect(&ffmpeg, &db, &first).unwrap().duplicates.len(), 1);
}

#[test]
fn multi_file_import_as_tracks_keeps_parts_without_a_merged_file() {
    let Some((ffmpeg, _)) = crate::ffmpeg::locate(None) else { return };
    let dir = tempfile::tempdir().unwrap();
    let paths = AppPaths::new(dir.path().join("data"));
    paths.ensure().unwrap();
    let db = Arc::new(Db::open(&paths.database).unwrap());
    let queue = JobQueue::new(db.clone(), Box::new(|_| {})).unwrap();
    queue.register(JobKind::Import, Arc::new(crate::recording::finalize::FinalizeJob {
        db: db.clone(), paths: paths.clone(), resource_dir: None,
    }));

    let first = dir.path().join("REC_0001.wav");
    make_tone(&ffmpeg, &first, 1);
    let second = dir.path().join("REC_0002.wav");
    make_tone(&ffmpeg, &second, 2);

    let job = import_parts::enqueue(&paths, &ffmpeg, &db, &queue, import_parts::ImportPartsRequest {
        paths: vec![first.display().to_string(), second.display().to_string()],
        title: None, meeting_date: None, tags: vec![], layout: import_parts::ImportLayout::Tracks,
        options: TranscribeOptions { language: "zh".into(), ..Default::default() },
    }).unwrap();
    assert!(job.is_track_import && !job.is_merge_import);
    queue.start();
    let done = wait_for(&queue, &job.id, Duration::from_secs(15), |j| !matches!(j.status.as_str(), "queued" | "running"));
    queue.shutdown();
    assert_eq!(done.status, "succeeded", "{:?}", done.error_code);

    let detail = db.with(|c| crate::meetings::view::detail(&paths, c, &job.id)).unwrap();
    assert_eq!(detail.audio_layout, "tracks");
    assert!(detail.audio.is_none(), "tracks have no single source file");
    assert_eq!(detail.tracks.len(), 2);
    assert_eq!(detail.tracks[0].file_name, "REC_0001.wav");
    assert_eq!(detail.tracks[1].part_index, 2);
    assert_eq!(std::fs::read(&detail.tracks[1].path).unwrap(), std::fs::read(&second).unwrap());
    // Offsets come from recognition; until then the player estimates them.
    assert!(detail.tracks.iter().all(|t| t.offset_ms.is_none() && t.duration_ms.is_some()));
    assert!(!paths.meetings_dir.join(&job.id).join("audio").join("merged.flac").exists());
    assert!(db.with(|c| original_audio(&paths, c, &job.id)).is_err());
    assert_eq!(db.with(|c| import_parts::asr_parts(&paths, c, &job.id)).unwrap().len(), 2);
}

/// The whole pipeline on a real recording, with the real engine, models and
/// FFmpeg; cancels once during recognition and resumes. Prints metrics only.
///
/// ```text
/// MEETING_STUDIO_E2E_AUDIO=<file> [MEETING_STUDIO_E2E_CHANNEL=0] [MEETING_STUDIO_E2E_LANGUAGE=zh]
/// [MEETING_STUDIO_E2E_DEVICE=cuda|cpu] [MEETING_STUDIO_E2E_MODELS=<models dir>]
/// cargo test --lib e2e_transcribe -- --ignored --nocapture
/// ```
/// Models default to the app's own folder (read only). Everything else goes
/// to a temporary folder.
#[test]
#[ignore = "needs engine/.venv, downloaded models, FFmpeg and MEETING_STUDIO_E2E_AUDIO"]
fn e2e_transcribe() {
    run_import_e2e(false);
}

#[test]
#[ignore = "needs local transcription models, FFmpeg, Ollama qwen3:4b and MEETING_STUDIO_E2E_AUDIO"]
fn e2e_auto_summary_after_import() {
    run_import_e2e(true);
}

fn run_import_e2e(auto_summary: bool) {
    // Engine and pipeline logs (ids, stages, error codes; never text).
    let _ = tracing_subscriber::fmt().with_test_writer().with_env_filter("info").try_init();
    let audio = std::env::var("MEETING_STUDIO_E2E_AUDIO").expect("set MEETING_STUDIO_E2E_AUDIO");
    let models_dir = std::env::var("MEETING_STUDIO_E2E_MODELS").map(std::path::PathBuf::from).unwrap_or_else(|_| {
        std::path::PathBuf::from(std::env::var("LOCALAPPDATA").unwrap()).join("com.meetingstudio.app").join("models")
    });
    let env = |k: &str| std::env::var(k).ok().filter(|v| !v.is_empty());

    let dir = tempfile::tempdir().unwrap();
    let paths = AppPaths::new(dir.path().join("data"));
    paths.ensure().unwrap();
    let db = Arc::new(Db::open(&paths.database).unwrap());
    // A new database defaults to cloud transcription; this test runs the engine.
    db.with(|c| crate::db::settings::set(c, crate::cloud_asr::MODE_KEY, &json!("local"))).unwrap();
    let launch = Launch::resolve(None, models_dir.clone(), paths.meetings_dir.clone(), paths.cache_dir.clone()).unwrap();
    let engine = EngineManager::new(Ok(launch), Box::new(|_: &EngineState| {}), None);
    engine.start().unwrap();
    let models = ModelManager::new(models_dir, db.clone(), Box::new(|_: &ModelEvent| {})).unwrap();
    let queue = JobQueue::new(db.clone(), Box::new(|_: &JobEvent| {})).unwrap();
    let pipeline = Arc::new(Pipeline { db: db.clone(), paths: paths.clone(), engine: engine.clone(), models, resource_dir: None, cloud: None });
    queue.register(JobKind::Transcribe, Arc::new(TranscribeJob(pipeline)));
    if auto_summary {
        queue.register(JobKind::Summarize, Arc::new(crate::summaries::SummaryJob(db.clone(), Arc::default())));
    }
    queue.start();

    let ffmpeg = crate::ffmpeg::require(None).unwrap();
    let options = TranscribeOptions {
        language: env("MEETING_STUDIO_E2E_LANGUAGE").unwrap_or_else(|| "zh".into()),
        channel: env("MEETING_STUDIO_E2E_CHANNEL").map(|c| c.parse().unwrap()),
        device: env("MEETING_STUDIO_E2E_DEVICE"),
        auto_summary: auto_summary.then(|| SummaryOptions {
            model_id: "summary-qwen3-4b".into(), detail_level: DetailLevel::Brief,
            ..Default::default()
        }),
        ..Default::default()
    };
    let req = ImportRequest { path: audio, title: None, meeting_date: None, tags: vec![], options: options.clone() };
    let started = Instant::now();
    let meeting = import(&paths, &ffmpeg, &db, &req).unwrap();
    let job = queue.enqueue(JobKind::Transcribe, Some(&meeting), None, &serde_json::to_value(&options).unwrap()).unwrap();

    let hour = Duration::from_secs(3600);
    if !auto_summary {
        // Cancel a quarter of the way into recognition, then resume.
        let mid = wait_for(&queue, &job.id, hour, |j| {
            !matches!(j.status.as_str(), "queued" | "running")
                || (j.stage.as_deref() == Some("transcribe") && j.progress.unwrap_or(0.0) > 0.2)
        });
        assert_eq!(mid.status, "running", "{:?}", mid.error_code);
        queue.cancel(&job.id).unwrap();
        let cancelled = wait_for(&queue, &job.id, Duration::from_secs(120), |j| j.status != "running");
        assert_eq!(cancelled.status, "cancelled");
        queue.retry(&job.id).unwrap();
    }
    let end = wait_for(&queue, &job.id, 3 * hour, |j| !matches!(j.status.as_str(), "queued" | "running"));
    assert_eq!(end.status, "succeeded", "{:?}", end.error_code);
    let wall = started.elapsed().as_secs_f64();

    let summary = db
        .with(|c| {
            let settings: String = c.query_row(
                "SELECT settings_json FROM transcript_versions WHERE meeting_id = ?1 AND is_current = 1",
                [&meeting],
                |r| r.get(0),
            )?;
            let count = |sql: &str| -> rusqlite::Result<i64> { c.query_row(sql, [&meeting], |r| r.get(0)) };
            let base = "FROM transcript_segments s JOIN transcript_versions v ON v.id = s.version_id WHERE v.meeting_id = ?1";
            Ok(json!({
                "wallSeconds": (wall * 10.0).round() / 10.0,
                "durationMs": count("SELECT duration_ms FROM meetings WHERE id = ?1")?,
                "segments": count(&format!("SELECT count(*) {base} AND s.raw_text <> ''"))?,
                "possibleMissed": count(&format!("SELECT count(*) {base} AND s.flags_json LIKE '%possibleMissed%'"))?,
                "hallucinationFlagged": count(&format!("SELECT count(*) {base} AND s.flags_json LIKE '%hallucination%'"))?,
                "overlap": count(&format!("SELECT count(*) {base} AND s.is_overlap = 1"))?,
                "speakers": count("SELECT count(*) FROM speakers WHERE meeting_id = ?1")?,
                "noNormalized": count(&format!("SELECT count(*) {base} AND s.raw_text <> '' AND s.normalized_text IS NULL"))?,
                "settings": serde_json::from_str::<Value>(&settings).unwrap(),
            }))
        })
        .unwrap();
    println!("E2E {}", serde_json::to_string_pretty(&summary).unwrap());
    assert!(summary["segments"].as_i64().unwrap() > 0);
    assert_eq!(summary["noNormalized"], 0);
    if auto_summary {
        let successor = queue.list().unwrap().into_iter().find(|candidate| {
            candidate.kind == JobKind::Summarize && candidate.meeting_id.as_deref() == Some(&meeting)
        }).expect("auto summary must be queued when transcription is saved");
        let result = wait_for(&queue, &successor.id, Duration::from_secs(190), |j| !matches!(j.status.as_str(), "queued" | "running"));
        assert_eq!(result.status, "succeeded", "{:?}", result.error_code);
        let counts = db.with(|c| Ok(c.query_row(
            "SELECT count(*), EXISTS(SELECT 1 FROM summaries s
               JOIN transcript_versions v ON v.id = s.transcript_version_id
               WHERE s.id = ?1 AND s.detail_level = 'brief' AND v.is_current = 1)
             FROM summary_sources WHERE summary_id = ?1",
            [&successor.id],
            |r| Ok((r.get::<_, i64>(0)?, r.get::<_, bool>(1)?)),
        )?)).unwrap();
        assert!(counts.0 > 0 && counts.1);
        println!("E2E auto summary citations: {}", counts.0);
    } else {
        // The retry continued inside recognition instead of starting over.
        assert!(summary["settings"]["stages"]["transcribe"]["resumedChunks"].as_u64().unwrap() > 0);
    }
    queue.shutdown();
    engine.stop();
}

#[test]
fn workspace_reads_and_edits_the_current_version() {
    let (db, dir) = db();
    add_meeting(&db, "m1");
    db.with(|c| {
        link_tags(c, "m1", &["週會".into(), "產品".into()])?;
        Ok(())
    })
    .unwrap();
    let v1 = db.with(|c| save_transcript(c, "m1", &sample(), None, &json!({"warnings": [{"code": "X"}]}))).unwrap();

    let listed = db.with(|c| view::list(c, 10)).unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].tags, ["產品", "週會"]);
    assert_eq!(listed[0].transcript_status, "done");

    let paths = AppPaths::new(dir.path().to_path_buf());
    let d = db.with(|c| view::detail(&paths, c, "m1")).unwrap();
    assert_eq!(d.version.as_ref().unwrap().id, v1);
    assert_eq!(d.version.as_ref().unwrap().settings["warnings"][0]["code"], "X");
    assert!(d.audio.is_none());
    assert_eq!(db.with(|c| view::detail(&paths, c, "nope")).unwrap_err().code(), "NOT_FOUND");

    let t = db.with(|c| view::transcript(c, "m1")).unwrap().unwrap();
    assert_eq!(t.segments.len(), 3);
    assert_eq!(t.speakers.iter().map(|s| s.label.as_str()).collect::<Vec<_>>(), ["A", "B"]);
    assert_eq!(t.segments[2].flags["possibleMissed"], true);

    let seg = t.segments[0].id.clone();
    db.with(|c| {
        c.execute("UPDATE meetings SET summary_status = 'done' WHERE id = 'm1'", [])?;
        Ok(())
    })
    .unwrap();
    db.with(|c| view::edit_segment(c, &view::SegmentEdit { segment_id: seg.clone(), text: Some("  大家早  ".into()) }))
        .unwrap();
    let t = db.with(|c| view::transcript(c, "m1")).unwrap().unwrap();
    assert_eq!((t.segments[0].edited_text.as_deref(), t.segments[0].is_edited), (Some("大家早"), true));
    let summary: String =
        db.with(|c| Ok(c.query_row("SELECT summary_status FROM meetings WHERE id = 'm1'", [], |r| r.get(0))?)).unwrap();
    assert_eq!(summary, "stale");

    // Back to what was recognised.
    db.with(|c| view::edit_segment(c, &view::SegmentEdit { segment_id: seg.clone(), text: None })).unwrap();
    let t = db.with(|c| view::transcript(c, "m1")).unwrap().unwrap();
    assert_eq!((t.segments[0].edited_text.as_deref(), t.segments[0].is_edited), (None, false));

    // Older versions are history.
    save_transcript_again(&db);
    let e = db.with(|c| view::edit_segment(c, &view::SegmentEdit { segment_id: seg, text: Some("x".into()) })).unwrap_err();
    assert_eq!(e.code(), "INVALID_INPUT");
}

fn save_transcript_again(db: &Db) {
    db.with(|c| save_transcript(c, "m1", &sample(), None, &json!({}))).unwrap();
}

#[test]
fn peaks_follow_the_loudest_sample_and_are_cached() {
    let (db, dir) = db();
    add_meeting(&db, "m1");
    let paths = AppPaths::new(dir.path().to_path_buf());
    assert!(db.with(|c| view::peaks(&paths, c, "m1")).unwrap().is_none());

    // 1 s of 16 kHz: silence, then a full-scale half second.
    let work = work_dir(&paths, "m1");
    std::fs::create_dir_all(&work).unwrap();
    let mut samples: Vec<i16> = vec![0; 8000];
    samples.extend((0..8000).map(|i| if i % 2 == 0 { i16::MAX } else { i16::MIN }));
    let mut wav = Vec::new();
    let data_len = (samples.len() * 2) as u32;
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + data_len).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    for v in [1u16, 1] {
        wav.extend_from_slice(&v.to_le_bytes());
    }
    wav.extend_from_slice(&16_000u32.to_le_bytes());
    wav.extend_from_slice(&32_000u32.to_le_bytes());
    for v in [2u16, 16] {
        wav.extend_from_slice(&v.to_le_bytes());
    }
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&data_len.to_le_bytes());
    for s in &samples {
        wav.extend_from_slice(&s.to_le_bytes());
    }
    std::fs::write(work.join("asr_input.wav"), wav).unwrap();
    db.with(|c| {
        c.execute(
            "INSERT INTO audio_files(id, meeting_id, kind, path, sample_rate) VALUES ('a', 'm1', 'asr_input', 'meetings/m1/work/asr_input.wav', 16000)",
            [],
        )?;
        Ok(())
    })
    .unwrap();

    let p = db.with(|c| view::peaks(&paths, c, "m1")).unwrap().unwrap();
    assert_eq!((p.per_second, p.duration_ms, p.data.len()), (view::PEAKS_PER_SECOND, 1000, 50));
    assert!(p.data[..25].iter().all(|&v| v == 0));
    assert!(p.data[25..].iter().all(|&v| v == 255));
    assert!(work.join("peaks.json").exists());
    let again = db.with(|c| view::peaks(&paths, c, "m1")).unwrap().unwrap();
    assert_eq!(again.data, p.data);
}

#[test]
fn speakers_are_renamed_reassigned_added_and_merged() {
    let (db, _dir) = db();
    add_meeting(&db, "m1");
    let v1 = db.with(|c| save_transcript(c, "m1", &sample(), None, &json!({}))).unwrap();
    let t = db.with(|c| view::transcript(c, "m1")).unwrap().unwrap();
    let (a, b) = (t.speakers[0].id.clone(), t.speakers[1].id.clone());

    db.with(|c| {
        speakers::update(c, &speakers::SpeakerUpdate { speaker_id: a.clone(), display_name: Some(" 王經理 ".into()), color_index: Some(5) })
    })
    .unwrap();
    let bad = speakers::SpeakerUpdate { speaker_id: a.clone(), display_name: None, color_index: Some(8) };
    assert_eq!(db.with(|c| speakers::update(c, &bad)).unwrap_err().code(), "INVALID_INPUT");

    // A hand-added speaker shows before it has any segment.
    let c_new = db.with(|c| speakers::add(c, "m1", Some("來賓"))).unwrap();
    assert_eq!(c_new.label, "C");
    let t = db.with(|c| view::transcript(c, "m1")).unwrap().unwrap();
    assert_eq!(t.speakers.len(), 3);
    assert_eq!((t.speakers[0].display_name.as_deref(), t.speakers[0].color_index), (Some("王經理"), 5));

    let seg2 = t.segments[1].id.clone();
    db.with(|c| speakers::set_segment_speaker(c, &speakers::SegmentSpeaker { segment_id: seg2.clone(), speaker_id: Some(c_new.id.clone()) }))
        .unwrap();
    let t = db.with(|c| view::transcript(c, "m1")).unwrap().unwrap();
    assert_eq!(t.segments[1].speaker_id.as_deref(), Some(c_new.id.as_str()));
    // B now has no segment in this version and none in any other: it still shows (it is unused, not gone).
    assert!(t.speakers.iter().any(|s| s.id == b));

    // Edit, then merge C into A: v1 is kept as it was, v2 carries the edit.
    let seg1 = t.segments[0].id.clone();
    db.with(|c| view::edit_segment(c, &view::SegmentEdit { segment_id: seg1, text: Some("早安".into()) })).unwrap();
    let merge = speakers::SpeakerMerge { meeting_id: "m1".into(), from: vec![c_new.id.clone()], into: a.clone() };
    let v2 = db.with(|c| speakers::merge(c, &merge)).unwrap();
    assert_ne!(v1, v2);
    let t = db.with(|c| view::transcript(c, "m1")).unwrap().unwrap();
    assert_eq!(t.version_id, v2);
    assert_eq!(t.segments[0].edited_text.as_deref(), Some("早安"));
    assert_eq!(t.segments[1].speaker_id.as_deref(), Some(a.as_str()));
    assert!(!t.speakers.iter().any(|s| s.id == c_new.id)); // only v1 uses C now
    db.with(|c| {
        let (in_v1, note): (Option<String>, Option<String>) = c.query_row(
            "SELECT (SELECT speaker_id FROM transcript_segments WHERE version_id = ?1 AND seq = 2),
                    (SELECT note FROM transcript_versions WHERE id = ?1)",
            [&v1],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        assert_eq!(in_v1.as_deref(), Some(c_new.id.as_str()));
        assert_eq!(note.as_deref(), Some("合併講者前"));
        Ok(())
    })
    .unwrap();

    // Old versions are history; a speaker from another meeting is refused.
    let old_seg: String = db
        .with(|c| Ok(c.query_row("SELECT id FROM transcript_segments WHERE version_id = ?1 AND seq = 1", [&v1], |r| r.get(0))?))
        .unwrap();
    let e = db.with(|c| speakers::set_segment_speaker(c, &speakers::SegmentSpeaker { segment_id: old_seg, speaker_id: None })).unwrap_err();
    assert_eq!(e.code(), "INVALID_INPUT");
    add_meeting(&db, "m2");
    let other = db.with(|c| speakers::add(c, "m2", None)).unwrap();
    let e = db.with(|c| speakers::merge(c, &speakers::SpeakerMerge { meeting_id: "m1".into(), from: vec![other.id], into: a })).unwrap_err();
    assert_eq!(e.code(), "INVALID_INPUT");

    let v3 = db.with(|c| speakers::create_version(c, "m1", Some("定稿"))).unwrap();
    assert_eq!(db.with(|c| view::transcript(c, "m1")).unwrap().unwrap().version_id, v3);
}

#[test]
fn versions_are_listed_read_and_restored() {
    let (db, _dir) = db();
    add_meeting(&db, "m1");
    let v1 = db.with(|c| save_transcript(c, "m1", &sample(), None, &json!({}))).unwrap();
    let seg = db.with(|c| view::transcript(c, "m1")).unwrap().unwrap().segments[0].id.clone();
    db.with(|c| view::edit_segment(c, &view::SegmentEdit { segment_id: seg, text: Some("早安".into()) })).unwrap();
    let v2 = db.with(|c| speakers::create_version(c, "m1", Some("校對完"))).unwrap();

    let list = db.with(|c| versions::list(c, "m1")).unwrap();
    assert_eq!(list.iter().map(|v| (v.version_no, v.is_current)).collect::<Vec<_>>(), [(2, true), (1, false)]);
    assert_eq!((list[1].note.as_deref(), list[1].edited, list[1].segments), (Some("校對完"), 1, 3));
    assert_eq!(list[0].parent_version_id.as_deref(), Some(v1.as_str()));

    // Edit v2, then go back to v1: v3 is a copy of v1, v2 keeps its edit.
    let seg = db.with(|c| view::transcript(c, "m1")).unwrap().unwrap().segments[0].id.clone();
    db.with(|c| view::edit_segment(c, &view::SegmentEdit { segment_id: seg, text: Some("午安".into()) })).unwrap();
    let v3 = db.with(|c| versions::restore(c, "m1", &v1)).unwrap();
    let t = db.with(|c| view::transcript(c, "m1")).unwrap().unwrap();
    assert_eq!((t.version_id.as_str(), t.segments[0].edited_text.as_deref()), (v3.as_str(), Some("早安")));
    let old = db.with(|c| view::transcript_version(c, "m1", v2.clone())).unwrap().unwrap();
    assert_eq!(old.segments[0].edited_text.as_deref(), Some("午安"));
    let list = db.with(|c| versions::list(c, "m1")).unwrap();
    assert_eq!(list[1].note.as_deref(), Some("還原第 1 版前"));
    assert_eq!(list[0].parent_version_id.as_deref(), Some(v1.as_str()));

    assert_eq!(db.with(|c| versions::restore(c, "m1", &v3)).unwrap_err().code(), "INVALID_INPUT");
    add_meeting(&db, "m2");
    assert_eq!(db.with(|c| versions::restore(c, "m2", &v1)).unwrap_err().code(), "NOT_FOUND");
    assert_eq!(db.with(|c| view::transcript_version(c, "m2", v1.clone())).unwrap_err().code(), "NOT_FOUND");
}

#[test]
fn dictionary_preview_calculates_changes_without_an_installed_engine() {
    let db = Db::open_in_memory().unwrap();
    add_meeting(&db, "m1");
    let mut transcript = sample();
    transcript.segments[0].raw_text = "软件です".into();
    transcript.segments[0].normalized_text = "软件です".into();
    let version = db.with(|c| {
        c.execute(
            "INSERT INTO vocabulary (id, kind, term, replacement, enabled) VALUES ('v1', 'replace', '開始', '開工', 1)",
            [],
        )?;
        save_transcript(c, "m1", &transcript, None, &json!({ "language": { "requested": "zh" } }))
    }).unwrap();
    let engine = EngineManager::new(Err("not installed".into()), Box::new(|_| {}), None);
    for mode in ["cloud", "local"] {
        db.with(|c| crate::db::settings::set(c, crate::cloud_asr::MODE_KEY, &json!(mode))).unwrap();
        let preview = crate::commands::dictionary_preview_for(&db, &engine, "m1").unwrap();
        assert_eq!((preview.version_id.as_str(), preview.segments), (version.as_str(), 2));
        assert_eq!(preview.changes.len(), 1);
        let change = &preview.changes[0];
        assert_eq!((change.seq, change.before.as_deref(), change.after.as_str()), (2, Some("開始吧"), "開工吧"));
        assert!(matches!(engine.state(), EngineState::NotInstalled { .. }));
    }
}

#[test]
fn dictionary_changes_go_into_a_new_version() {
    let (db, _dir) = db();
    add_meeting(&db, "m1");
    let v1 = db.with(|c| save_transcript(c, "m1", &sample(), None, &json!({"language": {"detected": "zh"}}))).unwrap();
    let raw = db.with(|c| versions::raw_texts(c, "m1")).unwrap();
    // The empty placeholder is left out; zh is converted.
    assert_eq!((raw.segments.len(), raw.convert), (2, true));
    let p = versions::dictionary_changes(raw, &["大家好".into(), "開工吧".into()]);
    assert_eq!(p.changes.len(), 1);
    assert_eq!((p.changes[0].seq, p.changes[0].before.as_deref(), p.changes[0].after.as_str()), (2, Some("開始吧"), "開工吧"));

    let apply = versions::DictionaryApply {
        meeting_id: "m1".into(),
        version_id: v1.clone(),
        changes: vec![versions::AppliedText { seq: 2, normalized_text: "開工吧".into() }],
    };
    let v2 = db.with(|c| versions::dictionary_apply(c, &apply)).unwrap();
    let t = db.with(|c| view::transcript(c, "m1")).unwrap().unwrap();
    assert_eq!((t.version_id.as_str(), t.segments[1].normalized_text.as_deref()), (v2.as_str(), Some("開工吧")));
    let list = db.with(|c| versions::list(c, "m1")).unwrap();
    assert_eq!((list[0].source.as_str(), list[1].note.as_deref()), ("dictionary", Some("套用字典前")));

    // The preview was for v1; v2 is current now.
    assert_eq!(db.with(|c| versions::dictionary_apply(c, &apply)).unwrap_err().code(), "STALE_PREVIEW");

    add_meeting(&db, "ja");
    db.with(|c| save_transcript(c, "ja", &sample(), None, &json!({"language": {"requested": "auto", "detected": "ja"}}))).unwrap();
    assert!(!db.with(|c| versions::raw_texts(c, "ja")).unwrap().convert);
}

#[test]
fn a_retranscribed_segment_is_replaced_in_a_new_version() {
    let (db, _dir) = db();
    add_meeting(&db, "m1");
    let v1 = db.with(|c| save_transcript(c, "m1", &sample(), None, &json!({}))).unwrap();
    let t = db.with(|c| view::transcript(c, "m1")).unwrap().unwrap();
    let seg = |start_ms, end_ms, text: &str| retranscribe::NewSegment {
        start_ms,
        end_ms,
        raw_text: text.into(),
        normalized_text: text.into(),
        avg_logprob: Some(-0.4),
        no_speech_prob: None,
        flags: serde_json::Map::new(),
    };
    // The first segment (0.5–2.25 s) becomes two; the next ones move down.
    let apply = retranscribe::RetranscribeApply {
        meeting_id: "m1".into(),
        version_id: v1.clone(),
        segment_id: t.segments[0].id.clone(),
        segments: vec![seg(0, 1_200, "大家"), seg(1_200, 9_000, "好")],
    };
    let v2 = db.with(|c| retranscribe::apply(c, &apply)).unwrap();
    let t2 = db.with(|c| view::transcript(c, "m1")).unwrap().unwrap();
    assert_eq!(t2.version_id, v2);
    let rows: Vec<_> = t2.segments.iter().map(|s| (s.seq, s.start_ms, s.end_ms, s.raw_text.as_str())).collect();
    // Times are kept inside the segment that was replaced.
    assert_eq!(rows[..3], [(1, 500, 1_200, "大家"), (2, 1_200, 2_250, "好"), (3, 2_250, 4_000, "开始吧")]);
    assert_eq!(rows.len(), 4);
    assert_eq!(t2.segments[0].speaker_id, t.segments[0].speaker_id);
    assert_eq!(t2.segments[0].flags["retranscribed"], json!(true));
    let list = db.with(|c| versions::list(c, "m1")).unwrap();
    assert_eq!((list[0].source.as_str(), list[1].note.as_deref()), ("reprocess", Some("重新辨識前")));
    // v1 is untouched.
    let old = db.with(|c| view::transcript_version(c, "m1", v1.clone())).unwrap().unwrap();
    assert_eq!(old.segments.len(), 3);

    // The preview was for v1.
    assert_eq!(db.with(|c| retranscribe::apply(c, &apply)).unwrap_err().code(), "STALE_PREVIEW");

    // The placeholder at the end, filled with one segment.
    let placeholder = t2.segments[3].id.clone();
    let fill = retranscribe::RetranscribeApply {
        meeting_id: "m1".into(),
        version_id: v2,
        segment_id: placeholder,
        segments: vec![seg(5_000, 8_000, "補上的話")],
    };
    db.with(|c| retranscribe::apply(c, &fill)).unwrap();
    let t3 = db.with(|c| view::transcript(c, "m1")).unwrap().unwrap();
    assert_eq!((t3.segments.len(), t3.segments[3].seq, t3.segments[3].raw_text.as_str()), (4, 4, "補上的話"));
    assert_eq!(t3.segments[3].flags.get("possibleMissed"), None);

    let empty = retranscribe::RetranscribeApply { segments: vec![], ..fill };
    assert_eq!(db.with(|c| retranscribe::apply(c, &empty)).unwrap_err().code(), "INVALID_INPUT");
}

#[test]
fn rediarize_starts_after_alignment_and_saves_its_own_source() {
    let (db, _dir) = db();
    add_meeting(&db, "m1");
    let settings = json!({
        "language": {"requested": "auto", "detected": "zh"}, "asrModel": "asr-large-v3", "durationMs": 9000,
        "stages": {"transcribe": {"segments": 3}, "align": {"skipped": "language"}, "diarize": {"speakers": 2}},
        "warnings": [{"code": "NO_ALIGN_MODEL", "message": "a"}, {"code": "POSSIBLE_MISSED", "message": "b"}],
    });
    let v1 = db.with(|c| save_transcript(c, "m1", &sample(), None, &settings)).unwrap();
    let cp = db.with(|c| pipeline::rediarize_checkpoint(c, "m1")).unwrap();
    assert_eq!(cp.done, ["prepare", "transcribe", "align"]);
    assert_eq!((cp.duration_ms, cp.asr_model.as_deref()), (Some(9000), Some("asr-large-v3")));
    assert!(cp.stages.contains_key("align") && !cp.stages.contains_key("diarize"));
    assert_eq!(cp.warnings.iter().map(|w| w.code.as_str()).collect::<Vec<_>>(), ["NO_ALIGN_MODEL"]);

    let again = json!({ "mode": "rediarize" });
    db.with(|c| save_transcript(c, "m1", &sample(), None, &again)).unwrap();
    let list = db.with(|c| versions::list(c, "m1")).unwrap();
    assert_eq!((list[0].source.as_str(), list[1].id.as_str(), list[1].note.as_deref()), ("rediarize", v1.as_str(), Some("重跑講者分離前")));

    add_meeting(&db, "none");
    assert!(db.with(|c| pipeline::rediarize_checkpoint(c, "none")).is_err());
}

#[test]
fn segments_are_replaced_and_renumbered_by_time() {
    let (db, _dir) = db();
    add_meeting(&db, "m1");
    let v1 = db.with(|c| save_transcript(c, "m1", &sample(), None, &json!({}))).unwrap();
    let t = db.with(|c| view::transcript(c, "m1")).unwrap().unwrap();
    let first = &t.segments[0];
    let row = |id: &str, start_ms, end_ms, text: &str| segments::SegmentRow {
        id: id.into(),
        speaker_id: first.speaker_id.clone(),
        start_ms,
        end_ms,
        raw_text: text.into(),
        normalized_text: Some(text.into()),
        edited_text: None,
        avg_logprob: None,
        no_speech_prob: None,
        is_overlap: false,
        flags: None,
        is_edited: false,
    };
    // Split the first segment (0.5–2.25 s) in two, keeping its id first.
    let split = segments::SegmentsReplace {
        meeting_id: "m1".into(),
        version_id: v1.clone(),
        remove: vec![first.id.clone()],
        insert: vec![row(&first.id, 500, 1_300, "大家"), row("new-1", 1_300, 2_250, "好")],
    };
    db.with(|c| segments::replace(c, &split)).unwrap();
    let t2 = db.with(|c| view::transcript(c, "m1")).unwrap().unwrap();
    let rows: Vec<_> = t2.segments.iter().map(|s| (s.seq, s.id.as_str(), s.raw_text.as_str())).collect();
    assert_eq!(rows[..2], [(1, first.id.as_str(), "大家"), (2, "new-1", "好")]);
    assert_eq!((t2.segments.len(), t2.segments[2].seq), (4, 3));

    // Undo: the same with the sides swapped brings the original row back.
    let original = row(&first.id, 500, 2_250, "大家好");
    let undo = segments::SegmentsReplace {
        remove: vec![first.id.clone(), "new-1".into()],
        insert: vec![segments::SegmentRow { normalized_text: Some("大家好".into()), ..original }],
        ..split.clone()
    };
    db.with(|c| segments::replace(c, &undo)).unwrap();
    let t3 = db.with(|c| view::transcript(c, "m1")).unwrap().unwrap();
    assert_eq!((t3.segments.len(), t3.segments[0].id.as_str(), t3.segments[0].end_ms), (3, first.id.as_str(), 2_250));
    assert_eq!(t3.segments.iter().map(|s| s.seq).collect::<Vec<_>>(), [1, 2, 3]);

    // Removing a row that is gone, a bad time, an unknown speaker, an old version.
    assert_eq!(db.with(|c| segments::replace(c, &undo)).unwrap_err().code(), "STALE_VERSION");
    let bad_time = segments::SegmentsReplace { remove: vec![], insert: vec![row("x", 3_000, 2_000, "a")], ..split.clone() };
    assert_eq!(db.with(|c| segments::replace(c, &bad_time)).unwrap_err().code(), "INVALID_INPUT");
    let mut stranger = row("y", 0, 10, "a");
    stranger.speaker_id = Some("nobody".into());
    let bad_speaker = segments::SegmentsReplace { remove: vec![], insert: vec![stranger], ..split.clone() };
    assert_eq!(db.with(|c| segments::replace(c, &bad_speaker)).unwrap_err().code(), "NOT_FOUND");
    let dup = segments::SegmentsReplace { remove: vec![], insert: vec![row(&first.id, 0, 10, "a")], ..split.clone() };
    assert_eq!(db.with(|c| segments::replace(c, &dup)).unwrap_err().code(), "INVALID_INPUT");
    db.with(|c| speakers::create_version(c, "m1", None)).unwrap();
    let add = segments::SegmentsReplace { remove: vec![], insert: vec![row("z", 9_500, 9_800, "後來")], ..split };
    assert_eq!(db.with(|c| segments::replace(c, &add)).unwrap_err().code(), "STALE_VERSION");
}

#[test]
fn only_unused_speakers_are_removed() {
    let (db, _dir) = db();
    add_meeting(&db, "m1");
    db.with(|c| save_transcript(c, "m1", &sample(), None, &json!({}))).unwrap();
    let t = db.with(|c| view::transcript(c, "m1")).unwrap().unwrap();
    let used = t.speakers[0].id.clone();
    assert_eq!(db.with(|c| speakers::remove(c, &used)).unwrap_err().code(), "INVALID_INPUT");
    let extra = db.with(|c| speakers::add(c, "m1", None)).unwrap();
    db.with(|c| speakers::remove(c, &extra.id)).unwrap();
    assert_eq!(db.with(|c| speakers::remove(c, &extra.id)).unwrap_err().code(), "NOT_FOUND");
    // Used only by an older version still counts as used.
    db.with(|c| speakers::create_version(c, "m1", None)).unwrap();
    let t2 = db.with(|c| view::transcript(c, "m1")).unwrap().unwrap();
    let seg = t2.segments.iter().find(|s| s.speaker_id.as_deref() == Some(used.as_str())).unwrap();
    db.with(|c| speakers::set_segment_speaker(c, &speakers::SegmentSpeaker { segment_id: seg.id.clone(), speaker_id: None })).unwrap();
    assert_eq!(db.with(|c| speakers::remove(c, &used)).unwrap_err().code(), "INVALID_INPUT");
}

/// A cloud provider that answers from memory and records what it was asked.
#[derive(Default)]
struct FakeCloud {
    calls: std::sync::Mutex<Vec<String>>,
    polls: std::sync::atomic::AtomicUsize,
    fail: bool,
}

impl crate::cloud_asr::Provider for Arc<FakeCloud> {
    fn upload(&self, file: &Path, _: &std::sync::atomic::AtomicBool) -> AppResult<String> {
        assert!(std::fs::metadata(file).unwrap().len() > 0, "compressed upload is empty");
        self.calls.lock().unwrap().push("upload".into());
        Ok("upload-1".into())
    }
    fn submit(&self, upload: &str, request: &crate::cloud_asr::Request, _: &std::sync::atomic::AtomicBool) -> AppResult<String> {
        self.calls.lock().unwrap().push(format!("submit {upload} {} {:?}", request.language, request.keyterms));
        Ok("job-1".into())
    }
    fn poll(&self, id: &str, _: &std::sync::atomic::AtomicBool) -> AppResult<crate::cloud_asr::Poll> {
        use crate::cloud_asr::{Poll, ProviderId, Recognition, Word};
        assert_eq!(id, "job-1");
        if self.polls.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 0 {
            return Ok(Poll::Pending);
        }
        if self.fail {
            return Ok(Poll::Failed("no speech".into()));
        }
        let w = |text: &str, start: u64, end: u64, speaker: &str| Word {
            text: text.into(), start_ms: start, end_ms: end, speaker: Some(speaker.into()), confidence: Some(0.9),
        };
        Ok(Poll::Done(Recognition {
            provider: ProviderId::AssemblyAi,
            model: Some("assemblyai-stt-3-7".into()),
            language: Some("zh".into()),
            audio_ms: Some(2000),
            words: vec![w("我们", 0, 500, "A"), w("开会。", 500, 1100, "A"), w("好的。", 1300, 1900, "B")],
        }))
    }
    fn delete(&self, id: &str) -> AppResult<()> {
        self.calls.lock().unwrap().push(format!("delete {id}"));
        Ok(())
    }
    fn test(&self) -> AppResult<()> {
        Ok(())
    }
}

/// Imports a 2 s tone and transcribes it with `fake` in cloud mode; returns
/// the job and the meeting.
fn cloud_run<P>(fake: P, provider: ProviderId) -> Option<(crate::jobs::JobView, String, Arc<Db>, AppPaths, tempfile::TempDir)>
where
    P: crate::cloud_asr::Provider + Clone + Send + Sync + 'static,
{
    let (ffmpeg, _) = crate::ffmpeg::locate(None)?;
    let dir = tempfile::tempdir().unwrap();
    let paths = AppPaths::new(dir.path().join("data"));
    paths.ensure().unwrap();
    let db = Arc::new(Db::open(&paths.database).unwrap());
    db.with(|c| {
        crate::db::settings::set(c, crate::cloud_asr::MODE_KEY, &json!("cloud"))?;
        crate::db::settings::set(c, crate::cloud_asr::PROVIDER_KEY, &json!(provider.as_str()))?;
        c.execute("INSERT INTO vocabulary (id, kind, term, enabled) VALUES ('v1', 'prompt', 'Meeting Studio', 1)", [])?;
        Ok(())
    })
    .unwrap();
    // No engine at all: cloud transcription must not need it.
    let engine = EngineManager::new(Err("not installed".into()), Box::new(|_: &EngineState| {}), None);
    let models = ModelManager::new(dir.path().join("models"), db.clone(), Box::new(|_: &ModelEvent| {})).unwrap();
    let queue = JobQueue::new(db.clone(), Box::new(|_: &JobEvent| {})).unwrap();
    let opener = fake.clone();
    let pipeline = Arc::new(Pipeline {
        db: db.clone(), paths: paths.clone(), engine, models, resource_dir: None,
        cloud: Some(Arc::new(move |_| Ok(Box::new(opener.clone()) as Box<dyn crate::cloud_asr::Provider>))),
    });
    queue.register(JobKind::Transcribe, Arc::new(TranscribeJob(pipeline)));
    queue.start();

    let src = dir.path().join("cloud.wav");
    make_tone(&ffmpeg, &src, 2);
    let options = TranscribeOptions { language: "zh-en".into(), ..Default::default() };
    let req = ImportRequest { path: src.display().to_string(), title: None, meeting_date: None, tags: vec![], options: options.clone() };
    let meeting = import(&paths, &ffmpeg, &db, &req).unwrap();
    let job = queue.enqueue(JobKind::Transcribe, Some(&meeting), None, &serde_json::to_value(&options).unwrap()).unwrap();
    let end = wait_for(&queue, &job.id, Duration::from_secs(120), |j| !matches!(j.status.as_str(), "queued" | "running"));
    queue.shutdown();
    Some((end, meeting, db, paths, dir))
}

#[test]
fn cloud_transcription_needs_no_engine_and_saves_a_normal_version() {
    let fake = Arc::new(FakeCloud::default());
    let Some((job, meeting, db, paths, _dir)) = cloud_run(fake.clone(), ProviderId::AssemblyAi) else { return };
    assert_eq!(job.status, "succeeded", "{:?}", job.error_code);
    assert_eq!(
        *fake.calls.lock().unwrap(),
        vec!["upload".to_string(), "submit upload-1 zh-en [\"Meeting Studio\"]".into(), "delete job-1".into()]
    );
    db.with(|c| {
        let (model_id, settings): (Option<String>, String) = c.query_row(
            "SELECT model_id, settings_json FROM transcript_versions WHERE meeting_id = ?1 AND is_current = 1",
            [&meeting],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        assert_eq!(model_id, None);
        let settings: Value = serde_json::from_str(&settings).unwrap();
        assert_eq!(settings["asrModel"], "assemblyai:assemblyai-stt-3-7");
        assert_eq!(settings["engine"], "cloud");
        assert_eq!(settings["provider"], "assemblyai");
        assert_eq!(settings["language"]["detected"], "zh");
        let mut st = c.prepare(
            "SELECT s.normalized_text, sp.label FROM transcript_segments s JOIN transcript_versions v ON v.id = s.version_id
             JOIN speakers sp ON sp.id = s.speaker_id WHERE v.meeting_id = ?1 ORDER BY s.seq",
        )?;
        let rows: Vec<(String, String)> = st.query_map([&meeting], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<Result<_, _>>()?;
        assert_eq!(rows, vec![("我們開會。".to_string(), "A".to_string()), ("好的。".into(), "B".into())]);
        let status: String = c.query_row("SELECT transcript_status FROM meetings WHERE id = ?1", [&meeting], |r| r.get(0))?;
        assert_eq!(status, "done");
        Ok(())
    })
    .unwrap();
    // The compressed upload does not stay on disk.
    assert!(!super::work_dir(&paths, &meeting).join("cloud_input.ogg").exists());
}

#[test]
fn cloud_meetings_redo_segments_and_speakers_in_the_cloud() {
    let Some((job, meeting, db, paths, dir)) = cloud_run(Arc::new(FakeCloud::default()), ProviderId::AssemblyAi) else { return };
    assert_eq!(job.status, "succeeded", "{:?}", job.error_code);
    let fake = Arc::new(FakeCloud::default());
    let opener = fake.clone();
    let engine = EngineManager::new(Err("not installed".into()), Box::new(|_: &EngineState| {}), None);
    let models = ModelManager::new(dir.path().join("models"), db.clone(), Box::new(|_: &ModelEvent| {})).unwrap();
    let pipeline = Pipeline {
        db: db.clone(), paths: paths.clone(), engine, models, resource_dir: None,
        cloud: Some(Arc::new(move |_| Ok(Box::new(opener.clone()) as Box<dyn crate::cloud_asr::Provider>))),
    };
    let (segment, start, end): (String, i64, i64) = db
        .with(|c| Ok(c.query_row(
            "SELECT s.id, s.start_ms, s.end_ms FROM transcript_segments s JOIN transcript_versions v ON v.id = s.version_id
             WHERE v.meeting_id = ?1 AND v.is_current = 1 ORDER BY s.seq LIMIT 1",
            [&meeting],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )?))
        .unwrap();

    // One segment: no engine, the clip goes up and is deleted afterwards.
    let preview = super::retranscribe::run_cloud(&pipeline, &meeting, &segment, "zh").unwrap();
    assert_eq!(preview.model_id, "assemblyai:assemblyai-stt-3-7");
    assert!(!preview.segments.is_empty());
    assert!(preview.segments.iter().all(|s| s.start_ms >= start && s.end_ms <= end));
    assert_eq!(preview.segments[0].normalized_text, "我們開會。");
    assert_eq!(
        *fake.calls.lock().unwrap(),
        vec!["upload".to_string(), "submit upload-1 zh [\"Meeting Studio\"]".into(), "delete job-1".into()]
    );
    let leftovers = std::fs::read_dir(super::work_dir(&paths, &meeting)).unwrap()
        .filter(|e| e.as_ref().unwrap().file_name().to_string_lossy().starts_with("retranscribe-"))
        .count();
    assert_eq!(leftovers, 0);

    // Speakers: the whole meeting again in the cloud, without the local diarization model.
    let opts = pipeline.rediarize_options(&meeting, SpeakerHint::Exact { count: 2 }).unwrap();
    assert_eq!(opts.engine.as_deref(), Some("cloud"));
    assert!(!opts.rediarize);
    assert_eq!(opts.language, "zh-en");
    assert_eq!(opts.speakers, SpeakerHint::Exact { count: 2 });
}

/// A provider that answers in the request (like Deepgram), with a tiny
/// upload limit so a 2 s recording goes in pieces.
#[derive(Default)]
struct FakeSync {
    pieces: std::sync::Mutex<Vec<u64>>,
}

impl crate::cloud_asr::Provider for Arc<FakeSync> {
    fn synchronous(&self) -> bool {
        true
    }
    fn max_upload_bytes(&self) -> Option<u64> {
        Some(1500)
    }
    fn transcribe(
        &self,
        file: &Path,
        _: &crate::cloud_asr::Request,
        duration_ms: u64,
        _: &std::sync::atomic::AtomicBool,
    ) -> AppResult<crate::cloud_asr::Recognition> {
        use crate::cloud_asr::{ProviderId, Recognition, Word};
        let bytes = std::fs::metadata(file).unwrap().len();
        assert!((1..=self.max_upload_bytes().unwrap()).contains(&bytes), "{bytes}");
        let mut pieces = self.pieces.lock().unwrap();
        pieces.push(duration_ms);
        let n = pieces.len();
        Ok(Recognition {
            provider: ProviderId::Deepgram,
            model: Some("nova-3".into()),
            language: Some("zh-TW".into()),
            audio_ms: Some(duration_ms),
            words: vec![Word { text: format!("第{n}段。"), start_ms: 100, end_ms: 400, speaker: Some("0".into()), confidence: None }],
        })
    }
    fn upload(&self, _: &Path, _: &std::sync::atomic::AtomicBool) -> AppResult<String> {
        unreachable!("synchronous providers do not upload first")
    }
    fn submit(&self, _: &str, _: &crate::cloud_asr::Request, _: &std::sync::atomic::AtomicBool) -> AppResult<String> {
        unreachable!()
    }
    fn poll(&self, _: &str, _: &std::sync::atomic::AtomicBool) -> AppResult<crate::cloud_asr::Poll> {
        unreachable!()
    }
    fn delete(&self, _: &str) -> AppResult<()> {
        Ok(())
    }
    fn test(&self) -> AppResult<()> {
        Ok(())
    }
}

#[test]
fn a_synchronous_provider_gets_long_input_in_pieces() {
    let fake = Arc::new(FakeSync::default());
    let Some((job, meeting, db, paths, _dir)) = cloud_run(fake.clone(), ProviderId::Deepgram) else { return };
    assert_eq!(job.status, "succeeded", "{:?}", job.error_code);
    let pieces = fake.pieces.lock().unwrap().clone();
    assert!(pieces.len() >= 2, "{pieces:?}");
    assert!((pieces.iter().sum::<u64>() as i64 - 2000).abs() < 50, "{pieces:?}");
    db.with(|c| {
        let mut st = c.prepare(
            "SELECT s.normalized_text, s.start_ms FROM transcript_segments s JOIN transcript_versions v ON v.id = s.version_id
             WHERE v.meeting_id = ?1 ORDER BY s.seq",
        )?;
        let rows: Vec<(String, i64)> = st.query_map([&meeting], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<Result<_, _>>()?;
        assert_eq!(rows.len(), pieces.len());
        assert_eq!(rows[0], ("第1段。".to_string(), 100));
        // The second piece's word is moved to where that piece starts.
        assert_eq!(rows[1].1, pieces[0] as i64 + 100);
        let settings: String = c.query_row(
            "SELECT settings_json FROM transcript_versions WHERE meeting_id = ?1 AND is_current = 1", [&meeting], |r| r.get(0),
        )?;
        let settings: Value = serde_json::from_str(&settings).unwrap();
        assert_eq!(settings["engine"], "cloud");
        assert_eq!(settings["asrModel"], "deepgram:nova-3");
        assert_eq!(settings["provider"], "deepgram");
        assert_eq!(settings["language"]["requested"], "zh-en");
        assert_eq!(settings["cloud"]["estimatedUsd"], 0.0002);
        assert_eq!(settings["estimatedCost"]["usd"], settings["cloud"]["estimatedUsd"]);
        Ok(())
    })
    .unwrap();
    let work = super::work_dir(&paths, &meeting);
    assert!(!work.join("cloud_input.piece.ogg").exists());
    assert!(!work.join("cloud_input.ogg").exists());
}

/// A provider with a length limit and an overlap (like Gemini) that labels
/// the same voice differently in each piece.
#[derive(Default)]
struct FakeOverlap {
    pieces: std::sync::Mutex<Vec<u64>>,
}

impl crate::cloud_asr::Provider for Arc<FakeOverlap> {
    fn synchronous(&self) -> bool {
        true
    }
    fn max_piece_ms(&self) -> Option<u64> {
        Some(1200)
    }
    fn piece_overlap_ms(&self) -> u64 {
        500
    }
    fn transcribe(
        &self,
        _: &Path,
        _: &crate::cloud_asr::Request,
        duration_ms: u64,
        _: &std::sync::atomic::AtomicBool,
    ) -> AppResult<crate::cloud_asr::Recognition> {
        use crate::cloud_asr::{ProviderId, Recognition, Word};
        let mut pieces = self.pieces.lock().unwrap();
        pieces.push(duration_ms);
        let w = |text: &str, start_ms, end_ms, speaker: &str| Word {
            text: text.into(), start_ms, end_ms, speaker: Some(speaker.into()), confidence: None,
        };
        // Piece 2 starts 500 ms before the cut, so its first word is piece 1's last.
        let words = if pieces.len() == 1 {
            vec![w("甲。", 550, 950, "spk_1")]
        } else {
            vec![w("甲。", 50, 450, "spk_9"), w("乙。", 1000, 1300, "spk_9")]
        };
        Ok(Recognition { provider: ProviderId::Gemini, model: Some("gemini-transcribe-1".into()), language: None, audio_ms: Some(duration_ms), words })
    }
    fn upload(&self, _: &Path, _: &std::sync::atomic::AtomicBool) -> AppResult<String> {
        unreachable!("synchronous providers do not upload first")
    }
    fn submit(&self, _: &str, _: &crate::cloud_asr::Request, _: &std::sync::atomic::AtomicBool) -> AppResult<String> {
        unreachable!()
    }
    fn poll(&self, _: &str, _: &std::sync::atomic::AtomicBool) -> AppResult<crate::cloud_asr::Poll> {
        unreachable!()
    }
    fn delete(&self, _: &str) -> AppResult<()> {
        Ok(())
    }
    fn test(&self) -> AppResult<()> {
        Ok(())
    }
}

#[test]
fn overlapping_pieces_keep_one_speaker_and_no_repeated_words() {
    let fake = Arc::new(FakeOverlap::default());
    let Some((job, meeting, db, _paths, _dir)) = cloud_run(fake.clone(), ProviderId::Gemini) else { return };
    assert_eq!(job.status, "succeeded", "{:?}", job.error_code);
    // Two pieces; the second also carries the 500 ms before its cut.
    let pieces = fake.pieces.lock().unwrap().clone();
    assert_eq!(pieces.len(), 2, "{pieces:?}");
    assert!((pieces[1] as i64 - 1500).abs() < 50, "{pieces:?}");
    db.with(|c| {
        let mut st = c.prepare(
            "SELECT s.normalized_text, s.speaker_id FROM transcript_segments s JOIN transcript_versions v ON v.id = s.version_id
             WHERE v.meeting_id = ?1 AND v.is_current = 1 ORDER BY s.seq",
        )?;
        let rows: Vec<(String, Option<String>)> = st.query_map([&meeting], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<Result<_, _>>()?;
        assert_eq!(rows.iter().map(|r| r.0.as_str()).collect::<String>(), "甲。乙。");
        let mut speakers: Vec<_> = rows.iter().map(|r| r.1.clone()).collect();
        speakers.dedup();
        assert_eq!(speakers.len(), 1, "{rows:?}");
        Ok(())
    })
    .unwrap();
}

#[test]
fn a_failed_cloud_job_starts_over_on_retry() {
    let fake = Arc::new(FakeCloud { fail: true, ..Default::default() });
    let Some((job, _meeting, db, _paths, _dir)) = cloud_run(fake, ProviderId::AssemblyAi) else { return };
    assert_eq!(job.status, "failed");
    assert_eq!(job.error_code.as_deref(), Some("CLOUD_ASR_FAILED"));
    let checkpoint: String = db
        .with(|c| Ok(c.query_row("SELECT checkpoint_json FROM processing_jobs WHERE id = ?1", [&job.id], |r| r.get(0))?))
        .unwrap();
    let checkpoint: Value = serde_json::from_str(&checkpoint).unwrap();
    assert_eq!(checkpoint["engine"], "cloud");
    assert!(checkpoint["cloud"].is_null(), "{checkpoint}");
}
