// Labels and timing for background jobs. Stage keys come from the backend
// (src-tauri/src/models/mod.rs, later the processing pipeline).

import type { JobKind, JobStatus, JobView } from "@/types/backend";

export const KIND_LABEL: Record<JobKind, string> = {
  import: "匯入",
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
};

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
