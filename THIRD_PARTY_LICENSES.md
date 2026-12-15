# 第三方授權

Meeting Studio AI 使用下列第三方軟體與模型。本文件分成四部分：

1. 安裝檔內附、由本程式散布的元件
2. 第一次啟動時由使用者電腦自行下載的 AI 引擎元件
3. 使用者自行下載的 AI 模型
4. 編譯進應用程式的函式庫（Rust、JavaScript、字型）

授權資訊取自各套件的中繼資料（Cargo、npm、Python 套件的 `METADATA` 與 `LICENSE` 檔），查核日期 2026-12-15。各授權的完整條文以各專案原始碼中的版本為準。

---

## 1. 安裝檔內附的元件

### FFmpeg 8.1（LGPL v3）

- 版本：`n8.1.4-18-g22b33bc196`，BtbN 的 Windows 共享版建置（`ffmpeg-n8.1-latest-win64-lgpl-shared-8.1`），以 `--enable-version3` 建置，**不含 GPL 元件**。
- 內附檔案：`ffmpeg.exe`、`ffprobe.exe` 與 `avcodec-62.dll`、`avdevice-62.dll`、`avfilter-11.dll`、`avformat-62.dll`、`avutil-60.dll`、`swresample-6.dll`、`swscale-9.dll`。未修改。
- 授權全文：安裝資料夾中的 `ffmpeg/LICENSE.txt`（GNU LGPL 第 3 版）。
- 原始碼：
  - FFmpeg：<https://github.com/FFmpeg/FFmpeg>，commit `22b33bc196`（`release/8.1` 分支）。
  - 建置腳本與相依函式庫版本：<https://github.com/BtbN/FFmpeg-Builds>。
- 使用方式：本程式以獨立行程執行 `ffmpeg.exe`／`ffprobe.exe`，不與它們連結。DLL 是動態載入的共享函式庫，使用者可以自行換成相容版本（把相同檔名的 DLL 放進 `ffmpeg` 資料夾，或以環境變數 `MEETING_STUDIO_FFMPEG_DIR` 指向另一份 FFmpeg）。
- FFmpeg 是 FFmpeg 開發者的商標，本程式與 FFmpeg 專案無關。

### uv 0.11.28（MIT 或 Apache-2.0，二擇一）

- Astral Software Inc. 的 Python 套件管理工具，用來在第一次啟動時安裝 AI 引擎。
- 原始碼與授權：<https://github.com/astral-sh/uv>

### AI 引擎原始碼（`engine/`）

本專案自己的程式碼（MIT 授權；`pyproject.toml`、`uv.lock`、`src/meeting_engine`），隨安裝檔散布，供第一次啟動時安裝。

---

## 2. 第一次啟動時下載的 AI 引擎元件

下列元件**不在安裝檔內**。使用者按下「安裝 AI 引擎」後，uv 從官方來源把它們下載到使用者電腦（`%LOCALAPPDATA%\com.meetingstudio.app\engine\`），版本由 `uv.lock` 鎖定。

| 元件 | 版本 | 授權 | 來源 |
|---|---|---|---|
| CPython（python-build-standalone） | 3.11–3.12 | PSF-2.0 | github.com/astral-sh/python-build-standalone |
| PyTorch（CUDA 12.8 版） | 2.8.0 | BSD-3-Clause | download.pytorch.org |
| torchaudio | 2.8.0 | BSD-2-Clause | download.pytorch.org |
| torchvision | 0.23.0 | BSD-3-Clause | download.pytorch.org |
| NVIDIA CUDA 執行階段與 cuDNN（PyTorch wheel 內附） | CUDA 12.8／cuDNN 9.10 | NVIDIA 軟體授權（可隨應用程式散布的部分） | download.pytorch.org |
| WhisperX | 3.8.6 | BSD-2-Clause | PyPI |
| faster-whisper | 1.2.1 | MIT | PyPI |
| CTranslate2 | 4.9.2 | MIT | PyPI |
| pyannote.audio | 4.2.0 | MIT | PyPI |
| pyannote.core／database／metrics／pipeline | 6.1／6.3／4.3／4.1 | MIT | PyPI |
| silero-vad | 6.3 | MIT | PyPI |
| OpenCC | 1.4.2 | Apache-2.0 | PyPI |
| PyAV（av） | 19.0.2 | BSD-3-Clause（內含 FFmpeg LGPL 函式庫） | PyPI |
| torchcodec | 0.7.0 | BSD-3-Clause | PyPI |
| transformers | 4.57.6 | Apache-2.0 | PyPI |
| huggingface_hub | 0.36.2 | Apache-2.0 | PyPI |
| onnxruntime | 1.32.0 | MIT | PyPI |
| NumPy | 2.5.5 | BSD-3-Clause（含 0BSD、MIT、Zlib、CC0 部分） | PyPI |
| SciPy | 1.18.1 | BSD-3-Clause | PyPI |
| pandas | 3.1.2 | BSD-3-Clause | PyPI |
| scikit-learn | 1.10.0 | BSD-3-Clause | PyPI |
| Lightning／PyTorch Lightning | 2.6.6 | Apache-2.0 | PyPI |
| matplotlib | 3.11.2 | PSF 相容授權 | PyPI |
| certifi | 2026.11.20 | MPL-2.0 | PyPI |
| tqdm | 4.70.1 | MPL-2.0 與 MIT | PyPI |

其餘間接相依套件（共約 100 個）的授權為 MIT、BSD、Apache-2.0、PSF、ISC 或 MPL-2.0，完整清單可在安裝後以引擎的 Python 執行 `pip-licenses`，或查看各套件 `site-packages/*.dist-info` 中的授權檔。

---

## 3. AI 模型

模型由使用者在「模型管理」頁自行下載，不在安裝檔內。

| 模型 | 用途 | 授權 | 來源 |
|---|---|---|---|
| Whisper Large-v3（CTranslate2 轉換） | 語音辨識 | MIT | huggingface.co/Systran/faster-whisper-large-v3 |
| Whisper Large-v3 Turbo（CTranslate2 轉換） | 語音辨識 | MIT | huggingface.co/dropbox-dash/faster-whisper-large-v3-turbo |
| Whisper Small（CTranslate2 轉換） | 語音辨識 | MIT | huggingface.co/Systran/faster-whisper-small |
| wav2vec2-large-xlsr-53-chinese-zh-cn | 中文時間對齊 | Apache-2.0 | huggingface.co/jonatasgrosman/wav2vec2-large-xlsr-53-chinese-zh-cn |
| wav2vec2-base-960h | 英文時間對齊 | Apache-2.0 | huggingface.co/facebook/wav2vec2-base-960h |
| pyannote speaker-diarization-community-1 | 講者分離 | CC-BY-4.0（下載前須在 Hugging Face 接受使用條款） | huggingface.co/pyannote/speaker-diarization-community-1 |
| Silero VAD（silero-vad 套件內附） | 語音偵測 | MIT | github.com/snakers4/silero-vad |
| Qwen3 4B／8B（透過 Ollama） | 摘要 | Apache-2.0 | ollama.com/library/qwen3 |

pyannote Community-1 依 CC-BY-4.0 要求標示出處：*pyannote speaker-diarization-community-1, © pyannoteAI, CC-BY-4.0*。

Ollama（MIT）是使用者另行安裝的獨立程式，本程式只透過本機 HTTP（127.0.0.1）與它溝通。

---

## 4. 編譯進應用程式的函式庫

### Rust（共 331 個 crate）

主要元件：Tauri 2 與 tauri-plugin-updater（MIT 或 Apache-2.0）、rusqlite 與內建的 SQLite（MIT；SQLite 本身為公眾領域）、cpal（Apache-2.0）、ureq（MIT 或 Apache-2.0）、keyring（MIT 或 Apache-2.0）、docx-rs（MIT）、zip（MIT）、windows-rs（MIT 或 Apache-2.0）、nvml-wrapper（MIT 或 Apache-2.0）、wmi（MIT 或 Apache-2.0）。

授權分布（依 `cargo tree` 的中繼資料）：

| 授權 | 數量 |
|---|---|
| MIT 或 Apache-2.0 | 208 |
| MIT | 67 |
| Unicode-3.0（ICU4X 相關，部分與 MIT／Apache 並列） | 19 |
| MPL-2.0 | 6 |
| Unlicense 或 MIT | 6 |
| BSD-3-Clause（與 MIT／Apache 組合） | 6 |
| Zlib（含與 MIT／Apache 的組合） | 5 |
| Apache-2.0 | 4 |
| ISC | 3 |
| 其他寬鬆授權組合（0BSD／CC0／MIT-0／ISC 與 MIT、Apache-2.0 的組合，含 ring 的 Apache-2.0 AND ISC） | 7 |

MPL-2.0 的 crate：`audio_thread_priority`、`cssparser`、`cssparser-macros`、`dtoa-short`、`option-ext`、`selectors`。均未修改，原始碼可在 <https://crates.io> 取得。

### JavaScript（前端，正式版相依）

| 授權 | 套件 |
|---|---|
| MIT | Vue、Vue Router、Pinia、vue-i18n、VueUse、reka-ui、TanStack Virtual、vue-sonner、Floating UI、clsx 等 |
| BSD-3-Clause | wavesurfer.js、source-map-js |
| Apache-2.0 | class-variance-authority、@internationalized/date、@internationalized/number、@swc/helpers |
| MIT 或 Apache-2.0 | @tauri-apps/api、@tauri-apps/plugin-dialog、@tauri-apps/plugin-opener、@tauri-apps/plugin-updater |
| ISC | Lucide 圖示（@lucide/vue）、picocolors |
| BSD-2-Clause | entities |
| 0BSD | tslib |

### 字型（SIL Open Font License 1.1）

- Inter（@fontsource-variable/inter），© The Inter Project Authors
- Noto Sans TC（@fontsource-variable/noto-sans-tc），© Google
