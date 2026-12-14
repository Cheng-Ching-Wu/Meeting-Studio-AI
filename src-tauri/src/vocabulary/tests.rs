use super::*;

fn db() -> (crate::db::Db, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    (crate::db::Db::open(&dir.path().join("t.db")).unwrap(), dir)
}

fn entry(kind: &str, term: &str, replacement: Option<&str>) -> EntryInput {
    EntryInput {
        kind: kind.into(),
        term: term.into(),
        replacement: replacement.map(Into::into),
        enabled: true,
        ..Default::default()
    }
}

#[test]
fn entries_are_checked_saved_and_deduplicated() {
    let (db, _dir) = db();
    let e = db.with(|c| save(c, &entry("replace", " 拍森 ", Some("Python")))).unwrap();
    assert_eq!((e.term.as_str(), e.replacement.as_deref()), ("拍森", Some("Python")));

    let dup = db.with(|c| save(c, &entry("replace", "拍森", Some("派森")))).unwrap_err();
    assert_eq!(dup.code(), "DUPLICATE");
    // Same word in another kind is a different entry.
    db.with(|c| save(c, &entry("prompt", "拍森", None))).unwrap();

    for bad in [entry("replace", "", Some("x")), entry("x", "a", None), entry("replace", "a", Some("a"))] {
        assert_eq!(db.with(|c| save(c, &bad)).unwrap_err().code(), "INVALID_INPUT");
    }
    // Case and whole-word options only apply to replace rules; prompts carry no replacement.
    let p = db
        .with(|c| save(c, &EntryInput { case_sensitive: true, replacement: Some("x".into()), ..entry("protect", "Pianote", None) }))
        .unwrap();
    assert_eq!((p.case_sensitive, p.replacement), (false, None));

    // Editing keeps the id; renaming onto another entry is a duplicate.
    let edited = db.with(|c| save(c, &EntryInput { id: Some(e.id.clone()), enabled: false, ..entry("replace", "拍森", Some("Python 3")) })).unwrap();
    assert_eq!((edited.id.as_str(), edited.enabled), (e.id.as_str(), false));
    assert_eq!(db.with(|c| list(c)).unwrap().len(), 3);
    assert_eq!(db.with(|c| delete(c, &[e.id.clone()])).unwrap(), 1);
}

#[test]
fn dictionary_holds_enabled_entries_only() {
    let (db, _dir) = db();
    db.with(|c| save(c, &entry("prompt", "Pianote", None))).unwrap();
    db.with(|c| save(c, &entry("protect", "OpenCC", None))).unwrap();
    db.with(|c| save(c, &EntryInput { whole_word: true, ..entry("replace", "AI", Some("人工智慧")) })).unwrap();
    db.with(|c| save(c, &EntryInput { enabled: false, ..entry("prompt", "停用的詞", None) })).unwrap();
    let d = db.with(|c| Dictionary::load(c)).unwrap();
    assert_eq!(d.prompt(), (Some("Pianote".to_string()), 1));
    assert_eq!(d.rules["protect"], json!(["OpenCC"]));
    assert_eq!(d.rules["replace"][0]["wholeWord"], true);
}

#[test]
fn prompt_is_cut_at_a_term() {
    assert_eq!(prompt_text(&[]), (None, 0));
    assert_eq!(prompt_text(&["Pianote".into(), "皮亞諾".into()]), (Some("Pianote、皮亞諾".into()), 2));
    let long: Vec<String> = (0..200).map(|i| format!("詞{i}")).collect();
    let (p, used) = prompt_text(&long);
    let p = p.unwrap();
    assert!(p.chars().count() <= MAX_PROMPT_CHARS && p.ends_with(|c: char| c.is_ascii_digit()));
    assert!(used < 200 && p.split('、').count() == used);
}

#[test]
fn csv_quoting_round_trips() {
    let rows = parse_csv("kind,term\r\nreplace,\"a,\"\"b\"\"\nc\"\n\nprompt,x");
    assert_eq!(rows, vec![vec!["kind", "term"], vec!["replace", "a,\"b\"\nc"], vec!["prompt", "x"]]);
    assert_eq!(csv_field("=SUM(A1)"), "\"'=SUM(A1)\"");
    assert_eq!(csv_field("plain"), "plain");
}

#[test]
fn export_and_import_csv_and_json() {
    let (db, dir) = db();
    db.with(|c| save(c, &EntryInput { category: Some("產品".into()), case_sensitive: true, ..entry("replace", "拍森", Some("Python")) }))
        .unwrap();
    db.with(|c| save(c, &entry("protect", "-v, --verbose", None))).unwrap();
    db.with(|c| save(c, &EntryInput { enabled: false, ..entry("prompt", "會議室 \"A\"", None) })).unwrap();

    for ext in ["csv", "json"] {
        let file = dir.path().join(format!("v.{ext}"));
        assert_eq!(db.with(|c| export(c, &file)).unwrap(), 3);
        // Importing into the same list finds only duplicates.
        let r = db.with(|c| import(c, &file)).unwrap();
        assert_eq!((r.added, r.duplicates, r.invalid.len()), (0, 3, 0), "{ext}");

        let (fresh, _d) = self::db();
        let r = fresh.with(|c| import(c, &file)).unwrap();
        assert_eq!((r.added, r.duplicates), (3, 0), "{ext}");
        let mut a: Vec<_> = db.with(|c| list(c)).unwrap().into_iter().map(|e| (e.kind, e.term, e.replacement, e.category, e.case_sensitive, e.enabled)).collect();
        let mut b: Vec<_> = fresh.with(|c| list(c)).unwrap().into_iter().map(|e| (e.kind, e.term, e.replacement, e.category, e.case_sensitive, e.enabled)).collect();
        a.sort();
        b.sort();
        assert_eq!(a, b, "{ext}");
    }

    // A spreadsheet in Chinese with a bad row.
    let file = dir.path().join("mine.csv");
    std::fs::write(&file, "\u{feff}kind,term,replacement\n替換規則,欸,\n提示詞,Meeting Studio,\nunknown,x,\n").unwrap();
    let (fresh, _d) = self::db();
    let r = fresh.with(|c| import(c, &file)).unwrap();
    assert_eq!((r.added, r.invalid.len(), r.invalid[0].row), (2, 1, 4));
    assert!(fresh.with(|c| list(c)).unwrap().iter().any(|e| e.term == "欸" && e.replacement.as_deref() == Some("")));

    let txt = dir.path().join("v.txt");
    std::fs::write(&txt, "x").unwrap();
    assert_eq!(fresh.with(|c| import(c, &txt)).unwrap_err().code(), "INVALID_INPUT");
}
