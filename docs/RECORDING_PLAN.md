# 會議錄音（F-04）實作規劃

狀態：**4a 擷取核心、4b 錄音頁與裝置處理、4c 完成流程已實作**（等待第 10 節硬體驗證）。第 12 節的決定暫採建議值。
規格來源：[DEVELOPMENT_PLAN.md](DEVELOPMENT_PLAN.md) F-04；已知事實來自 [PHASE0_REPORT.md](PHASE0_REPORT.md) §4.6 與 `spikes/phase0/wasapi`。

## 1. 目標與範圍

錄下會議中**自己的聲音（麥克風）**與**電腦播出的聲音（系統音訊，WASAPI loopback）**，各存成獨立音軌。錄完後校正兩軌的時間差、混成一軌，交給既有的辨識流程。

要做到：

- 錄音時可以暫停、繼續、停止；看得到計時、兩軌的音量和最近的波形。
- 程式當掉、斷電、系統睡眠後，已錄的內容不會遺失；下次啟動時可以恢復或捨棄。
- 裝置被拔掉或預設輸出換了，會提示並暫停，不會默默錄進一段空白。
- 1 小時錄音結束時，兩軌的時間誤差不超過 20 ms。
- 開始前提醒使用者取得與會者同意（可在設定關閉，設定鍵 `recording.consent_reminder` 已存在）。

不做（V1）：

- 邊錄邊辨識。
- 只錄某個程式的聲音（Windows 的 process loopback）。
- 錄影、錄螢幕。
- 獨佔模式（exclusive mode）擷取。

## 2. Phase 0 已知事實

| 項目 | 結果 | 對設計的影響 |
|---|---|---|
| cpal 0.18 擷取麥克風 | ✅ 48 kHz 2 ch，3 秒得到 144,000 frames | 可直接用 cpal |
| cpal loopback（對輸出裝置開 input stream） | ⚠️ 可開啟；**沒有聲音時不送封包**；有聲音時**尚未驗證** | 必須以時間戳補靜音；4a 第一件事是補驗證 |
| 麥克風 3 秒內 overrun 一次 | ⚠️ | 擷取 callback 不能做任何慢事；需環形緩衝區與獨立寫檔執行緒 |

4a 查證結果（讀 cpal 0.18.2 原始碼與實測）：

| 項目 | 結果 |
|---|---|
| capture 時間戳來源 | ✅ 就是 `IAudioCaptureClient::GetBuffer` 回傳的 QPC 位置（100 ns 單位），不必自己呼叫 `QueryPerformanceCounter` |
| MMCSS | ✅ cpal 的 `realtime` feature 會在擷取執行緒呼叫 `audio_thread_priority`（MMCSS），失敗時退回 `THREAD_PRIORITY_TIME_CRITICAL`，並以 `RealtimeDenied` 錯誤回報；不必自己呼叫 `AvSetMmThreadCharacteristicsW` |
| 預設裝置變更 | ✅ 以「系統預設」開的 stream，cpal 自己註冊 `IMMNotificationClient`，變更時回報 `StreamInvalidated`；裝置消失回報 `DeviceNotAvailable`。4b 可能不必自己實作 COM 介面 |
| 6 秒冒煙測試（內建麥克風 + 藍牙耳機輸出） | 兩軌 48 kHz 2 ch；CPU 0.1–0.2%；ring 溢位 0；麥克風啟動時 xrun 1 次（待 10 分鐘測試確認是否只在啟動時）；麥克風漂移 −4.7 ppm |
| 強制結束後恢復（自測 7 秒） | 修復後長度與最後進度相同，損失 0 ms |

## 3. 架構

### 3.1 模組

新增 `src-tauri/src/recording/`：

| 檔案 | 職責 |
|---|---|
| `devices.rs` | 列出麥克風與輸出裝置；`IMMNotificationClient` 監看裝置拔除、停用、預設裝置變更 |
| `capture.rs` | 為每一軌開 cpal stream；callback 只把樣本與時間戳推進環形緩衝區 |
| `writer.rs` | 每軌一個寫檔執行緒：取出樣本、補空檔、轉 16-bit、分塊寫 WAV、計算音量 |
| `session.rs` | 錄音 session 的狀態機與資料庫紀錄；暫停、繼續、停止；啟動時掃描未完成的 session |
| `finalize.rs` | 停止後組合分塊、校正漂移、混音，建立會議與 `audio_files` |

### 3.2 執行緒與資料流

```
cpal callback（即時執行緒）
  └─ 只做：複製樣本 + 記錄 capture 時間戳 → 推入 SPSC 環形緩衝區（每軌約 2 秒容量）
       不配置記憶體、不上鎖、不寫檔、不發事件

寫檔執行緒（每軌一條）
  ├─ 取出封包，比對時間戳 → 有空檔就補靜音
  ├─ f32 → i16，寫入目前的分塊 WAV
  ├─ 每秒 flush；每 10 秒 sync_data
  ├─ 計算 peak / RMS → 交給 session
  └─ 緩衝區滿（overrun）→ 記錄次數與遺失長度，用靜音補足長度

session（控制執行緒）
  ├─ 每 50 ms 發一次 recording://level 事件（兩軌音量、計時、波形取樣）
  └─ 每 10 秒更新資料庫的 recorded_ms 與分塊資訊
```

- 環形緩衝區使用無鎖的單一生產者、單一消費者（SPSC）佇列（`rtrb` crate）。
- 擷取執行緒的優先權：開啟 cpal 的 `realtime` feature，由 cpal 套用 MMCSS（見第 2 節）。
- 擷取在後端執行，與前端頁面無關：切換頁面不會中斷錄音。錄音中關閉視窗會先詢問。
- 錄音期間以 `SetThreadExecutionState(ES_CONTINUOUS | ES_SYSTEM_REQUIRED)` 防止系統自動睡眠；停止後解除。

### 3.3 時間戳與補靜音

- 每個封包記錄 cpal 提供的 capture 時間戳（`GetBuffer` 的 QPC 位置，已查證）。
- 開始錄音時取一個共同的起點（anchor）。每軌都維護一條「錄音時間軸」：牆上時間減去起點之前、減去暫停、截止於停止。
- 寫檔執行緒記下上一個封包在時間軸上的結束位置；新封包的位置比它晚超過 20 ms，就把差距補成靜音。這同時處理 loopback 靜音時不送封包，以及 overrun 遺失的資料。小於 20 ms 的抖動不補，所以裝置時脈的漂移會留在檔案裡，交給完成流程量測與校正。
- 起點之前的樣本丟棄；第一個封包之前與停止之後的空檔一律**精確**補齊（不受 20 ms 門檻限制）。因此每一軌都從同一個起點開始、在同一個停止點結束，混音時不需要另外對齊起點。

### 3.4 暫停

- 暫停時兩軌的 stream 繼續開著，寫檔執行緒丟棄樣本，並記下暫停開始與結束的 QPC。
- 兩軌在同一個 QPC 時間點停止和恢復寫入，所以暫停不影響同步。跨過暫停點的封包以樣本為單位裁切。
- 檔案的時間軸不含暫停的時間。`events_json` 保留暫停紀錄，供日後在逐字稿標示。

### 3.5 裝置變更

偵測的來源是 cpal stream 的錯誤 callback：裝置消失時回報 `DeviceNotAvailable`，「系統預設」裝置被換掉時回報 `StreamInvalidated`（cpal 內部已用 `IMMNotificationClient` 監看）。4a 已把這些記成 `device_lost` 旗標；4b 據此暫停並提示。

| 事件 | 處理 |
|---|---|
| 麥克風或錄系統音的輸出裝置被拔除、停用 | 整個 session 自動暫停（兩軌一起，保持同步），提示「裝置中斷」；可選其他裝置後繼續，或停止 |
| 預設輸出裝置變更（例如插上耳機） | 預設跟著換；若 session 指定的是「系統預設」，就暫停並詢問是否改錄新裝置 |
| 換裝置後取樣率不同 | 新的一段從新分塊開始，分塊各自記錄格式；混音時統一重取樣 |
| 系統睡眠或休眠 | stream 會失效，處理方式同裝置中斷；醒來後提示 |

需要的 `windows` crate features 見第 8 節。

## 4. 磁碟寫入與資料格式

### 4.1 分塊 WAV

```
meetings/<預先產生的 meeting_id>/recording/
  mic/chunk-0001.wav, chunk-0002.wav, …
  system/chunk-0001.wav, …
```

- 每塊 5 分鐘。關閉時寫入正確的 WAV 標頭長度。
- 當掉時最後一塊的標頭長度是錯的，恢復時依檔案大小重算即可，最多只損失最後約 1 秒未 flush 的資料。
- 系統音訊一直沒有聲音時，該軌在第一個封包或停止前不會產生檔案；當掉後恢復的這一軌可能比較短或不存在。由於兩軌都從同一個起點開始，完成流程只要把較短的軌在尾端補靜音即可。
- 錄音中一律以 16-bit PCM、裝置原生的取樣率與聲道數存放。48 kHz 立體聲每軌每小時約 690 MB，兩軌約 1.4 GB。
- 開始前檢查剩餘空間：至少要能錄 2 小時，不足時警告但允許開始。錄音中剩餘空間低於 1 GB 時提示，低於 300 MB 時自動停止並完成存檔。

### 4.2 完成後的檔案

```
meetings/<meeting_id>/audio/
  recording_mic.flac       麥克風原始軌（無損，保留）
  recording_system.flac    系統音訊原始軌（無損，保留）
  recording_mix.flac       校正後的混音，48 kHz 單聲道（播放與辨識的來源）
meetings/<meeting_id>/work/asr_input.wav   由既有 pipeline 產生
```

分塊在 FLAC 檔驗證成功（長度與 session 紀錄相符）後才刪除。

## 5. 資料庫（migration 0004）

```sql
CREATE TABLE recording_sessions (
  id                  TEXT PRIMARY KEY,
  meeting_id          TEXT NOT NULL,            -- 預先產生，完成後才建立 meetings 列
  status              TEXT NOT NULL CHECK (status IN
                        ('recording','paused','finalizing','done','interrupted','discarded','failed')),
  mic_device          TEXT,                     -- 裝置 ID 與顯示名稱的 JSON；NULL 表示不錄這軌
  system_device       TEXT,
  started_at          TEXT NOT NULL,
  ended_at            TEXT,
  recorded_ms         INTEGER NOT NULL DEFAULT 0,   -- 不含暫停
  events_json         TEXT,                     -- 暫停、裝置中斷、補靜音、overrun 的紀錄
  error_code          TEXT,
  error_message       TEXT,
  updated_at          TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

CREATE TABLE recording_chunks (
  session_id   TEXT NOT NULL REFERENCES recording_sessions(id) ON DELETE CASCADE,
  track        TEXT NOT NULL CHECK (track IN ('mic','system')),
  seq          INTEGER NOT NULL,
  path         TEXT NOT NULL,                   -- 相對於資料目錄
  sample_rate  INTEGER NOT NULL,
  channels     INTEGER NOT NULL,
  start_frame  INTEGER NOT NULL,                -- 這塊第一個樣本在該軌中的位置
  frames       INTEGER,                         -- 關閉時寫入；NULL 表示未正常關閉
  PRIMARY KEY (session_id, track, seq)
);
```

- 錄音中不建立 `meetings` 列，所以歷史頁、搜尋、備份統計不會出現半成品。
- 完成時在同一個交易中：
  - 建立 `meetings` 列（`transcript_status = 'none'`）。
  - 寫入 3 筆 `audio_files`（`recording_mic`、`recording_system`、`recording_mix`；這 3 個 kind 已在 schema 中）。
  - 把 session 標為 `done`。
- 需要配合修改的既有程式：
  - `meetings::original_audio()` 改為：先找 `original`，沒有就用 `recording_mix`。
  - 刪除會議時的檔案清單已涵蓋所有 kind，不需要改。
  - 備份已包含整個 meetings 資料夾，錄音中的分塊也會一起備份。

## 6. 恢復與完成

### 6.1 啟動時

- 狀態為 `recording`、`paused`、`finalizing` 的 session 一律改成 `interrupted`。
- 錄音頁與總覽頁顯示「有一段未完成的錄音（約 N 分鐘，日期時間）」，提供兩個選項：
  - **恢復**：修正最後一塊的 WAV 標頭，再走正常的完成流程。
  - **捨棄**：確認後刪除分塊資料夾，session 標為 `discarded`。

### 6.2 完成流程（finalize）

用 FFmpeg（已內建於 app）分 4 步，實作為**一次** FFmpeg 執行、同時輸出 3 個 FLAC（`recording/finalize.rs`）：

1. **組合**：每軌用 concat demuxer 把分塊接起來。同一軌中途換了格式（例如藍牙耳機切換模式）時，每段相同格式的分塊是一個輸入，先轉成該軌第一段的格式再用 `concat` 濾鏡接起來。
2. **漂移校正**（**需審閱的決定**）：
   - 用「實際取樣率重取樣」，不用 `aresample=async`。做法是用整段的 QPC 經過時間除以寫入的樣本數，算出裝置實際的取樣率（例如標稱 48000，實測 47998.6），讓 FFmpeg 把這軌當成實測的取樣率讀入，再重取樣到 48 kHz。
   - 理由：`aresample=async` 靠的是輸入時間戳，但 WAV 分塊沒有逐封包的時間戳，用了也看不出漂移。
   - 實作：牆鐘長度（`recordedNs`）與檔案長度記在停止時的 `stop` 事件裡。混音時用 `asetrate=960000,aresample=B,asetrate=48000`，B = 960000 × 牆鐘長度 ÷ 檔案長度；`asetrate` 只接受整數，所以用 960000 當基準，精度約 1 ppm（1 小時約 4 ms）。實測 2 小時、+50 ppm 的輸入，輸出樣本數與預期完全相同。
   - 兩者相差小於 5 ms 時略過（原訂「0.005%」在 1 小時會差 180 ms，超過 20 ms 的目標，已改）。偏差超過 1% 視為量測問題，不校正。
   - 寫檔時慢的裝置每累積 20 ms 就補一段靜音，所以實際需要校正的主要是時脈偏快的裝置。
   - 當掉後恢復的錄音沒有 `stop` 事件，不校正。
   - 原始兩軌（`recording_mic.flac`、`recording_system.flac`）保持錄到的樣子，不校正。
3. **對齊**：寫檔時兩軌已從同一個起點開始（見 3.3 節）。較短的軌不必 `apad`：`amix` 用 `duration=longest`，短的那軌結束後就當成靜音。
4. **混音**：`amix=inputs=2:normalize=0` 加上 `alimiter=limit=0.95:level=0:latency=1` 防止破音。`latency=1` 補回限幅器的前視延遲，避免時間偏移；`level=0` 避免自動調整音量。輸出 48 kHz 單聲道 16-bit FLAC。只錄一軌時直接轉檔。

之後：

- 驗證混音長度與預期長度相差小於 0.5 秒，才刪除分塊。預期長度是各軌混音後長度的最大值（校正過的軌用牆鐘長度）。
- 建立會議（預設標題「錄音 2026-12-14 14:30」），錄音頁自動開啟這場會議。會議頁對還沒有逐字稿的會議顯示播放器和「開始辨識」（語言、講者人數）。
- 完成流程以 `import` 類型的作業在 IO 執行線上跑，有進度、可取消。按「停止」後自動排入；匯入音檔不使用作業，所以 `import` 作業在介面上顯示為「整理錄音」。
- 取消或失敗時，未完成的輸出會刪除，分塊保留，session 回到 `interrupted` 並記下錯誤訊息，列在「未完成的錄音」。「恢復」會修復分塊（必要時）並重新排入完成流程；中斷的同一個作業會被續用，不會重複排入。
- 開始時把 session 從 `interrupted` 改成 `finalizing`，同一段錄音只會有一個完成流程在跑。
- 會議、3 筆 `audio_files`、session 標為 `done`、作業連到會議，以及（設定開啟時）辨識作業，在同一個交易中寫入。

## 7. 介面

### 7.1 錄音頁（取代目前的「尚未提供」頁面）

開始前：

- 選擇麥克風與要錄的輸出裝置。各有「不錄這一軌」選項，預設為「系統預設裝置」。
- 試錄音量計：選好裝置後就顯示即時音量，確認收得到聲音。
- 顯示估計可錄時間（依剩餘空間）。
- 按「開始錄音」時，若未關閉提醒，先顯示同意提醒：「錄音前，請確認所有與會者都知道並同意錄音。」附「不再提醒」勾選。

錄音中：

- 大型計時器（不含暫停時間）、錄音中指示。
- 兩軌各一條音量計（peak 與 RMS、破音提示）和最近 30 秒的滾動波形。
- 暫停／繼續、停止。停止前確認一次。
- 提醒：
  - 啟用雙軌時，麥克風和系統音訊都連續 30 秒無訊號才提醒。
  - 只錄麥克風時，連續 30 秒無訊號才提醒。只錄系統音訊時，連續 5 分鐘無訊號才提醒。
  - 裝置中斷、空間不足。
- 側邊欄與狀態列顯示錄音中，點擊回到錄音頁。

停止後：

- 顯示完成流程的進度。
- 預覽頁：
  - 播放混音，可切換只聽麥克風或只聽系統音訊。
  - 填寫標題、日期、標籤、語言、講者人數（沿用匯入頁的元件）。
  - 「建立辨識作業」或「先存起來」。
  - 「捨棄錄音」要確認。

### 7.2 設定頁

- 預設麥克風與輸出裝置、同意提醒開關、錄完是否自動開始辨識。

## 8. 新增依賴（實作前需確認）

| 依賴 | 用途 | 備註 |
|---|---|---|
| `cpal` 0.18 | 擷取 | spike 已使用 |
| `rtrb` | 無鎖 SPSC 環形緩衝區 | 小型、無其他依賴 |
| ~~`hound`~~ | — | 不採用；WAV 讀寫與標頭修復自寫（`recording/wav.rs`，約 100 行） |
| `windows` 加 feature：`Win32_System_Threading`（4a 已加，測試工具量 CPU 用）；4b 再加 `Win32_System_Power`（防睡眠） | 防睡眠、CPU 量測 | 已有 `windows` 0.61。MMCSS 與裝置通知由 cpal 處理，不需要 `Win32_Media_Audio`、`Win32_System_Com`、`implement` |

`cpal` 以 `features = ["realtime"]` 加入（多帶入小型的 `audio_thread_priority`）。

不需要新的大型下載；FFmpeg 已內建。

## 9. 實作順序與驗收

### 4a 擷取核心（約 1 週）

- `capture` + `writer` + `session` + migration 0004 + 啟動時恢復掃描。✅
- 硬體測試工具 `src-tauri/examples/record_probe.rs`（取代原訂的開發版指令，不必開 app）：錄 N 秒、只印指標、預設在報告後刪除音檔；`--recover` 量測強制結束後的損失。✅
- 資料庫紀錄（`store`）已有建立、分塊、進度、事件、恢復、捨棄；錄音核心與資料庫的串接在 4b 和錄音頁一起做。
- 單元測試（不需硬體）：補靜音的計算、WAV 標頭修正、分塊輪替、狀態機、恢復掃描，都用合成資料。
- **硬體驗證（需要你協助，見第 10 節）**：
  - loopback 在有聲音時的實際擷取（補上 Phase 0 第 14 項）。
  - 時間戳的來源。
  - MMCSS 是否生效。
  - 10 分鐘錄音的 overrun 次數。
- 驗收：10 分鐘雙軌錄音 overrun 為 0；強制結束程序後重新啟動可恢復，損失小於 2 秒。

### 4b 錄音頁與裝置處理（約 1 週）

- 完整的錄音頁、同意提醒、暫停／繼續、音量計與波形事件、`IMMNotificationClient`、防睡眠、關閉視窗確認。✅
  - 後端 `recording/manager.rs`：每 100 ms 發 `recording://status`；分塊與每 10 秒的進度寫入資料庫；裝置中斷自動暫停並記入 `events_json`；按「繼續」時重開中斷的軌（「系統預設」改錄新的預設裝置），新的一段從新分塊開始、可換格式；`SetThreadExecutionState` 防睡眠；剩餘空間低於 1 GB 提示、低於 300 MB 自動停止並保留；寫檔失敗也自動停止。
  - 開始前的試聽音量計（`Monitor`，不寫檔）。
  - 裝置變更不另外實作 `IMMNotificationClient`，沿用 cpal 的偵測（見第 2 節）。
  - 「未完成的錄音」列出中斷或整理失敗的錄音，可恢復或捨棄（4c 起「停止」後會自動整理成會議）。
  - 設定頁新增「開始錄音前提醒取得與會者同意」開關；裝置選擇記在 `recording.mic_device`、`recording.system_device`。
- 驗收：錄音中拔掉 USB 耳機會自動暫停並提示，接回後可繼續，兩軌仍同步；切換頁面不影響錄音。

### 4c 完成流程與辨識銜接（約 1 週）

- `finalize`（組合、漂移校正、對齊、混音）、建立會議、預覽頁、`original_audio()` 修改、設定頁選項。✅
  - 細節見 6.2 節。
  - 會議的來源音訊改為「先找 `original`，沒有就用 `recording_mix`」（播放、辨識、長度更新都用同一規則）。
  - 新增 `meeting_transcribe` 指令：對還沒有逐字稿的會議排入辨識。
  - 設定頁新增「錄音整理完成後自動開始辨識」（`recording.auto_transcribe`，預設關閉；開啟時用中文與預設模型）。
- 單元測試：漂移比例計算、FFmpeg 參數組成、長度驗證。✅ 另外用開發版 FFmpeg 跑完整流程：中途換格式、偏快 1000 ppm 的麥克風、較短的系統音訊軌；缺分塊時失敗並保留分塊、補回後重試成功；同一段錄音不會被整理兩次。
- 驗收：
  - 1 小時錄音兩軌誤差 ≤ 20 ms（量法見第 10 節）。
  - 錄完可直接建立辨識作業並得到逐字稿。
  - 2 小時錄音的完成流程在 3 分鐘內完成。

## 10. 需要你的硬體與協助的測試

自動測試無法插拔裝置，以下項目需要你在自己的電腦上操作。工具只印數字，不回報錄音內容；音檔預設在報告後刪除。

在 `src-tauri` 資料夾執行（release 版，避免除錯版的效能影響）：

```
cargo run --release --example record_probe -- --list            # 列出裝置（錄的是 Windows 預設裝置）
cargo run --release --example record_probe -- --seconds 600     # 情境 1：錄 10 分鐘
cargo run --release --example record_probe -- --seconds 3600 --out C:\temp\probe   # 錄到指定資料夾
cargo run --release --example record_probe -- --recover C:\temp\probe              # 情境 7：強制結束後量測損失
```

其他選項：`--no-mic`、`--no-system`、`--keep`（保留音檔）。

| # | 情境 | 看什麼 |
|---|---|---|
| 1 | 內建麥克風 + 喇叭，播 YouTube 同時講話 10 分鐘 | 兩軌都有聲音、overrun 次數、CPU 使用率 |
| 2 | 對時測試：用喇叭播放每秒一聲的節拍音 1 小時，麥克風同時收音 | 混音後兩軌節拍的時間差，開頭與結尾各量一次 → 漂移 ms/小時 |
| 3 | USB 耳機，錄音中拔掉再插回 | 自動暫停、提示、可繼續、沒有遺失 |
| 4 | 藍牙耳機（會議中切換到通話模式） | 取樣率中途改變時的處理；音質提示 |
| 5 | 錄音中切換 Windows 預設輸出裝置 | 詢問是否跟著換 |
| 6 | 錄音中讓筆電睡眠再喚醒 | 視為裝置中斷，已錄內容完整 |
| 7 | 錄音中從工作管理員結束程式 | 重新啟動後提示恢復，損失 < 2 秒 |
| 8 | 實際一場 Teams / Meet 線上會議 | 整體流程；對方聲音在系統音訊軌 |
| 9 | 2 小時錄音 | 磁碟用量、完成流程時間、記憶體是否穩定 |

## 11. 風險

| 風險 | 影響 | 對策 |
|---|---|---|
| cpal 的 loopback 在有聲音時的行為未驗證 | 系統音訊軌可能不可用 | 4a 第一步先驗證；不行就直接用 `windows` crate 呼叫 WASAPI（`IAudioClient` + `AUDCLNT_STREAMFLAGS_LOOPBACK`），約多 3–4 天 |
| 喇叭外放時，麥克風也收到對方的聲音（回音） | 混音中對方的話重複出現，講者分離可能把同一人分成兩人 | 開始前建議戴耳機；偵測到兩軌高度相關時提示。V1 不做回音消除 |
| 藍牙耳機切到通話模式（HFP） | 取樣率中途變成 16 kHz、音質下降 | 依 3.5 節換分塊處理；介面提示「藍牙通話模式音質較差」 |
| 受 DRM 保護的播放內容 | loopback 錄到靜音 | 屬系統限制，說明文件註明 |
| 其他程式獨佔音訊裝置 | stream 無法開啟 | 顯示明確錯誤：「裝置正被其他程式獨佔使用」 |
| 錄音占用磁碟大（每小時約 1.4 GB 暫存） | 空間不足 | 開始前估算，錄音中監看，不足時自動停止並完成存檔 |
| 兩個裝置取樣率不同（44.1 / 48 kHz） | 混音前需要統一 | 完成流程時統一重取樣到 48 kHz |
| cpal 未來改版 | API 變動 | 鎖定 0.18；擷取程式集中在 `capture.rs` |

## 12. 需要你決定的事項

1. **漂移校正方式**：採用 6.2 節的「實際取樣率重取樣」，而不是 F-04 原文寫的 `aresample=async`。理由見 6.2 節。
2. **混音格式**：48 kHz 單聲道 FLAC（建議）。另一個選項是立體聲，左聲道放麥克風、右聲道放系統音訊；聽的時候可以分辨，但檔案大一倍。
3. **錄完是否自動開始辨識**：建議預設「否」，先進預覽頁確認，可在設定開啟。
4. **原始兩軌是否永久保留**：F-04 要求保留（建議）。每小時約多 600–800 MB（FLAC）。
5. **分塊長度**：5 分鐘（建議）。較短則恢復時損失不變，但檔案數變多。
