# 介面設計系統

桌面應用程式，介面全部是繁體中文，預設深色主題。元件來自 shadcn-vue（reka-ui）+ Tailwind CSS v4，圖示用 Lucide（`@lucide/vue`）。

## 原則

1. **只顯示真實的值。** 沒有範例資料、假進度、估計的速度。讀不到的值顯示「無法偵測」（`orUnknown`），無法估計的進度顯示不定進度條，不填數字。
2. **說明原因與下一步。** 錯誤訊息告訴使用者發生什麼、該怎麼做（訊息由 Rust 端產生，見 ARCHITECTURE.md 中的 `error.rs`）。不能用的功能說明缺什麼、在哪裡設定。
3. **尚未完成的頁面誠實標示。** 用 `NotYetAvailable`，寫明預計在哪個階段完成，不放示意畫面。
4. **桌面應用程式，不是網頁。** 視窗本身不捲動，只有內容區捲動；一般文字不可選取，使用者會複製的內容（路徑、名稱、逐字稿）加上 `selectable`。

## 色彩 token

定義在 `src/styles/globals.css`。元件只用語意名稱（`bg-card`、`text-muted-foreground`），不直接寫色碼。

| Token | 用途 | 深色 | 淺色 |
|---|---|---|---|
| `background` | 視窗底色 | `#101319` | `#f7f8fa` |
| `card` / `popover` | 卡片、浮動面板 | `#191e28` | `#ffffff` |
| `sidebar` | 側邊欄 | `#151922` | `#eef0f4` |
| `foreground` | 主要文字 | `#e5e9f2` | `#161a22` |
| `muted-foreground` | 次要文字、說明 | `#8e99ac` | `#5b6578` |
| `primary` | 主要按鈕、焦點、目前位置 | `#637ce5` | `#4d66d6` |
| `accent` | 選取中的項目、hover | `#252d3c` | `#e7eaf2` |
| `border` / `input` | 分隔線、輸入框 | `#2a303d` | `#dde1e8` |
| `success` | 通過、就緒、可以使用 | `#34d399` | `#059669` |
| `warning` | 需要注意但仍可操作 | `#fbbf24` | `#b45309` |
| `destructive` | 錯誤、失敗、刪除 | `#f87171` | `#dc2626` |
| `speaker-1` … `speaker-8` | 講者顏色，依 `speakers.color_index` 循環 | | |

狀態顏色一律搭配圖示或文字，不單靠顏色表達（例如 ✓ 已驗證、✗ 未通過）。

主題：深色 / 淺色 / 跟隨系統，存在 `appearance.theme`；以 `<html class="dark">` 切換。

## 字型與文字

- 字型：Inter（英數）+ Noto Sans TC（中文），兩者都隨程式打包，不從網路載入；備援為微軟正黑體。等寬字用 Cascadia Mono / Consolas，用於路徑與版本號。
- 字級：頁面標題 `text-lg font-semibold`；區塊標題 `text-sm font-medium`；內文 `text-sm`；補充說明 `text-xs text-muted-foreground`。
- 標點用全形（，、。：「」（））；中英數之間留半形空格（「Whisper Large-v3 模型」、「5.0 GB」）。
- 數字格式：容量用 `formatBytes`（1024 進位，與 Windows 檔案總管一致）；時間長度用 `formatClock` / `formatDurationLong`；日期時間用 `toLocaleString("zh-TW")`。
- 用字：「顯示記憶體」（VRAM）、「記憶體」（RAM）、「下載」、「校驗」、「載入測試」、「相容性測試」、「講者分離」、「字詞對齊」。同一件事全介面只用一種說法。

## 版面

```
┌──────────┬──────────────────────────────────────┐
│          │ PageHeader（標題、說明、右側動作）        │
│ 側邊欄    ├──────────────────────────────────────┤
│ AppSidebar│ 內容（px-8 py-6，可捲動）               │
│          │                                      │
├──────────┴──────────────────────────────────────┤
│ StatusBar：AI 引擎、運算裝置、Ollama、背景作業、資源使用 │
└─────────────────────────────────────────────────┘
```

- `AppShell` 負責以上配置；路由 `meta.bare` 的頁面（首次設定）佔滿整個視窗。
- 內容區塊之間 `gap-6`，同一區塊內 `gap-3`。卡片內距 `px-4 py-4`。
- 清單用 `divide-y divide-border` 分隔，不在每一列畫外框。

## 元件

### 基礎（`components/ui/`，由 shadcn-vue CLI 產生）

Badge、Button、Card、Dialog、DropdownMenu、Input、Label、Popover、Progress、ScrollArea、Separator、Skeleton、Sonner（通知）、Tabs、Tooltip。需要新元件時用 CLI 加入，不手寫替代品。

按鈕層級：一個畫面只有一個實心的主要按鈕（`default`）；次要動作用 `outline`；低強調用 `ghost`；危險動作用 `destructive` 並先確認。

### 組合（`components/patterns/` 等）

| 元件 | 用途 |
|---|---|
| `AppShell`、`AppSidebar`、`StatusBar` | 外框 |
| `PageHeader` | 每頁頂端：標題、說明、右側動作按鈕 |
| `EmptyState` | 沒有資料時：圖示、說明、下一步按鈕 |
| `NotYetAvailable` | 尚未開發的頁面，標示預計階段 |
| `JobsPanel` | 狀態列「背景作業」彈出面板 |
| `ExternalLink` | 在系統瀏覽器開啟（只允許 `capabilities/default.json` 列出的網域） |
| `AppLogo` | 與應用程式圖示相同的圖形 |
| `EngineCard`、`HfTokenCard`、`ModelItem` | AI 引擎、Token、單一模型（模型管理頁與首次設定共用） |

## 狀態的呈現

| 狀態 | 呈現 |
|---|---|
| 載入中（第一次） | `Skeleton`，形狀接近最終內容 |
| 重新整理中 | 保留舊內容，按鈕圖示旋轉並停用 |
| 進度可估計 | 進度條 + 百分比 + 階段文字；下載另顯示速度與剩餘時間（以實際傳輸計算） |
| 進度無法估計 | 不定進度條 + 階段文字，不顯示百分比 |
| 空的 | `EmptyState` |
| 錯誤 | 紅色文字（`role="alert"`），放在出錯的位置旁邊；可重試的附重試按鈕 |
| 背景動作的結果 | Sonner 通知（右下角）：成功用 success，失敗用 error 並帶 Rust 回傳的訊息 |

## 無障礙

- 所有操作可用鍵盤完成；焦點框使用 `ring` 色，不移除。
- 只有圖示的按鈕要有 `aria-label`；裝飾用圖示加 `aria-hidden="true"`。
- 動態更新的錯誤用 `role="alert"`，一般狀態用 `role="status"`；步驟清單用 `aria-current="step"`。
- 區塊用 `<section aria-labelledby>` 搭配標題，方便螢幕閱讀器跳轉。

## 文字資源

側邊欄與狀態列的文字在 `src/i18n/locales/zh-TW.ts`。頁面內的說明文字目前直接寫在元件裡；V1 只有繁體中文。
