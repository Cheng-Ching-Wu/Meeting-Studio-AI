# Meeting Studio AI

在 Windows 電腦上，把會議錄音變成可編輯、可搜尋的繁體中文逐字稿與結構化摘要。預設用雲端語音辨識服務處理，裝好填入金鑰就能用；也可以改成完全在本機處理，錄音不離開電腦。

## 功能

- **匯入或錄音**：匯入常見音訊、影片檔，或同時錄下麥克風與電腦播放的聲音（線上會議的對方）。
- **逐字稿**：兩種處理方式擇一，也可以每場會議各自選擇。
  - 雲端：上傳到 AssemblyAI、Deepgram、ElevenLabs 或 OpenAI 相容端點辨識（前三者可分離講者），依音訊長度付費，不需要顯示卡或下載模型。
  - 本機：Whisper 語音辨識、字詞時間對齊、pyannote 講者分離，免費、不連網。
  - 兩種都會自動轉成繁體中文並套用你的專有名詞字典。
- **編輯**：邊聽邊改，拆分、合併、改講者、調時間，全部可以復原；保留版本記錄。
- **摘要**：可用本機 Ollama、自行設定的雲端模型或 ChatGPT 方案產生目的、重點、決議、後續事項，每一項都連回逐字稿原文；可以辨識完自動產生。
- **管理**：全文搜尋歷史會議，匯出 Word、Markdown、純文字、SRT、JSON（可選用或自訂匯出範本，並預覽版面），備份與還原。
- **依硬體調整（本機模式）**：實際測試你的顯示卡，推薦適合的模型；沒有 NVIDIA 顯示卡也能用 CPU 處理。

## 安裝

下載安裝檔後依 [安裝說明](docs/INSTALLATION.md) 操作。

| | 雲端模式（預設） | 本機模式 |
|---|---|---|
| 需要 | Windows 10／11 64 位元、網路、語音辨識服務的 API 金鑰 | Windows 10／11 64 位元、8 GB 記憶體（建議 16 GB）、15 GB 以上可用空間；建議 6 GB 以上顯示記憶體的 NVIDIA 顯示卡 |
| 第一次設定 | 貼上 API 金鑰 | 安裝 AI 引擎（下載約 3–4 GB）與模型，之後不需要網路 |
| 費用 | 依音訊長度向服務商付費（每小時約 $0.20–0.31，依服務而定） | 免費 |

## 隱私

- 沒有帳號、雲端同步或使用統計。
- 雲端模式只把音訊送到你選的語音辨識服務，每次上傳前顯示目的地與預估金額，完成後要求服務刪除辨識結果。
- 本機模式的 AI 引擎在程式層級封鎖所有對外連線。
- 雲端摘要只在你確認手動送出，或同意自動摘要使用雲端模型時，連到你設定的摘要服務。

詳見 [隱私說明](docs/PRIVACY.md)。

## 文件

| 文件 | 內容 |
|---|---|
| [INSTALLATION](docs/INSTALLATION.md) | 安裝、首次設定、更新、解除安裝、疑難排解 |
| [PRIVACY](docs/PRIVACY.md) | 資料存放位置、網路連線、雲端服務、Token 與紀錄檔 |
| [CHANGELOG](CHANGELOG.md) | 版本變更 |
| [THIRD_PARTY_LICENSES](THIRD_PARTY_LICENSES.md) | 第三方軟體與模型授權 |
| [TEST_PLAN](docs/TEST_PLAN.md)／[TEST_REPORT](docs/TEST_REPORT.md) | 測試範圍與結果、未驗證項目 |
| [ROADMAP_V2](docs/ROADMAP_V2.md) | 下一版的候選方向 |
| [ARCHITECTURE](docs/ARCHITECTURE.md) | 系統設計（開發者） |
| [DATABASE](docs/DATABASE.md)、[IPC_PROTOCOL](docs/IPC_PROTOCOL.md)、[MODELS](docs/MODELS.md)、[RECORDING_PLAN](docs/RECORDING_PLAN.md)、[UI_DESIGN_SYSTEM](docs/UI_DESIGN_SYSTEM.md) | 各模組細節（開發者） |

## 開發

### 架構

| 層 | 技術 | 位置 |
|---|---|---|
| 介面 | Vue 3、TypeScript、Tailwind、shadcn-vue、Pinia | `src/` |
| 應用程式 | Rust、Tauri 2、SQLite（FTS5） | `src-tauri/` |
| 雲端辨識 | AssemblyAI（上傳後輪詢）、Deepgram、ElevenLabs、OpenAI 相容端點（同步回應，超過上限切段上傳）的 REST API，在 Rust 端組成逐字稿 | `src-tauri/src/cloud_asr/` |
| AI 引擎（本機模式） | Python 子行程（stdin/stdout JSON lines）：faster-whisper、WhisperX 對齊、pyannote.audio、OpenCC | `engine/` |
| 音訊 | FFmpeg CLI | 安裝檔內附 |
| 摘要 | Ollama（使用者另外安裝）、OpenAI 相容／Anthropic 端點、ChatGPT 方案 | `src-tauri/src/summaries/` |

### 需要的工具

- Node.js 22 與 pnpm
- Rust（stable，MSVC）
- [uv](https://docs.astral.sh/uv/)（AI 引擎的 Python 環境）
- FFmpeg LGPL 共享版：解壓縮到 `.tools/ffmpeg/`（例如 BtbN 的 `ffmpeg-n8.1-latest-win64-lgpl-shared-8.1`），開發版會自動找到；或放在 PATH 中

### 執行

```sh
pnpm install
cd engine && uv sync && cd ..   # 安裝 AI 引擎的開發環境（engine/.venv，約 8 GB）
pnpm tauri dev
```

開發版直接使用 `engine/.venv`，不經過首次安裝流程。

### 測試

```sh
pnpm test            # 前端
pnpm typecheck       # TypeScript
pnpm test:rust       # Rust
cd engine && uv run pytest -q   # AI 引擎
```

需要模型、Ollama 或網路的測試見 [TEST_PLAN](docs/TEST_PLAN.md)。

### 建置安裝檔

安裝檔會為程式內的自動更新簽章，所以需要更新簽章私鑰（建立於 `%USERPROFILE%\.tauri\meeting-studio-ai.key`，密碼在同資料夾的 `.password.txt`；GitHub Actions 使用同名的 Secrets）：

```powershell
$env:TAURI_SIGNING_PRIVATE_KEY = Get-Content "$env:USERPROFILE\.tauri\meeting-studio-ai.key" -Raw
$env:TAURI_SIGNING_PRIVATE_KEY_PASSWORD = Get-Content "$env:USERPROFILE\.tauri\meeting-studio-ai.key.password.txt" -Raw
pnpm bundle
```

**私鑰遺失就無法再發布更新**（已安裝的程式只接受這把私鑰簽章的更新），請把私鑰與密碼備份到密碼管理器等安全的地方。

1. `scripts/prepare-bundle.mjs` 把 AI 引擎專案、`uv.exe`（取自 `UV_EXE` 或 PATH）與 `.tools/ffmpeg` 中的 FFmpeg 複製到 `src-tauri/bundle-resources/`（不納入版控）。
2. `tauri build` 合併 `src-tauri/tauri.bundle.conf.json`（資源對應與 NSIS 設定）後建置。

輸出：`src-tauri/target/release/bundle/nsis/Meeting Studio AI_<版本>_x64-setup.exe`。第一次建置時 Tauri 會自動下載 NSIS。

### 發布（GitHub Actions）

`.github/workflows/release.yml` 在 Windows 上建置安裝檔：

1. 把 `package.json`、`src-tauri/tauri.conf.json`、`src-tauri/Cargo.toml` 的版本改成新版本，更新 CHANGELOG，commit。
2. 推上版本 tag：`git tag -a v0.2.0 -m "..." && git push origin v0.2.0`。
3. Actions 建置完成後，安裝檔、`.sha256` 與自動更新用的 `latest.json` 會附在該版本的**草稿** release 上；補上說明後按 Publish。發布後，已安裝的程式（0.2.0 起）下次啟動就會提示更新。`latest.json` 的更新說明取自 CHANGELOG 中該版本的段落。

也可以在 Actions 頁面手動執行（Run workflow），只建置並保留成 artifact，不建立 release。

FFmpeg 不從上游下載，而是取自本 repo 的 `build-deps` release（`ffmpeg-n8.1.4-win64-lgpl-shared.zip`，以 SHA-256 鎖定），確保每次建置附帶相同的檔案。要換 FFmpeg 版本時，上傳新的壓縮檔到 `build-deps`，並更新 workflow 中的檔名與雜湊值。

## 授權

本專案以 [MIT 授權](LICENSE) 釋出。內附的 FFmpeg 為 LGPL v3，其他第三方元件與模型的授權見 [THIRD_PARTY_LICENSES](THIRD_PARTY_LICENSES.md)。
