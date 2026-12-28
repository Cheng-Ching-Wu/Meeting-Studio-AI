# 資料庫

SQLite，一個檔案：`<資料夾>/meeting-studio.db`（資料夾位置見「系統設定」，預設為 `%LOCALAPPDATA%\com.meetingstudio.app`，可搬到其他位置，見 ARCHITECTURE.md 的 `location.rs`）。結構定義在 `src-tauri/migrations/`，存取都經過 Rust（`src-tauri/src/db/`）；前端不能直接下 SQL。

## 原則

- **ID** 一律是 UUID v4 文字；**時間** 一律是 UTC ISO-8601 文字（`2026-12-11T08:29:27.123Z`）。
- **檔案路徑** 存相對於資料夾的路徑。讀取時要經 `AppPaths::resolve_stored` 解析，它會拒絕任何跑出資料夾的路徑（`..`、絕對路徑）。
- **不存任何憑證。** Hugging Face Token 只在 Windows 認證管理員；`app_settings` 只接受白名單內的鍵（`db/settings.rs` 的 `ALLOWED_KEYS`），白名單裡沒有可放憑證的項目。
- **刻意沒有待辦 / 行動項目的資料表**（V1 範圍外）。`processing_jobs` 是背景工作佇列，不是待辦功能；`db::tests::has_no_action_item_tables` 會檢查這點。
- **歷史不被覆寫**：逐字稿與摘要都以版本保存，每個會議最多一個「目前版本」（部分唯一索引保證）。

## 連線設定

開啟時設定：

| PRAGMA | 值 | 理由 |
|---|---|---|
| `foreign_keys` | ON | 刪除會議時連帶刪除音訊、講者、逐字稿、摘要 |
| `journal_mode` | WAL | 讀取不被寫入阻擋 |
| `synchronous` | NORMAL | WAL 下的建議值；斷電最多遺失最後一筆交易，不會損毀 |
| `busy_timeout` | 5000 ms | |

一個 `Mutex<Connection>`，所有存取經 `Db::with`。重度工作（下載、推論）不持有連線，只在更新狀態時短暫取用。

## 版本與遷移

- 版本號存在 `PRAGMA user_version`，等於已套用的遷移數量。
- `db/mod.rs` 的 `MIGRATIONS` 依序列出遷移檔；啟動時從目前版本之後逐一套用，每個遷移一個交易，失敗就整個回滾。
- 資料庫版本比程式新（例如降版安裝）時拒絕開啟（`SchemaTooNew`），不嘗試讀寫。
- 遷移只能新增，不能修改已發佈的檔案。

| 版本 | 檔案 | 內容 |
|---|---|---|
| 1 | `0001_init.sql` | 全部資料表、索引、全文搜尋觸發器 |
| 2 | `0002_model_errors.sql` | `models` 加上 `last_error_code`、`last_error_message`、`downloaded_bytes` |

## 資料表

目前程式實際讀寫的是 `app_settings`、`models`、`processing_jobs`，以及匯入與轉錄用到的 `meetings`、`tags`、`meeting_tags`、`audio_files`、`speakers`、`transcript_versions`、`transcript_segments`（讀取 `vocabulary`）。其他資料表已建立並有測試，供之後的功能使用。

會議的檔案：

```
meetings/<id>/
  audio/original.<副檔名>   匯入時複製的原始檔，不修改
  work/asr_input.wav        辨識用 16 kHz 單聲道（audio_files.kind = asr_input）
  work/*.json               各階段結果，可重建
```

### 設定

| 資料表 | 用途 |
|---|---|
| `app_settings` | 鍵值設定，值為 JSON。鍵限白名單：`appearance.theme`、`onboarding.completed`、`compute.strategy` 等 |

### 會議

| 資料表 | 用途 |
|---|---|
| `meetings` | 會議本身。`duration_ms` 取完整解碼的長度，不信任檔頭；`transcript_status` / `summary_status` 給列表顯示 |
| `categories`、`tags`、`meeting_tags` | 分類（一對多）與標籤（多對多），名稱不分大小寫唯一 |
| `audio_files` | 原始檔、錄音的麥克風 / 系統音軌、混音、ASR 輸入檔。`sha256` 用於重複匯入提醒；`header_duration_ms` 與 `duration_ms` 分開存，因為容器宣稱的長度可能是錯的 |
| `speakers` | 只在單一會議內有意義，不跨會議辨識，不存聲紋。每次辨識各自建立講者（代號接續 A、B、C…）：不同次講者分離的 `SPEAKER_00` 不代表同一個人，沿用會把使用者取的名字套到別人身上 |

### 逐字稿

| 資料表 | 用途 |
|---|---|
| `transcript_versions` | 每次辨識、手動編輯、重新處理都是新版本；`parent_version_id` 記錄來源，`settings_json` 記錄當時的模型與參數 |
| `transcript_segments` | 一個版本的分段。`flags_json` 例：`{"possibleMissed":true}`（空白段落，可能漏辨識）、`{"hallucination":"boilerplate"}`（疑似幻覺，保留文字）、`{"aligned":"zh"}`、`{"retranscribed":true}`（單段重新辨識的結果）。三種文字分開存：`raw_text`（模型原始輸出）、`normalized_text`（簡轉繁與字典）、`edited_text`（使用者編輯，存在時優先）。`avg_logprob` / `no_speech_prob` 是模型的原始分數，只作提示，不代表準確率 |

### 摘要

| 資料表 | 用途 |
|---|---|
| `summary_templates` | 摘要範本；最多一個預設 |
| `summaries` | 摘要版本。`template_snapshot_json` 保存產生當下的範本，之後修改範本不影響舊摘要；逐字稿改動後 `is_stale` 標示需要重新產生 |
| `summary_sources` | 摘要每一項引用的逐字稿分段，用於點擊跳轉與檢查引用是否存在 |

### 匯出

| 資料表 | 用途 |
|---|---|
| `export_templates` | 自訂的匯出範本，`definition_json` 是整份定義。內建範本不在資料庫，預設範本是設定 `export.default_template` |

### 字典

| 資料表 | 用途 |
|---|---|
| `vocabulary` | 三種刻意分開：`prompt`（提示模型的專有名詞）、`replace`（辨識後的取代，必須有 `replacement`）、`protect`（不被簡轉繁或取代改動） |

### 模型與背景作業

| 資料表 | 用途 |
|---|---|
| `models` | 模型目錄的狀態。啟動時與程式內建的目錄（`models/catalog.rs`）同步：新增缺少的列；上次關閉時仍在下載的改為 `paused`；標示 `ready` 但缺少驗證清單的改回 `not_downloaded`。`integrity_json` 存每個檔案的雜湊，`load_test_json` 存最近一次實際載入測試。內建模型（Silero VAD）的 `provider` 存為 `local` |
| `processing_jobs` | 背景作業佇列，見下節 |
| `job_artifacts` | 作業產生的中間檔 |
| `pending_file_deletions` | 刪除資料列時無法刪掉的檔案（例如被其他程式鎖住），待之後重試。目前還沒有程式寫入或重試，Phase 2 刪除會議時開始使用 |

### 背景作業的狀態

```
queued ──► running ──► succeeded
              │  ├──► failed ─────┐
              │  └──► cancelled ──┤ 重試（保留 checkpoint_json）
              │                   ▼
              └─(關閉 app)─► interrupted ──► queued
```

- `progress` 為 0–1；`NULL` 代表無法估計（介面顯示不定進度），不填假數字。
- `checkpoint_json` 讓重試從中斷處繼續，例如下載的版本與已完成的檔案。
- 啟動時仍是 `running` 的作業代表上次沒有正常結束，一律改為 `interrupted`，錯誤碼 `INTERRUPTED`，由使用者決定是否繼續。

## 全文搜尋

- `search_index` 是 FTS5 虛擬表，使用 `trigram` 分詞：Phase 0 驗證過中文 3 字以上的子字串可以命中；更短的查詢改用 `LIKE`。
- 索引的對象：會議標題、逐字稿分段（取 `edited_text`、`normalized_text`、`raw_text` 中第一個有值的）、摘要純文字。
- `search_refs` 對應「索引列 ↔ 來源列」，FTS 的 rowid 就是 `search_refs.id`。更新與刪除透過它找到索引列，不必掃描 FTS 表。
- 全部由觸發器維護，應用程式不需要手動同步；刪除會議時整個會議的索引一併移除。

## 備份

資料庫與音訊、模型都在同一個資料夾下，關閉 app 後複製整個資料夾即可完整備份。WAL 模式下若在執行中複製，需連同 `meeting-studio.db-wal` 一起複製。
