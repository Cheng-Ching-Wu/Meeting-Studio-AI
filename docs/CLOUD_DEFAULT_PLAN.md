# 規劃：雲端預設、本機選配

> 狀態：規劃中，尚未實作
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

**初步結論**：

- **排除 OpenAI**：沒有逐字時間，逐字稿高亮與點字跳轉會失效；25 MB 上限要切段；而且講者分離模型即將下架。
- **排除 Groq 當主力**：沒有講者分離。可以考慮之後當成「只要文字」的便宜選項。
- **首選 AssemblyAI**：明確支援台灣華語，講者分離和逐字時間都有，單檔上限夠大。
- **備選 Deepgram 和 ElevenLabs**。
- 最後選哪家，以**第 0 階段的實測**為準（見第 8 節）。

**介面設計成可以換服務商**：程式碼保留介面，讓之後加入其他服務商時不必改流程。但第一版只做一家。

---

## 4. 產品設計

### 4.1 兩種模式

| | 雲端模式（預設） | 本機模式（選配） |
|---|---|---|
| 需要下載 | 無 | AI 引擎約 8 GB，加上模型 2–5 GB |
| 需要的帳號 | 語音辨識服務的 API 金鑰；摘要另外用 API 金鑰或 ChatGPT 登入 | Hugging Face Token（講者分離用）；本機摘要另需 Ollama |
| 音檔去向 | **上傳到所選的服務商** | 不離開電腦 |
| 費用 | 依服務商計費 | 免費 |
| 網路 | 辨識和摘要時都需要 | 不需要 |

- 模式是**全域設定**，放在「設定」→「AI 處理方式」。新增會議的頁面可以針對這一場暫時改用另一種模式（前提是那種模式已經設定好）。
- 兩種模式可以同時設定好，隨時切換。切換不會影響已經完成的會議。

### 4.2 第一次設定流程

```
歡迎 → 選擇處理方式
        ├─ 雲端（推薦）→ 填入語音辨識金鑰 → 測試連線 → 摘要方式（金鑰／ChatGPT 登入／先略過）→ 完成
        └─ 本機       → 現有流程：硬體 → 儲存位置 → 引擎 → FFmpeg → Ollama → Token → 模型 → 測試
```

- 雲端這條路**完全不出現**引擎、模型、Ollama、Hugging Face 等步驟。
- 選雲端之前，畫面要清楚寫出「錄音檔會上傳到〇〇處理」以及大約的費用，使用者勾選同意後才能繼續。
- `onboarding.ts` 的功能檢查依模式判斷可用性。在雲端模式下，有金鑰就算「匯入音訊與轉錄」「講者分離」「字詞時間」可用；有雲端摘要模型或 ChatGPT 登入就算「AI 摘要」可用。

### 4.3 每場會議的告知與確認

- 開始辨識前顯示一行提示：「將上傳到 〇〇（約 1:02:00，預估 $0.22）」。第一次使用時用對話框確認，之後只顯示提示，可以在設定改成每次都確認。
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
  provider.rs     // trait：上傳、提交、查詢、取消、解析結果
  assemblyai.rs   // 第一家實作
  mapping.rs      // 服務商的結果 → 我們的 TranscriptFile
```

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
| 可能漏辨識（VAD） | 第一版**略過**。之後可以考慮用 FFmpeg 的 silencedetect 粗略判斷 |
| 講者代號 | 服務商的 A/B/0/1 → 我們的 `SPEAKER_00`…，沿用 `speaker_label` |

在 `engine/tests` 和 Rust 測試準備同一組輸入，確保兩個版本對同一份資料的切段與正規化結果一致。

### 5.4 其他功能的相容性

| 功能 | 雲端模式 |
|---|---|
| 錄音、匯入、多檔合併與多音軌 | 不受影響（都在 prepare 之前，或只讀 `asr_input`） |
| 單段重新辨識（`retranscribe.rs`） | 用 FFmpeg 剪出那一段，上傳給服務商。按鈕上標示會產生費用 |
| 重新講者分離（只改人數） | 有些服務商可以指定講者人數，但只能整場重跑並重新計費。第一版在雲端模式隱藏這個功能，或改成「整場重新辨識」並提示費用 |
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
  - `cloud_asr.provider`
  - `cloud_asr.confirm`：每次確認或只提示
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
| **0. 實測** | 挑 3–5 場真實中文會議（含台灣華語、中英夾雜、多人），送 AssemblyAI、Deepgram、ElevenLabs，並和本機 Large-v3 比較：錯字率、講者正確率、逐字時間、費用、處理時間。寫成小腳本即可，不進產品 | 選定第一家服務商，結果記錄在本文件 |
| **1. 雲端辨識核心** | `cloud_asr` 模組、壓縮上傳、輪詢接續、Rust 版 assemble、pipeline 分支、單元測試（用錄好的服務商回應當測試資料） | 在設定裡手動切到雲端後，匯入的會議能完成轉錄，結果與本機格式相同 |
| **2. 模式與設定流程** | 「AI 處理方式」設定、新的第一次設定流程、`onboarding.ts` 依模式判斷、每場會議的上傳提示與確認、本機模式按需安裝 | 全新安裝走雲端路線，不會下載引擎或模型 |
| **3. 摘要整合** | 雲端自動摘要、摘要方式選擇放進設定流程 | 雲端模式能轉錄完自動摘要 |
| **4. 其他功能與文件** | 單段重新辨識、重新講者分離的處理、PRIVACY / INSTALLATION / README 更新 | 第 5.4 節表格的項目都有對應 |

---

## 9. 待決定

1. **第一家服務商**：等第 0 階段實測。暫定 AssemblyAI。
2. **ChatGPT 登入能不能用來轉錄**：目前那套登入走的是 Responses API，很可能不包含語音轉錄端點，需要查證。如果不行，雲端模式至少要一把語音辨識服務的金鑰。
3. **升級的既有使用者**：本文件先假設維持本機模式（5.5）。也可以改成升級後跳出一次說明讓他們自己選。
4. **OpenCC 的 Rust 實作**：找現成套件，或者自己內建 s2twp 轉換表。
5. **雲端模式要不要保留「可能漏辨識」標示**：第一版先略過。
6. **費用顯示**：價格會變動，可以把價格寫死在程式裡定期更新，或者只顯示時長、不顯示金額。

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
