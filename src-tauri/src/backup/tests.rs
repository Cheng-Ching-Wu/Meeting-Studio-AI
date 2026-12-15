use std::io::Write as _;

use super::*;

struct Env {
    paths: AppPaths,
    db: Db,
    dir: tempfile::TempDir,
    out: tempfile::TempDir,
}

fn env() -> Env {
    let dir = tempfile::tempdir().unwrap();
    let paths = AppPaths::new(dir.path().join("data"));
    paths.ensure().unwrap();
    let db = Db::open(&paths.database).unwrap();
    Env { paths, db, dir, out: tempfile::tempdir().unwrap() }
}

fn no_cancel() -> AppResult<()> {
    Ok(())
}

fn quiet(_: &str, _: f64) {}

fn seed(e: &Env) {
    e.db.with(|c| {
        c.execute("INSERT INTO meetings(id, title, meeting_date) VALUES ('m1', '週會', '2026-12-14')", [])?;
        Ok(())
    })
    .unwrap();
    let audio = e.paths.meetings_dir.join("m1/audio");
    fs::create_dir_all(&audio).unwrap();
    fs::write(audio.join("original.mp3"), vec![7u8; 4096]).unwrap();
    fs::write(e.paths.meetings_dir.join("m1/notes.txt"), "工作檔").unwrap();
}

fn make_backup(e: &Env) -> PathBuf {
    let target = e.out.path().join("b.zip");
    create(&e.paths, &e.db, &target, &no_cancel, &quiet).unwrap();
    target
}

/// Rewrites a backup with `edit` applied to its manifest and entries.
fn tamper(src: &Path, dst: &Path, edit: impl Fn(&str, Vec<u8>) -> Option<(String, Vec<u8>)>) {
    let mut zip = ZipArchive::new(File::open(src).unwrap()).unwrap();
    let mut w = ZipWriter::new(File::create(dst).unwrap());
    for i in 0..zip.len() {
        let mut f = zip.by_index(i).unwrap();
        let mut bytes = Vec::new();
        f.read_to_end(&mut bytes).unwrap();
        if let Some((name, bytes)) = edit(f.name(), bytes) {
            w.start_file(name, SimpleFileOptions::default()).unwrap();
            w.write_all(&bytes).unwrap();
        }
    }
    w.finish().unwrap();
}

fn edit_manifest(m: &mut Manifest, f: impl Fn(&mut Manifest)) -> Vec<u8> {
    f(m);
    serde_json::to_vec(m).unwrap()
}

#[test]
fn backup_has_manifest_snapshot_and_meeting_files() {
    let e = env();
    seed(&e);
    let target = make_backup(&e);
    let info = inspect(&target).unwrap();
    assert_eq!(info.meeting_count, 1);
    assert_eq!(info.schema_version, db::SCHEMA_VERSION);
    assert!(!info.needs_upgrade);
    assert_eq!(info.file_count, 3, "database, audio, work file");
    let mut zip = open_zip(&target).unwrap();
    let m = read_manifest(&mut zip).unwrap();
    let names: Vec<&str> = m.files.iter().map(|f| f.path.as_str()).collect();
    assert!(names.contains(&"meetings/m1/audio/original.mp3") && names.contains(&"meetings/m1/notes.txt"));
    assert_eq!(zip.by_name("meetings/m1/audio/original.mp3").unwrap().compression(), CompressionMethod::Stored);
    // Nothing left behind next to the target or in the cache.
    assert_eq!(fs::read_dir(e.out.path()).unwrap().count(), 1);
    assert_eq!(fs::read_dir(&e.paths.cache_dir).unwrap().count(), 0);
}

#[test]
fn backup_refuses_bad_targets_and_cleans_up_when_cancelled() {
    let e = env();
    seed(&e);
    assert!(create(&e.paths, &e.db, &e.out.path().join("b.txt"), &no_cancel, &quiet).is_err());
    assert!(create(&e.paths, &e.db, &e.paths.data_dir.join("b.zip"), &no_cancel, &quiet).is_err(), "inside the data folder");
    let stop = || Err(crate::jobs::cancelled());
    assert!(create(&e.paths, &e.db, &e.out.path().join("b.zip"), &stop, &quiet).is_err());
    assert_eq!(fs::read_dir(e.out.path()).unwrap().count(), 0);
}

#[test]
fn restore_round_trip_keeps_the_previous_data() {
    let e = env();
    seed(&e);
    let target = make_backup(&e);

    // Change things after the backup.
    e.db.with(|c| {
        c.execute("INSERT INTO meetings(id, title, meeting_date) VALUES ('m2', '後來的', '2026-12-15')", [])?;
        Ok(())
    })
    .unwrap();
    fs::write(e.paths.meetings_dir.join("m1/audio/original.mp3"), b"changed").unwrap();

    stage(&e.paths, &target, &no_cancel, &quiet).unwrap();
    assert!(restore_pending(&e.paths));
    drop(e.db); // as at restart

    let result = apply_pending_restore(&e.paths).unwrap();
    assert!(result.ok, "{}", result.message);
    let kept = PathBuf::from(result.kept.unwrap());
    assert!(kept.join("meeting-studio.db").is_file());
    assert_eq!(fs::read(kept.join("meetings/m1/audio/original.mp3")).unwrap(), b"changed");
    assert_eq!(fs::read(e.paths.meetings_dir.join("m1/audio/original.mp3")).unwrap(), vec![7u8; 4096]);
    assert!(!restore_pending(&e.paths));
    assert!(!e.paths.data_dir.join(STAGING).exists());
    assert_eq!(kept_copies(&e.paths).len(), 1);

    let db = Db::open(&e.paths.database).unwrap();
    let titles: Vec<String> = db
        .with(|c| Ok(c.prepare("SELECT title FROM meetings")?.query_map([], |r| r.get(0))?.collect::<Result<_, _>>()?))
        .unwrap();
    assert_eq!(titles, ["週會"]);
    let reported = take_restore_result(&e.paths).unwrap();
    assert!(reported.ok);
    assert!(take_restore_result(&e.paths).is_none(), "reported once");
    drop(e.dir);
}

#[test]
fn damaged_or_foreign_backups_are_refused() {
    let e = env();
    seed(&e);
    let good = make_backup(&e);
    let manifest = {
        let mut zip = open_zip(&good).unwrap();
        read_manifest(&mut zip).unwrap()
    };
    let bad = e.out.path().join("bad.zip");
    let code = |p: &Path| inspect(p).map(|_| ()).unwrap_err().code().to_string();

    // A changed byte: the manifest still reads, the checksum does not match.
    tamper(&good, &bad, |name, mut bytes| {
        if name.ends_with("notes.txt") {
            bytes[0] ^= 1;
        }
        Some((name.into(), bytes))
    });
    assert!(inspect(&bad).is_ok());
    let err = stage(&e.paths, &bad, &no_cancel, &quiet).unwrap_err();
    assert!(err.to_string().contains("檢查碼不符"), "{err}");
    assert!(!restore_pending(&e.paths) && !e.paths.data_dir.join(STAGING).exists());

    // Newer schema.
    tamper(&good, &bad, |name, bytes| {
        if name == MANIFEST {
            Some((name.into(), edit_manifest(&mut manifest.clone(), |m| m.schema_version = db::SCHEMA_VERSION + 1)))
        } else {
            Some((name.into(), bytes))
        }
    });
    assert_eq!(code(&bad), "BACKUP_TOO_NEW");

    // A path that would escape the data folder.
    tamper(&good, &bad, |name, bytes| {
        if name == MANIFEST {
            Some((
                name.into(),
                edit_manifest(&mut manifest.clone(), |m| {
                    m.files.push(ManifestFile { path: "meetings/../../evil.dll".into(), size: 1, sha256: "0".repeat(64) })
                }),
            ))
        } else {
            Some((name.into(), bytes))
        }
    });
    assert_eq!(code(&bad), "BACKUP_INVALID");

    // A listed file missing from the archive.
    tamper(&good, &bad, |name, bytes| (!name.ends_with("notes.txt")).then(|| (name.into(), bytes)));
    assert_eq!(code(&bad), "BACKUP_INVALID");

    // Not ours at all.
    tamper(&good, &bad, |name, bytes| (name != MANIFEST).then(|| (name.into(), bytes)));
    assert_eq!(code(&bad), "BACKUP_INVALID");
    fs::write(&bad, b"not a zip").unwrap();
    assert_eq!(code(&bad), "BACKUP_INVALID");
}

#[test]
fn entry_names_are_confined() {
    for ok in ["meeting-studio.db", "meetings/a/audio/x.mp3"] {
        assert!(allowed_entry(ok), "{ok}");
    }
    for bad in ["meetings/../x", "meetings//x", "meetings/a/", "models/x", "C:/x", "meetings\\..\\x", "meetings/./x", "/meetings/x", "meetings/a/x.mp3:hidden", "meetings/a/x\u{0}y"] {
        assert!(!allowed_entry(bad), "{bad}");
    }
}

#[test]
fn failed_swap_puts_the_old_data_back() {
    let e = env();
    seed(&e);
    let target = make_backup(&e);
    stage(&e.paths, &target, &no_cancel, &quiet).unwrap();
    drop(e.db);
    // The staged database vanished (e.g. removed by a cleaner).
    fs::remove_file(e.paths.data_dir.join(STAGING).join(DB_ENTRY)).unwrap();
    let before = fs::read(&e.paths.database).unwrap();
    let r = apply_pending_restore(&e.paths).unwrap();
    assert!(!r.ok);
    assert_eq!(fs::read(&e.paths.database).unwrap(), before, "live database untouched");
    assert!(e.paths.meetings_dir.join("m1/audio/original.mp3").is_file());
    assert!(!restore_pending(&e.paths), "no restart loop");
    assert!(kept_copies(&e.paths).is_empty());
}

/// On Windows a folder holding an open file cannot be moved, so the swap
/// fails after the live data was already moved aside.
#[cfg(windows)]
#[test]
fn swap_failure_midway_is_rolled_back() {
    let e = env();
    seed(&e);
    let target = make_backup(&e);
    stage(&e.paths, &target, &no_cancel, &quiet).unwrap();
    drop(e.db);
    let staged = e.paths.data_dir.join(STAGING).join("meetings/m1/audio/original.mp3");
    let _lock = File::open(&staged).unwrap();
    let live_before = fs::read(&e.paths.database).unwrap();
    let r = apply_pending_restore(&e.paths).unwrap();
    assert!(!r.ok);
    assert_eq!(fs::read(&e.paths.database).unwrap(), live_before);
    assert!(e.paths.meetings_dir.join("m1/notes.txt").is_file());
    assert!(kept_copies(&e.paths).is_empty());
    assert!(!restore_pending(&e.paths));
}
