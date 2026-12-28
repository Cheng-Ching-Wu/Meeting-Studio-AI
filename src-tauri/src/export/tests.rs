use std::io::Read;

use rusqlite::params;

use super::*;
use crate::summaries::{ExportItem, ExportSection};

fn doc() -> Doc {
    Doc {
        title: "產品週會".into(),
        meeting_date: "2026-12-14".into(),
        duration_ms: Some(3_900_000),
        tags: vec!["產品".into(), "週會".into()],
        notes: Some("第一行\n第二行".into()),
        speakers: vec![("a".into(), "王小明".into()), ("b".into(), "B".into())],
        lines: vec![
            Line { start_ms: 1_500, end_ms: 4_000, speaker_id: Some("a".into()), speaker: Some("王小明".into()), text: "大家好，開始開會".into() },
            Line { start_ms: 3_725_250, end_ms: 3_730_000, speaker_id: None, speaker: None, text: "# 不是標題".into() },
        ],
        summary: Some(ExportSummary {
            template_name: "一般會議".into(),
            model_name: "qwen3:8b".into(),
            created_at: "2026-12-14T03:00:00Z".into(),
            stale: true,
            is_edited: false,
            sections: vec![
                ExportSection {
                    key: "decision".into(),
                    title: "決議".into(),
                    items: vec![ExportItem { text: "延後一週".into(), speakers: vec!["王小明".into()], cited_ms: vec![1_500, 62_000] }],
                    edited_text: None,
                    speakers: vec![],
                },
                ExportSection { key: "follow_up".into(), title: "待辦".into(), items: vec![], edited_text: Some("通知客戶".into()), speakers: vec!["B".into()] },
            ],
        }),
        audio_layout: "tracks".into(),
        parts: vec![
            Part { index: 1, file_name: "REC_0001.WAV".into(), start_ms: Some(0), duration_ms: Some(2_000_000) },
            Part { index: 2, file_name: "REC_0002.WAV".into(), start_ms: Some(2_000_000), duration_ms: Some(1_900_000) },
        ],
    }
}

fn opts(format: Format) -> ExportOptions {
    ExportOptions { format, ..Default::default() }
}

#[test]
fn times_and_file_names() {
    assert_eq!(clock(3_725_250), "01:02:05");
    assert_eq!(srt_time(3_725_250), "01:02:05,250");
    assert_eq!(srt_time(-5), "00:00:00,000");
    assert_eq!(file_name("週會: Q4/規劃?", "2026-12-14", Format::Docx), "2026-12-14 週會_ Q4_規劃_.docx");
    assert_eq!(file_name("報告...", "2026-12-14", Format::Md), "2026-12-14 報告.md");
    assert_eq!(file_name("x", "", Format::Txt), "x.txt");
    assert_eq!(file_name("", "", Format::Txt), "會議_.txt");
    assert_eq!(file_name("con", "", Format::Txt), "會議_con.txt");
    assert_eq!(file_name("COM1", "", Format::Srt), "會議_COM1.srt");
    assert_eq!(file_name("COMMIT", "", Format::Srt), "COMMIT.srt");
    assert!(file_name(&"長".repeat(300), "2026-01-01", Format::Json).chars().count() <= 125);
}

#[test]
fn markdown_has_every_part_and_escapes_markup() {
    let md = markdown(&doc(), &ExportOptions { citations: true, ..opts(Format::Md) });
    for want in [
        "# 產品週會\n",
        "- 長度：1 小時 5 分\n",
        "- 講者：王小明、B\n",
        "## 備註\n\n第一行  \n第二行",
        "> 注意：摘要產生後",
        "### 決議\n\n- 延後一週（講者：王小明；00:00:01、00:01:02）\n",
        "### 待辦\n\n通知客戶  \n（來源講者：B）",
        "**[00:00:01] 王小明**：大家好，開始開會",
        "**[01:02:05] 未指定講者**：\\# 不是標題",
    ] {
        assert!(md.contains(want), "missing {want:?} in\n{md}");
    }
    let bare = markdown(&doc(), &ExportOptions { include_info: false, include_summary: false, timestamps: false, speakers: false, ..opts(Format::Md) });
    assert_eq!(bare, "# 產品週會\n\n## 逐字稿\n\n大家好，開始開會\n\n\\# 不是標題\n");
}

/// The whole output, so a change to the shared layout cannot shift anything unnoticed.
#[test]
fn default_output_is_fixed() {
    let md = "# 產品週會\n\n- 日期：2026-12-14\n- 長度：1 小時 5 分\n- 講者：王小明、B\n- 標籤：產品、週會\n\n\
        ## 備註\n\n第一行  \n第二行\n\n\
        ## 摘要\n\n> 注意：摘要產生後逐字稿又有修改，內容可能需要更新。\n\n\
        ### 決議\n\n- 延後一週（講者：王小明）\n\n\
        ### 待辦\n\n通知客戶  \n（來源講者：B）\n\n\
        ## 逐字稿\n\n**[00:00:01] 王小明**：大家好，開始開會\n\n**[01:02:05] 未指定講者**：\\# 不是標題\n";
    assert_eq!(markdown(&doc(), &opts(Format::Md)), md);
    let txt = "產品週會\n日期：2026-12-14\n長度：1 小時 5 分\n講者：王小明、B\n標籤：產品、週會\n\
        \n【備註】\n第一行\n第二行\n\
        \n【摘要】\n注意：摘要產生後逐字稿又有修改，內容可能需要更新。\n\
        \n決議\n・延後一週（講者：王小明）\n\
        \n待辦\n通知客戶\n（來源講者：B）\n\
        \n【逐字稿】\n[00:00:01] 王小明：大家好，開始開會\n[01:02:05] 未指定講者：# 不是標題\n";
    assert_eq!(plain_text(&doc(), &opts(Format::Txt)), txt.replace('\n', "\r\n"));
}

#[test]
fn plain_text_uses_crlf() {
    let t = plain_text(&doc(), &opts(Format::Txt));
    assert!(t.starts_with("產品週會\r\n日期：2026-12-14\r\n"));
    assert!(t.contains("【摘要】\r\n"));
    assert!(t.contains("・延後一週（講者：王小明）\r\n"), "citations are off by default");
    assert!(t.contains("[00:00:01] 王小明：大家好，開始開會\r\n"));
    assert!(!t.replace("\r\n", "").contains('\n'));
}

#[test]
fn srt_splits_long_lines_and_keeps_times_inside_the_segment() {
    let mut d = doc();
    d.lines = vec![Line {
        start_ms: 10_000,
        end_ms: 20_000,
        speaker_id: None,
        speaker: Some("A".into()),
        text: "第一句話比較長一點，第二句話也不短喔。第三句話接著說下去，最後一句結束了".into(),
    }];
    let o = ExportOptions { srt_line_chars: 10, ..opts(Format::Srt) };
    let s = srt(&d, &o);
    let cues: Vec<&str> = s.split("\r\n\r\n").filter(|c| !c.is_empty()).collect();
    assert!(cues.len() >= 2, "{s}");
    assert!(cues[0].starts_with("1\r\n00:00:10,000 --> "));
    assert!(cues.last().unwrap().contains(" --> 00:00:20,000\r\n"));
    let mut last_end = 10_000;
    for cue in &cues {
        let lines: Vec<&str> = cue.split("\r\n").collect();
        let (a, b) = lines[1].split_once(" --> ").unwrap();
        let ms = |t: &str| {
            let (hms, milli) = t.split_once(',').unwrap();
            let p: Vec<i64> = hms.split(':').map(|x| x.parse().unwrap()).collect();
            ((p[0] * 60 + p[1]) * 60 + p[2]) * 1000 + milli.parse::<i64>().unwrap()
        };
        assert_eq!(ms(a), last_end, "cues follow each other");
        assert!(ms(b) >= ms(a));
        last_end = ms(b);
        assert!(lines.len() - 2 <= 2, "at most two text lines: {cue}");
        for text in &lines[2..] {
            assert!(text.chars().count() <= 10, "line too long: {text}");
        }
    }
    assert!(cues[0].contains("A："));
    assert!(!cues[1].contains("A："), "speaker only on the first cue");
    // Nothing is lost.
    let joined: String = cues.iter().flat_map(|c| c.split("\r\n").skip(2)).collect();
    assert_eq!(joined.replace("A：", ""), d.lines[0].text.replace(' ', ""));
}

#[test]
fn json_follows_the_options() {
    let v = json_value(&doc(), &opts(Format::Json));
    assert_eq!(v["schemaVersion"], 1);
    assert_eq!(v["meeting"]["durationMs"], 3_900_000);
    assert_eq!(v["transcript"][0]["startMs"], 1500);
    assert_eq!(v["transcript"][0]["speakerId"], "a");
    assert_eq!(v["speakers"][0]["name"], "王小明");
    assert_eq!(v["summary"]["sections"][0]["items"][0]["citedMs"][1], 62_000);
    let lean = json_value(&doc(), &ExportOptions { include_summary: false, timestamps: false, speakers: false, include_info: false, ..opts(Format::Json) });
    assert!(lean.get("summary").is_none() && lean.get("speakers").is_none());
    assert!(lean["transcript"][0].get("startMs").is_none());
    assert!(lean["meeting"].get("notes").is_none());
}

#[test]
fn json_lists_the_parts_of_a_multi_file_meeting() {
    let v = json_value(&doc(), &opts(Format::Json));
    assert_eq!(v["meeting"]["audioLayout"], "tracks");
    assert_eq!(v["parts"][1]["index"], 2);
    assert_eq!(v["parts"][1]["fileName"], "REC_0002.WAV");
    assert_eq!(v["parts"][1]["startMs"], 2_000_000);
    assert_eq!(v["parts"][1]["durationMs"], 1_900_000);
    let lean = json_value(&doc(), &ExportOptions { include_info: false, ..opts(Format::Json) });
    assert!(lean.get("parts").is_none());
    let single = json_value(&Doc { parts: vec![], audio_layout: "single".into(), ..doc() }, &opts(Format::Json));
    assert!(single.get("parts").is_none() && single["meeting"].get("audioLayout").is_none());
}

#[test]
fn docx_is_a_word_package_with_the_text() {
    let bytes = docx(&doc(), &opts(Format::Docx)).unwrap();
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
    let mut xml = String::new();
    zip.by_name("word/document.xml").unwrap().read_to_string(&mut xml).unwrap();
    for want in ["產品週會", "延後一週", "大家好，開始開會", "第二行", "Heading1"] {
        assert!(xml.contains(want), "missing {want}");
    }
    let mut styles = String::new();
    zip.by_name("word/styles.xml").unwrap().read_to_string(&mut styles).unwrap();
    assert!(styles.contains("heading 1") && styles.contains(CJK_FONT));
}

#[test]
fn options_and_requests_are_checked() {
    let none = ExportOptions { include_info: false, include_summary: false, include_transcript: false, ..opts(Format::Md) };
    assert!(none.validate().is_err());
    assert!(ExportOptions { srt_line_chars: 3, ..opts(Format::Srt) }.validate().is_err());
    let dir = tempfile::tempdir().unwrap();
    let ok = dir.path().join("a.md").display().to_string();
    let req = |path: String, format| ExportRequest { meeting_id: "m".into(), options: opts(format), path };
    assert!(req(ok.clone(), Format::Md).validate().is_ok());
    assert!(req(ok, Format::Docx).validate().is_err(), "extension must match");
    assert!(req("a.md".into(), Format::Md).validate().is_err(), "relative");
    assert!(req(dir.path().join("missing/a.md").display().to_string(), Format::Md).validate().is_err());
}

#[test]
fn write_file_replaces_without_leftovers() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("x.txt");
    std::fs::write(&path, "old").unwrap();
    write_file(&path, b"new").unwrap();
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "new");
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
}

#[test]
fn loads_current_version_with_names_and_previews() {
    let db = Db::open_in_memory().unwrap();
    db.with(|c| {
        c.execute("INSERT INTO meetings(id, title, meeting_date, duration_ms) VALUES ('m', '週會', '2026-12-14', 60000)", [])?;
        c.execute("INSERT INTO speakers(id, meeting_id, label, display_name) VALUES ('sa', 'm', 'A', '王小明'), ('sb', 'm', 'B', NULL), ('sc', 'm', 'C', NULL)", [])?;
        c.execute("INSERT INTO transcript_versions(id, meeting_id, version_no, source) VALUES ('v1', 'm', 1, 'asr')", [])?;
        c.execute("INSERT INTO transcript_versions(id, meeting_id, version_no, source, is_current) VALUES ('v2', 'm', 2, 'manual', 1)", [])?;
        for (id, v, seq, sp, raw, edited) in [
            ("s0", "v1", 0, "sa", "舊的", None),
            ("s1", "v2", 0, "sa", "原文", Some("改過的")),
            ("s2", "v2", 1, "sb", "第二段", None),
            ("s3", "v2", 2, "sb", "  ", None),
        ] {
            c.execute(
                "INSERT INTO transcript_segments(id, version_id, seq, speaker_id, start_ms, end_ms, raw_text, edited_text) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![id, v, seq, sp, seq * 1000, seq * 1000 + 900, raw, edited],
            )?;
        }
        Ok(())
    })
    .unwrap();
    db.with(|c| {
        let d = load(c, "m")?;
        assert_eq!(d.lines.iter().map(|l| l.text.as_str()).collect::<Vec<_>>(), ["改過的", "第二段"]);
        assert_eq!(d.speakers.iter().map(|(_, n)| n.as_str()).collect::<Vec<_>>(), ["王小明", "講者 B"], "C has no lines");
        assert!(d.summary.is_none());
        let p = preview(c, Some("m"), &opts(Format::Docx))?;
        assert_eq!(p.file_name, "2026-12-14 週會.docx");
        assert!(p.text.is_empty() && p.blocks.contains(&Block::Lines(vec![
            ("[00:00:00] 王小明".into(), "改過的".into()),
            ("[00:00:01] 講者 B".into(), "第二段".into()),
        ])));
        let p = preview(c, Some("m"), &opts(Format::Md))?;
        assert!(p.text.contains("**[00:00:00] 王小明**：改過的") && !p.blocks.is_empty());
        assert!(p.notes.iter().any(|n| n.contains("還沒有摘要")));
        assert!(!p.has_summary && p.has_transcript);
        assert!(matches!(load(c, "nope"), Err(AppError::NotFound(_))));
        Ok(())
    })
    .unwrap();
}

// -- templates ---------------------------------------------------------------

fn with(id: &str, format: Format) -> ExportOptions {
    let t = template::builtins().into_iter().find(|t| t.id == id).unwrap().definition;
    ExportOptions { speakers: t.speakers, timestamps: t.timestamps, citations: t.citations, template: Some(t), ..opts(format) }
}

fn part(bytes: Vec<u8>, name: &str) -> Option<String> {
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
    let mut xml = String::new();
    zip.by_name(name).ok()?.read_to_string(&mut xml).unwrap();
    Some(xml)
}

#[test]
fn builtin_templates_are_valid_and_standard_changes_nothing() {
    let all = template::builtins();
    assert_eq!(all.iter().filter(|t| t.is_default).map(|t| t.id.as_str()).collect::<Vec<_>>(), [template::STANDARD_ID]);
    for t in &all {
        t.definition.check().unwrap();
    }
    assert_eq!(markdown(&doc(), &with("standard", Format::Md)), markdown(&doc(), &opts(Format::Md)));
    assert_eq!(plain_text(&doc(), &with("standard", Format::Txt)), plain_text(&doc(), &opts(Format::Txt)));
}

#[test]
fn formal_minutes_put_decisions_first_and_only_once() {
    let mut d = doc();
    d.summary.as_mut().unwrap().sections[0].items[0].text = "延後|一週\n再確認".into();
    let md = markdown(&d, &ExportOptions { citations: true, ..with("formal", Format::Md) });
    assert!(md.contains("| 項目 | 內容 |\n| --- | --- |\n| 日期 | 2026-12-14 |\n"), "{md}");
    assert!(md.contains("## 決議事項\n\n> 注意"), "{md}");
    assert!(md.contains("| 編號 | 決議 | 講者 | 引用時間 |\n| --- | --- | --- | --- |\n| 1 | 延後\\|一週<br>再確認 | 王小明 | 00:00:01、00:01:02 |\n\n## 討論摘要\n\n### 待辦"), "{md}");
    assert!(!md.contains("### 決議") && !md.contains("逐字稿\n\n**"));
    assert_eq!(md.matches("注意：").count(), 1);
    let txt = plain_text(&doc(), &with("formal", Format::Txt));
    assert!(txt.contains("日期：2026-12-14\r\n") && txt.contains("・延後一週（講者：王小明）\r\n"), "{txt}");
}

#[test]
fn formal_word_file_has_tables_colours_and_page_numbers() {
    let bytes = docx(&doc(), &with("formal", Format::Docx)).unwrap();
    let body = part(bytes.clone(), "word/document.xml").unwrap();
    assert_eq!(body.matches("<w:tbl>").count(), 2);
    assert!(body.contains(r#"w:fill="1F3A5F""#) && body.contains(r#"w:val="double""#));
    let footer = part(bytes.clone(), "word/footer1.xml").unwrap();
    assert!(footer.contains("PAGE") && footer.contains("NUMPAGES"), "{footer}");
    assert!(part(bytes, "word/styles.xml").unwrap().contains("1F3A5F"));
    assert!(part(docx(&doc(), &opts(Format::Docx)).unwrap(), "word/footer1.xml").is_none());
}

#[test]
fn missing_parts_leave_no_empty_headings() {
    let mut d = doc();
    d.notes = None;
    d.summary.as_mut().unwrap().sections.remove(1);
    let md = markdown(&d, &with("formal", Format::Md));
    assert!(!md.contains("討論摘要") && !md.contains("備註"), "{md}");
    d.summary.as_mut().unwrap().sections[0].items.clear();
    assert!(!markdown(&d, &with("formal", Format::Md)).contains("##"));
    d.summary = None;
    assert!(!markdown(&d, &with("brief", Format::Md)).contains("##"));
}

#[test]
fn an_edited_decision_section_is_text_not_a_table() {
    let mut d = doc();
    let sec = &mut d.summary.as_mut().unwrap().sections[0];
    sec.items.clear();
    sec.edited_text = Some("改寫過的決議".into());
    let md = markdown(&d, &with("formal", Format::Md));
    assert!(md.contains("改寫過的決議") && !md.contains("編號"));
}

#[test]
fn merging_joins_only_one_speakers_neighbours() {
    let line = |id: Option<&str>, text: &str| Line { start_ms: 0, end_ms: 1, speaker_id: id.map(Into::into), speaker: id.map(Into::into), text: text.into() };
    let long = "長".repeat(MERGED_CHARS);
    let lines = [line(Some("a"), "好的。"), line(Some("a"), "OK,"), line(Some("a"), "next"), line(Some("b"), "是"), line(None, "一"), line(None, "二"), line(Some("a"), &long), line(Some("a"), "完")];
    let got: Vec<String> = merge_lines(&lines).into_iter().map(|l| l.text).collect();
    assert_eq!(got, ["好的。OK, next", "是", "一", "二", long.as_str(), "完"]);
}

#[test]
fn transcript_table_follows_the_shown_columns() {
    let mut t = template::standard();
    t.line_style = LineStyle::Table;
    let o = ExportOptions { template: Some(t), timestamps: false, ..opts(Format::Md) };
    assert!(markdown(&doc(), &o).contains("| 講者 | 內容 |\n| --- | --- |\n| 王小明 | 大家好，開始開會 |\n"));
    assert!(docx(&doc(), &ExportOptions { format: Format::Docx, speakers: false, ..o }).is_ok());
}

#[test]
fn template_checks_and_old_jobs() {
    let mut bad = with("formal", Format::Docx);
    bad.include_info = false;
    bad.include_summary = false;
    assert!(bad.validate().is_err(), "nothing of the template is left");
    let mut twice = template::standard();
    twice.blocks.push(twice.blocks[0].clone());
    assert!(twice.check().is_err());
    // A job queued before templates existed can still be read.
    let old: ExportRequest = serde_json::from_value(json!({
        "meetingId": "m", "path": "C:/a.md", "options": { "format": "md", "includeSummary": false }
    }))
    .unwrap();
    assert!(old.options.template.is_none() && !old.options.include_summary);
    // The template goes through a job's JSON unchanged.
    let o = with("formal", Format::Docx);
    let back: ExportOptions = serde_json::from_value(serde_json::to_value(&o).unwrap()).unwrap();
    assert_eq!(back.template, o.template);
}

#[test]
fn preview_blocks_are_clipped_and_have_a_stable_shape() {
    let rows = |n: usize| (0..n).map(|_| (String::new(), "字".repeat(10))).collect::<Vec<_>>();
    let (b, cut) = clip(vec![Block::Title("t".into()), Block::Lines(rows(5)), Block::Title("x".into())], 25);
    assert!(cut);
    assert_eq!(b, [Block::Title("t".into()), Block::Lines(rows(3))]);
    assert!(!clip(vec![Block::Lines(rows(2))], 25).1);
    assert_eq!(serde_json::to_value(Block::Heading { level: 1, text: "a".into() }).unwrap(), json!({ "kind": "heading", "value": { "level": 1, "text": "a" } }));
    assert_eq!(serde_json::to_value(Block::Fields(vec![("日期", "x".into())])).unwrap(), json!({ "kind": "fields", "value": [["日期", "x"]] }));
}

#[test]
fn custom_templates_are_saved_defaulted_and_deleted() {
    use template::{delete, list, save, set_default};
    let db = Db::open_in_memory().unwrap();
    db.with(|c| {
        assert_eq!(list(c)?.len(), 4);
        assert_eq!(save(c, Some("formal"), template::standard()).unwrap_err().code(), "TEMPLATE_BUILTIN");
        assert_eq!(delete(c, "formal").unwrap_err().code(), "TEMPLATE_BUILTIN");
        assert!(matches!(save(c, Some("nope"), template::standard()), Err(AppError::NotFound(_))));

        let mut input = template::standard();
        input.name = "  團隊範本 ".into();
        input.blocks.reverse();
        let mine = save(c, None, input.clone())?;
        assert_eq!((mine.definition.name.as_str(), mine.is_builtin, mine.is_default), ("團隊範本", false, false));
        assert_eq!(mine.definition.blocks, input.blocks, "the order is kept");
        input.name = "改名".into();
        assert_eq!(save(c, Some(&mine.id), input)?.id, mine.id);

        let default = |c: &Connection| -> AppResult<Vec<String>> { Ok(list(c)?.into_iter().filter(|t| t.is_default).map(|t| t.id).collect()) };
        set_default(c, "formal")?;
        assert_eq!(default(c)?, ["formal"]);
        set_default(c, &mine.id)?;
        assert_eq!(default(c)?, [mine.id.clone()]);
        assert!(set_default(c, "nope").is_err());
        delete(c, &mine.id)?;
        assert_eq!(default(c)?, [template::STANDARD_ID], "back to the standard one");
        assert_eq!(list(c)?.len(), 4);
        Ok(())
    })
    .unwrap();
}

#[test]
fn template_files_round_trip_and_refuse_other_json() {
    use template::{read_file, write_template};
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("t.json");
    let formal = template::builtins().remove(1).definition;
    write_template(&path, &formal).unwrap();
    assert_eq!(read_file(&path).unwrap(), formal);
    assert!(write_template(&dir.path().join("t.txt"), &formal).is_err());
    let good = std::fs::read_to_string(&path).unwrap();
    for bad in [
        good.replace("\"schemaVersion\": 1", "\"schemaVersion\": 2"),
        good.replace("\"fontPt\": 11", "\"fontPt\": 99"),
        good.replace("\"look\": \"formal\"", "\"look\": \"other\""),
        // A summary template's file.
        r#"{"schemaVersion":1,"template":{"name":"x","sections":[]}}"#.into(),
    ] {
        assert_ne!(bad, good);
        std::fs::write(&path, bad).unwrap();
        assert_eq!(read_file(&path).unwrap_err().code(), "INVALID_INPUT");
    }
}

#[test]
fn every_builtin_previews_the_sample_without_warnings() {
    let db = Db::open_in_memory().unwrap();
    db.with(|c| {
        for t in template::builtins() {
            let p = preview(c, None, &with(&t.id, Format::Docx))?;
            assert!(p.notes.is_empty() && !p.truncated && p.blocks.len() > 2, "{}", t.id);
        }
        Ok(())
    })
    .unwrap();
}

/// Writes one Word file per template for looking at in Word:
/// `EXPORT_SAMPLES=<folder> cargo test --lib word_samples -- --ignored`.
#[test]
#[ignore = "writes files to look at by hand"]
fn word_samples() {
    let dir = PathBuf::from(std::env::var("EXPORT_SAMPLES").expect("EXPORT_SAMPLES"));
    for t in template::builtins() {
        std::fs::write(dir.join(format!("{}.docx", t.id)), docx(&doc(), &with(&t.id, Format::Docx)).unwrap()).unwrap();
    }
}
