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
| Python 引擎 | 推論：語音辨識、講者分離、對齊、相容性測試、模型載入測試 | 不連網路、不讀寫資料庫、不決定流程 |
| Ollama | 摘要用的語言模型 | 只透過 127.0.0.1 存取 |

## Rust 模組（`src-tauri/src/`）

| 模組 | 內容 |
|---|---|
| `lib.rs` | 啟動順序：路徑 → 紀錄檔 → 資料庫 → AI 引擎（背景啟動）→ 模型管理 → 作業佇列 → 註冊指令。關閉時先停作業佇列再停引擎 |
| `commands.rs` | 前端能呼叫的全部指令。檢查輸入，重度工作丟到 blocking 執行緒（`spawn_blocking`），不佔用 async runtime |
| `error.rs` | `AppError`：跨 IPC 的錯誤只帶穩定的 `code` 與給使用者看的繁中 `message`；內部細節只寫紀錄檔 |
| `paths.rs` | 資料夾配置，所有資料都在同一個資料夾下（見 DATABASE.md） |
| `db/` | SQLite 連線、遷移、設定白名單 |
| `engine/` | AI 引擎子行程：啟動、握手、請求 / 回應配對、取消、逾時、崩潰偵測；相容性測試結果的保存 |
| `jobs/` | 背景作業佇列（見下節） |
| `models/` | 模型目錄（`catalog.rs`）、Hugging Face 下載與校驗（`hf.rs`）、狀態與預設模型（`mod.rs`） |
| `hardware/` | CPU、記憶體、顯示卡（DXGI + NVML）、磁碟、即時使用量 |
| `ollama.rs` | Ollama 狀態、模型下載與刪除 |
| `ffmpeg.rs` | 尋找並驗證 FFmpeg（環境變數 → 隨附 → 開發用 `.tools` → PATH） |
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

## AI 引擎

協定與錯誤碼見 [IPC_PROTOCOL.md](IPC_PROTOCOL.md)。重點：

- 一個子行程，以 JSON lines 在 stdin / stdout 溝通；每個請求有 id，可取消。
- 引擎內有全域鎖：同一時間只有一個重度工作（載入模型、推論）在用 GPU，其他請求回報 `queued` 等待。
- 相容性測試在每個裝置上實際運算並比對結果；能否用 GPU 只看測試結果，不看顯示卡名稱。結果存在資料夾的 `probe-report.json`，引擎的 PyTorch 版本改變時作廢，顯示卡變更時不採用。
- 開發時使用 `engine/.venv`；安裝版的 Python 環境在 Phase 5 處理。

## 隱私

- 會議資料（音訊、逐字稿、摘要）只存在本機資料夾，沒有雲端同步，沒有遙測。
- 對外連線只有三種，且都由使用者動作觸發：從 huggingface.co 下載模型、透過 Ollama 下載摘要模型、在系統瀏覽器開啟說明連結（允許的網域列在 `capabilities/default.json`）。
- AI 引擎啟動時設定離線環境變數並關閉 pyannote 與 Hugging Face 的遙測；它不會收到 Token（啟動前從環境變數移除）。
- Hugging Face Token 只存在 Windows 認證管理員，只送往 huggingface.co；前端只知道「是否已設定」。
- 紀錄檔只記錄 id、階段、耗時與錯誤碼，不含逐字稿、摘要內容或任何憑證。引擎記錄例外時只記類型與堆疊位置，不記訊息內容（訊息可能含使用者資料）。

## 測試

| 指令 | 範圍 |
|---|---|
| `pnpm test` | 前端邏輯（vitest） |
| `pnpm typecheck` | TypeScript 嚴格模式 |
| `pnpm test:rust` | Rust 單元測試；含實際啟動 `engine/.venv` 的引擎測試（沒有 venv 時略過） |
| `cargo test -- --ignored` | 需要網路的 Hugging Face 測試 |
| `cd engine && uv run pytest` | 引擎協定 |
