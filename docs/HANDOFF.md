# 交接說明（2026-12-15）

給接手這個專案的 AI Agent。先讀這份，再依需要讀 `docs/` 其他文件。

## 專案

Meeting-Studio-AI：本機執行的會議錄音轉逐字稿桌面 App。
- 前端：Tauri 2 + Vue 3 + TypeScript、shadcn-vue、Pinia、TanStack Virtual、wavesurfer.js 8。
- 後端：Rust（`src-tauri/`），SQLite（rusqlite）。
- AI 引擎：Python 子行程（`engine/`），stdin/stdout JSON lines 溝通。負責 faster-whisper、wav2vec2 對齊、pyannote 講者分離與 OpenCC。**引擎絕不能連網**。

要看的文件：
- 功能與階段：`docs/DEVELOPMENT_PLAN.md`
- 系統設計：`docs/ARCHITECTURE.md`（每一步完成時都有更新，最準）
- 資料表：`docs/DATABASE.md`
- 引擎協定：`docs/IPC_PROTOCOL.md`
- 介面規範：`docs/UI_DESIGN_SYSTEM.md`

## 進度

- **v0.1.0 已發布**：公開 repo <https://github.com/Cheng-Ching-Wu/Meeting-Studio-AI>，Release `v0.1.0` 附安裝檔（本機 `pnpm bundle` 建置後用 `gh release create` 手動上傳）。`main` 已快轉到 Phase 5 最新版，只有 `main` 和 tag 推上 GitHub，phase 分支只在本機。
- 之後的版本用 GitHub Actions 建置（`.github/workflows/release.yml`，推 `v*` tag 觸發，產生草稿 release），流程見 README「發布」。FFmpeg 取自 `build-deps` release，以 SHA-256 鎖定。
- 程式內自動更新（`tauri-plugin-updater`）：端點是 GitHub 最新 release 的 `latest.json`，由 workflow 產生。簽章私鑰在使用者電腦 `%USERPROFILE%\.tauri\meeting-studio-ai.key`（密碼檔同資料夾）與 GitHub Secrets；**不可遺失或外洩**。本機 `pnpm bundle` 需要先設定 `TAURI_SIGNING_PRIVATE_KEY(_PASSWORD)` 環境變數。
- 2026-12-15 發布前改寫過歷史：所有 commit 的 email 換成 GitHub noreply，因此所有 commit hash 都和舊紀錄不同（本文件已更新）。
- Phase 0、1 完成（c671bb4）。
- Phase 2 在分支 `phase-2-transcription` 上，已 commit 的部分：

| commit | 內容 |
|---|---|
| 3c360a0 | 背景轉錄管線：匯入、VAD、ASR、對齊、講者分離、組裝 |
| 9e3461c | 匯入 UI、逐字稿工作區、波形播放器 |
| 233f6da | 講者管理（改名、顏色、改派、新增、合併）與版本快照 |
| 088c72e | 版本記錄、比較、還原 |
| 2f9cb64 | 專有名詞頁（提示詞、替換規則、保留詞、匯入匯出、預覽） |
| 97ac873 | 對既有逐字稿重新套用字典 |
| 7682648 | 單段重新辨識（引擎 `transcribe_range`） |
| 7f3d4c1 | 只重跑講者分離（重新組裝段落） |
| 11956e1 | 段落拆分、合併、新增、刪除、改時間（可復原） |
| 3b67896 | 搜尋取代、講者／時間篩選 |

| 3f1c93d | 播放器選區播放、移除沒有段落的講者 |

- Phase 2 計畫中的功能已完成。驗收還需要使用者提供：
  - 一段 ≥ 2 小時的真實會議錄音
  - 一段真實的中英混合錄音
  - `spikes/phase0/samples/` 裡的 `tts_meeting.wav`、`long_2h*` 是 TTS 合成的，只適合用來測流程和壓力，不能用來判斷辨識品質。
- Phase 3（Ollama 摘要）在分支 `phase-3-summary` 上，已 commit 的部分：

| commit | 內容 |
|---|---|
| 2376836 | Ollama 摘要生成測試（模型管理） |
| a298ede | 結構化會議摘要與音訊引用 |
| 7bacd9b | 摘要版本、編輯、複製 |
| 4745fc0 | 匯入／辨識後自動排入摘要 |
| ef8e9d8 | 摘要範本管理與本機預覽 |
| 9264f95 | 摘要中的講者選取連到逐字稿講者 |

- Phase 3 里程碑測試（1 小時合成逐字稿，`summaries/long_test.rs`）：
  - 以 qwen3:8b 為驗收基準，12 個決議全部引用到決議段落，耗時約 413 秒（8B 在 6 GB 顯示卡上放不下，有部分跑在 CPU）。
  - qwen3:4b 約 70 秒，但會把 2 個決議歸到結論或後續討論。改提示措辭沒有幫助，反而更差，所以提示維持原版。
  - 兩個模型都會把兩個決議合成一項，也會讓同一個決議在結論、重點裡重複出現。這部分還沒處理，可以考慮合併各批結果後再整理一次。
  - 執行方式：`cargo test --lib e2e_one_hour_synthetic_summary -- --ignored --nocapture`；加上 `MEETING_STUDIO_SUMMARY_MODEL=summary-qwen3-4b` 可改用 4B 對照。
- Phase 4（錄音、歷史、匯出）在分支 `phase-4-history-export` 上，計畫中的功能已完成：

| commit | 內容 |
|---|---|
| 86a441a | 歷史頁：搜尋、篩選、列表／卡片檢視 |
| e94a249 | 會議編輯、收藏、封存、複製、刪除與批次操作 |
| 7c544a1 | 匯出 Word、Markdown、純文字、SRT、JSON |
| b3f42f1 | 總覽統計、備份成 ZIP、驗證後還原 |
| 281d575 | 錄音核心：分塊 WAV、當掉後恢復、硬體測試工具 `record_probe` |
| 4bd55f3 | 錄音頁：試聽、裝置中斷自動暫停與重開、背景錄音、關閉視窗確認 |
| e45f3c2 | 錄音完成流程：漂移校正、混音、建立會議、會議頁開始辨識 |

- 錄音的設計與驗收見 `docs/RECORDING_PLAN.md`。第 10 節的硬體測試（10 分鐘雙軌、1 小時對時、插拔、睡眠、2 小時）還要使用者在自己的電腦上做。
- Phase 5（強化與交付）在分支 `phase-5-hardening` 上：

| commit | 內容 |
|---|---|
| 2ffa83b | 安全與錯誤恢復：引擎網路封鎖、紀錄去敏、磁碟已滿 |
| 26e878a | NSIS 安裝檔、AI 引擎首次安裝（`engine/setup.rs`）、交付文件 |
| 4679b4c | MIT 授權，0.1.0 發布 |

  - 使用者決定：2 小時壓力測試（C）略過；Playwright（E）需要下載瀏覽器，未執行。
  - AI 引擎採「第一次啟動時下載」：安裝檔只帶引擎專案與 uv，由 `uv sync --frozen` 安裝；FFmpeg（LGPL）包進安裝檔。
  - 建置：`pnpm bundle`（見 README）。測試結果與未驗證項目見 `docs/TEST_REPORT.md`。

## 使用者的工作習慣（必須遵守）

- 回覆一律用**繁體中文**，包括簡短的狀態說明。程式註解與 commit 訊息用英文。
- 流程：做完一步 → 使用者在 App 裡實測 → 使用者回「都正常，先 commit 再繼續」才 commit。**每次 commit 前都要經過使用者同意**；沒有要求就不要 push。
- 不要擅自下載大檔案，或做難以復原的事；小型 npm、crate 套件可以加。
- 使用者的真實錄音只回報指標（時間、段落數、講者數），**不看、不寫出內容**。記錄檔也不能含逐字稿文字。
- HF token 只存在 Windows 認證管理員。不要把使用者的 email 或個人資料送到外部服務。
- 只關閉自己啟動的程式。使用者常自己開著 `pnpm tauri dev`，Rust 改動後會自動重編重啟，不要另外再開一份；Vite 8 會擋掉第二個 dev server。
- 遇到真正需要使用者決定的產品選擇時才發問，例如重跑講者分離時「重新組裝段落」還是「只改講者」。

## 開發與檢查

- 啟動：`pnpm tauri dev`
- 前端：`pnpm test`（vitest，目前 74 個）、`pnpm typecheck`（vue-tsc）；沒有 lint script。
- Rust：在 `src-tauri/` 執行 `cargo test --lib`，目前 141 個通過、10 個 ignored。
  - 有一個既有 warning：`JobContext.kind`。clippy 另有幾個既有的 collapsible-if 提示。
  - 錄音硬體測試：`cargo run --release --example record_probe -- --help` 的選項見 RECORDING_PLAN 第 10 節。
  - 端到端：`MEETING_STUDIO_E2E_AUDIO=<檔案> cargo test --lib e2e_transcribe -- --ignored --nocapture`
- 引擎：在 `engine/` 執行 `.venv/Scripts/python -m pytest -q`，目前 31 個。
- App 資料夾：`%LOCALAPPDATA%\com.meetingstudio.app`，內含 DB、`models/`、`meetings/<id>/work/`。已下載的模型有 asr-large-v3、align-zh、align-en、diarization-community-1；Ollama 有 qwen3:4b、qwen3:8b。FFmpeg 開發用的複本在 `.tools/ffmpeg`。
- 測試用會議：AISHELL-4 範例，約 33.5 分鐘，7 位講者。

## 重要設計（摘要，細節見 ARCHITECTURE.md）

- Tauri 指令都經過 `blocking()`（spawn_blocking）；DB 存取用 `Db.with(|c| ...)`；錯誤用 `AppError`（`coded(code, msg)` 給前端判斷）。
- 前端 TypeScript 開啟了 `noUncheckedIndexedAccess`。
- 逐字稿版本：
  - 版本存在 `transcript_versions`，同一場會議只有一個 `is_current`。
  - 段落分三份文字：`raw_text`（模型原始輸出）、`normalized_text`（簡轉繁與字典）、`edited_text`（使用者編輯，有就優先）。
  - 講者屬於會議，由各版本共用。
  - 會改寫內容的操作（合併講者、還原、套用字典、單段重新辨識、重跑講者分離）都會先保存舊版本，並在舊版本上寫 note。
- 前端的復原／重做在 `lib/transcript.ts` 的 `History`：
  - `Change` 分三種：`text`、`speaker`、`segments`。
  - `segments` 類型對應後端的 `segments_replace`：移除一些段落、插入一些段落，在一個交易內完成後依（開始、結束、id）重新編號。復原就是兩邊對調。
- 轉錄作業（`meetings/pipeline.rs`）：
  - 階段依序是 prepare → transcribe → align → diarize → assemble → save，有 checkpoint，可以續跑。
  - `TranscribeOptions.rediarize` 會從目前版本的設定建立起始 checkpoint，只重跑 diarize、assemble、save。
- 字典：替換規則比對的是**轉成繁體之後**的文字；日文、韓文不做簡繁轉換，逐段判斷。

## 已知的小問題（未處理）

- 替換規則的取代文字為空字串（等於刪除一個詞）時，會留下兩個空格。
- 拆分後的兩段，文字會成為新的「辨識文字」，因此不能再「還原為辨識結果」，只能用 Ctrl+Z 退回。
