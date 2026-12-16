# 規劃：雲端預設、本機選配

> 狀態：第 1、1b、2、3、4 階段已完成；第 0 階段與實機測試尚未進行（見第 10 節）
> 建立日期：2026-12-15

## 1. 背景與目標

目前所有 AI 功能都在本機執行，代價是使用者裝完程式後還要再裝很多東西：

| 項目 | 大小 | 怎麼來的 |
|---|---|---|
| AI 引擎（Python 與 torch CUDA 版） | 約 8 GB | 第一次設定時自動安裝 |
| 語音辨識模型（Large-v3 / Turbo） | 2.9 / 1.6 GB | 模型管理下載 |
| 字詞對齊模型（中文、英文） | 1.2 + 0.36 GB | 模型管理下載 |
| 講者分離模型 | 32 MB | 要先註冊 Hugging Face、接受條款、建立 Token |
| Ollama 程式 | 約 3.4 GB | 使用者自己另外安裝（內含 NVIDIA 兩套與 AMD 一套顯卡函式庫） |
| 摘要模型（Qwen3 4B / 8B） | 2.5 / 5.2 GB | 經 Ollama 下載 |

全部加起來接近 20 GB，對只想整理會議的人來說太重。

**目標**：

- **雲端是預設模式**。裝完程式後，填入 API 金鑰（或登入）就能辨識和摘要，**不用下載 AI 引擎、模型或 Ollama**。
- **本機變成選配模式**。在意隱私或需要離線的人，到設定開啟後才下載引擎和模型。現有的本機流程完整保留。
- 兩種模式產出的逐字稿格式相同，後續的編輯、播放、摘要、匯出都不必分開處理。

不在這次範圍：

- 即時（串流）轉錄。這次只做錄完或匯入後的批次辨識。
- 由我們自己架伺服器代收音檔或代付費用。使用者一律用自己的 API 金鑰直接連到服務商。
- 本機模式的瘦身（例如改用 llama.cpp、CPU 版 torch），之後另外規劃。

---

## 2. 現況（和這次有關的部分）

- **辨識流程**（`meetings/pipeline.rs`）依序是：
  1. **prepare**：在 Rust 端用 FFmpeg 轉成 16 kHz 的 `asr_input.wav`。FFmpeg 已經隨程式附上（`bundle-resources/ffmpeg`），**不依賴 AI 引擎**。
  2. **transcribe / align / diarize**：都交給 Python 引擎（faster-whisper、wav2vec2、pyannote）。
  3. **assemble**：也在 Python 引擎（`engine/src/meeting_engine/assemble.py`，約 385 行），工作包括：
     - 逐字分配講者，並在講者換人處切段；
     - 把過短的片段併入相鄰段落；
     - 標記可能的幻覺文字；
     - 用 OpenCC s2twp 加使用者字典做文字正規化；
     - 用 VAD 找出「可能漏辨識」的區段。
  4. **save**：在 Rust 端寫入 `TranscriptFile`，也就是含講者與時間的 segments。
- **雲端摘要已經有了**：
  - 支援 OpenAI 相容與 Anthropic 端點（`cloud_summary.rs`），也支援 ChatGPT 登入（`chatgpt.rs`）。
  - 金鑰存在 Windows 認證管理員（`credentials.rs`），HTTP 用 `ureq`。
  - 每次手動產生摘要前，會先確認要傳送的內容（`summaries/cloud.rs`）。
- **轉錄完自動摘要**目前只支援 Ollama 模型（`commit_transcript` 會先檢查 `ollama::summary_model`）。
- **設定流程**（`lib/onboarding.ts`）把「Ollama 正在執行」和「已下載摘要模型」當成 AI 摘要的必要條件，沒有考慮雲端摘要。
- **引擎的網路封鎖**只作用在 Python 引擎內部，Rust 端可以正常連網。

---

## 3. 雲端語音辨識服務比較

> 資料取自 2026 年 12 月的網路搜尋，其中不少是第三方整理，彼此也有出入。**實作前請以各家官方定價頁與文件為準。**

| 服務 / 模型 | 批次價格（每小時音訊） | 講者分離 | 逐字時間 | 單檔上限 | 中文 | 備註 |
|---|---|---|---|---|---|---|
| **AssemblyAI** Universal-3.5 Pro | 約 $0.21，講者分離另加 $0.02 | ✅ | ✅（含在基本價） | 上傳 2.2 GB；以網址提交 5 GB、10 小時 | ✅ 官方頁面明列「台灣華語」 | 非同步：上傳 → 提交 → 輪詢 |
| **Deepgram** Nova-3（多語） | 約 $0.31（$0.0052/分） | ✅ 批次免費 | ✅ | 待查 | 有來源提到支援繁體華語，但沒找到官方確認 | 註冊送 $200 試用額度 |
| **ElevenLabs** Scribe v3 | 約 $0.20 | ✅ 最多 32 人，含在基本價 | ✅ | 3–5 GB、10–15 小時（來源不一） | 宣稱支援 90 多種語言，中文表現沒有資料 | 靜音也計費 |
| **OpenAI** gpt-4o-transcribe-diarize | 約 $0.36 | ✅ | ❌ 沒有逐字時間 | 25 MB | ✅ | **已宣布停用，預計 2027-02-26 下架**；新的 GPT-Transcribe 沒有講者分離 |
| **Groq** whisper-large-v3（turbo） | $0.111（turbo 為 $0.04） | ❌ | ✅ | 付費帳號 100 MB，免費帳號 25 MB | ✅ | 速度快、價格低，但沒有講者分離 |

**換算**：一場一小時的會議大約 $0.15–0.35。每月 20 小時，大約每月 $3–7。

**結論：開放多家，由使用者選擇**

| 選項 | 功能 | 定位 |
|---|---|---|
| **AssemblyAI** | 完整：講者分離、逐字時間 | **預設推薦**。明確支援台灣華語，單檔上限夠大 |
| **Deepgram** | 完整 | 可選 |
| **ElevenLabs** | 完整 | 可選 |
| **OpenAI 相容端點** | **只有文字**：沒有講者分離。逐字時間看模型而定 | 進階選項。可以填 Groq、OpenAI，或自架的相容伺服器 |

- OpenAI 的講者分離模型即將下架，又沒有逐字時間，所以**不當作完整選項**。想用 OpenAI 或 Groq 的人可以走「OpenAI 相容端點」，介面上清楚標示沒有講者分離。
- 三家完整服務商共用同一個介面（見 5.1）。之後要加其他服務商時，只要多寫一個轉接器，不必改流程。
- **第 0 階段的實測**（見第 8 節）用來確認 AssemblyAI 適合當預設，並把各家在中文會議上的表現寫進說明，幫助使用者選擇。如果實測發現別家明顯更好，再改預設推薦。

---

## 4. 產品設計

### 4.1 兩種模式

| | 雲端模式（預設） | 本機模式（選配） |
|---|---|---|
| 需要下載 | 無 | AI 引擎約 8 GB，加上模型 2–5 GB |
| 需要的帳號 | 一家語音辨識服務的 API 金鑰（ChatGPT 登入暫時不用於轉錄，見第 9 節）；摘要另外用 API 金鑰或 ChatGPT 登入 | Hugging Face Token（講者分離用）；本機摘要另需 Ollama |
| 音檔去向 | **上傳到所選的服務商** | 不離開電腦 |
| 費用 | 依服務商計費 | 免費 |
| 網路 | 辨識和摘要時都需要 | 不需要 |

- 模式是**全域設定**，放在「設定」→「AI 處理方式」。新增會議的頁面可以針對這一場暫時改用另一種模式（前提是那種模式已經設定好）。
- 兩種模式可以同時設定好，隨時切換。切換不會影響已經完成的會議。

### 4.2 第一次設定流程

```
歡迎 → 選擇處理方式
        ├─ 雲端（推薦）→ 選語音辨識服務（預設 AssemblyAI）→ 填入金鑰 → 測試連線 → 摘要方式（金鑰／ChatGPT 登入／先略過）→ 完成
        └─ 本機       → 現有流程：硬體 → 儲存位置 → 引擎 → FFmpeg → Ollama → Token → 模型 → 測試
```

- 雲端這條路**完全不出現**引擎、模型、Ollama、Hugging Face 等步驟。
- 服務選單把三家完整服務商列在前面，每家附上一行說明：價格、講者分離、取得金鑰的連結。「OpenAI 相容端點」放在「進階」裡，選了會顯示「沒有講者分離，整份逐字稿只有一位講者」。
- 選雲端之前，畫面要清楚寫出「錄音檔會上傳到〇〇處理」以及大約的費用，使用者勾選同意後才能繼續。
- `onboarding.ts` 的功能檢查依模式判斷可用性。在雲端模式下，有金鑰就算「匯入音訊與轉錄」「講者分離」「字詞時間」可用；有雲端摘要模型或 ChatGPT 登入就算「AI 摘要」可用。

### 4.3 每場會議的告知與確認

- 開始辨識前顯示一行提示：「將上傳到 〇〇（約 1:02:00，預估 $0.22）」。第一次使用時用對話框確認，之後只顯示提示，可以在設定改成每次都確認。
- **預估金額**來自程式內建的價格表（`cloud_asr/pricing.rs`）：記錄每家服務商與模型的每小時價格和資料日期，隨版本更新。
  - 金額旁邊一律標示「預估，以服務商帳單為準」。
  - 「OpenAI 相容端點」的價格由使用者自行填寫。沒填就只顯示時長。
  - 設定頁的服務說明也顯示同一份價格表和資料日期。
- 會議資訊記錄用了哪個服務商和模型，寫在逐字稿版本的 `settings`。
- 雲端辨識失敗時（網路、額度、金鑰錯誤），工作會停在可以重試的狀態，錯誤訊息用中文說明原因。如果已經裝好本機模式，提供「改用本機辨識」的按鈕。

### 4.4 自動摘要

- 雲端模式預設不開「轉錄完自動摘要」。使用者開啟後，等於同意每次轉錄完就把逐字稿送到所選的摘要服務，所以跳過逐次確認。設定頁要寫清楚這一點。
- `commit_transcript` 要改成：自動摘要也能排入雲端模型或 ChatGPT 的摘要工作。

---

## 5. 架構

### 5.1 新增 `cloud_asr` 模組（Rust）

```
src-tauri/src/cloud_asr.rs
src-tauri/src/cloud_asr/
  provider.rs       // trait：上傳、提交、查詢、取消、解析結果；以及各家的能力（講者分離、逐字時間、單檔上限）
  assemblyai.rs     // 非同步：上傳 → 提交 → 輪詢
  deepgram.rs       // 同步或回呼；批次直接上傳音檔
  elevenlabs.rs     // 同步或 webhook；批次直接上傳音檔
  openai_compat.rs  // POST /v1/audio/transcriptions
  pricing.rs        // 內建價格表（見 4.3）
  mapping.rs        // 各家結果 → 共用的中間格式（字、時間、講者）→ TranscriptFile
```

- 每家轉接器只負責把結果轉成共用的中間格式。後面的切段、正規化、存檔都共用，各家行為才會一致。
- 每家都要有錄好的真實回應當測試資料，放在 `src-tauri/tests/fixtures/cloud_asr/`。

**OpenAI 相容端點的特殊處理**：

- 填寫項目有端點網址、模型名稱、單檔上限（預設 25 MB），以及每小時價格（選填）。
- 壓縮後仍超過上限時，依時長切段上傳，切點選在靜音處，再把各段的時間接回去。
- 先用 `response_format=verbose_json` 並要求逐字時間（`timestamp_granularities[]=word`）：
  - 有回傳逐字時間：照常使用；
  - 只有段落時間：逐字稿高亮退回以段落為單位；
  - 端點不接受這些參數：退回純文字加段落時間。
- 沒有講者分離，所有段落都歸給同一位講者。

- 沿用 `ureq`，以及 `credentials.rs` 的金鑰存取（新增 `asr:<provider>` 這類鍵）。
- **上傳前先壓縮**：用已附上的 FFmpeg 把 `asr_input.wav` 轉成 16 kHz 單聲道 Opus（約 32 kbps，一小時約 14 MB）。各家單檔上限都夠用，上傳也快。
- 非同步服務（上傳 → 提交 → 輪詢）的狀態寫進工作的 checkpoint，例如服務商的 transcript id。程式重開後可以接著查詢，不必重新上傳、重複付費。
- 取消工作時，同時呼叫服務商的取消或刪除 API（如果有）。
- 服務商支援「處理完刪除資料」的參數時，預設開啟。

### 5.2 辨識流程的分支

`pipeline.rs` 的 `run` 依模式分成兩條路：

| 步驟 | 本機模式 | 雲端模式 |
|---|---|---|
| prepare | FFmpeg（不變） | FFmpeg（不變），再加一步壓縮 |
| transcribe | 引擎 faster-whisper | `cloud_asr`：上傳並取回含講者與逐字時間的結果 |
| align | 引擎 wav2vec2 | **略過**（服務商已提供逐字時間） |
| diarize | 引擎 pyannote | **略過**（服務商已提供講者） |
| assemble | 引擎 `assemble.py` | **Rust 版的精簡 assemble**（見 5.3） |
| save | 不變 | 不變 |

- `ensure_engine()` 和 `choose_device()` 只在本機模式呼叫。雲端模式**完全不需要 AI 引擎**。
- 使用者字典除了用於正規化，也轉成服務商的關鍵詞提示（AssemblyAI 的 word boost、Deepgram 的 keyterm 等），取代 Whisper 的 prompt。

### 5.3 Rust 版的精簡 assemble

雲端模式沒有 Python 引擎，所以需要在 Rust 重寫 `assemble.py` 的一部分：

| 功能 | 雲端模式怎麼處理 |
|---|---|
| 逐字分配講者、換人處切段 | 服務商已給每個字的講者，只要依講者切段 |
| 過短片段併入相鄰段落 | 移植原本的規則（1 秒、2 個字） |
| 幻覺標記 | 雲端模型比較少出現字幕腔，但規則簡單，一併移植 |
| OpenCC s2twp 與字典 | **需要 Rust 的 OpenCC 實作或內建轉換表，待查**。字典規則可以直接移植 |
| 可能漏辨識（VAD） | 第一版**拿掉**（第 9 節已決定）。之後可以考慮用 FFmpeg 的 silencedetect 粗略判斷 |
| 講者代號 | 服務商的 A/B/0/1 → 我們的 `SPEAKER_00`…，沿用 `speaker_label` |

在 `engine/tests` 和 Rust 測試準備同一組輸入，確保兩個版本對同一份資料的切段與正規化結果一致。

### 5.4 其他功能的相容性

| 功能 | 雲端模式 |
|---|---|
| 錄音、匯入、多檔合併與多音軌 | 不受影響（都在 prepare 之前，或只讀 `asr_input`） |
| 單段重新辨識（`retranscribe.rs`） | 用 FFmpeg 剪出那一段，上傳給服務商。按鈕上標示會產生費用 |
| 重新講者分離（只改人數） | 有些服務商可以指定講者人數，但只能整場重跑並重新計費。第一版在雲端模式隱藏這個功能，或改成「整場重新辨識」並提示費用。OpenAI 相容端點本來就沒有講者分離，不提供這個功能 |
| 播放、高亮、點字跳轉 | 只要有逐字時間就不受影響 |
| 匯出 | 不受影響 |

### 5.5 本機模式變成按需安裝

- 雲端模式下，第一次設定和啟動時都不安裝或啟動引擎。只有切到本機模式，或在模型管理按下載時，才進入安裝流程。
- 模型管理頁在雲端模式下改成顯示「本機模式未啟用」，附上啟用按鈕和需要的空間。
- 已經裝好引擎的使用者升級後，**預設維持本機模式**，不會突然開始上傳音檔。只有全新安裝才預設雲端。

---

## 6. 資料

- 設定表新增：
  - `processing.mode`：`cloud` 或 `local`
  - `cloud_asr.provider`：`assemblyai`、`deepgram`、`elevenlabs` 或 `openai_compat`，預設 `assemblyai`
  - `cloud_asr.openai_compat`：端點網址、模型、單檔上限、每小時價格
  - `cloud_asr.confirm`：每次確認或只提示
- 金鑰每家分開存放，例如 `asr:assemblyai`，切換服務商時不必重填。
- 不需要新增資料表。逐字稿版本的 `settings` 本來就是 JSON，加上 `"engine": "cloud"`、`"provider"`、`"model"` 即可。`asrModel` 改填服務商的模型名稱。
- 工作的 checkpoint 新增服務商的工作 id，用來接續查詢。

---

## 7. 文件與隱私

- **PRIVACY.md**：
  - 開頭改寫成「預設使用雲端服務處理，可改成完全在本機」；
  - 連線表新增「雲端語音辨識：上傳的音訊、字典關鍵詞、API 金鑰」；
  - 附上各服務商的資料保存政策連結。
- **INSTALLATION.md**：改成先介紹雲端模式（裝完、填金鑰），本機模式移到後段的「進階」。
- **README**：功能說明與系統需求分成兩種模式寫。
- 介面中所有「全部在本機」之類的文案要逐一檢查。

---

## 8. 分階段

| 階段 | 內容 | 完成條件 |
|---|---|---|
| **0. 實測** | 挑 3–5 場真實中文會議（含台灣華語、中英夾雜、多人），送 AssemblyAI、Deepgram、ElevenLabs，並和本機 Large-v3 比較：錯字率、講者正確率、逐字時間、費用、處理時間。寫成小腳本即可，不進產品；順便錄下各家的真實回應當測試資料 | 確認預設推薦的服務商，結果記錄在本文件 |
| **1. 雲端辨識核心** | `cloud_asr` 的共用介面與中間格式、AssemblyAI 轉接器、壓縮上傳、輪詢接續、Rust 版 assemble、pipeline 分支、單元測試 | 在設定裡手動切到雲端後，匯入的會議能用 AssemblyAI 完成轉錄，結果與本機格式相同 |
| **1b. 其他服務商** | Deepgram、ElevenLabs、OpenAI 相容端點（含切段上傳與功能退化）、`pricing.rs` 價格表 | 四個選項都能完成轉錄。OpenAI 相容端點能正確退化成單一講者 |
| **2. 模式與設定流程** | 「AI 處理方式」設定、新的第一次設定流程、`onboarding.ts` 依模式判斷、每場會議的上傳提示與確認、本機模式按需安裝 | 全新安裝走雲端路線，不會下載引擎或模型 |
| **3. 摘要整合** | 雲端自動摘要、摘要方式選擇放進設定流程 | 雲端模式能轉錄完自動摘要 |
| **4. 其他功能與文件** | 單段重新辨識、重新講者分離的處理、PRIVACY / INSTALLATION / README 更新 | 第 5.4 節表格的項目都有對應 |

---

## 9. 決定（2026-12-15）

| # | 問題 | 決定 |
|---|---|---|
| 1 | 支援哪些服務商 | AssemblyAI、Deepgram、ElevenLabs 三家完整支援，另加「OpenAI 相容端點」作為只有文字的進階選項。**預設推薦 AssemblyAI** |
| 2 | ChatGPT 登入能不能用來轉錄 | **ChatGPT 方案的政策不允許的話，就先不做**。雲端模式至少要一家語音辨識服務的金鑰。實作前要查證；查到可以時再另外評估 |
| 3 | 升級的既有使用者 | **維持本機模式**（5.5）。只有全新安裝才預設雲端 |
| 4 | OpenCC 的 Rust 實作 | 技術選擇，實作第 1 階段時評估：找現成套件，或內建 s2twp 轉換表。標準是轉換結果要和 Python 版一致 |
| 5 | 雲端模式的「可能漏辨識」標示 | **第一版拿掉** |
| 6 | 費用顯示 | **顯示預估金額**，用程式內建的價格表（4.3），一律標示「預估，以服務商帳單為準」 |

---

## 10. 實作紀錄

### 第 1 階段（2026-12-15）

**完成的部分**：

- **後端模組** `src-tauri/src/cloud_asr/`：
  - `Provider` trait：上傳、提交、查詢、刪除、測試；
  - AssemblyAI 轉接器；
  - 共用的 HTTP 層：429 與 5xx 會重試，錯誤訊息用中文，金鑰不進紀錄；
  - `assemble`：把服務商回傳的字詞轉成我們的逐字稿段落。
- **辨識流程**（`pipeline.rs`）：
  - 工作第一次執行時決定用本機還是雲端，記在 checkpoint，重試不會換邊；
  - 服務商的工作 id 也存在 checkpoint，重試或重開程式會接著查詢，不重新上傳；
  - 雲端模式完全不啟動 AI 引擎；
  - 處理完成或取消時，會要求服務商刪除音檔與結果；
  - 壓縮後上傳的 Opus 檔，上傳完就刪掉。
- **簡轉繁**（`src-tauri/src/textnorm.rs`）：
  - 用 Rust 重寫 OpenCC s2twp 的演算法；
  - 詞庫直接匯出自引擎用的 OpenCC 1.4.2（`src-tauri/src/textnorm_data/`）；
  - 測試用 4837 組由 Python OpenCC 產生的對照資料比對，結果完全一致。
- **設定與介面**：
  - 新增設定項 `processing.mode`、`cloud_asr.provider`；
  - 金鑰存在 Windows 認證管理員；
  - 「系統設定」新增「雲端語音辨識（預覽）」卡片：開關、驗證並儲存金鑰、測試連線、刪除金鑰；
  - 雲端模式設定好時，新增會議頁和會議頁不再因為沒有本機模型而擋住辨識。

**和計畫不同的地方**：

- **OpenCC**：沒有用現成套件。Rust 套件 ferrous-opencc 的詞庫和引擎不同，會把「通過了提案」轉成「透過了提案」；Python 1.4.2 的轉換流程（正規化步驟、union 與 short_circuit 兩種詞庫組合規則）它也不支援。
- **段落切分**：服務商的同一位講者可能連續講好幾分鐘，所以先依句末標點切句，停頓 1.5 秒以上也切，超過 15 秒遇到逗號就切，最長不超過 30 秒。切好的句子再依講者分段，最後套用和引擎相同的碎片合併規則。
- **信心分數**：沒有 `avgLogprob`，改用字詞平均信心值取對數存入，讓「辨識信心低」的標示照常運作（約低於 37% 時顯示）。
- **模型欄位**：逐字稿版本的 `model_id` 欄位會關聯到本機模型表，雲端版本不填。雲端模型改記在設定的 `asrModel`，格式是 `assemblyai:assemblyai-stt-3-7`。
- **語言**：「中英混合」送出時用 `zh`。「自動」改成開啟服務商的語言偵測，並以 Universal-2 作為後備模型。
- **測試資料**：AssemblyAI 回應的測試資料是照官方文件寫的，第 0 階段實測時要換成真實錄下的回應。

**後續完成的部分**：

- 第一次設定流程與全新安裝預設雲端已在第 2 階段完成。
- 費用預估與每場會議的上傳確認已在第 2 階段完成。
- 單段重新辨識、重新講者分離已在第 4 階段完成。
- Deepgram、ElevenLabs、OpenAI 相容端點已在第 1b 階段完成。
- 重新套用字典與詞彙預覽可直接在雲端模式使用，見本節最後的更新。

### 第 2 階段（2026-12-16）

**完成的部分**：

- **模式預設值**：沒有 `processing.mode` 的資料庫視為全新安裝，預設雲端。啟動時若已完成（或略過）首次設定，就寫入 `local`，既有使用者升級後維持本機（`cloud_asr::settle_mode`）。
- **引擎按需啟動**：雲端模式啟動程式時不啟動 AI 引擎。執行本機辨識或本機單段重新辨識時按需啟動引擎。引擎本來就只在使用者按下安裝時才下載。
- **價格表** `cloud_asr/pricing.rs`：AssemblyAI STT-3.7 每小時 $0.21、講者分離 $0.02、關鍵詞 $0.05（2026-12-16 官方定價頁）。辨識完成的版本在 `settings.estimatedCost` 記下預估金額與價格日期。
- **首次設定**：歡迎之後先選「處理方式」。雲端路線只有「語音辨識服務」（金鑰）與「摘要方式」（雲端 API 或 ChatGPT 方案，可略過）兩步，不出現引擎、模型、Ollama、Hugging Face。選雲端要勾選上傳與收費的說明才能繼續。可用功能的檢查依模式判斷。
- **系統設定**：原本的「雲端語音辨識（預覽）」改成放在最上面的「AI 處理方式」卡片：選雲端或本機、服務的金鑰與價格、上傳前確認方式（只有第一次／每次）。
- **每場會議**：新增會議頁在兩種方式都可用時可以只針對這次匯入改用另一種（`TranscribeOptions.engine`）。開始按鈕旁顯示「將上傳到 AssemblyAI（約 1:02:00，預估 $0.24，以服務商帳單為準）」。第一次上傳（或設定成每次）會跳出確認對話框。會議頁的「開始辨識」也一樣。
- **模型管理**：雲端模式下預設打開「雲端服務」分頁；「本機模型」分頁頂端顯示「本機模式未啟用」與「改用本機模式」按鈕，下面的內容仍可操作，方便先安裝再切換。
- **狀態列**：雲端模式顯示「AI 處理：雲端（AssemblyAI）」，不顯示引擎、運算裝置與未連線的 Ollama。

**和計畫不同的地方**：

- 新增設定項 `cloud_asr.confirm`（`first`／`always`）與 `cloud_asr.confirmed`。計畫中的 `cloud_asr.openai_compat` 留到第 1b 階段。
- 模型管理頁在雲端模式不隱藏本機內容，只加上提示。
- 雲端辨識失敗時「改用本機辨識」的按鈕還沒做。目前失敗的工作照常可以重試。
- 錄音完成後的自動辨識（`recording.auto_transcribe`）在雲端模式下需要另外同意（`cloud_asr.auto_consent`）：在系統設定打開自動辨識，或自動辨識開著時切到雲端，都會先問一次。沒同意的話，後端不會自動排入辨識，會議停在「開始辨識」；用哪種引擎在錄音整理完成時就決定（`cloud_asr::auto_transcribe_engine`）。錄音頁會顯示錄完會不會自動上傳。

### 第 3 階段（2026-12-16）

**完成的部分**：

- **雲端自動摘要**：新增會議時的「辨識完成後自動產生摘要」可以選本機 Ollama、已設定金鑰的雲端模型或 ChatGPT 方案，選單依來源分組。雲端模式預設選雲端模型，本機模式預設選本機模型。自動摘要的開關仍是每次匯入時決定，預設關閉。
- **同意**：新增設定項 `cloud_summary.auto_consent`。第一次在自動摘要選雲端模型時跳出對話框，同意後之後不再詢問；系統設定可以關閉，關閉後再選雲端模型會重新詢問。後端在排入辨識前（`SummaryOptions::prepare_auto`）和辨識完成要排入摘要時（`commit_transcript`）都會檢查同意與模型是否存在。辨識完成時同意已被撤回、模型被刪除或 ChatGPT 已登出，就不排入摘要（只寫紀錄），不影響逐字稿。
- **送出內容的確認**：手動摘要的確認綁定按下當時的內容指紋。自動摘要的工作帶 `cloudAuto`，在開始執行時才依當時的逐字稿產生指紋（`summaries::cloud::auto_approval`），所以排隊期間改了講者名稱或逐字稿也不會失敗。自動摘要不匿名講者。
- **首次設定**：本機路線的「AI 摘要」在已設定雲端摘要模型或 ChatGPT 方案時也算可用。雲端路線第 2 階段已經有「摘要方式」一步。

**和計畫不同的地方**：

- 會議頁的「開始辨識」（錄音完成後手動開始）目前沒有自動摘要選項，和第 3 階段之前一樣。
- 已排入的雲端自動摘要若在執行前撤回同意，工作會失敗並顯示原因，可以在同意後重試。

### 第 4 階段（2026-12-16）

**完成的部分**：

- **單段重新辨識**：雲端模式下（依全域設定）用 FFmpeg 剪出那一段、壓成 Opus 上傳，辨識完要求服務刪除，再用同一套 Rust assemble 轉成段落（`retranscribe::run_cloud`、`ffmpeg::encode_range_for_upload`）。不需要引擎，也不受「有辨識作業執行中」的限制。對話框顯示會上傳到哪裡與這一段的預估金額。
- **重新講者分離**：目前版本是雲端辨識的會議（`settings.engine == "cloud"`），改成用新的講者人數把整場重新上傳辨識，不需要本機的講者分離模型。對話框說明會重新計費、文字也會重新辨識，並顯示整場的預估金額。開始前檢查服務商有金鑰。本機辨識的會議維持原本只重跑講者分離的做法。
- **文件**：PRIVACY 改寫開頭、連線表加入雲端辨識的上傳、單段重新辨識、刪除結果與自動摘要，並新增「雲端語音辨識」一節，附 AssemblyAI 的資料保存政策連結。INSTALLATION 先寫雲端模式（貼金鑰即可），本機模式移到「進階」，並補上兩種模式的系統需求與疑難排解。README 的功能、系統需求、隱私與架構表都分成兩種模式寫。
- **介面文案**：「AI 處理方式」卡片原本寫「單段重新辨識與重新分離講者目前仍需要本機的 AI 引擎」，改成說明兩者在雲端模式的做法與計費。

**和計畫不同的地方**：

- 第 5.4 節提到「OpenAI 相容端點不提供重新講者分離」，留到第 1b 階段加入該服務商時處理。
- 單段重新辨識跟著全域模式走，不看那場會議當初用哪種方式辨識。

### 第 1b 階段與零碎項目（2026-12-16）

**完成的部分**：

- **服務商介面**：`Provider` 多了同步方式（`synchronous()`、`transcribe()`、`max_upload_bytes()`）。AssemblyAI 維持上傳、送出、輪詢、刪除；其他三家一個請求就拿回結果。`cloud_asr::transcribe_file` 在超過單次上傳上限時切成等長的幾段（上限的 90%），每段用 `encode_range_for_upload` 剪出、送出，再把字詞時間位移回整場的時間軸。HTTP client 加上自己組的 multipart（`Form`）與指定 Content-Type 的原始內容。
- **Deepgram**：`POST /v1/listen`，nova-3、`smart_format`、`diarize_model=latest`、`mip_opt_out=true`；`zh` 用 `zh-TW`、中英夾雜用 `multi`、自動偵測用 `detect_language`；字典詞彙用重複的 `keyterm`（最多 50 個、每個最多 50 字）。金鑰測試用 `GET /v1/projects`。
- **ElevenLabs**：`POST /v1/speech-to-text`（multipart），scribe_v3、`diarize`、逐字時間、`num_speakers`（最多 32）、`keyterms`；只取 `type == "word"` 的項目，信心值用 `exp(logprob)`。辨識完成後 `DELETE` 這份逐字稿。金鑰測試用 `GET /v1/user`。
- **OpenAI 相容端點**：設定 `cloud_asr.openai_compat`（API 位址、模型、單次上傳上限 MB、選填的每小時價格）。要求 https，只有 localhost / 127.0.0.1 / [::1] 可用 http，不接受帳密、查詢字串或片段。送 `verbose_json` 與 segment、word 兩種時間，字典詞彙以「、」串成 `prompt`（最多 200 字）；端點拒絕時改送 `json` 再試。結果優先用 segment，其次 word，最後整段文字當一段。沒有講者分離，整份逐字稿只有一位講者；重跑講者會回 `NO_DIARIZATION`，會議頁的「重跑講者」按鈕也停用。回應的語言可能是英文名稱（"chinese"），`our_language` 多認 ISO 639-3 代碼與英文名稱。
- **價格**：`pricing.rs` 加入 Deepgram（nova-3 每小時 $0.258，關鍵詞另加 $0.078）、ElevenLabs（$0.20，關鍵詞另加 $0.05）。OpenAI 相容端點沒填價格時 `known = false`，介面只顯示長度，預估金額存 null。
- **設定介面**：`CloudAsrProviderPanel` 加上服務商下拉選單、各家說明與取得金鑰的連結；選 OpenAI 相容端點時先填端點設定才能輸入金鑰，並說明本機伺服器金鑰隨便填一個字即可。
- **改用本機辨識**：雲端辨識失敗（錯誤碼 `CLOUD_ASR*`）且本機已有語音模型時，會議頁顯示「改用本機辨識」。新指令 `meeting_transcribe_locally` 讀出失敗作業的設定、把 engine 改成 local 後重新排入；重跑講者的作業不適用。
- **會議頁的自動摘要**：把新增會議頁的自動摘要選項（模型群組、範本、詳細程度、雲端同意對話框）抽成 `AutoSummaryOptions` 元件，會議頁的「開始辨識」也能選辨識完自動摘要。
- **文件**：PRIVACY 的連線表與「雲端語音辨識」一節列出四種服務與各自的保存方式；INSTALLATION 加上服務比較表與取得金鑰的連結；README 更新功能與架構說明。

**和計畫不同的地方**：

- 第 1b 階段採等長切段，後續已改為優先在靜音處切段。
- 測試資料是依各家文件的回應格式手寫的，不是真實回應（第 0 階段的實測還沒做）。
- 第 1b 階段的 ElevenLabs 中英夾雜只送 `zh`，後續已補上英文提示。
- 都還沒有用真實金鑰實際測過。

### 字典預覽與 Deepgram 費用估算（2026-12-16）

- 套用字典與詞彙預覽在雲端模式使用內建 Rust 正規化，本機引擎無法啟動時也可使用。OpenCC s2twp 的 4,837 組對照結果一致，字典規則在少數 Unicode 大小寫比對上有差異，因此本機引擎可用時仍採用 Python 的結果。
- Deepgram 批次辨識依送出的語言選擇費率。單語每小時 $0.258，中英夾雜（`zh-en`）每小時 $0.312，字典關鍵詞另加 $0.078。未指定語言的通用價格說明採單語費率，錄音的自動辨識估算依預設辨識語言。會議版本在 `settings.cloud.estimatedUsd` 記錄預估金額，`settings.estimatedCost` 也保留金額與價格日期。
- 第 0 階段與實機測試待進行。

### 超限錄音切段與 ElevenLabs 中英夾雜

- 同步辨識的音檔超過單次上傳上限時，FFmpeg 會找出靜音區間，在原定切點附近優先選靜音處切段。附近沒有靜音或偵測失敗時沿用原切點。各段連續且不重疊，上傳前檢查實際大小，超限的段會再切，逐字時間依每段起點位移回原錄音。跨段的講者代號仍由各段各自辨識。
- ElevenLabs Scribe v3 的中英夾雜請求使用 `language_code=zh`，並加送一個 `secondary_language_codes=en` 的 multipart 欄位。辨識品質等第 0 階段用同一段錄音比較。
- 雲端逐字稿第一版繼續省略「可能漏辨識」。等有真實錄音後，可把非靜音區間與逐字稿時間軸比對，人工抽查誤報再決定是否加上複聽提示。

---

## 參考資料（2026-12 搜尋）

- [AssemblyAI：Mandarin Speech-to-Text API](https://www.assemblyai.com/languages/mandarin)
- [AssemblyAI：Speech-to-text API pricing guide (2026)](https://www.assemblyai.com/blog/speech-to-text-api-pricing)
- [Deepgram Pricing 2026: Nova-3 Batch vs Streaming](https://brasstranscripts.com/blog/deepgram-pricing-per-minute-2025-real-time-vs-batch)
- [Deepgram's Nova-3 review](https://neurlcreators.substack.com/p/nova-3-deepgram-review)
- [ElevenLabs Speech to Text (Scribe) 2026: Price, Limits](https://www.stork.ai/blog/elevenlabs-speech-to-text-scribe-2026)
- [OpenAI：GPT-4o Transcribe Diarize model](https://developers.openai.com/api/docs/models/gpt-4o-transcribe-diarize)
- [GPT-Transcribe: OpenAI's New Speech-to-Text Model](https://spokenly.app/blog/gpt-transcribe)
- [GroqDocs：Whisper Large v3](https://console.groq.com/docs/model/whisper-large-v3)
- [Speaker Diarization API Comparison 2026](https://www.forasoft.com/blog/article/speaker-diarization-api-comparison)
- [Speech-to-Text API Comparison: Price per Hour, Diarization and Data Use](https://transcriptionindex.com/transcription-apis/)
