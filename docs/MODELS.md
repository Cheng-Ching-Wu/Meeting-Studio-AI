# 模型管理

## 下載

Hugging Face 模型由 App（Rust，`src-tauri/src/models/`）下載，不交給 Python 引擎，原因有三：

- 引擎維持離線。
- HF Token 不會進入 Python。
- 續傳、校驗、錯誤分類都由 App 掌控。

### 流程

1. 讀取 `main` 目前的 commit，固定在這個版本，再取得檔案清單和雜湊值。
   - LFS 檔案取 `lfs.oid`（SHA-256）。
   - 一般檔案取 git blob id（SHA-1）。
2. 只下載目錄（catalog）列出的檔案，略過 README、圖片和其他框架的權重。
3. 檢查磁碟空間：至少要有剩餘下載量再加 500 MB。
4. 逐一下載到 `<id>.partial/<檔名>.part`。
   - 已下載的部分用 HTTP Range 續傳。
   - 伺服器忽略 Range 時，從頭下載並修正已顯示的進度。
5. 每個檔案下載完立刻校驗雜湊值；失敗就刪除該檔並回 `INTEGRITY`。
6. 全部通過後寫入 `manifest.json`，再把整個 `<id>.partial/` 改名為 `<id>/`。
   - 因此模型資料夾只有兩種狀態：完整且已校驗，或不存在。
7. 遠端版本更新時，暫停中的舊版本部分檔案會先清除，不會混用兩個版本的檔案。

### 中斷與恢復

- App 關閉或當機時正在下載的模型，下次啟動時會變成「已暫停」，可以繼續下載。
- 狀態是「就緒」但資料夾已消失的模型，會被改回「未下載」。

### 網路

- TLS 使用 Windows SChannel 和系統憑證庫，在公司憑證代理環境下也能運作。
- Token 只送往 huggingface.co。下載會被轉址到 CDN 的預先簽章網址，ureq 在轉址時不帶 `Authorization` header。

## 錯誤分類

| code | 情境 | 使用者看到的處理方式 |
|---|---|---|
| `HF_TOKEN_REQUIRED` | 需要授權的模型但沒有 Token（含 HTTP 401 且未帶 Token、匿名時雜湊值被隱藏） | 到上方設定 Token |
| `HF_TOKEN_INVALID` | 帶了 Token 仍回 401 | Token 無效或已撤銷，請重新設定 |
| `HF_TERMS_NOT_ACCEPTED` | 403 | 附模型頁面連結，請接受使用條款 |
| `DISK_FULL` | 空間不足 | 顯示還需要多少空間、目前可用多少 |
| `NETWORK` | 連線中斷 | 已下載的部分保留，可以繼續 |
| `INTEGRITY` | 雜湊值不符 | 已刪除損毀檔案，請重新下載 |

## HF Token

- 儲存位置：Windows 認證管理員，服務名稱 `com.meetingstudio.app`，帳號 `huggingface-token`。
- 儲存前先檢查格式（`hf_` 開頭），再呼叫 `whoami-v2` 驗證，通過才寫入。
- 前端只能查詢「是否已設定」，拿不到 Token 本身。
- 不寫入資料庫、設定、LocalStorage 或記錄檔。
- 引擎程序會清除繼承來的 `HF_TOKEN` 環境變數。

## 推薦

推薦邏輯在 `src/lib/recommend.ts`，只用實測數據：

- 相容性測試的結果：GPU 要通過驗算，而且 CTranslate2 看得到它。
- 目前可用的顯示記憶體和記憶體。
- 目錄中各模型的需求量（Phase 0 對真實工作量的實測；尚未實測的標示為估計值）。

各階段的模型是依序載入、用完即釋放，所以每個模型分別和可用記憶體比較，並額外保留 500 MB。

還沒有相容性測試結果時不做任何推薦，以免把有好 GPU 的電腦誤判成只能用 CPU。測試結果存在資料夾中的 `probe-report.json`，重新開啟應用程式後仍會沿用；引擎的 torch 版本改變時，舊結果會作廢，需要重新測試。換了顯示卡時，結果與目前偵測到的 GPU 對不上，同樣不會被採用。

| 類型 | 規則 |
|---|---|
| ASR | 放得下就用 Large-v3（真實中文最好），其次 Turbo（GPU），再其次 Turbo（CPU）；可用記憶體少於 2 GB 時用 Small |
| 摘要 | 8B 能完整放進 GPU 才推薦（部分卸載到 CPU 會慢約 4 倍），否則用 4B |

## Ollama 模型

- 透過 `/api/pull`（串流進度）和 `/api/delete` 管理，不直接操作 Ollama 的資料夾。
- 是否已安裝以 `/api/tags` 為準。
