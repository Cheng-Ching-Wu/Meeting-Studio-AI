# 規劃：資料位置與雲端摘要模型

> 狀態：A 已實作（`feature/data-location` 分支，待實機測試）；B 尚未實作
> 建立日期：2026-12-15
> 預定版本：0.3.0

兩個獨立的功能，可以分開實作與發布：

- **A. 選擇資料位置**：把會議、模型與 AI 引擎搬到其他磁碟。
- **B. 雲端模型設定**：讓使用者自行選擇用雲端 AI 產生摘要。

第 4 節是已決定的事項。

---

## A. 選擇資料位置

### A1. 現況

- 所有資料都在 `%LOCALAPPDATA%\com.meetingstudio.app\`，位置寫死在啟動程式中（`app_local_data_dir`）。
- 資料庫裡的檔案路徑一律是資料夾內的**相對路徑**，所以搬動整個資料夾後，資料庫不用改。
- 佔空間的是：模型（每個 0.4–3 GB）、AI 引擎（約 8 GB）、會議音訊（錄音每小時約 1.4 GB 暫存，整理後較小）。
- 首次設定的「資料位置」步驟目前只顯示位置，並註明「這個版本還不能變更資料位置」。

### A2. 設計

**位置指標**：預設資料夾 `%LOCALAPPDATA%\com.meetingstudio.app\` 永遠保留，裡面放一個 `location.json`，記錄實際的資料位置。沒有這個檔案就使用預設位置，所以現有使用者不受影響。

**搬移流程**（「設定」→「資料儲存」→「變更位置」，首次設定的「資料位置」步驟也可以操作）：

1. 選擇目標資料夾，檢查以下條件：
   - 必須是空的或不存在的資料夾，不能在目前的資料夾內，也不能在 `Program Files` 底下。
   - 可寫入（實際寫入一個測試檔）。
   - 可用空間要大於目前資料量加 1 GB。
   - 網路磁碟和雲端同步資料夾（OneDrive、Google 雲端硬碟、Dropbox）要提出警告：同步程式可能鎖住或回滾資料庫檔案，造成損毀。
2. 錄音中、有背景作業、或正在下載模型時不能開始搬移。
3. 搬移作業（背景作業，有進度、可取消）：
   - 停止 AI 引擎，暫停匯入、錄音與模型下載。
   - **複製**（不是移動）會議、模型、引擎、快取到新位置，逐檔核對大小。
   - 資料庫在下一步處理，因為程式執行中它一直是開著的。
4. 寫入「待切換」標記，重新啟動程式。
5. 下次啟動時，在開啟資料庫之前（和目前「還原備份」同一個時間點）：
   - 複製資料庫到新位置，並做完整性檢查。
   - 更新 `location.json`，從新位置開啟。
   - 失敗時維持舊位置，並告訴使用者原因。
6. 確認新位置可以正常使用後，「資料儲存」卡片提供「刪除舊位置的資料」按鈕。**不會自動刪除**舊資料。

同一顆磁碟內搬移時，第 5 步可以直接改名資料夾，幾乎是瞬間完成，第 3 步的複製也可以省略。

**AI 引擎**：uv 建立的 Python 環境含有絕對路徑，搬移後會失效。

- `installed.json` 要記錄安裝時的位置；位置不同就視為「需要重新設定」，並自動重跑 `uv sync`。
- 因為 uv 的快取也一起搬過去了，重跑通常不需要網路，只需數十秒。

**新位置找不到時**（例如外接硬碟沒有插上）：

- 不可以默默在預設位置建立一個空的資料庫，否則使用者會以為資料全部消失。
- 啟動時改為顯示一個說明畫面，提供三個選項：「重試」、「選擇資料位置」（例如磁碟代號改變時）、「恢復使用預設位置」（會清楚標示那裡可能沒有資料）。

**不在這次範圍**：Ollama 的摘要模型由 Ollama 自己管理（`OLLAMA_MODELS` 環境變數），本程式不搬動，只在說明中提到。

### A3. 其他影響

| 項目 | 處理方式 |
|---|---|
| 備份與還原 | 不受影響（相對路徑） |
| 播放器（asset protocol） | 啟動時依新位置設定允許的資料夾 |
| 解除安裝的「刪除應用程式數據」 | 只會刪除預設資料夾。在解除安裝說明與「資料儲存」卡片中註明，自訂位置的資料需要手動刪除 |
| 紀錄檔去敏 | 新位置若在使用者資料夾外，路徑會原樣寫入紀錄檔。只含資料夾路徑，不含會議內容，可以接受 |

### A4. 測試

- 單元測試：位置檢查、指標檔讀寫、啟動時切換（成功、資料庫損毀、目標消失）、同磁碟改名。
- 實機測試：搬到另一顆磁碟後辨識、播放、摘要、備份都正常；搬移途中取消；搬移途中關閉程式；拔除外接硬碟後啟動。

### A5. 實作備註（與上面設計不同之處）

- **同磁碟改名沒有做**：同一顆磁碟也一律複製。改名在來源是預設資料夾時不可行（裡面還有 `location.json` 與 WebView2 的設定檔），省下的時間不值得多一條路徑的風險。
- 複製作業沿用 `backup` 作業種類（`mode: "relocate"`），不必改資料庫的 CHECK 條件；作業清單以 `isRelocate` 顯示為「搬移資料」。
- 啟動時切換前會再同步一次：複製後到重新啟動前新增或刪除的檔案都會反映到新位置。
- 不複製 `engine/project/.venv`，啟動後自動重跑 AI 引擎安裝（從已複製的 uv 快取重建）。
- 取消搬移（複製完成、尚未重新啟動）會刪除已複製到新位置的檔案。
- 選到非空的資料夾時，自動改提議在裡面建立「Meeting Studio」資料夾。
- 搬回預設資料夾：需要先刪除那裡的舊資料（只剩 WebView2 設定與 `location.json` 時才算空的）。
- 首次設定的「資料位置」步驟移到「AI 引擎」之前；從這一步重新啟動後會回到同一步。

---

## B. 雲端模型設定

### B1. 現況與原則

- 目前摘要只透過本機的 Ollama（127.0.0.1）產生；V1 刻意不做雲端功能，ROADMAP_V2 把雲端列為「需使用者明確選擇」的候選項目。
- 本程式最重要的承諾是「資料不離開電腦」。雲端功能必須是：
  - **預設關閉**，由使用者主動設定。
  - **清楚標示**：使用者在送出之前，就知道哪些內容會送到哪裡。
  - **不影響其他部分**：AI 引擎維持完全離線；語音辨識、講者分離仍在本機進行。

### B2. 架構

摘要程式（`summaries.rs`）目前直接使用 `ollama::SummarySession`。改法如下：

- 抽出一個「摘要模型」介面，只有一個功能：給系統提示、輸入、JSON schema、輸出上限，回傳模型輸出的文字。Ollama 是第一個實作，雲端是第二個。
- 後續的驗證（JSON 格式、引用的段落必須存在）、合併、版本儲存都沿用，雲端模型的輸出一樣要通過驗證。
- 分段大小依模型的上下文長度決定。雲端模型通常有 100K 以上的上下文，1–2 小時的會議可以一次送出，不需要分段再合併。Phase 3 發現的「決議被拆成兩項」問題也會因此減少。
- 結構化輸出：
  - OpenAI 相容 API 使用 `response_format: json_schema`。
  - Anthropic 使用工具呼叫或 structured outputs。
  - 不支援的服務改在提示中附上 schema，再由本程式驗證。

### B3. 設定

「模型管理」新增「雲端模型」區塊（預設沒有任何項目）：

| 欄位 | 說明 |
|---|---|
| 名稱 | 自訂，例如「公司 Azure」 |
| 類型 | OpenAI 相容（涵蓋 OpenAI、Azure OpenAI、Google Gemini 的相容端點、OpenRouter，以及 LM Studio 等本機伺服器）／Anthropic |
| 端點網址 | 預設依類型填入。只接受 HTTPS；`localhost` 例外 |
| 模型名稱 | 服務提供的模型代號，例如 `claude-sonnet-5-5` |
| API 金鑰 | 存在 Windows 認證管理員，比照 Hugging Face Token：前端只知道「已設定」，紀錄檔和資料庫都不會有金鑰 |
| 上下文長度、輸出上限 | 有預設值，可以調整 |

另外有一個「測試連線」按鈕，只送出一句固定的測試文字，不含任何會議內容。

設定好的雲端模型會出現在摘要的模型選單中，並加上「雲端」標記，和本機模型分開列出。

### B4. 隱私與同意

- **第一次啟用時**顯示說明視窗，內容包括：
  - 會送出的內容：逐字稿文字、講者名稱、摘要範本。不會送出音訊。
  - 送到哪裡：服務名稱與網址。
  - 該服務可能依自己的政策保存資料，請先確認公司規範。

  按「我了解並同意」之後才能使用。
- **每次產生摘要前都要確認**：選擇的模型是雲端時，按下產生後先顯示確認視窗：服務名稱、網址、預估送出字數、是否代號化講者名稱，按「傳送」才送出。
- **自動摘要**（匯入後自動產生）**只使用本機模型**。預設模型就算設為雲端，也不會自動送出。
- **講者名稱代號化（選用）**：送出前把講者名稱換成「講者 A」、「講者 B」，收到結果後再換回來。
- 摘要版本記錄使用的服務與模型，在摘要頁顯示「由 ○○ 產生」。
- 紀錄檔只記錄服務類型、耗時、token 數與錯誤碼，不記錄網址中的帳號資訊、金鑰或內容。
- PRIVACY.md、首次設定的隱私說明與設定頁的隱私卡片都要更新。

### B5. 錯誤處理

| 狀況 | 處理方式 |
|---|---|
| 401／403 | 金鑰無效或沒有權限，請到設定更新 |
| 429 | 依 `Retry-After` 等待後重試一次，仍失敗就請使用者稍後再試 |
| 額度用盡、帳單問題 | 顯示服務回傳的原因 |
| 內容被安全過濾擋下 | 明確告知，並建議改用本機模型 |
| 逾時、連線中斷 | 可以重試；已完成的分段保留 |

### B6. 測試

- 單元測試：用本機的假 HTTP 伺服器模擬兩種 API，包括成功、格式錯誤、401、429、逾時、輸出被截斷，不需要真的金鑰。
- 需要金鑰的端對端測試標為 `#[ignore]`，以環境變數提供金鑰，由使用者自行執行。
- 確認自動摘要絕不會使用雲端模型，以及金鑰不會出現在資料庫、設定和紀錄檔中。

### B7. 用訂閱方案登入（2026-12-15 查核）

使用者希望「登入帳號、用訂閱額度」而不是申請 API 金鑰。各家目前的規定：

| 服務 | 第三方程式能否用訂閱額度 | 來源 |
|---|---|---|
| Anthropic（Claude Pro／Max） | **不允許**。條款明訂第三方開發者不得在自己的程式提供 Claude.ai 登入，也不得用 Pro／Max 等方案的憑證代使用者送出請求；必須使用 API 金鑰 | [Claude Code 法遵說明](https://code.claude.com/docs/en/legal-and-compliance) |
| OpenAI（ChatGPT Plus／Pro） | **可行，開源本機程式免申請**。「Sign in with ChatGPT」讓使用者授權程式使用方案額度（使用者可在 ChatGPT 設定上限）。分兩條路：付費或雲端託管的商業程式要填意願表、建立 OAuth app 並送審；**開源且在本機執行的程式**可直接用動態註冊，不需審核、client secret 或 API 金鑰（「available to all open-source partners」）。本專案（MIT、免費、本機）屬於後者。說明頁另列 Go／Business，開發者文件只寫 Plus／Pro | [說明](https://help.openai.com/en/articles/20001542)、[快速入門](https://developers.openai.com/siwc/quickstart)、[開源整合](https://developers.openai.com/siwc/token-sharing-open-source) |
| Google（Google AI 方案） | **實質上不可行**。只有 Google AI Ultra 個人方案，在 2027-01-09 前的 30 天試辦期間、限官方列出的程式碼代理工具；用在名單外的程式可能永久失去這項權限。其他情況需使用 Gemini API 金鑰 | [Google AI Studio 說明](https://aistudio.google.com/docs/google-ai-plan-in-other-apps) |

**結論**：

- 第一版維持 **API 金鑰**（B3 的設計）。
- 「摘要模型介面」要預留未來加入 OAuth 登入類型的彈性。
- 「Sign in with ChatGPT」可作為第三種提供者，在 OpenAI 相容與 Anthropic 完成後以**實驗功能**加入。它仍是預覽階段，規則可能變動；開源專案的資格沒有明確定義，實作前再確認一次文件。

#### Sign in with ChatGPT 實作要點（開源流程）

登入與註冊（[sign-in 文件](https://developers.openai.com/siwc/token-sharing-open-source/sign-in)）：

- OIDC + PKCE（S256），開系統瀏覽器到 `https://auth.openai.com/api/accounts/authorize`。每次嘗試產生新的 `state`、`nonce`、PKCE verifier。
- 回呼固定為 `http://127.0.0.1:<port>/auth/callback`：只有連接埠可以變，不能改用 `localhost`，也不能改路徑。由 Rust 端在開瀏覽器前先啟動本機 listener。
- 首次註冊用 `client_id=dynamic_agent_client`、`agent_name_hint=Meeting Studio AI`，回呼會帶回專屬的 `client_id`（`oaiapp_...`），保存後之後都用它，不要存 `dynamic_agent_client`。
- `ext_agent_host_id`：每台電腦在首次登入前產生並保存，格式 `urn:uuid:<UUIDv4>`，不可使用 email 等可識別使用者的值。
- scope：`openid profile email offline_access resource.invoke chatgpt.tokens.use.direct`，`resource=https://api.openai.com/v1`。
- 用 `POST https://auth.openai.com/api/accounts/oauth/token` 交換授權碼，不需要 client secret。驗證 ID token（JWKS 簽章、issuer、audience = 專屬 client ID、到期時間、nonce），並確認取得的權限裡有 `chatgpt.tokens.use.direct`，才能使用方案額度。
- 權杖（access、rotating refresh、id token）存在 Windows 認證管理員；刷新成功後一起替換。使用者拒絕授權（`access_denied`）時停止，不要交換授權碼。
- 按鈕文字為「Continue with ChatGPT」，使用 OpenAI 核准的品牌素材（實作前讀 [UI/UX guidelines](https://developers.openai.com/siwc/ui-ux-guidelines)）。

請求限制（[preview limitations](https://developers.openai.com/siwc/token-sharing-open-source/preview-limitations)），與 Chat Completions 不同，需獨立實作：

- 只能用 Responses API，必須設 `store: false`、`stream: true`，`input` 為陣列並帶齊所需內容；不能使用 `previous_response_id`。
- **不接受 `role: "system"` 訊息**，摘要指示改放在 `instructions`。
- **不支援 `temperature`、`max_output_tokens`**、`top_p`、`metadata`、`user` 等欄位，摘要長度只能靠提示詞控制。
- 不支援音訊輸入與轉錄 API。這與「雲端只用在摘要」的決定一致。

實作查核補充（2026-12-15）：

- 註冊依帳號及工作區分開保存，重新授權沿用已核發的 client ID，登出清除本機權杖前會嘗試撤銷更新權杖。UUIDv4 主機 ID 仍受支援，官方也提供較優先推薦的 JWK thumbprint 選項。 [帳號與工作階段](https://developers.openai.com/siwc/token-sharing-open-source/profiles-and-sessions) · [開源整合](https://developers.openai.com/siwc/token-sharing-open-source)
- 用帳號的 bearer token 讀取模型清單，只顯示該帳號可見的模型。Responses 串流必須收到完成事件後才採用結果。 [模型與推論](https://developers.openai.com/siwc/token-sharing-open-source/models-and-inference)
- 使用官方按鈕圖示。首次授權顯示方案說明，選擇 ChatGPT 模型時標示使用方案。收到方案用量限制後會暫停新請求，並提供 ChatGPT 用量設定入口。 [UI／UX 指引](https://developers.openai.com/siwc/ui-ux-guidelines)

---

## 3. 建議順序

1. **A 資料位置**：只動本機，風險在資料安全，獨立發布為 0.3.0。
2. **B 雲端摘要**：先做「摘要模型介面」的重構，確認 Ollama 的行為不變，再加上雲端實作與設定介面，發布為 0.4.0。或者兩者一起作為 0.3.0 發布。

## 4. 已決定事項（2026-12-15）

| 項目 | 決定 |
|---|---|
| 搬移範圍 | 整個資料夾一起搬（會議、模型、AI 引擎、資料庫在同一處） |
| 雲端用途 | 只用在摘要；音訊不離開電腦，語音辨識與講者分離維持本機 |
| 支援的服務 | OpenAI 相容 API 與 Anthropic 原生 API |
| 送出前確認 | 每次用雲端模型產生摘要前都要確認，顯示服務名稱與預估送出字數 |
