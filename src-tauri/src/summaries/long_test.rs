use std::time::{Duration, Instant};

use super::*;
use crate::jobs::{JobEvent, JobKind, JobQueue};

// Each agenda item spans five minutes and ends with one explicit resolution.
const AGENDA: [(&str, &str, &str, &str); 12] = [
    ("展示安排", "改到週五上午", "場地的投影接頭是否相容", "場務可以沿用原本預留的會議室"),
    ("測試範圍", "先驗證登入與登出流程", "密碼重設是否已涵蓋所有例外", "測試環境已有相同版本的服務"),
    ("報表格式", "報表以月為單位顯示", "跨月份的統計歸屬", "目前的資料可以依日期重新分組"),
    ("客服入口", "在首頁放置固定的支援連結", "手機版會不會遮住其他按鈕", "設計稿已包含桌面與手機畫面"),
    ("字典維護", "以共用清單管理專有名詞", "不同部門的用詞衝突", "清單中已有各部門提供的常用詞"),
    ("無障礙驗收", "首輪以鍵盤操作為驗收重點", "讀屏軟體的播報順序", "已有一份常見鍵盤互動的檢查表"),
    ("備份策略", "保留最近七份每日備份", "假日備份的執行時間", "目前的儲存空間可容納現有備份"),
    ("導覽說明", "將快速入門放在第一次啟動時顯示", "哪些提示需要支援多語系", "使用者測試曾反映入口位置難找"),
    ("匯出檔名", "將會議日期放在預設檔名的最前面", "檔名有重複時的提示", "早期匯出只用了會議名稱"),
    ("版面配置", "以左欄呈現篩選條件", "視窗縮小時側欄如何收合", "既有列表在寬視窗仍有足夠空間"),
    ("影片示範", "採用兩分鐘的短版示範", "字幕是否需要再做人工校對", "初版腳本已列出畫面與操作步驟"),
    ("上線順序", "先讓內部測試人員使用新版", "何時開放給其他人", "測試人員已準備好用來確認功能的範例"),
];

const TURN_MS: i64 = 30_000;
const DURATION_MS: i64 = 3_600_000;

fn synthetic_turns(topic: &str, decision: &str, question: &str, context: &str) -> [String; 10] {
    [
        format!("接下來討論{topic}。{context}，這是目前手上的資訊。我們先列出各自理解的狀況，再確認是已知的事實或需要驗證的假設。這段希望保留足夠的時間討論，大家可以補充目前看到的限制。"),
        format!("我想先補充{topic}的背景。{context}，但現有的準備只涵蓋最常見的情境。若使用者從別的入口開始，仍有幾個步驟需要確認。這些資訊先作為比較的基準，討論時也能知道是哪個前提不同。"),
        format!("針對{topic}，有人建議維持原本的安排，也有人提議{decision}。兩個想法都只是提案，目前還沒有採用任何一個。我們希望比較需要投入的時間，以及哪個方案能讓第一次接觸的人比較容易理解。"),
        format!("從目前的回饋看來，{topic}有兩種常見情境。第一種可以沿用既有的做法，第二種需要額外一步確認。我建議把這兩種情境分開記錄，否則會把熟悉操作的回饋和第一次使用的回饋混在一起。"),
        format!("還有一個問題是{question}。我手上還沒有證據可以回答，所以先列為未解決，等手邊的資料齊全再回頭看。即使其他部分可以先往下進行，這一題也不該直接寫成已確認或當成大家已經同意。"),
        format!("我同意把範圍釐清之後再比較{topic}的選項。如果後續的測試結果和預期不同，我們要能找到使用過的資料和記錄。今天能確認的是目前討論的內容，還不能把沒有談到的情況延伸成既定規格。"),
        format!("關於{topic}的風險，我擔心只看最順利的流程會忽略例外。可以找兩個不同的例子來比對，再核對目前的紀錄是否完整。這是驗證方式的建議，並不表示已經排定時間，也沒有確認具體人選。"),
        format!("在收斂{topic}之前，我把大家的觀點整理一下。{context}；至於剛才提出的其它做法，先記錄理由和可能影響。如果最後選擇某一個方案，也保留這些背景，以後有新資訊時可以回頭比較。"),
        format!("我再確認一次{topic}的提案內容。仍有疑問的地方可以提出來，我們在這段會議只處理有足夠資訊的部分。像{question}，到現在都沒有明確答案，請仍放在未解問題，避免被誤讀為已經處理。"),
        format!("主席逐一確認，四位講者都同意了。關於{topic}，本次會議已確認的決議是「{decision}」，正式採用這個方案並記入會議紀錄。其餘提案留作討論資料，{question}仍未解決，會後有新資訊再提出。"),
    ]
}

fn make_hour_fixture(db: &Db) -> (usize, usize, HashSet<String>) {
    db.with(|c| {
        let tx = c.transaction()?;
        tx.execute(
            "INSERT INTO meetings(id, title, meeting_date, duration_ms, transcript_status)
             VALUES ('synthetic-hour','Synthetic acceptance','2026-12-14',?1,'done')", [DURATION_MS],
        )?;
        tx.execute_batch(
            "INSERT INTO transcript_versions(id, meeting_id, version_no, source, is_current)
                VALUES ('hour-version','synthetic-hour',1,'asr',1);
             INSERT INTO models(id, kind, name, provider, source)
                VALUES ('summary-qwen3-4b','summary','Qwen3 4B','ollama','qwen3:4b'),
                       ('summary-qwen3-8b','summary','Qwen3 8B','ollama','qwen3:8b');",
        )?;
        for label in ["A", "B", "C", "D"] {
            tx.execute("INSERT INTO speakers(id, meeting_id, label) VALUES (?1,'synthetic-hour',?1)", [label])?;
        }
        let mut count = 0;
        let mut characters = 0;
        let mut decision_ids = HashSet::new();
        {
            let mut stmt = tx.prepare(
                "INSERT INTO transcript_segments(id, version_id, seq, speaker_id, start_ms, end_ms, raw_text, normalized_text)
                 VALUES (?1,'hour-version',?2,?3,?4,?5,?6,?6)",
            )?;
            for (topic, decision, question, context) in AGENDA {
                let turns = synthetic_turns(topic, decision, question, context);
                let last_turn = turns.len() - 1;
                for (index, text) in turns.into_iter().enumerate() {
                    let id = format!("turn-{count}");
                    let speaker = ["A", "B", "C", "D"][index % 4];
                    let start = count as i64 * TURN_MS;
                    characters += text.chars().count();
                    count += 1;
                    stmt.execute(params![id, count as i64, speaker, start, start + TURN_MS, text])?;
                    if index == last_turn { decision_ids.insert(id); }
                }
            }
        }
        tx.commit()?;
        Ok((count, characters, decision_ids))
    }).unwrap()
}

#[test]
#[ignore = "runs a one-hour synthetic transcript on the installed local Ollama qwen3:8b model (minutes)"]
fn e2e_one_hour_synthetic_summary() {
    let db = Arc::new(Db::open_in_memory().unwrap());
    let (segments, characters, decision_ids) = make_hour_fixture(&db);
    assert_eq!(segments as i64 * TURN_MS, DURATION_MS);
    assert!(characters > 9_000);
    let request = SummaryRequest {
        meeting_id: "synthetic-hour".into(), version_id: "hour-version".into(),
        // The acceptance baseline is 8B; MEETING_STUDIO_SUMMARY_MODEL=summary-qwen3-4b compares the small one.
        options: SummaryOptions {
            model_id: std::env::var("MEETING_STUDIO_SUMMARY_MODEL").unwrap_or_else(|_| "summary-qwen3-8b".into()),
            ..Default::default()
        },
    };
    let queue = JobQueue::new(db.clone(), Box::new(|event| {
        let JobEvent::Changed { job } = event;
        if job.status == "running" && job.stage.as_deref() == Some("summary_generate") {
            if let Some(progress) = job.progress {
                println!("progress_percent={:.0}", progress * 100.0);
            }
        }
    })).unwrap();
    queue.register(JobKind::Summarize, Arc::new(SummaryJob(db.clone(), Arc::default())));
    queue.start();
    let start = Instant::now();
    let job = queue.enqueue(JobKind::Summarize, Some(&request.meeting_id), Some(&request.options.model_id), &json!(request)).unwrap();
    loop {
        let state = queue.get(&job.id).unwrap();
        if !matches!(state.status.as_str(), "queued" | "running") {
            assert_eq!(state.status, "succeeded", "{:?}", state.error_code);
            break;
        }
        assert!(start.elapsed() < Duration::from_secs(900), "long summary job timed out");
        std::thread::sleep(Duration::from_millis(100));
    }
    let result = db.with(|c| get(c, &request.meeting_id, None)).unwrap().unwrap();
    queue.shutdown();
    let all_items: Vec<_> = result.sections.iter().flat_map(|section| &section.items).collect();
    let citations = all_items.iter().map(|item| item.citations.len()).sum::<usize>();
    let decisions = result.sections.iter().find(|section| section.key == "decision").unwrap();
    let decision_coverage: HashSet<_> = decisions.items.iter().flat_map(|item| &item.citations)
        .filter(|citation| decision_ids.contains(&citation.segment_id)).map(|citation| &citation.segment_id).collect();
    println!("ONE_HOUR_SUMMARY {}", json!({
        "durationMs": DURATION_MS, "segments": segments, "characters": characters, "speakers": result.speaker_names.len(),
        "chunks": result.stats.chunks, "retries": result.stats.retries, "sections": result.sections.len(), "items": all_items.len(),
        "citations": citations, "discardedReferences": result.stats.discarded_references, "discardedItems": result.stats.discarded_items,
        "decisions": decisions.items.len(), "expectedDecisionSources": decision_ids.len(), "citedDecisionSources": decision_coverage.len(),
        "elapsedSeconds": (start.elapsed().as_secs_f64() * 10.0).round() / 10.0,
    }));
    // Diagnostics (synthetic data only): batch ranges, and where each
    // agenda item's resolution segment ended up.
    let (rows, template) = db.with(|c| Ok((source_rows(c, &request)?, request.options.template(c)?))).unwrap();
    let (_, chunks) = plan(&rows, &template.definition, request.options.detail_level).unwrap();
    for (i, chunk) in chunks.iter().enumerate() {
        let (lo, hi) = (chunk.refs.iter().min().unwrap(), chunk.refs.iter().max().unwrap());
        println!("CHUNK {i}: segments {}..={} (turn-{}..turn-{})", lo, hi, lo - 1, hi - 1);
    }
    let mut decision_ids_sorted: Vec<_> = decision_ids.iter().cloned().collect();
    decision_ids_sorted.sort_by_key(|id| id.trim_start_matches("turn-").parse::<i64>().unwrap());
    for id in &decision_ids_sorted {
        let turn: i64 = id.trim_start_matches("turn-").parse().unwrap();
        let chunk = chunks.iter().position(|c| c.refs.contains(&(turn + 1))).unwrap();
        let topic_start = chunks.iter().position(|c| c.refs.contains(&(turn - 8))).unwrap();
        let cited_in: Vec<_> = result.sections.iter()
            .filter(|s| s.items.iter().any(|item| item.citations.iter().any(|c| &c.segment_id == id)))
            .map(|s| s.key.as_str()).collect();
        println!("DECISION {id} topic={} chunk={chunk} topic_starts_in_chunk={topic_start} cited_in={cited_in:?}", AGENDA[(turn / 10) as usize].0);
    }
    let merged = decisions.items.iter()
        .filter(|item| item.citations.iter().filter(|c| decision_ids.contains(&c.segment_id)).count() > 1).count();
    let repeated = decision_ids.iter().filter(|id| result.sections.iter()
        .any(|s| s.key != "decision" && s.items.iter().any(|item| item.citations.iter().any(|c| &c.segment_id == *id)))).count();
    println!("DECISION_QUALITY {}", json!({"cited": decision_coverage.len(), "expected": decision_ids.len(), "mergedItems": merged, "repeatedElsewhere": repeated}));
    for item in &decisions.items {
        let ids: Vec<_> = item.citations.iter().map(|c| c.segment_id.as_str()).collect();
        println!("DECISION_ITEM {ids:?} {}", item.text);
    }
    assert!(result.stats.chunks > 1);
    assert_eq!(result.version.transcript_version_no, Some(1));
    assert!(!result.version.stale);
    assert!(all_items.iter().all(|item| !item.citations.is_empty()));
    for source in all_items.iter().flat_map(|item| &item.citations) {
        let turn = source.segment_id.strip_prefix("turn-").unwrap().parse::<i64>().unwrap();
        assert!((0..segments as i64).contains(&turn));
        assert_eq!(source.start_ms, turn * TURN_MS);
        assert_eq!(source.end_ms, source.start_ms + TURN_MS);
    }
    assert_eq!(decision_coverage.len(), decision_ids.len(), "each confirmed decision should cite its resolution segment");
}
