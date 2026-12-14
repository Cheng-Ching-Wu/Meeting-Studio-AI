# AI 引擎通訊協定（Protocol v1）

桌面程式（Rust，`src-tauri/src/engine/`）與本機 AI 引擎（Python，`engine/src/meeting_engine/`）之間的通訊方式。前端不直接連引擎，一律經由 Tauri 指令（`engine_status`、`engine_restart`、`engine_probe`）。

## 程序

- 啟動指令：`python -I -m meeting_engine`
  - `-I` 是隔離模式，忽略 `PYTHON*` 環境變數、使用者 site-packages 和目前目錄。
  - 啟動時不顯示主控台視窗（`CREATE_NO_WINDOW`）。
- Python 執行環境的尋找順序：
  1. `MEETING_STUDIO_ENGINE_PYTHON`
  2. 開發版：`engine/.venv`（需先在 `engine/` 執行 `uv sync`）
  3. 安裝版：`<resources>/engine/python/python.exe`（Phase 5 打包）
- App 啟動後在背景啟動引擎，不阻塞視窗。啟動時只載入通訊迴圈（約 0.2 秒）；PyTorch 等重型套件第一次用到時才載入。
- 結束方式：App 結束時送出 `shutdown`，3 秒內沒結束就強制終止。App 若意外終止，stdin 會關閉，引擎讀到 EOF 後自行結束。
- 引擎意外結束時：
  - 狀態變成 `failed`。
  - 所有等待中的請求立即失敗，錯誤碼 `ENGINE_EXITED`。
  - 不會自動重啟，由使用者在「模型管理」重新啟動。

## 訊息格式

UTF-8 JSON，一行一則。stdout 只傳協定訊息；引擎的記錄寫到 stderr，由 App 轉入記錄檔，每行最多 400 字。

| 方向 | 形式 |
|---|---|
| App → 引擎 | `{"id":"r1","method":"probe","params":{}}` |
| 引擎 → App，成功 | `{"id":"r1","result":{...}}` |
| 引擎 → App，失敗 | `{"id":"r1","error":{"code":"...","message":"..."}}` |
| 引擎 → App，進度 | `{"event":"progress","id":"r1","data":{...}}` |
| 引擎 → App，啟動完成 | `{"event":"ready","data":{"engineVersion":"0.1.0","protocolVersion":1,"pid":123}}` |

- 每個請求在引擎端各自用一條執行緒處理，所以長時間工作進行中仍可接收其他請求和取消。
- 取消：`{"id":"r2","method":"cancel","params":{"target":"r1"}}`。
  - 被取消的請求會回 `CANCELLED`。
  - App 端請求逾時時會自動送出取消，並回 `ENGINE_TIMEOUT`。
- 協定版本與 App 不同時，App 拒絕連線，回 `ENGINE_PROTOCOL`。

## 指令

| method | 說明 | 時限 |
|---|---|---|
| `ping` | 存活檢查 | — |
| `info` | 引擎與 Python 版本、套件版本（只讀套件資訊，不載入 PyTorch） | 15 秒 |
| `probe` | 推論相容性測試（見下方） | 240 秒 |
| `load_test` | 載入已下載的模型，對 6 秒合成音訊實際執行一次，回傳載入／執行時間與顯示記憶體用量 | 300 秒 |
| `transcribe` | 語音偵測 + 語音辨識，寫出 `asr.json`（見下方「轉錄管線」） | 30 分鐘 + 音訊長度 × 3 |
| `transcribe_range` | 只重新辨識一段時間（單段重新辨識），結果直接回傳、不寫檔 | 10 分鐘 |
| `align` | 字詞時間對齊，寫出 `aligned.json` | 同上 |
| `diarize` | 講者分離，寫出 `diarization.json` | 同上 |
| `assemble` | 講者指派、平滑、幻覺標示、繁中正規化、漏辨識偵測，寫出 `transcript.json`；只用 CPU，不取得模型鎖 | 10 分鐘 |
| `normalize` | 對任意文字做同樣的繁中正規化與字典處理（字典預覽、套用字典用） | — |
| `cancel` | 取消指定請求 | — |
| `shutdown` | 結束引擎 | — |

### 模型與裝置鎖

`probe`、`load_test` 以及之後的辨識、講者分離作業都要先取得同一把鎖，所以同一時間只會有一個工作在載入模型。

- 等待鎖的請求會送出 `{"stage":"queued"}` 進度事件。
- 等待中仍可以取消。
- 這樣顯示記憶體不會被兩個模型同時佔用，記憶體用量的量測結果也才可信。

### 轉錄管線（transcribe / align / diarize / assemble）

由 App 的轉錄作業依序呼叫（`src-tauri/src/meetings/pipeline.rs`）。共同規則：

- 只傳路徑。音訊與結果都是 `meetings/<id>/work/` 下的檔案，必須位於 App 設定的會議資料夾（`MEETING_ENGINE_MEETINGS_DIR`）內；模型資料夾必須位於 `MEETING_ENGINE_MODELS_DIR` 內。否則回 `INVALID_PARAMS`。
- 輸入音訊是 App 用 FFmpeg 轉好的 16 kHz 單聲道 16-bit WAV。引擎以 memory-map 逐段讀取，不把整段音訊載入記憶體（講者分離除外，pyannote 需要整段波形）。
- 裝置由 App 依相容性測試決定：`device`（`cuda`／`cpu`）、`deviceIndex`。
- 輸出檔先寫暫存檔再改名，不會留下寫到一半的檔案。
- 進度事件：`{"stage": "...", "done": n, "total": n}`；沒有 `done`／`total` 時代表無法估計。
- 回傳值只有計數、時間與記憶體用量，不含任何文字。

| method | 主要參數 | 說明 |
|---|---|---|
| `transcribe` | `audio`、`out`、`checkpoint`、`model`、`computeType`、`language`（`auto`／`zh`／`en`／`ja`／`ko`／`zh-en`）、`prompt` | Silero VAD（主要一道，另一道更敏感的供漏辨識偵測）→ 語音區段合併成不超過 30 秒的片段 → 逐段 faster-whisper。`zh-en` 每段各自偵測語言；`auto` 用前 90 秒語音決定一次。每 15 秒寫一次 checkpoint，同樣的輸入重跑時從最後完成的片段繼續 |
| `transcribe_range` | `audio`、`model`、`computeType`、`language`、`prompt`、`start`／`end`（秒，最長 600 秒）、`dictionary`、`convert` | 不做 VAD（主流程漏掉的可能正是 VAD），前後各多取 0.3 秒，整段交給 faster-whisper；結果的時間限制在 `start`–`end` 之內，正規化方式同 `assemble`，疑似幻覺只標示不刪除。回傳 `language` 與 `segments`（含文字，只給 App 顯示，不寫入記錄檔） |
| `align` | `audio`、`asr`、`out`、`models`（`{"zh": 路徑, "en": 路徑}`） | wav2vec2 + CTC 強制對齊（`torchaudio.functional.forced_align`）。依文字的書寫系統選模型；沒有對應模型或對齊失敗的段落保留 Whisper 的字詞時間 |
| `diarize` | `audio`、`out`、`model`、`numSpeakers` 或 `minSpeakers`／`maxSpeakers` | pyannote Community-1，整場一次處理。只輸出講者時段與重疊時段，不輸出聲紋 |
| `assemble` | `audio`、`asr`（或 `aligned`）、`diarization`（可省略）、`out`、`dictionary` | 見 ARCHITECTURE.md「轉錄管線」 |

不使用 WhisperX 的 `align()`：它用 nltk 斷句，缺少 punkt 資料時會**自行連網下載**，違反引擎不連網的原則。對齊方法相同，直接呼叫 wav2vec2 與 torchaudio。

### load_test

參數：`kind`（`asr`／`diarization`／`alignment`）、`path`、`device`（`cuda`／`cpu`）、`computeType`、`language`。

- `path` 必須位於 App 設定的模型資料夾（`MEETING_ENGINE_MODELS_DIR`）內，否則回 `INVALID_PARAMS`。
- 顯示記憶體用量是整張卡可用量的下降值，只是短音訊下的下限。長會議的需求以 Phase 0 對真實工作量的實測為準，見 `src-tauri/src/models/catalog.rs`。

### probe

用實際運算判斷能不能用，不看顯示卡名稱：

- 每張 CUDA 卡各做一次 fp16 矩陣乘法，再和 CPU 的 float64 結果比對。
- 檢查 CTranslate2 看得到幾張 CUDA 卡，以及支援哪些精度。
- 一張卡判定為「可用」的條件：矩陣乘法驗算通過，而且 CTranslate2 看得到它。判斷邏輯在 `src/lib/engine.ts`。
- `binaryCompatible`：PyTorch 是否內建這張卡可直接執行的 kernel。同一主版本、較舊或相同次版本的 kernel 都能執行，例如 sm_86 的 kernel 可在 sm_89 卡上跑。
- 主程式把最近一次的結果存成資料夾中的 `probe-report.json`，重新開啟後沿用。引擎握手回報的 PyTorch 版本與結果不同時作廢；前端在顯示卡與結果對不上時不採用（`probeMatchesHardware`）。

前端可呼叫的 Rust 指令（不是這個協定）以 `src-tauri/src/commands.rs` 與 `src/lib/ipc.ts` 為準。

## 錯誤碼

| code | 來源 | 意義 |
|---|---|---|
| `ENGINE_NOT_INSTALLED` | App | 找不到 Python 執行環境 |
| `ENGINE_NOT_RUNNING` | App | 引擎未就緒（未啟動、啟動中或已失敗） |
| `ENGINE_START_FAILED` | App | 程序無法啟動，或 30 秒內沒送出 `ready` |
| `ENGINE_BUSY` | App | 已在啟動中 |
| `ENGINE_PROTOCOL` | App | 協定版本不符或回傳格式錯誤 |
| `ENGINE_TIMEOUT` | App | 請求逾時，已要求引擎取消 |
| `ENGINE_EXITED` | App | 處理中引擎結束 |
| `BAD_JSON`、`BAD_REQUEST`、`INVALID_PARAMS`、`UNKNOWN_METHOD`、`DUPLICATE_ID`、`MESSAGE_TOO_LARGE` | 引擎 | 請求本身有誤 |
| `CANCELLED` | 引擎 | 已取消 |
| `CUDA_UNAVAILABLE` | 引擎 | 要求在 GPU 上測試，但沒有可用的 CUDA 裝置 |
| `OUT_OF_MEMORY` | 引擎 | 顯示記憶體或記憶體不足 |
| `MODEL_LOAD_FAILED` | 引擎 | 模型無法載入或執行（檔案可能不完整） |
| `INFERENCE_FAILED` | 引擎 | 模型已載入，處理音訊時失敗 |
| `AUDIO_INVALID` | 引擎 | 辨識用音訊不是預期的 16 kHz 單聲道 WAV |
| `CONFIG` | 引擎 | 引擎缺少必要的環境設定 |
| `INTERNAL` | 引擎 | 未預期的例外；詳細資訊只寫入記錄檔 |

`message` 一律為給使用者看的繁體中文。

## 隱私

- 引擎啟動時、在載入任何機器學習套件之前，先設定以下環境變數（`privacy.py`）；App 啟動引擎時也會再設定一次：
  - `PYANNOTE_METRICS_ENABLED=false`：關閉 pyannote 預設送往 otel.pyannote.ai 的使用統計。
  - `HF_HUB_OFFLINE=1`、`HF_HUB_DISABLE_TELEMETRY=1`、`TRANSFORMERS_OFFLINE=1`、`DO_NOT_TRACK=1`。
- 引擎只讀寫兩個資料夾：模型資料夾（讀）與會議資料夾（讀寫工作檔），都由 App 以環境變數指定。
- 引擎不繼承環境中的 `HF_TOKEN`、`HUGGING_FACE_HUB_TOKEN`、`PYTHONPATH`、`PYTHONHOME`。憑證日後由 App 從 Windows 認證管理員取出，隨單一請求傳入。
- 未預期的例外只記錄例外類型和堆疊位置，不記錄例外訊息，因為機器學習套件的錯誤訊息可能夾帶輸入內容。
- App 收到無法解析的 stdout 行時只記錄長度，不記錄內容。

## 已知的 Windows 陷阱

Windows 上，一條執行緒對 pipe 做同步讀取時，其他對同一個標準輸入 handle 的操作都會被擋住。PyTorch 初始化時會碰到標準輸入，所以如果讀取迴圈直接讀 fd 0，在其他執行緒 `import torch` 會卡死，實測超過 150 秒仍未完成。

引擎的做法：

- 讀取迴圈改讀 fd 0 的複本。
- 把 fd 0 換成 NUL。

這樣 `import torch` 回到約 2 秒。修改 `__main__._protocol_streams` 時務必保留這個處理。
