// Labels and timing for background jobs. Stage keys come from the backend
// (src-tauri/src/models/mod.rs, src-tauri/src/meetings/pipeline.rs and the
// engine steps it passes through).

import type { JobKind, JobStatus, JobView } from "@/types/backend";

export const KIND_LABEL: Record<JobKind, string> = {
  import: "整理錄音",
  transcribe: "語音辨識",
  diarize: "講者分離",
  summarize: "產生摘要",
  model_download: "下載模型",
  export: "匯出",
  backup: "備份",
};

export const STATUS_LABEL: Record<JobStatus, string> = {
  queued: "排隊中",
  running: "處理中",
  paused: "已暫停",
  succeeded: "完成",
  failed: "失敗",
  cancelled: "已取消",
  interrupted: "已中斷",
};

const STAGE_LABEL: Record<string, string> = {
  resolve: "取得檔案清單",
  download: "下載中",
  verify: "校驗檔案",
  finalize: "完成安裝",
  pull: "透過 Ollama 下載",
  ollama_check: "檢查 Ollama 模型",
  ollama_test: "生成範例摘要",
  ollama_retry: "重試生成範例摘要",
  summary_generate: "分析逐字稿",
  summary_retry: "重試分析逐字稿",
  summary_save: "儲存摘要與來源引用",
  // transcription
  prepare: "轉換音訊格式",
  engine_start: "啟動 AI 引擎",
  probe: "檢查運算裝置",
  queued: "等待 AI 引擎",
  load_model: "載入模型",
  vad: "偵測語音區段",
  transcribe: "語音辨識",
  align: "對齊字詞時間",
  diarize: "講者分離",
  segmentation: "講者分離",
  embeddings: "講者分離",
  speaker_counting: "講者分離",
  discrete_diarization: "講者分離",
  cloud_compress: "壓縮音訊",
  cloud_upload: "上傳音訊",
  cloud_wait: "雲端辨識中",
  assemble: "整理逐字稿",
  save: "儲存逐字稿",
  // recording finalize
  import_copy: "複製原始音檔",
  import_merge: "合併音檔",
  recording_mix: "合併與混音",
  recording_verify: "檢查音檔",
  recording_save: "建立會議",
};

export function jobLabel(job: JobView): string {
  if (job.isMergeImport) return "合併音檔";
  if (job.isTrackImport) return "匯入音軌";
  if (job.isPreview) return "摘要範本預覽";
  if (job.isRelocate) return "搬移資料";
  return job.kind === "summarize" && !job.meetingId ? "摘要生成測試" : KIND_LABEL[job.kind];
}

export function stageLabel(stage: string | null): string | null {
  return stage ? (STAGE_LABEL[stage] ?? stage) : null;
}

export function isActive(j: JobView): boolean {
  return j.status === "queued" || j.status === "running";
}

export function needsAttention(j: JobView): boolean {
  return j.status === "failed" || j.status === "interrupted";
}

/** Elapsed time of a job: until now while running, until it finished otherwise. */
export function elapsedMs(j: JobView, now: number = Date.now()): number | null {
  if (!j.startedAt) return null;
  const end = j.finishedAt ? Date.parse(j.finishedAt) : j.status === "running" ? now : null;
  return end === null ? null : Math.max(0, end - Date.parse(j.startedAt));
}

export function formatElapsed(ms: number | null): string | null {
  if (ms === null) return null;
  const s = Math.round(ms / 1000);
  if (s < 60) return `${s} 秒`;
  const m = Math.floor(s / 60);
  if (m < 60) return `${m} 分 ${s % 60} 秒`;
  return `${Math.floor(m / 60)} 小時 ${m % 60} 分`;
}
