use super::*;

fn no_cancel() -> AppResult<()> {
    Ok(())
}

struct Env {
    _dir: tempfile::TempDir,
    default: PathBuf,
    root: PathBuf,
}

/// A default folder holding data (a database with one row, a meeting file,
/// an engine with an environment) plus WebView2's profile.
fn setup() -> Env {
    let dir = tempfile::tempdir().unwrap();
    let default = dir.path().join("default");
    for (rel, body) in [
        ("meetings/m1/audio/original.flac", "audio"),
        ("models/asr/model.bin", "weights"),
        ("engine/uv-cache/wheel.whl", "wheel"),
        ("engine/installed.json", "{}"),
        ("engine/project/.venv/Scripts/python.exe", "venv"),
        ("EBWebView/Default/prefs", "webview"),
        ("restore-staging/meeting-studio.db", "staged"),
    ] {
        let p = default.join(rel);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, body).unwrap();
    }
    let c = rusqlite::Connection::open(default.join(DB_NAME)).unwrap();
    c.execute_batch("PRAGMA journal_mode=WAL; CREATE TABLE t(x); INSERT INTO t VALUES (42);").unwrap();
    // Left open on purpose in some tests; here it closes.
    drop(c);
    Env { root: dir.path().to_path_buf(), _dir: dir, default }
}

fn quiet(_: &str, _: f64) {}

#[test]
fn no_pointer_means_the_default_folder() {
    let e = setup();
    assert_eq!(resolve(&e.default), Location::Ready(e.default.clone()));
}

#[test]
fn a_full_move_copies_switches_and_keeps_the_old_data() {
    let e = setup();
    let target = e.root.join("D").join("Meeting Data");
    copy_for_move(&e.default, &e.default, &target, &no_cancel, &quiet).unwrap();
    assert_eq!(pending_target(&e.default), Some(target.clone()));
    // Copied: data. Not copied: the database (yet), WebView2, a staged
    // restore, the engine environment.
    assert!(target.join("meetings/m1/audio/original.flac").is_file());
    assert!(target.join("engine/uv-cache/wheel.whl").is_file());
    assert!(!target.join(DB_NAME).exists());
    assert!(!target.join("EBWebView").exists());
    assert!(!target.join("restore-staging").exists());
    assert!(!target.join("engine/project/.venv").exists());

    // A meeting added before the restart is picked up by the switch.
    fs::write(e.default.join("meetings/m1/notes.txt"), "later").unwrap();
    let (dir, result) = apply_pending_move(&e.default, &e.default).unwrap();
    assert!(result.ok, "{}", result.message);
    assert_eq!(dir, target);
    assert_eq!(fs::read_to_string(target.join("meetings/m1/notes.txt")).unwrap(), "later");
    let c = rusqlite::Connection::open(target.join(DB_NAME)).unwrap();
    assert_eq!(c.query_row("SELECT x FROM t", [], |r| r.get::<_, i64>(0)).unwrap(), 42);

    assert_eq!(resolve(&e.default), Location::Ready(target.clone()));
    assert!(pending_target(&e.default).is_none());
    assert!(take_result(&e.default).unwrap().ok);
    assert!(take_result(&e.default).is_none(), "reported once");
    // The old copy stays until asked.
    assert!(e.default.join(DB_NAME).is_file());
    assert_eq!(previous(&e.default), Some(e.default.clone()));

    delete_previous(&e.default, &target).unwrap();
    assert!(!e.default.join(DB_NAME).exists());
    assert!(!e.default.join("meetings").exists());
    assert!(e.default.join("EBWebView/Default/prefs").is_file(), "WebView2's profile stays");
    assert!(e.default.join(POINTER).is_file());
    assert!(previous(&e.default).is_none());
    assert_eq!(resolve(&e.default), Location::Ready(target));
}

#[test]
fn moving_back_to_the_emptied_default_folder_is_allowed() {
    let e = setup();
    let target = e.root.join("D");
    copy_for_move(&e.default, &e.default, &target, &no_cancel, &quiet).unwrap();
    apply_pending_move(&e.default, &e.default).unwrap();
    // Still holds the old data: refused.
    assert!(check_target(&target, &e.default).is_err());
    delete_previous(&e.default, &target).unwrap();
    // Only WebView2 and the pointer left: fine.
    check_target(&target, &e.default).unwrap();
    copy_for_move(&e.default, &target, &e.default, &no_cancel, &quiet).unwrap();
    let (dir, r) = apply_pending_move(&e.default, &target).unwrap();
    assert!(r.ok, "{}", r.message);
    assert_eq!(dir, e.default);
    assert!(e.default.join("meetings/m1/audio/original.flac").is_file());
    assert_eq!(previous(&e.default), Some(target));
}

#[test]
fn targets_that_cannot_work_are_refused() {
    let e = setup();
    let cur = &e.default;
    assert!(check_target(cur, cur).is_err(), "same folder");
    assert!(check_target(cur, &cur.join("sub")).is_err(), "inside");
    assert!(check_target(cur, &e.root).is_err(), "a parent");
    assert!(check_target(cur, Path::new("relative")).is_err());
    let busy = e.root.join("busy");
    fs::create_dir_all(&busy).unwrap();
    fs::write(busy.join("x.txt"), "x").unwrap();
    assert!(check_target(cur, &busy).is_err(), "not empty");
    let file = e.root.join("file.txt");
    fs::write(&file, "x").unwrap();
    assert!(check_target(cur, &file).is_err(), "a file");

    let ok = check_target(cur, &e.root.join("new")).unwrap();
    assert!(ok.bytes > 0);
    assert!(!e.root.join("new").exists(), "the check creates nothing");
}

#[test]
fn sync_folders_get_a_warning() {
    assert!(looks_synced(Path::new("C:/Users/a/OneDrive - Contoso/Meetings")));
    assert!(looks_synced(Path::new("G:/My Drive/x")));
    assert!(looks_synced(Path::new("D:/Dropbox/x")));
    assert!(!looks_synced(Path::new("D:/Meeting Studio")));
}

#[test]
fn paths_compare_like_windows() {
    assert!(same_path(Path::new("D:/Data/"), Path::new("d:\\data")));
    assert!(inside(Path::new("D:/Data/x"), Path::new("d:/data")));
    assert!(!inside(Path::new("D:/Database"), Path::new("D:/Data")));
}

#[test]
fn a_cancelled_copy_leaves_nothing_behind() {
    let e = setup();
    let target = e.root.join("D");
    let cancel = || Err(crate::jobs::cancelled());
    assert!(copy_for_move(&e.default, &e.default, &target, &cancel, &quiet).is_err());
    assert!(!target.exists());
    assert!(pending_target(&e.default).is_none());

    // An existing empty folder is kept, emptied again.
    fs::create_dir_all(&target).unwrap();
    assert!(copy_for_move(&e.default, &e.default, &target, &cancel, &quiet).is_err());
    assert!(target.is_dir() && fs::read_dir(&target).unwrap().next().is_none());
}

#[test]
fn cancelling_a_prepared_move_removes_the_copy() {
    let e = setup();
    let target = e.root.join("D");
    copy_for_move(&e.default, &e.default, &target, &no_cancel, &quiet).unwrap();
    cancel_pending(&e.default).unwrap();
    assert!(pending_target(&e.default).is_none());
    assert!(!target.exists());
    assert!(apply_pending_move(&e.default, &e.default).is_none());
}

#[test]
fn a_missing_target_at_startup_keeps_the_old_folder() {
    let e = setup();
    let target = e.root.join("D");
    copy_for_move(&e.default, &e.default, &target, &no_cancel, &quiet).unwrap();
    fs::remove_dir_all(&target).unwrap(); // the drive was unplugged
    let (dir, r) = apply_pending_move(&e.default, &e.default).unwrap();
    assert!(!r.ok);
    assert_eq!(dir, e.default);
    assert_eq!(resolve(&e.default), Location::Ready(e.default.clone()));
}

#[test]
fn a_changed_source_cancels_the_switch() {
    let e = setup();
    let target = e.root.join("D");
    copy_for_move(&e.default, &e.default, &target, &no_cancel, &quiet).unwrap();
    let (dir, r) = apply_pending_move(&e.default, &e.root.join("elsewhere")).unwrap();
    assert!(!r.ok);
    assert_eq!(dir, e.root.join("elsewhere"));
    assert!(!target.join(DB_NAME).exists());
}

#[test]
fn a_missing_data_folder_is_reported_not_replaced() {
    let e = setup();
    let gone = e.root.join("E-drive");
    write_json(&e.default.join(POINTER), &Pointer { data_dir: gone.clone(), previous: None }).unwrap();
    assert_eq!(resolve(&e.default), Location::Missing(Some(gone)));

    fs::write(e.default.join(POINTER), "{ not json").unwrap();
    assert_eq!(resolve(&e.default), Location::Missing(None));

    // Recovery: a folder without data is refused; one with data is used.
    assert!(use_existing(&e.default, &e.root).is_err());
    let moved = e.root.join("F");
    fs::create_dir_all(&moved).unwrap();
    fs::copy(e.default.join(DB_NAME), moved.join(DB_NAME)).unwrap();
    use_existing(&e.default, &moved).unwrap();
    assert_eq!(resolve(&e.default), Location::Ready(moved));

    use_default(&e.default).unwrap();
    use_default(&e.default).unwrap();
    assert_eq!(resolve(&e.default), Location::Ready(e.default.clone()));
}

#[test]
fn the_current_folder_is_never_deleted_as_old_data() {
    let e = setup();
    write_json(&e.default.join(POINTER), &Pointer { data_dir: e.default.clone(), previous: Some(e.default.clone()) }).unwrap();
    assert!(delete_previous(&e.default, &e.default).is_err());
    assert!(e.default.join(DB_NAME).is_file());
}
