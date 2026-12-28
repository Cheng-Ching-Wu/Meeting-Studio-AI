//! A made-up meeting for previewing templates without opening a real one.

use super::{Doc, Line};
use crate::summaries::{ExportItem, ExportSection, ExportSummary};

pub fn doc() -> Doc {
    let names = ["林雅文", "陳柏宇", "黃思齊"];
    let ids = ["a", "b", "c"];
    let line = |at: i64, who: usize, text: &str| Line {
        start_ms: at * 1000,
        end_ms: at * 1000 + 8000,
        speaker_id: Some(ids[who].into()),
        speaker: Some(names[who].into()),
        text: text.into(),
    };
    let item = |text: &str, who: &[usize], at: i64| ExportItem {
        text: text.into(),
        speakers: who.iter().map(|i| names[*i].into()).collect(),
        cited_ms: vec![at * 1000],
    };
    let section = |key: &str, title: &str, items| ExportSection { key: key.into(), title: title.into(), items, edited_text: None, speakers: vec![] };
    Doc {
        title: "官網改版週會（範例）".into(),
        meeting_date: "2026-01-05".into(),
        duration_ms: Some(48 * 60_000),
        tags: vec!["官網".into(), "週會".into()],
        notes: Some("下次會議前先看過新版首頁的設計稿。".into()),
        speakers: ids.iter().zip(names).map(|(i, n)| (i.to_string(), n.to_string())).collect(),
        lines: vec![
            line(12, 0, "首頁的設計稿昨天定稿了，這週開始切版。"),
            line(41, 0, "手機版的選單有小改，等一下給大家看。"),
            line(95, 1, "轉址清單我整理了一半，產品頁的部分還沒列完。"),
            line(154, 0, "那上線日延到 1 月 18 日，大家可以嗎？"),
            line(172, 1, "可以，這樣測試時間比較夠。"),
            line(201, 2, "那前一週開始，舊站就先不要再更新內容。"),
            line(248, 2, "英文版的翻譯時程我還在確認，下週回報。"),
        ],
        summary: Some(ExportSummary {
            template_name: "一般會議".into(),
            model_name: String::new(),
            created_at: String::new(),
            stale: false,
            is_edited: false,
            sections: vec![
                section("highlight", "重點", vec![item("新版首頁設計已完成，進入切版階段。", &[0], 12), item("舊網址轉址清單還缺產品頁。", &[1], 95)]),
                section("decision", "已確認決議", vec![item("新版官網延到 1 月 18 日上線。", &[0, 1], 154), item("上線前一週停止更新舊站內容。", &[2], 201)]),
                section("question", "未解決問題", vec![item("英文版是否同時上線，等翻譯時程確認。", &[2], 248)]),
            ],
        }),
        audio_layout: "single".into(),
        parts: vec![],
    }
}
