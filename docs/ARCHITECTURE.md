# 架構

Meeting Studio AI 是 Windows 桌面應用程式，所有處理都在本機完成。三個行程：

```
┌──────────────────────────── Tauri 視窗（WebView2）────────────────────────────┐
│  Vue 3 前端：頁面、Pinia store、shadcn-vue 元件                                │
│  只透過 src/lib/ipc.ts 呼叫 Rust 指令，並監聽 Rust 推送的事件                    │
└───────────────▲──────────────────────────────────────────────┬───────────────┘
                │ 事件 engine:// models:// jobs://              │ invoke（指令）
┌───────────────┴──────────────────────────────────────────────▼───────────────┐
│  Rust 主程式（src-tauri）                                                      │
│  指令層 → 服務：硬體偵測、SQLite、背景作業佇列、模型管理、Ollama、FFmpeg、憑證     │
└───────┬───────────────────────────┬───────────────────────────┬──────────────┘
        │ JSON lines（stdin/stdout） │ HTTP 127.0.0.1:11434       │ HTTPS（只有下載）
┌───────▼──────────────┐   ┌────────▼────────┐          ┌───────▼────────┐
│ Python AI 引擎        │   │ Ollama（摘要）   │          │ huggingface.co │
│ engine/，子行程        │   │ 使用者自行安裝   │          │                │
└──────────────────────┘   └─────────────────┘          └────────────────┘
```

## 分工

| 層 | 負責 | 不做 |
|---|---|---|
| 前端 | 顯示、輸入驗證提示、依實測數據推薦模型（`lib/recommend.ts`） | 不直接存取檔案、資料庫、網路或 AI 引擎 |
| Rust | 唯一的資料來源與權限邊界：資料庫、檔案、下載、行程管理、作業排程 | 不做 AI 推論 |
| Python 引擎 | 推論：語音辨識、講者分離、對齊、逐字稿組裝與正規化、相容性測試、模型載入測試 | 不連網路、不讀寫資料庫、不決定流程；只讀寫 App 指定的模型與會議資料夾 |
| Ollama | 摘要用的語言模型 | 只透過 127.0.0.1 存取 |

## Rust 模組（`src-tauri/src/`）

| 模組 | 內容 |
|---|---|
| `lib.rs` | 啟動順序：資料位置（`location.json`，待完成的搬移）→ 路徑 → 紀錄檔 → 資料庫 → AI 引擎（背景啟動）→ 模型管理 → 作業佇列 → 註冊指令。關閉時先停作業佇列再停引擎 |
| `commands.rs` | 前端能呼叫的全部指令。檢查輸入，重度工作丟到 blocking 執行緒（`spawn_blocking`），不佔用 async runtime |
| `error.rs` | `AppError`：跨 IPC 的錯誤只帶穩定的 `code` 與給使用者看的繁中 `message`；內部細節只寫紀錄檔 |
| `paths.rs` | 資料夾配置，所有資料都在同一個資料夾下（見 DATABASE.md） |
| `location.rs` | 資料位置：預設資料夾的 `location.json` 指向實際位置；搬移分兩步（背景作業複製 → 下次啟動時補上變動、用 `VACUUM INTO` 寫入資料庫並檢查後才切換）；找不到資料夾時只顯示救援畫面，不建立空資料庫 |
| `db/` | SQLite 連線、遷移、設定白名單 |
| `engine/` | AI 引擎子行程：啟動、握手、請求 / 回應配對、取消、逾時、崩潰偵測；相容性測試結果的保存 |
| `jobs/` | 背景作業佇列（見下節） |
| `models/` | 模型目錄（`catalog.rs`）、Hugging Face 下載與校驗（`hf.rs`）、狀態與預設模型（`mod.rs`） |
| `hardware/` | CPU、記憶體、顯示卡（DXGI + NVML）、磁碟、即時使用量 |
| `ollama.rs` | Ollama 狀態、模型下載與刪除、摘要生成測試 |
| `summaries.rs` | 摘要模型介面、分批、輸出與來源驗證、合併、版本儲存 |
| `cloud_summary.rs` | OpenAI 相容與 Anthropic API、設定、連線測試與錯誤處理 |
| `chatgpt.rs`、`chatgpt/` | ChatGPT 開源客戶端 OAuth 註冊、帳號與權杖輪替、方案模型清單、Responses 串流 |
| `templates.rs` | 內建及自訂範本、預設管理、JSON 匯入匯出 |
| `ffmpeg.rs` | 尋找並驗證 FFmpeg（環境變數 → 隨附 → 開發用 `.tools` → PATH）；ffprobe 讀檔、轉成辨識用音訊 |
| `meetings/` | 音訊匯入（`mod.rs`）、轉錄作業（`pipeline.rs`）、逐字稿寫入（`store.rs`） |
| `credentials.rs` | Hugging Face Token，存在 Windows 認證管理員 |
| `logging.rs` | 每日輪替的紀錄檔 |

## 前端（`src/`）

| 位置 | 內容 |
|---|---|
| `lib/ipc.ts` | 每個 Rust 指令的型別化包裝；錯誤轉成 `IpcError(code, message)` |
| `types/backend.ts` | 與 Rust 序列化結構一一對應的型別（camelCase） |
| `stores/` | `system`（硬體、引擎、相容性測試、Ollama、FFmpeg）、`models`、`jobs`、`settings` |
| `lib/` | 不碰 UI 的邏輯，各有 vitest 測試：`engine`（判斷可用裝置）、`recommend`（模型推薦）、`jobs`、`onboarding`、`format` |
| `pages/` | 每個側邊欄項目一頁，另有全視窗的首次設定（`/welcome`） |
| `components/ui/` | shadcn-vue 產生的基礎元件；`patterns/`、`models/`、`onboarding/` 是組合元件 |
| `i18n/` | 介面文字，目前只有 zh-TW |

## 事件

Rust 主動推送狀態變化，前端不輪詢這些狀態：

| 事件 | 內容 |
|---|---|
| `engine://state` | AI 引擎狀態：`notInstalled` / `stopped` / `starting` / `ready` / `failed` |
| `engine://setup` | AI 引擎首次安裝：`idle` / `running`（階段、已下載量）/ `failed` / `done` |
| `models://event` | 模型下載進度與狀態變化 |
| `jobs://event` | 作業狀態（立即）與進度（每 250 ms 最多一次） |

只有便宜的查詢會輪詢：狀態列的資源使用量（5 秒）與 Ollama 狀態（15 秒）。

## 背景作業佇列

- 作業存在 `processing_jobs`，關閉 app 不會遺失。
- 兩條通道：**GPU 通道**一次一個（轉錄、講者分離、摘要，避免顯示記憶體不足）；**IO 通道**一次兩個（模型下載等）。
- 每種作業註冊一個 handler（`JobHandler`：`run` / `finished` / `dropped`）。handler 透過 `JobContext` 回報進度、檢查取消、保存 checkpoint。
- 取消：執行中的作業設取消旗標，由 handler 在安全點結束；排隊中的直接取消。
- 重試保留 checkpoint，從中斷處繼續。handler panic 時作業標為失敗（`INTERNAL`），佇列繼續運作。
- 啟動時，上次仍在執行的作業改為 `interrupted`，由使用者按「繼續」。

## Ollama 摘要生成測試

- 模型管理可對已安裝的摘要模型送出生成測試。測試使用內建的虛構會議紀錄，經由摘要作業的 GPU 通道執行。SQLite 只保存作業狀態與錯誤，不保存範例內容或模型回覆。
- Rust 透過 `127.0.0.1:11434` 檢查模型後呼叫 `/api/chat`，停用代理與重新導向。生成完成後立即卸載模型。回應中斷或不完整時自動重試一次，作業狀態與耗時可在背景作業查看。
- 取消會在收到下一則串流訊息或到達連線逾時時生效。模型載入期間可能需要等待。

## 會議摘要

- 在會議工作區的「摘要」選擇本機 Ollama 或已設定的雲端模型。本機路徑由 Rust 確認 Ollama 使用本機 GGUF。兩條路徑都從目前逐字稿版本讀取有效文字，依序採用人工編輯、正規化與原始辨識。播放器在切換工作區檢視時保留，點摘要引用會跳到來源音訊，在波形上標示引用範圍與起迄時間。
- Ollama 的 context 設為 8,192 tokens，單批用保守的 UTF-8 位元組預算，預留所選範本的指令與輸出空間。過長的單一段落按字元邊界切分，各片段沿用原段落引用。
- 模型以 JSON Schema 產生結構化項目。Rust 再驗證欄位與當批引用，移除無效引用並記錄數量，只保留仍有來源的項目。合併時依區塊保留項目，相同文字合併引用，決議不再送模型改寫。格式無效或連線中斷時，每批最多自動重試一次。
- 摘要作業建立時指定逐字稿版本。SQLite 在同一交易內確認版本和內容未變更，再寫入摘要版本、範本快照和引用。生成失敗或取消時保留上一版摘要。本機摘要重試時重新分批。雲端摘要在原逐字稿、範本與服務設定相符時可沿用已完成的批次。
- 雲端模型依設定的上下文及輸出上限分批。OpenAI 相容端點使用 Chat Completions 的 JSON schema，Anthropic 使用 Messages API 工具輸出。若端點明確拒絕結構化欄位，改在提示附上 schema。兩種回應都沿用摘要格式與引用驗證。
- 雲端設定保存於 SQLite，API 金鑰保存於 Windows 認證管理員。端點須使用 HTTPS，本機回環位址可使用 HTTP，請求禁止轉址。連線測試使用固定文字。
- 手動送出前，Rust 依逐字稿快照、範本、服務設定與講者代號選項計算確認指紋及預估字數。排入作業和執行時都驗證指紋。摘要版本保存服務與模型名稱。
- 生成時可選擇精簡、標準或詳細，詳細程度會調整提示、單批項目數與輸出預算，並與摘要版本一起保存。摘要版本可在工作區回看。人工編輯目前版本時以區塊為單位儲存純文字，搜尋與複製使用編輯後文字。原本的生成項目及其引用保留在資料庫，編輯後的文字區塊以純文字顯示。
- 生成項目保存有效引用所對應的講者 ID，在摘要與預覽中顯示目前的來源講者名稱。人工編輯時可用下拉選單選取目前逐字稿的講者，選取結果以 ID 儲存。另保存來源名稱快照，講者更名後提醒檢查手動文字。舊摘要從已有的引用解析講者，舊的人工編輯區塊則於第一次相關更名前補記名稱。更名或調色沿用摘要，重新指派段落講者仍會標記摘要過期。
- 匯入時可選擇自動摘要，預設關閉。開啟時會保存本次匯入指定的本機模型和詳細程度，並在同一筆 SQLite 交易內寫入逐字稿、最終 checkpoint 及摘要作業。作業中斷後續跑可辨識已完成的儲存，避免重複產生逐字稿或摘要。空逐字稿和重跑講者分離時略過自動摘要，摘要執行失敗時可在背景作業重試。

- ChatGPT 方案使用 OIDC 授權碼與 PKCE，從系統瀏覽器回到綁定 127.0.0.1 的一次性回呼。以 OpenAI JWKS 驗證 ID token。用戶端註冊存在 SQLite，帳號權杖在 Windows 認證管理員以同一代的記錄更新，輪替由跨程序鎖序列化。
- ChatGPT 方案沿用雲端摘要的同意指紋、分批續跑與引文驗證。指紋亦綁定帳號註冊。推論固定使用 OpenAI 的 Responses HTTP 端點，帶齊每批輸入並在收到完成事件後才採用摘要。

## 摘要範本

- 內建六種範本可查看、複製、匯出或設為預設。自訂範本可以編輯名稱、描述、詳細程度與有順序的區塊，並透過 `schemaVersion: 1` 的 JSON 匯入匯出。
- 手動生成與匯入自動摘要都在送出時保存範本快照。模型輸出的區塊代碼須屬於該快照，摘要閱讀時按快照中的順序、標題呈現。刪除或修改範本後，歷史摘要仍可讀取原快照。
- 預覽可選內建虛構範例或已完成逐字稿的本機會議，經由同一條 GPU 作業佇列呼叫 Ollama。預覽結果最多保留八份在 App 記憶體，預覽流程不建立會議摘要版本。

## 匯出範本

- `export.rs` 的 `layout` 依範本把會議轉成一串 `Block`，決定內容與順序；Word、Markdown、純文字與前端的 `ExportPaper.vue`（版面預覽）各自呈現同一串 `Block`。SRT 與 JSON 的結構固定，不套用範本。
- 四種內建範本寫在 `export/template.rs`，自訂範本存在 `export_templates`。匯出作業的參數帶有範本快照；沒有範本的舊作業使用「標準」。
- 範本編輯頁的預覽不需要會議，預設使用 `export/sample.rs` 的虛構會議。
- JSON 檔使用 `schemaVersion: 1` 與 `exportTemplate`，和摘要範本的檔案不能互換。

## 轉錄管線

匯入（`meeting_import`）：

1. ffprobe 讀格式、聲道、標頭長度；計算 SHA-256。`audio_inspect` 先回報同一檔案是否已匯入過，由使用者決定是否繼續。
2. 原始檔**複製**到 `meetings/<id>/audio/original.<副檔名>`，之後不再修改。
3. 建立會議，排入轉錄作業（GPU 通道）。

轉錄作業依序執行下列階段，每完成一個就記入作業的 checkpoint；重試時從第一個未完成的階段繼續，`transcribe` 內部也能從最後完成的片段繼續。中間檔都在 `meetings/<id>/work/`，可以重建。

| 階段 | 執行者 | 內容 |
|---|---|---|
| `prepare` | FFmpeg | 取第一條音軌（或指定聲道），`highpass=80` + `loudnorm`，轉 16 kHz 單聲道 WAV。以解碼長度為準，與標頭差超過 2% 時加上警告 |
| `transcribe` | 引擎 | VAD + 逐段語音辨識。裝置由相容性測試決定；尚未測試時作業會先執行一次 |
| `align` | 引擎 | 字詞時間對齊。沒有模型、語言不支援或失敗時改用辨識模型的時間點，記為警告 |
| `diarize` | 引擎 | 講者分離。沒有模型時整份逐字稿為單一講者，記為警告；執行失敗則作業失敗（已完成的辨識保留） |
| `assemble` | 引擎 | 依字詞指派講者並在換人處切段；不到 1 秒或 2 個字的碎片併入相鄰段；沒有講者覆蓋的字給時間最近的講者；標示疑似幻覺（字幕套語、重複）但不刪除；OpenCC s2twp 與字典（日文、韓文不轉換）；更敏感的第二道 VAD 聽到、卻沒有任何段落涵蓋且高於底噪的 3 秒以上區段，插入空白段落並標示「可能漏辨識」 |
| `save` | SQLite | 一個交易內寫入新的逐字稿版本、講者與段落，設為目前版本 |

- 警告（沒有對齊模型、檔案長度不符、可能漏辨識……）存在逐字稿版本的 `settings_json.warnings`，不讓作業失敗。
- 各階段回報的計數、耗時與顯示記憶體用量存在 `settings_json.stages`。
- 端到端測試：`MEETING_STUDIO_E2E_AUDIO=<檔案> cargo test --lib e2e_transcribe -- --ignored --nocapture`（使用 App 資料夾中已下載的模型，其餘寫入暫存資料夾；途中取消一次再繼續，驗證 checkpoint；只印出指標）。

## 逐字稿工作區與播放器

- 指令：`meetings_list`、`meeting_get`、`transcript_get`（目前版本）、`segment_edit`、`meeting_peaks`（`meetings/view.rs`）。
- 編輯直接寫入目前版本的 `edited_text`；`raw_text` / `normalized_text` 不會改動，所以隨時能還原成辨識結果。舊版本不能編輯。編輯後若已有摘要，摘要狀態改為 `stale`。
- 講者（`meetings/speakers.rs`）：講者屬於會議，由使用它的各個版本共用，所以改名、改顏色會出現在所有用到這位講者的版本。可以改單一段落的講者（能復原），也能新增講者。合併講者會改寫段落，所以合併前先建立版本。移除講者只限沒有任何版本使用的講者（版本共用講者，保存的版本不能被改動）。
- 建立版本（`snapshot`）：把目前版本連同修改一起複製成新版本並設為目前版本；舊版本就此凍結，`note` 寫在被凍結的版本上（例如「合併講者前」）。段落 id 會換新，所以前端會重新讀取並清空復原紀錄。
- 版本記錄（`meetings/versions.rs`、`lib/versions.ts`）：列出所有版本，選一個和目前版本比較。由同一份複製出來的版本，段落時間相同，所以用時間配對（誤差 300 ms 內），文字差異用字元層級的 LCS 標示；重新辨識產生的版本切段方式不同，會顯示成刪除＋新增。還原舊版本＝把它複製成新的目前版本，原本的目前版本保留（標註「還原第 N 版前」）。
- 重跑講者分離（F-06，`meeting_rediarize`）：沿用已完成的辨識，只重跑 `diarize` → `assemble` → `save`，可改指定講者人數。
  - 走同一個轉錄作業（`TranscribeOptions.rediarize`），起始 checkpoint 由目前版本的 `settings_json` 建立：`prepare`、`transcribe`、`align` 視為完成，沿用它們的統計與辨識相關警告。`work/` 裡的 `asr_input.wav`、`asr.json` 不在時拒絕（`REDIARIZE_UNAVAILABLE`），不會默默重跑整場。
  - 段落重新組裝（換人處重新切段），所以新版本（`source = rediarize`）不含手動修改與講者名稱；原本的版本標註「重跑講者分離前」並保留。講者會重新建立（講者 A、B……）。
  - 同一場會議已有未結束的辨識作業時拒絕（`BUSY`）。作業進行中，工作區上方顯示進度；完成後自動切到新版本。
- 單段重新辨識（`meetings/retranscribe.rs`）：「可能漏辨識」的空白段落、或語言判斷錯的段落，可以只重新辨識那一段，並指定語言。
  - 預設用會議的語言；模型沿用這份逐字稿當初用的模型，若已刪除則改用預設模型；裝置選擇同轉錄作業。
  - 不經過作業佇列，直接呼叫引擎的 `transcribe_range`。有辨識作業正在執行時會拒絕（回傳 `BUSY`），以免排在整場辨識後面。
  - 結果先顯示給使用者，按「取代」才寫入新版本（`source = reprocess`），原本的版本標註「重新辨識前」並保留。新段落沿用原段落的講者，時間限制在原段落範圍內，標示 `retranscribed`。
  - 結果之後逐字稿若又變動，取代會回傳 `STALE_PREVIEW`。
- 段落結構編輯（`meetings/segments.rs`、`lib/segments.ts`）：拆分、與下一段合併、新增、刪除、修改時間。每一種都是「移除這些段落、插入那些段落」，由 `segments_replace` 在一個交易內完成，再依（開始、結束、id）重新編號；復原就是兩邊對調，被移除的段落以原本的 id 插回。
  - 拆分：編輯時按 Alt+Enter，從游標處拆開；播放位置落在段落內就從那裡切，否則依文字比例。兩段的文字成為新的辨識文字（標示 `split`）。
  - 合併：保留前一段的 id 與講者；中文直接相接，英文之間補空格；任一段改過，合併後的文字算修改過。
  - 新增的段落是空白段落（標示 `manual`），有空檔時填滿空檔。
  - 只能改目前版本；版本已換時回傳 `STALE_VERSION`。
- 搜尋、取代與篩選（`lib/search.ts`、`TranscriptToolbar.vue`）：都在前端進行，比對畫面上顯示的文字（有修改就用修改後的），不分大小寫、逐字比對。篩選可依講者（含未指定）、時間範圍（與範圍重疊的段落），以及「只顯示有搜尋結果的段落」。搜尋與取代只作用在講者／時間篩選範圍內的段落。單一取代是一般的文字修改；全部取代是一次結構修改（同 id 的段落換成新文字），一次 Ctrl+Z 就能整批復原。Ctrl+F 聚焦搜尋框，Enter／Shift+Enter 跳到下一個／上一個。
- 復原／重做只存在前端（`lib/transcript.ts` 的 `History`），每一步都立即存檔；存檔失敗時畫面和復原堆疊都會回到原狀。
- 波形：Rust 從 16 kHz 的辨識用 WAV 算出每秒 50 個峰值（0–255），存成 `work/peaks.json`。前端不會解碼整個檔案。
- 選區播放：點波形跳到該處，拖曳則選取一段（regions plugin 的 drag selection，取代 `dragToSeek`），可播放選區或重複播放。
- 播放：原始檔經 Tauri asset protocol 串流，可讀範圍只開放 `meetings/` 資料夾（啟動時以 `asset_protocol_scope` 設定，設定檔中的 scope 是空的）。原始格式無法播放時，改用辨識用 WAV。
- 逐字稿用 TanStack Virtual 虛擬列表；播放時自動捲到目前段落，使用者自己捲動後暫停 4 秒。
- 選檔用 `tauri-plugin-dialog`，權限只開 `dialog:allow-open`。拖曳檔案用視窗內建的 drag-drop 事件。兩者都只把路徑交給 `audio_inspect` / `meeting_import`，前端不讀檔案。

## 專有名詞（字典）

- `vocabulary.rs`：辨識提示詞（`prompt`）、替換規則（`replace`）、保留詞（`protect`）三類分開管理；同類型同一個詞（不分大小寫）只能有一筆。大小寫與全字比對只對替換規則有意義。
- `Dictionary::load` 只讀取啟用中的詞，轉錄管線和預覽共用這個函式，所以預覽結果就是實際辨識會套用的結果。預覽會呼叫引擎的 `normalize`（輕量，不佔 GPU 鎖）。
- 提示詞依加入順序以「、」串接，上限 400 字，在詞的邊界截斷；頁面會顯示有幾個詞放得進去。
- 匯入／匯出：CSV（UTF-8 加 BOM，Excel 可直接開；以 `=`、`+`、`-`、`@` 開頭的欄位會加上 `'`，防止被當成公式，匯入時再去掉）與 JSON（`schemaVersion: 1`）。檔案路徑來自開啟／另存新檔對話框（`dialog:allow-open`、`dialog:allow-save`），讀寫由 Rust 進行。已存在的詞會略過；無法讀取的列會回報列號與原因。
- 字典改動只影響之後的辨識。要套用到既有的逐字稿，用工作區的「套用字典」：
  - Rust 讀出目前版本每段的 `raw_text`，送給引擎的 `normalize` 重新處理，跟現存的 `normalized_text` 比較，列出會改變的段落。日文、韓文的會議不做簡繁轉換；`normalize` 也會逐段判斷文字是否為日文或韓文，跟 `assemble` 一致。
  - 替換規則比對的是轉成繁體之後的文字。
  - 使用者勾選要套用的段落後寫入新版本（`source = dictionary`），原本的版本標註「套用字典前」並保留。手動修改過的段落仍以使用者的修改為準。
  - 預覽之後如果逐字稿又變動了（目前版本換了），套用會回傳 `STALE_PREVIEW`，要求重新預覽。

## AI 引擎

協定與錯誤碼見 [IPC_PROTOCOL.md](IPC_PROTOCOL.md)。重點：

- 一個子行程，以 JSON lines 在 stdin / stdout 溝通；每個請求有 id，可取消。
- 引擎內有全域鎖：同一時間只有一個重度工作（載入模型、推論）在用 GPU，其他請求回報 `queued` 等待。
- 相容性測試在每個裝置上實際運算並比對結果；能否用 GPU 只看測試結果，不看顯示卡名稱。結果存在資料夾的 `probe-report.json`，引擎的 PyTorch 版本改變時作廢，顯示卡變更時不採用。
- Python 的選擇順序（`engine/launch.rs`）：環境變數 `MEETING_STUDIO_ENGINE_PYTHON` → 開發版的 `engine/.venv` → 安裝版已安裝的引擎。

## 安裝檔與 AI 引擎安裝

- `pnpm bundle`：`scripts/prepare-bundle.mjs` 把引擎專案（`pyproject.toml`、`uv.lock`、`src/`）、`uv.exe`、FFmpeg 與 `THIRD_PARTY_LICENSES.md` 複製到 `src-tauri/bundle-resources/`，`tauri build` 再合併 `tauri.bundle.conf.json` 把它們放進資源資料夾。資源只在建置安裝檔時加入，`pnpm tauri dev` 不受影響。
- 安裝檔不含 Python：CUDA 版 PyTorch 會讓環境達到 7–8 GB。第一次啟動時由 `engine/setup.rs` 安裝：
  1. 檢查可用空間（10 GB），停止引擎。
  2. 把引擎專案複製到 `<資料夾>/engine/project/`。
  3. 執行 `uv sync --frozen --no-dev --managed-python`。uv 的快取（`engine/uv-cache/`）與 Python（`engine/python/`）都在資料夾內，取消或失敗後再執行只會下載缺少的部分。清除繼承來的 `UV_*`、`PIP_*`、`PYTHON*` 環境變數並設 `UV_NO_CONFIG`，不受使用者電腦上的設定影響。
  4. 每秒以快取與 Python 資料夾的大小回報進度（`engine://setup`）。
  5. 成功後寫入 `installed.json`（引擎專案檔案的 SHA-256 指紋），切換引擎的 Python 並啟動。
- 搬移資料位置時不複製 `engine/project/.venv`（含絕對路徑，且檔案是 uv 快取的硬連結），只複製快取與 Python；切換後的第一次啟動自動重跑安裝，從快取重建環境，不需要網路。
- 程式更新後，若內附的引擎專案指紋不同，引擎狀態變成「需要更新」，重新執行安裝即可（uv 只補差異）。
- FFmpeg 的尋找順序：`MEETING_STUDIO_FFMPEG_DIR` → 資源資料夾的 `ffmpeg/` → 開發版的 `.tools/ffmpeg` → PATH。

## 隱私

- 會議資料（音訊、逐字稿、摘要）只存在本機資料夾，沒有雲端同步，沒有遙測。
- 啟動時檢查更新（`tauri-plugin-updater`，只讀本專案 GitHub 最新 release 的 `latest.json`；可在設定關閉，設定鍵 `updates.auto_check`；下載的安裝檔以 `tauri.conf.json` 中的公鑰驗證簽章）。其餘對外連線由使用者動作觸發：安裝 AI 引擎（uv 從 PyPI、download.pytorch.org 與 GitHub 的 python-build-standalone 下載鎖定的套件）、從 huggingface.co 下載模型、透過 Ollama 下載摘要模型、在系統瀏覽器開啟說明連結（允許的網域列在 `capabilities/default.json`），以及測試已設定的雲端摘要端點或確認送出手動摘要。
- AI 引擎啟動時設定離線環境變數並關閉 pyannote 與 Hugging Face 的遙測；它不會收到 Token（啟動前從環境變數移除）。
- 引擎另外在 Python 的 `socket` 層擋掉所有非本機（127.0.0.1、::1）的連線、傳送與名稱查詢（`meeting_engine/privacy.py` 的 `block_network`），所以就算某個函式庫忽略離線變數也連不出去。引擎本身不需要網路，模型由 app 下載。
- Hugging Face Token 只存在 Windows 認證管理員，只送往 huggingface.co；前端只知道「是否已設定」。
- 紀錄檔只記錄 id、階段、耗時與錯誤碼，不含逐字稿、摘要內容或任何憑證。引擎記錄例外時只記類型與堆疊位置，不記訊息內容（訊息可能含使用者資料）。
- 寫入紀錄檔前，每一行的使用者資料夾路徑（`%USERPROFILE%`，含 Windows 帳號名稱）都換成 `~`（`logging.rs`）。
- 檔案路徑的限制：
  - 資料庫裡的路徑一律是資料夾內的相對路徑，經 `resolve_within` 檢查後才使用。
  - 還原備份只寫入資料庫與 `meetings/` 底下的檔案；檔名不能有 `..`、反斜線、冒號（NTFS 替代資料流）或控制字元。
  - 匯出、備份、範本與專有名詞匯出只寫到存檔對話框選的絕對路徑，副檔名必須符合格式。
- 磁碟已滿在任何地方（檔案、SQLite、FFmpeg 輸出）都回報為 `DISK_FULL`，訊息會請使用者清出空間，不會被誤報成檔案損毀。

## 測試

| 指令 | 範圍 |
|---|---|
| `pnpm test` | 前端邏輯（vitest） |
| `pnpm typecheck` | TypeScript 嚴格模式 |
| `pnpm test:rust` | Rust 單元測試；含實際啟動 `engine/.venv` 的引擎測試（沒有 venv 時略過） |
| `cargo test -- --ignored` | 需要網路的 Hugging Face 測試 |
| `cd engine && uv run pytest` | 引擎協定 |
