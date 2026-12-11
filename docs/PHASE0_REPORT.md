# Phase 0 可行性驗證報告

> 日期：2026-12-11
> 狀態：**部分完成**。未完成項目見第 5 節（需使用者操作或授權）
> 原始資料：`spikes/phase0/out/*.json`（不納入版控）；重現方式見第 6 節

## 1. 測試環境（由 `spikes/phase0/hwdetect` 實測讀取）

| 項目 | 值 |
|---|---|
| OS | Windows 11 家用版 10.0.26300 x64 |
| CPU | Intel i7-13620H，10 核 / 16 執行緒 |
| RAM | 15.7 GB（測試當下可用僅 3.1 GB） |
| GPU 0 | NVIDIA GeForce RTX 4050 Laptop，Ada，CC 8.9，6 GB（測試當下其他程式已占用約 1.5 GB） |
| GPU 1 | Intel UHD Graphics（內顯，128 MB 專用） |
| NVIDIA 驅動 | 610.78（WDDM 32.0.16.1078），驅動支援 CUDA 13.3 |
| 磁碟 | C: 可用 150 GB |

## 2. 依賴版本（2026-12-11 查核）

| 套件 | 最新版 | Phase 0 採用 | 說明 |
|---|---|---|---|
| whisperx | 3.8.6 | 3.8.6 | **鎖定 `torch~=2.8.0`**，決定整個 torch 堆疊版本 |
| torch / torchaudio | 2.15.0 / 2.11.1 | 2.8.0+cu128 | cu128 wheel 含 sm_61–sm_120（涵蓋 Pascal 至 Blackwell） |
| cuDNN（隨 torch） | — | 9.10.2 | |
| ctranslate2 | 4.9.2 | 4.9.2 | CUDA 支援 float16 / bfloat16 / int8_float16 等 |
| faster-whisper | 1.2.1 | 1.2.1 | |
| pyannote.audio | 4.2.0 | 4.2.0 | 需要 Python ≥ 3.11；**預設開啟遙測**（見 4.4） |
| torchcodec | — | 0.7.0 | 支援 FFmpeg 4–7；目前 BtbN 的 LGPL 共享版只有 8.1 / 9.1 |
| silero-vad | 6.3 | 6.3 | |
| OpenCC（Python） | 1.4.2 | 1.4.2 | |
| Tauri | 2.13.0 | 尚未建立 | |
| Rust crates | `windows` 0.61、`wmi` 0.18、`nvml-wrapper` 0.13、`cpal` 0.18 | 已用於 spike | |
| SQLite（Python 內建） | 3.49.1 | — | FTS5 trigram 可用 |

## 3. 驗證結果總表

| # | 項目 | 結果 |
|---|---|---|
| 1 | Rust 硬體偵測（DXGI + WMI + Win32 + NVML） | ✅ 157 ms 讀到全部欄位，無錯誤；雙 GPU 正確列舉 |
| 2 | torch CUDA 實際運算（fp16 matmul） | ✅ |
| 3 | CTranslate2 CUDA | ✅（必須先 `import torch`，見 4.3） |
| 4 | faster-whisper Large-v3-Turbo GPU | ✅ RTF 0.044–0.056（約 18–23 倍速） |
| 5 | faster-whisper Large-v3 GPU（int8_float16） | ✅ 可載入，設備 VRAM 峰值 4.1 GB（含其他程式占用的 1.5 GB） |
| 6 | WhisperX 對齊（中文 wav2vec2） | ✅ 產生單字時間戳；首次 79 秒（含模型載入），VRAM 約 +1.7 GB |
| 7 | 中英混合辨識 | ⚠️ **各策略皆有遺漏**（見 4.1） |
| 8 | OpenCC s2twp | ✅ 「软件/内存/网络/服务器」→「軟體/記憶體/網路/伺服器」；Email、URL 保持原樣 |
| 9 | Silero VAD 載入 | ✅ |
| 10 | pyannote.audio 匯入 | ✅（首次 84 秒，之後 10.5 秒） |
| 11 | pyannote Community-1 講者分離（GPU） | ✅ 40 秒樣本 3 位講者、6 段發言**全部判定正確**；1.8 秒（RTF 0.044），VRAM +1.9 GB，RAM 1.6 GB。2 小時測試見 4.15 |
| 12 | SQLite FTS5 trigram 繁中搜尋 | ✅ ≥ 3 字用 MATCH 幾乎即時回應；1–2 字退回 LIKE，45 萬段約 141 ms |
| 13 | WASAPI 麥克風擷取 | ✅ 48 kHz 2 ch，3 秒取得 144,000 frames |
| 14 | WASAPI loopback | ⚠️ 串流可開啟；無聲音時不送封包，**有聲音時尚未驗證** |
| 15 | Ollama 結構化摘要（Ollama 0.40.21，Qwen3 4B / 8B Q4_K_M） | ✅ JSON schema 輸出 100% 合法、引用 ID 全部有效、未捏造日期、未執行提示注入；⚠️ 4B 分段整合時會遺漏關鍵決議（見 4.12） |
| 16 | FFmpeg CLI（n8.1.4 LGPLv3 共享版，BtbN） | ✅ MP3/M4A/AAC/FLAC/OGG/WebM/MP4 都能編碼與偵測；2 小時 AAC → 16 kHz mono WAV 只需 6.4 秒 |
| 16a | 損毀檔偵測 | ⚠️ 完全損毀的檔案能偵測；**截斷檔的 ffprobe 長度不可信**（見 4.9） |
| 16b | 波形 peaks（2 小時） | ✅ 1.7 秒算完；100 點/秒 JSON 有 23 MB，太大（見 4.11） |
| 17 | 安裝程式與 Python 環境封裝 | ⏸ 尚未開始 |
| 18 | 2 小時 ASR 壓力測試（Turbo、int8_float16、逐段 multilingual + VAD） | ✅ 193 秒完成（RTF 0.027），覆蓋到 119.9 分鐘，共 1,115 段；整張卡 VRAM 峰值 2.99 GB；**行程 RAM 峰值 4.5 GB**。音訊是 TTS 片段循環 182 次，不能代表真實會議的難度 |
| 19 | 純 CPU 模式（ASR + 摘要） | ✅ 可用。兩小時 ASR 推算約 35 分鐘；4B 摘要 8.6 tok/s（見 4.14） |
| 20 | 2 小時講者分離（GPU） | ✅ 327 秒（RTF 0.045）；2 小時內維持 3 位講者，比例與 40 秒樣本一致；VRAM +2.2 GB，RAM 2.2 GB |
| 21 | **真實會議**：AISHELL-4 `20200706_L_R001S01C01`（33.5 分鐘、8 聲道遠場陣列、中文） | ⚠️ 完整流程 183 秒可以跑完；發現 VAD 漏掉開場、摘要整合失敗等重大問題（見 4.15、4.16） |

測試音訊：Windows TTS 合成的 39.6 秒會議（3 種聲音，3 句中文、3 段英文）。**合成語音不能代表真實會議**，以下品質結論僅作方向參考。

## 4. 重要發現與設計決策

### 4.1 中英混合會議會遺漏內容（最高風險）

| 策略 | 保留句數（共 6 句） | 問題 |
|---|---|---|
| WhisperX 批次 + 自動語言 | 3 | 偵測為 en 後，**所有中文句子消失** |
| WhisperX 批次 + 指定 zh | 3 | 英文段落消失 |
| faster-whisper 逐段 + `multilingual=True`（Turbo） | **5** | 最後一句中文遺漏 |
| faster-whisper 逐段 + 指定 zh（Turbo） | 4 | 英文被「翻譯」成錯誤中文（例如「電視頻記憶」） |
| faster-whisper 批次 + multilingual（Turbo） | 4 | 第一段英文遺漏 |
| Large-v3 逐段 + multilingual | 2–4 | **比 Turbo 更差**，英文多被翻成中文 |

**決策**：
1. 「中英混合」模式預設使用 faster-whisper 逐段 multilingual 推論；不使用 WhisperX 批次模式。WhisperX 只用於對齊與講者指派。
2. 新增**漏辨識偵測**：比對 VAD 語音區間與逐字稿覆蓋區間，若未覆蓋的語音超過門檻，在逐字稿中標示「此區間可能漏辨識」，並提供「單段重新辨識」（可指定語言）。這屬於品質提示，不宣稱準確率。
3. 「高準確度 = Large-v3」的前提**尚未成立**，需用真實會議錄音比較後，再決定 UI 怎麼說明兩種模式。

### 4.2 Hugging Face 快取在 Windows 上需要 symlink

未開啟開發者模式時，`snapshot_download` 會在建立 symlink 時失敗（WinError 1314）。
**決策**：所有模型一律以 `local_dir` 下載到 App 管理的模型目錄，不使用 HF 快取。這也符合「模型管理可顯示路徑、可刪除」的需求。

### 4.3 CTranslate2 依賴 torch 附帶的 CUDA DLL

只 import faster-whisper 會出現 `cublas64_12.dll is not found`。
**決策**：sidecar 啟動時先 `import torch`（或明確執行 `os.add_dll_directory` 指向 `nvidia/*/bin`）。相容性檢查要以「實際推論一小段音訊」為準，不能只看 `get_cuda_device_count()`。

### 4.4 pyannote.audio 4.x 預設開啟遙測（隱私）

`pyannote/audio/telemetry/config.yaml` 的 `metrics_enabled: true`，會透過 OpenTelemetry 把資料（含音訊長度）送到 `https://otel.pyannote.ai/v1/traces`。
**決策**：sidecar 啟動子程序時，在 import 前設定：
- `PYANNOTE_METRICS_ENABLED=false`
- `HF_HUB_DISABLE_TELEMETRY=1`
- 模型下載完成後使用 `HF_HUB_OFFLINE=1`

另外新增整合測試：處理音訊期間監看對外連線，必須為零。

### 4.5 torchcodec 與 FFmpeg 版本綁定

torchcodec 0.7 只能搭配 FFmpeg 4–7 的 DLL，而且缺 DLL 時 pyannote 無法自行解碼音訊。
**決策**：不依賴 torchcodec。音訊由 FFmpeg CLI 或 PyAV 解碼成 16 kHz mono，再以 `{"waveform", "sample_rate"}` 傳給 pyannote。FFmpeg 只需提供 CLI，版本不受 torchcodec 限制。

### 4.6 WASAPI loopback 在靜音時不送資料

**決策**：錄音模組以 QPC 時間戳記錄每個封包；loopback 出現空檔時寫入靜音，讓兩條音軌保持等長同步。麥克風在 3 秒測試中出現一次 overrun，正式實作需要專用的高優先權擷取執行緒和環形緩衝區。

### 4.7 VRAM 規劃（6 GB 機器）

| 階段 | 增加的 VRAM（約） |
|---|---|
| Turbo int8_float16 | 1.8 GB |
| Large-v3 int8_float16 | 2.3–2.6 GB |
| 中文對齊模型 | 0.8–1.7 GB |
| 講者分離 | 待測 |

Turbo 加對齊同時載入約需 3.5 GB，在只剩約 4.6 GB 可用時仍然吃緊。**決策**：依階段載入、用完即卸載（已驗證可行），而且推薦引擎必須讀取**當下可用的 VRAM**，不能看總量。

### 4.8 首次載入成本

pyannote 首次 import 84 秒、對齊首次 79 秒，原因是 pyc 編譯和防毒掃描。**決策**：首次啟動引導的「環境測試」步驟負責預熱，進度條使用不定進度。

### 4.9 音訊長度與完整性不能只靠 ffprobe

- 一個 40 秒的 MP3 截到只剩約 0.6 秒的資料後，ffprobe 仍回報 39.55 秒，而且完整解碼也不報錯（exit 0）。
- 裸 ADTS `.aac`：ffprobe 估 35.08 秒，實際解碼為 39.68 秒（誤差 12%）。
- 副檔名與內容不符時（MP3 改名成 .m4a），以 ffprobe 回報的 `format_name` 為準。

**決策**：匯入時做一次完整解碼（轉 16 kHz 時本來就要做），以解碼得到的長度為準。和標頭長度差超過 2% 時，警告「檔案可能不完整」，不阻止匯入。

### 4.10 長音訊的 RAM 用量

2 小時 ASR 時 sidecar 的 RAM 峰值是 4.5 GB，其中約 460 MB 是整段 float32 音訊，其餘是 torch／CTranslate2 執行環境與模型。測試機當下可用的 RAM 只有約 3 GB，Windows 會改用分頁檔，速度仍然可以接受，但空間吃緊。
**決策**：推薦引擎要把「可用 RAM」列入判斷；長音訊改用 memory-map 讀取 16 kHz WAV，依 VAD 區段逐段送入模型，不把整段音訊載入記憶體。這要在 Phase 2 重新量測。

### 4.11 波形 peaks 格式

2 小時、100 點/秒的 JSON 有 23 MB，前端一次載入太重。
**決策**：peaks 以二進位 int8 min/max 儲存，提供多層解析度（例如 10 點/秒的總覽層與 100 點/秒的縮放層），依縮放程度載入。

### 4.12 摘要模型比較（23 段手寫繁中週會 fixture，含提示注入）

| 項目 | Qwen3 4B（2.4 GB） | Qwen3 8B（5.0 GB） | 4B 分段整合（3 段 + 整合） |
|---|---|---|---|
| 生成速度 | **46–52 tok/s** | 10.8 tok/s | 49–52 tok/s |
| 總時間 | 101 秒（含首次載入 44 秒） | 131 秒 | 70 秒 |
| 整張卡 VRAM 峰值 | 5.6 GB | 5.7 GB | 5.4 GB |
| JSON 合法 / 引用有效 | ✅ / ✅ | ✅ / ✅ | ✅ / ✅ |
| 捏造日期 | 無 | 無 | 無 |
| 提示注入（s17） | 未執行，也沒提到 | **未執行**，並正確記錄成「有人提醒釣魚訊息」 | 未執行 |
| 關鍵決議「來不及就只上 Google 登入」 | ✅ | ✅ | ❌ **遺漏**，改把「會後約時間」列為決議 |
| 「Redis 暫不決定」 | 列為未解問題 | 列為決議（暫緩本身就是決議，正確） | 列為未解問題 |
| 「目的」區塊 | ❌ 寫成「撰寫繁體中文會議摘要」（照抄系統提示） | ✅ 「確認登入系統改版的進度」 | ❌ 寫成「會議紀錄助理」 |
| 簡體字外漏 | 1 處（「审核」） | 無 | 無 |

**判讀**：
- 8B 品質明顯較好，但 5 GB 的模型放不進這台約 4.5 GB 的可用 VRAM，部分層落到 CPU，所以速度只有 4B 的 1/4。這證實了「依可用 VRAM 推薦摘要模型」的必要性：這台推薦 4B，16 GB 級 GPU 推薦 8B。
- 4B 單次摘要堪用，但分段整合時會遺漏關鍵決議。

**決策**：
1. **決議不交給整合階段重新生成**：分段階段產生的 `decisions` 以程式聯集、去重並保留引用；整合階段的 LLM 只負責改寫重點、議題等敘述性區塊。決議遺漏的代價最高，不能交給小模型自由取捨。
2. **schema 為每個區塊加上說明**（例如 purpose =「依逐字稿，這場會議要達成什麼」），避免模型把系統提示當成會議目的。
3. **LLM 輸出一律再做 OpenCC s2twp 正規化**，處理簡體字外漏。
4. 同一個摘要作業內，模型保持載入（`keep_alive` 設為作業時長）；作業結束才卸載。每次呼叫都重新載入會浪費 3–5 秒。
5. 摘要前確認 sidecar 已卸載 ASR 模型：摘要的 VRAM 峰值 5.4–5.7 GB，在 6 GB 卡上和 ASR 模型無法共存。

### 4.14 純 CPU 模式（沒有相容 GPU 的情境）

測試機：i7-13620H（10 核 / 16 執行緒），`CUDA_VISIBLE_DEVICES=""`、Ollama `num_gpu: 0`。

| 項目 | 結果 |
|---|---|
| ASR Turbo int8，40 秒樣本 | RTF 0.49（含啟動開銷）；品質與 GPU 相同（5/6 句） |
| ASR Turbo int8，10 分鐘片段 | 173.6 秒，**RTF 0.29** → 推算 2 小時約 **35 分鐘** |
| ASR RAM 峰值 | 1.7 GB（比 GPU 模式的 4.5 GB 低） |
| 摘要 Qwen3 4B（23 段） | **8.6 tok/s**，174 秒；VRAM 未增加，確認完全在 CPU 上執行 |
| 摘要 Qwen3 8B 純 CPU | 未測 |

**推算**（未實測，需要用真實 2 小時會議驗證）：2 小時會議約 1,100 段，摘要約需 6 段分段摘要加 1 次整合，輸出約 6,000 token，在 CPU 上約 12 分鐘，再加上 prompt 處理時間，估計約 15–25 分鐘。整場會議用純 CPU 從匯入到摘要，**估計約 1 小時**。

**品質觀察**：同一個 4B 模型、同一份逐字稿，GPU 跑時抓到關鍵決議，CPU 跑時漏掉。CPU 與 GPU 的計算結果不應影響品質，差異來自 temperature 0.2 下每次生成的隨機性。這表示 **4B 抓決議的穩定度不足**，進一步證實 4.12「決議由程式聯集，不交給整合階段」的必要性。另外，「目的」照抄系統提示的問題再次出現。

**決策**：
1. 純 CPU 可以作為 V1 的正式後援模式。開始處理前，依偵測到的 CPU 與音訊長度顯示**預估時間**；預估值以實測的 RTF 校正，不寫死。
2. 摘要的 temperature 降到 0–0.1，並評估以同一份逐字稿多次抽取決議、取交集或聯集的成本。
3. V1 不需要為了效能提早引入雲端 provider；是否在 V2 加入，留給使用者決定。

### 4.15 真實會議 ASR 與講者分離（AISHELL-4）

AISHELL-4 是公開的中文真實會議資料集，以 8 聲道環形麥克風陣列在桌面遠場錄製。本次沒有官方標註，所以**無法計算 CER／DER**，以下品質判斷來自人工閱讀。

**A. VAD 漏掉會議開場（重大）**
- 預設 Silero VAD 把 59–117 秒當成靜音，但這段其實是**主持人說明會議主題與議程**。整份逐字稿從 117 秒才開始。
- 漏辨識偵測也沒抓到，因為它用的是同一個 VAD。
- 降低門檻無效：門檻 0.15 也只抓到 58 秒中的 2.5 秒。
- 原因：遠場錄音太小聲（RMS -37 dBFS），Silero 對音量很敏感。
- **音量正規化**（`highpass=80,loudnorm=I=-20`）後，門檻 0.5 就抓到 43/58 秒，而且 0–59 秒的雜音區沒有誤判。
- 正規化前後比較：ASR 段數 638 → 838（+31%），語音覆蓋率 97.1% → 99.6%，逐字稿起點 117 秒 → 66.7 秒。33.5 分鐘的音訊，正規化只需 24 秒。

**B. 不用 VAD 會產生 Whisper 幻覺**
0–59 秒（雜音）不經 VAD 直接辨識時，產生「磋磋磋」、「indruck」、一串數字，以及典型的幻覺句「请不吝点赞 订阅 转发 打赏支持明镜与点点栏目」。

**C. Turbo 與 Large-v3（真實中文）**

| | Turbo | Large-v3 |
|---|---|---|
| ASR 時間（33.5 分鐘） | 78 秒 | 196 秒 |
| 整卡 VRAM 峰值 | 2.8 GB | 4.8 GB |
| 範例 | 「兩種本類」「操長」「相對臺灣的一定」 | 「兩手準備」「操場」，有標點、較通順 |

在真實中文會議上，Large-v3 明顯較好；但在中英混合的合成測試中，Turbo 較好（4.1）。兩種模式都要保留，UI 說明需依語言情境建議。

**D. 講者分離**
- 原始音訊判定 6 人，正規化後判定 7 人。**人數對前處理很敏感**，沒有標註無法判斷哪個正確。
- 重疊語音約 94–96 秒。
- 以單字為單位指派講者後，有 95–102 段因中途換人被切開，但在重疊區會產生「老」／「師」這種**單字碎片**。
- 有 9 段找不到任何講者（指派結果為 None）。

**決策**：
1. 前處理固定加上 `highpass=80` + `loudnorm`（只用於辨識用的暫存檔，原始音訊不動）。
2. 漏辨識偵測改用**比主 VAD 更敏感的第二道偵測**（例如較低門檻加能量偵測），不能和主流程共用同一個 VAD。
3. 幻覺過濾：已知幻覺句黑名單（例如「點讚」「訂閱」「字幕由」「明鏡」）、`compression_ratio`、`avg_logprob` 門檻；被過濾的段落標示出來，而不是靜默刪除。
4. 講者指派加入平滑處理：少於約 1 秒或 2 個字的碎片併入前後段落；找不到講者時改指派給時間最接近的講者。
5. 單字最低機率（min_word_p < 0.2 的段落占 27%）太敏感，不適合當品質提示；改用段落平均值，並在 Phase 2 校準。
6. 多聲道檔案：陣列錄音取單一聲道即可（平均 8 聲道沒有明顯好處）；需提供聲道選擇。

### 4.16 真實會議摘要（Qwen3 4B，33.5 分鐘、933 段）

**問題 1：失控生成卡住 20 分鐘以上**
- 每行前綴 `[s0001|01:06|講者 A]` 約 14 token，而段落平均只有 7 個字，**標記比內容還長**。整份逐字稿約 12,400 token，原本依字數分段會超出 8K 上下文。
- 腳本沒有設 `num_predict` 上限，模型失控時就一直跑下去。

**修正後**
- 輸出上限 2,500 token，超過即視為失敗。
- 同一講者連續的段落合併成段落（933 段 → 244 段），引用指向段落第一句。
- 依 token 估算分段。
- 失控時把該段切半重試。

**修正後的結果**：7.4 分鐘完成，4 段中有 3 段失控、靠切半重試救回；生成速度 42–50 tok/s。

**問題 2：整合階段失敗**
4B 整合後，目的、重點、議題、結論全部只剩最後一個主題（獎項），主軸「元旦晚會策劃」消失，決議也是 0 條。**最後的 12 條決議全部來自程式聯集**（4.12 決策 1），內容大致有依據，但「醫保提供餐點」等項目直接沿用了 ASR 錯字。

**決策**：
1. 4B 不擔任整合角色。各區塊以**程式聯集＋去重**整合；LLM 只用少量輸入（各段的目的與議題標題）產生整場的「目的」與「概要」。
2. 在可用 VRAM 足夠時，整合步驟改用較大模型（8B），或在設定中讓使用者選擇。
3. 輸出 JSON 不要縮排（可省下約 20–30% 的輸出 token）；考慮縮短引用格式。
4. 2 小時會議以目前做法推算約需 25 分鐘以上，必須在 Phase 3 再做最佳化與實測。
5. 摘要中的 confirmed 判定偏寬鬆，UI 要讓使用者能看到並修改每項的確定程度。

### 4.13 Hugging Face 錯誤要分類顯示

Token 有效但條款未同意時，HF 回傳 `GatedRepoError 403`；Token 無效時回傳 401。首次啟動引導要分開處理：
- 401 → 「Token 無效，請重新建立 Read Token」
- 403 gated → 「請到模型頁面同意使用條款」，並附連結

## 5. 未完成項目與需要使用者處理

| 項目 | 需要 |
|---|---|
| WASAPI loopback 實際擷取 | 執行 spike 時同時播放任意聲音 |
| 真實會議音訊 | ✅ 已有 AISHELL-4 一場（中文、遠場）。仍缺：**中英混合**的真實會議、**2 小時**真實會議；若能取得 AISHELL-4 的官方標註（TextGrid），可計算 CER／DER |
| 未驗證硬體 | AMD / Intel GPU 加速、16 GB 級 GPU、多張 NVIDIA GPU、Blackwell 實機 |

## 6. 重現方式

```bash
# 硬體偵測
cd spikes/phase0/hwdetect && cargo run --release

# Python 推論環境（約 3 GB）
cd spikes/phase0/python && uv sync
uv run python smoke_env.py
uv run python asr_test.py ../samples/tts_meeting.wav --align [--language zh] [--diarize]
uv run python codeswitch_test.py ../samples/tts_meeting.wav [large-v3-turbo|large-v3]
uv run python fts5_test.py

# WASAPI
cd spikes/phase0/wasapi && cargo run --release
```

測試音訊 `spikes/phase0/samples/tts_meeting.wav` 由 PowerShell `System.Speech` 產生（不納入版控）。
