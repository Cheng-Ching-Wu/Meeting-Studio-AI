use rusqlite::params;

use super::*;

struct Fixture {
    _dir: tempfile::TempDir,
    paths: AppPaths,
    db: Db,
    out: PathBuf,
}

fn fixture() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let paths = AppPaths::new(dir.path().join("data"));
    paths.ensure().unwrap();
    let db = Db::open(&paths.database).unwrap();
    let out = dir.path().join("out");
    fs::create_dir_all(&out).unwrap();
    Fixture { _dir: dir, paths, db, out }
}

impl Fixture {
    fn meeting(&self, id: &str, title: &str) {
        self.db
            .with(|c| {
                c.execute("INSERT INTO meetings(id, title, meeting_date) VALUES (?1, ?2, '2026-12-17')", params![id, title])?;
                Ok(())
            })
            .unwrap();
    }

    /// An audio row and its file (unless `on_disk` is false).
    fn audio(&self, meeting: &str, kind: &str, rel: &str, original: Option<&str>, part: Option<i64>, on_disk: bool) {
        if on_disk {
            let path = self.paths.data_dir.join(rel);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, format!("{kind} bytes")).unwrap();
        }
        self.db
            .with(|c| {
                c.execute(
                    "INSERT INTO audio_files(id, meeting_id, kind, path, original_filename, part_index, duration_ms, size_bytes)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, 60000, 11)",
                    params![crate::db::new_id(), meeting, kind, rel, original, part],
                )?;
                Ok(())
            })
            .unwrap();
    }

    fn options(&self, meeting: &str) -> AudioExportOptions {
        self.db.with(|c| options(&self.paths, c, meeting)).unwrap()
    }

    fn prepare(&self, req: &AudioExportRequest) -> AppResult<Vec<PathBuf>> {
        self.db.with(|c| Ok(prepare(&self.paths, c, req)?.into_iter().map(|(_, t)| t).collect()))
    }
}

fn request(content: Content, format: AudioFormat, path: &Path) -> AudioExportRequest {
    AudioExportRequest {
        meeting_id: "m".into(),
        content,
        format,
        bitrate_kbps: None,
        path: path.display().to_string(),
    }
}

fn names(targets: &[PathBuf]) -> Vec<String> {
    targets.iter().map(|t| t.file_name().unwrap().to_string_lossy().into_owned()).collect()
}

#[test]
fn offers_the_files_each_kind_of_meeting_has() {
    let f = fixture();
    // Imported single file.
    f.meeting("single", "週會");
    f.audio("single", "original", "meetings/single/audio/original.M4A", Some("錄音.m4a"), None, true);
    f.audio("single", "asr_input", "meetings/single/work/asr_input.wav", None, None, true);
    let o = f.options("single");
    let full = o.full.unwrap();
    assert_eq!((full.stem.as_str(), full.extension.as_str(), full.label), ("2026-12-17 週會", "m4a", None));
    assert!(o.tracks.is_empty());

    // Recording: the mix, plus microphone and system sound.
    f.meeting("rec", "訪談");
    for kind in ["recording_system", "recording_mic", "recording_mix"] {
        f.audio("rec", kind, &format!("meetings/rec/audio/{kind}.flac"), None, None, true);
    }
    let o = f.options("rec");
    assert_eq!(o.full.unwrap().extension, "flac");
    let stems: Vec<_> = o.tracks.iter().map(|t| t.stem.as_str()).collect();
    assert_eq!(stems, ["2026-12-17 訪談 麥克風", "2026-12-17 訪談 系統聲音"]);

    // Merged import: the merged file, plus each part in order.
    f.meeting("merged", "研討會");
    f.audio("merged", "import_part", "meetings/merged/audio/part2.wav", Some("下午.WAV"), Some(2), true);
    f.audio("merged", "import_part", "meetings/merged/audio/part1.mp3", Some("上午.mp3"), Some(1), true);
    f.audio("merged", "import_merged", "meetings/merged/audio/merged.flac", None, None, true);
    let o = f.options("merged");
    assert_eq!(o.full.unwrap().extension, "flac");
    let tracks: Vec<_> = o.tracks.iter().map(|t| (t.label.clone().unwrap(), t.extension.clone())).collect();
    assert_eq!(tracks, [("1_上午".to_string(), "mp3".to_string()), ("2_下午".to_string(), "wav".to_string())]);

    // Kept as tracks: no whole-meeting file.
    f.meeting("tracks", "兩支錄音筆");
    f.audio("tracks", "import_part", "meetings/tracks/audio/a.wav", Some("A.wav"), Some(1), true);
    let o = f.options("tracks");
    assert!(o.full.is_none());
    assert_eq!(o.tracks.len(), 1);

    assert!(matches!(f.db.with(|c| options(&f.paths, c, "nope")), Err(AppError::NotFound(_))));
}

#[test]
fn names_track_files_without_overwriting() {
    let f = fixture();
    f.meeting("m", "週會");
    f.audio("m", "recording_mic", "meetings/m/audio/recording_mic.flac", None, None, true);
    f.audio("m", "recording_system", "meetings/m/audio/recording_system.flac", None, None, true);
    f.audio("m", "recording_mix", "meetings/m/audio/recording_mix.flac", None, None, true);
    fs::write(f.out.join("2026-12-17 週會 麥克風.mp3"), b"keep").unwrap();

    let targets = f.prepare(&request(Content::Tracks, AudioFormat::Mp3, &f.out)).unwrap();
    assert_eq!(names(&targets), ["2026-12-17 週會 麥克風 (2).mp3", "2026-12-17 週會 系統聲音.mp3"]);
    let targets = f.prepare(&request(Content::Tracks, AudioFormat::Original, &f.out)).unwrap();
    assert_eq!(names(&targets), ["2026-12-17 週會 麥克風.flac", "2026-12-17 週會 系統聲音.flac"]);

    // A long title still leaves room for the track name.
    f.meeting("long", &"很長的標題".repeat(40));
    f.audio("long", "recording_mic", "meetings/long/audio/recording_mic.flac", None, None, true);
    let o = f.options("long");
    assert!(o.tracks[0].stem.ends_with(" 麥克風"));
}

#[test]
fn refuses_what_the_job_could_not_do() {
    let f = fixture();
    f.meeting("m", "週會");
    f.audio("m", "original", "meetings/m/audio/original.mp3", Some("a.mp3"), None, true);
    let target = f.out.join("週會.mp3");
    assert_eq!(f.prepare(&request(Content::Full, AudioFormat::Original, &target)).unwrap(), std::slice::from_ref(&target));
    assert_eq!(f.prepare(&request(Content::Full, AudioFormat::Mp3, &target)).unwrap(), std::slice::from_ref(&target));

    let err = |req: &AudioExportRequest| f.prepare(req).unwrap_err().to_string();
    assert!(err(&request(Content::Full, AudioFormat::M4a, &target)).contains(".m4a"));
    assert!(err(&request(Content::Full, AudioFormat::Original, Path::new("週會.mp3"))).contains("儲存的位置"));
    assert!(err(&request(Content::Full, AudioFormat::Original, &f.out.join("沒有/週會.mp3"))).contains("資料夾不存在"));
    assert!(err(&request(Content::Tracks, AudioFormat::Original, &f.out)).contains("沒有分開的音軌"));
    assert!(err(&request(Content::Full, AudioFormat::Original, &f.paths.meetings_dir.join("週會.mp3"))).contains("資料夾裡"));
    let mut odd = request(Content::Full, AudioFormat::Mp3, &target);
    odd.bitrate_kbps = Some(320);
    assert!(err(&odd).contains("音質"));

    // A meeting kept as tracks has no single file.
    f.meeting("t", "分軌");
    f.audio("t", "import_part", "meetings/t/audio/a.wav", Some("A.wav"), Some(1), true);
    let mut req = request(Content::Full, AudioFormat::Original, &f.out.join("分軌.wav"));
    req.meeting_id = "t".into();
    assert!(err(&req).contains("各音軌分開"));

    // The data sits on a drive that is not connected.
    f.meeting("gone", "外接硬碟");
    f.audio("gone", "original", "meetings/gone/audio/original.wav", Some("會議.wav"), None, false);
    assert!(f.options("gone").full.unwrap().missing);
    let mut req = request(Content::Full, AudioFormat::Original, &f.out.join("x.wav"));
    req.meeting_id = "gone".into();
    assert!(err(&req).contains("找不到音檔「會議.wav」"));
}

#[test]
fn copies_through_a_temporary_file() {
    let f = fixture();
    let src = f.out.join("src.bin");
    let bytes: Vec<u8> = (0..(COPY_CHUNK * 2 + 17)).map(|i| (i % 251) as u8).collect();
    fs::write(&src, &bytes).unwrap();
    let target = f.out.join("copy.bin");
    let mut seen = Vec::new();
    copy_file(&src, &target, &AtomicBool::new(false), &mut |p| seen.push(p)).unwrap();
    assert_eq!(fs::read(&target).unwrap(), bytes);
    assert_eq!(seen.last().copied(), Some(1.0));
    assert!(!partial(&target).exists());

    let stopped = f.out.join("stopped.bin");
    let e = copy_file(&src, &stopped, &AtomicBool::new(true), &mut |_| {}).unwrap_err();
    assert_eq!(e.code(), "CANCELLED");
    assert!(!stopped.exists() && !partial(&stopped).exists());

    assert!(copy_file(&f.out.join("missing.bin"), &f.out.join("x.bin"), &AtomicBool::new(false), &mut |_| {}).is_err());
}

/// Real FFmpeg (development copy).
#[test]
fn converts_to_mp3_and_m4a() {
    let Some((dir, _)) = crate::ffmpeg::locate(None) else { return };
    let f = fixture();
    let wav = f.out.join("tone.wav");
    let ok = ffmpeg::ffmpeg_command(&dir)
        .args(["-f", "lavfi", "-i", "sine=frequency=440:duration=2", "-ac", "2", "-ar", "96000"])
        .arg(&wav)
        .status()
        .unwrap();
    assert!(ok.success());
    let source = Source {
        info: AudioFileInfo {
            label: None,
            stem: "tone".into(),
            extension: "wav".into(),
            codec: None,
            size_bytes: None,
            duration_ms: Some(2000),
            missing: false,
        },
        path: wav,
        display: "tone.wav".into(),
        sample_rate: Some(96_000),
        channels: Some(2),
    };
    for (format, ext, codec) in [(AudioFormat::Mp3, "mp3", "mp3"), (AudioFormat::M4a, "m4a", "aac")] {
        let target = f.out.join(format!("週會.{ext}"));
        let req = request(Content::Full, format, &target);
        encode(&dir, &source, &target, &req, "週會", &AtomicBool::new(false), &mut |_| {}).unwrap();
        assert!(!partial(&target).exists());
        let probe = ffmpeg::probe(&dir, &target).unwrap();
        assert_eq!(probe.codec.as_deref(), Some(codec));
        assert!(probe.duration_ms.is_some_and(|d| (1900..=2200).contains(&d)), "{:?}", probe.duration_ms);
    }
}
