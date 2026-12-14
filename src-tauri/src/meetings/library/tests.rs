use std::time::Instant;

use rusqlite::{Connection, params};

use super::*;
use crate::db::Db;

fn meeting(c: &Connection, id: &str, title: &str, date: &str) {
    c.execute("INSERT INTO meetings(id, title, meeting_date) VALUES (?1, ?2, ?3)", params![id, title, date]).unwrap();
}

/// A transcript version with one segment per text; speakers cycle A/B.
fn version(c: &Connection, meeting_id: &str, no: i64, current: bool, texts: &[&str]) -> String {
    let vid = format!("{meeting_id}-v{no}");
    c.execute(
        "INSERT INTO transcript_versions(id, meeting_id, version_no, source, is_current) VALUES (?1, ?2, ?3, 'asr', ?4)",
        params![vid, meeting_id, no, current],
    )
    .unwrap();
    for label in ["A", "B"] {
        c.execute(
            "INSERT OR IGNORE INTO speakers(id, meeting_id, label) VALUES (?1, ?2, ?3)",
            params![format!("{meeting_id}-{label}"), meeting_id, label],
        )
        .unwrap();
    }
    for (i, t) in texts.iter().enumerate() {
        let speaker = format!("{meeting_id}-{}", if i % 2 == 0 { "A" } else { "B" });
        c.execute(
            "INSERT INTO transcript_segments(id, version_id, seq, speaker_id, start_ms, end_ms, raw_text)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![format!("{vid}-s{i}"), vid, i as i64, speaker, i as i64 * 1000, i as i64 * 1000 + 900, t],
        )
        .unwrap();
    }
    vid
}

fn summary(c: &Connection, meeting_id: &str, no: i64, current: bool, text: &str) {
    c.execute(
        "INSERT INTO summaries(id, meeting_id, version_no, template_snapshot_json, model_name, content_json, content_text, is_current)
         VALUES (?1, ?2, ?3, '{}', 'm', '[]', ?4, ?5)",
        params![format!("{meeting_id}-sum{no}"), meeting_id, no, text, current],
    )
    .unwrap();
    if current {
        c.execute("UPDATE meetings SET summary_status = 'done' WHERE id = ?1", [meeting_id]).unwrap();
    }
}

fn tag(c: &Connection, meeting_id: &str, name: &str) {
    c.execute("INSERT OR IGNORE INTO tags(id, name) VALUES (?1, ?1)", [name]).unwrap();
    c.execute("INSERT INTO meeting_tags(meeting_id, tag_id) VALUES (?1, ?2)", [meeting_id, name]).unwrap();
}

fn ids(page: &LibraryPage) -> Vec<&str> {
    page.items.iter().map(|i| i.summary.id.as_str()).collect()
}

fn query(text: &str) -> LibraryQuery {
    LibraryQuery { text: text.into(), ..Default::default() }
}

fn fixture() -> Db {
    let db = Db::open_in_memory().unwrap();
    db.with(|c| {
        meeting(c, "m1", "產品週會", "2026-12-01");
        version(c, "m1", 1, false, &["舊版本提到預算凍結"]);
        version(c, "m1", 2, true, &["今天討論發版時程", "QA 需要多兩天", "結論是延後一週"]);
        summary(c, "m1", 1, false, "決議\n舊摘要提到行銷活動");
        summary(c, "m1", 2, true, "決議\n發版延後一週，QA 補測。\n\n待辦\n通知客戶");
        tag(c, "m1", "產品");
        tag(c, "m1", "週會");

        meeting(c, "m2", "預算審查", "2026-11-15");
        version(c, "m2", 1, true, &["明年預算增加一成", "行銷活動預算維持"]);
        tag(c, "m2", "財務");

        meeting(c, "m3", "封存的會議", "2026-10-01");
        c.execute("UPDATE meetings SET is_archived = 1 WHERE id = 'm3'", [])?;
        meeting(c, "m4", "最愛 QA sync", "2026-12-10");
        c.execute("UPDATE meetings SET is_favorite = 1, transcript_status = 'failed' WHERE id = 'm4'", [])?;
        Ok(())
    })
    .unwrap();
    db
}

#[test]
fn lists_unarchived_newest_first_with_counts_and_preview() {
    let db = fixture();
    let page = db.with(|c| search(c, &LibraryQuery::default())).unwrap();
    assert_eq!(ids(&page), ["m4", "m1", "m2"]);
    assert_eq!(page.total, 3);
    let m1 = &page.items[1];
    assert_eq!(m1.speaker_count, 2);
    assert_eq!(m1.summary_preview.as_deref(), Some("發版延後一週，QA 補測。"));
    assert_eq!(m1.summary.tags, ["產品", "週會"]);
    assert_eq!(m1.summary.summary_status, "done");
    assert!(m1.hit.is_none());
    assert_eq!(page.items[0].speaker_count, 0);
    assert_eq!(page.items[0].summary_preview, None);
}

#[test]
fn trigram_search_covers_title_current_segments_and_current_summary_only() {
    let db = fixture();
    db.with(|c| {
        // In the current transcript: the earliest matching segment is shown.
        let page = search(c, &query("延後一週"))?;
        assert_eq!(ids(&page), ["m1"]);
        let hit = page.items[0].hit.as_ref().unwrap();
        assert_eq!(hit.source, "segment");
        assert_eq!(hit.segment_id.as_deref(), Some("m1-v2-s2"));
        assert_eq!(hit.start_ms, Some(2000));
        assert_eq!(hit.count, 2, "segment and current summary");
        assert_eq!(hit.snippet, "結論是延後一週");

        // Only an older version / older summary mention these: no hit.
        assert!(search(c, &query("預算凍結"))?.items.is_empty());
        assert_eq!(ids(&search(c, &query("行銷活動"))?), ["m2"]);

        // Title only.
        let page = search(c, &query("預算審"))?;
        assert_eq!(ids(&page), ["m2"]);
        assert_eq!(page.items[0].hit.as_ref().unwrap().source, "title");

        // Summary only, case-insensitive ASCII.
        let page = search(c, &query("通知客"))?;
        assert_eq!(page.items[0].hit.as_ref().unwrap().source, "summary");
        assert_eq!(ids(&search(c, &query("qa 補"))?), ["m1"]);
        Ok(())
    })
    .unwrap();
}

#[test]
fn short_queries_fall_back_to_like() {
    let db = fixture();
    db.with(|c| {
        assert_eq!(ids(&search(c, &query("預算"))?), ["m2"], "older m1 version mentions it too");
        assert_eq!(ids(&search(c, &query("qa"))?), ["m4", "m1"]);
        assert_eq!(ids(&search(c, &query("週"))?), ["m1"]);
        // LIKE wildcards are literal.
        assert!(search(c, &query("%"))?.items.is_empty());
        assert!(search(c, &query("_"))?.items.is_empty());
        Ok(())
    })
    .unwrap();
}

#[test]
fn fts_operators_are_matched_literally() {
    let db = fixture();
    db.with(|c| {
        assert!(search(c, &query("QA OR 預算"))?.items.is_empty());
        assert!(search(c, &query("\"QA\" NEAR"))?.items.is_empty());
        assert!(search(c, &query("a*b"))?.items.is_empty());
        Ok(())
    })
    .unwrap();
}

#[test]
fn filters_combine() {
    let db = fixture();
    db.with(|c| {
        let q = |f: fn(&mut LibraryQuery)| {
            let mut q = LibraryQuery::default();
            f(&mut q);
            q
        };
        assert_eq!(ids(&search(c, &q(|q| q.archived = Archived::Only))?), ["m3"]);
        assert_eq!(search(c, &q(|q| q.archived = Archived::Include))?.total, 4);
        assert_eq!(ids(&search(c, &q(|q| q.favorite_only = true))?), ["m4"]);
        assert_eq!(ids(&search(c, &q(|q| q.tags = vec!["產品".into(), "週會".into()]))?), ["m1"]);
        assert!(search(c, &q(|q| q.tags = vec!["產品".into(), "財務".into()]))?.items.is_empty());
        assert_eq!(ids(&search(c, &q(|q| q.transcript_status = vec!["failed".into()]))?), ["m4"]);
        assert_eq!(ids(&search(c, &q(|q| q.summary_status = vec!["none".into()]))?), ["m4", "m2"]);
        let range = q(|q| {
            q.date_from = Some("2026-11-01".into());
            q.date_to = Some("2026-12-01".into());
        });
        assert_eq!(ids(&search(c, &range)?), ["m1", "m2"]);
        assert_eq!(ids(&search(c, &q(|q| q.sort = Sort::DateAsc))?), ["m2", "m1", "m4"]);
        let limited = search(c, &q(|q| q.limit = Some(1)))?;
        assert_eq!((limited.items.len(), limited.total), (1, 3));

        let mut text_and_tag = query("QA");
        text_and_tag.tags = vec!["週會".into()];
        assert_eq!(ids(&search(c, &text_and_tag)?), ["m1"]);
        Ok(())
    })
    .unwrap();
}

#[test]
fn bad_input_is_rejected() {
    let db = fixture();
    db.with(|c| {
        let bad_date = LibraryQuery { date_from: Some("12/01".into()), ..Default::default() };
        assert!(matches!(search(c, &bad_date), Err(AppError::InvalidInput(_))));
        let bad_status = LibraryQuery { summary_status: vec!["nope".into()], ..Default::default() };
        assert!(matches!(search(c, &bad_status), Err(AppError::InvalidInput(_))));
        assert!(matches!(search(c, &query(&"字".repeat(201))), Err(AppError::InvalidInput(_))));
        Ok(())
    })
    .unwrap();
}

#[test]
fn snippets_cut_around_the_match() {
    assert_eq!(snippet("abcdefghij", "EF", 2), "…cdefgh…");
    assert_eq!(snippet("ab\ncd", "c", 5), "ab cd");
    assert_eq!(snippet("沒有命中的長句子", "xyz", 2), "沒有命中…");
    assert_eq!(preview("決議\n第一行\n第二行\n\n待辦\nx").as_deref(), Some("第一行 第二行"));
    assert_eq!(preview("決議\n"), None);
}

#[test]
fn tag_counts_and_last_tab() {
    let db = fixture();
    db.with(|c| {
        let t = tags(c)?;
        assert_eq!(t.iter().map(|t| (t.name.as_str(), t.count)).collect::<Vec<_>>(), [("產品", 1), ("財務", 1), ("週會", 1)]);
        set_last_tab(c, "m1", "summary")?;
        set_last_tab(c, "m1", "summary")?;
        let tab: String = c.query_row("SELECT last_tab FROM meetings WHERE id = 'm1'", [], |r| r.get(0))?;
        assert_eq!(tab, "summary");
        assert!(matches!(set_last_tab(c, "m1", "other"), Err(AppError::InvalidInput(_))));
        assert!(matches!(set_last_tab(c, "missing", "summary"), Err(AppError::NotFound(_))));
        Ok(())
    })
    .unwrap();
}

/// Search speed on a synthetic library: 300 one-hour meetings of 600
/// segments each (180k segments) plus a stale version for a third of them.
/// Prints timings only. Run with:
/// cargo test --lib library::tests::bench_search -- --ignored --nocapture
#[test]
#[ignore = "benchmark: builds ~240k synthetic segments"]
fn bench_search() {
    const MEETINGS: usize = 300;
    const SEGMENTS: usize = 600;
    let words = ["預算", "時程", "客戶", "部署", "測試", "架構", "需求", "風險", "人力", "合約", "介面", "效能"];
    let db = Db::open_in_memory().unwrap();
    let built = Instant::now();
    db.with(|c| {
        let tx = c.transaction()?;
        for m in 0..MEETINGS {
            let id = format!("m{m:04}");
            meeting(&tx, &id, &format!("第 {m} 次{}會議", words[m % words.len()]), &format!("2026-{:02}-{:02}", m % 12 + 1, m % 28 + 1));
            let texts: Vec<String> = (0..SEGMENTS)
                .map(|i| {
                    let (a, b) = (words[(m + i) % words.len()], words[(m * 7 + i * 3) % words.len()]);
                    format!("關於{a}的部分我們需要再確認一下{b}，第{i}點請大家會後回覆 ticket-{m}-{i}")
                })
                .collect();
            let refs: Vec<&str> = texts.iter().map(String::as_str).collect();
            if m % 3 == 0 {
                version(&tx, &id, 1, false, &refs[..SEGMENTS / 2]);
            }
            version(&tx, &id, 2, true, &refs);
            summary(&tx, &id, 1, true, &format!("重點\n{}與{}的討論", words[m % 12], words[(m + 5) % 12]));
        }
        tx.commit()?;
        Ok(())
    })
    .unwrap();
    println!("BENCH build meetings={MEETINGS} segments={} secs={:.1}", MEETINGS * SEGMENTS, built.elapsed().as_secs_f64());

    let cases: &[(&str, &str)] = &[
        ("list", ""),
        ("short-common", "預算"),
        ("short-rare", "效"),
        ("trigram-common", "需要再確認"),
        ("trigram-rare", "ticket-17-42"),
        ("trigram-none", "完全不存在的字"),
    ];
    for (name, text) in cases {
        let q = query(text);
        db.with(|c| search(c, &q)).unwrap(); // warm the page cache
        let runs = 5;
        let t = Instant::now();
        let mut page = None;
        for _ in 0..runs {
            page = Some(db.with(|c| search(c, &q)).unwrap());
        }
        let page = page.unwrap();
        println!(
            "BENCH {name} ms={:.1} total={} returned={}",
            t.elapsed().as_secs_f64() * 1000.0 / runs as f64,
            page.total,
            page.items.len()
        );
    }
}
