// What the mini window shows: the recording first, then running jobs, then
// queued ones, at most MAX_JOB_ROWS of them.

import { isActive } from "@/lib/jobs";
import type { JobView } from "@/types/backend";

export const MAX_JOB_ROWS = 2;
/** How long "全部完成" stays before the mini window closes. */
export const DONE_CLOSE_MS = 3000;

/** The window label the backend gives the mini window (src-tauri/src/mini_window.rs). */
export const MINI_LABEL = "mini";

/** True inside the mini window; `#/mini` previews it in a browser. */
export function isMiniWindow(): boolean {
  if (typeof window === "undefined") return false;
  const internals = (window as { __TAURI_INTERNALS__?: { metadata?: { currentWindow?: { label?: string } } } })
    .__TAURI_INTERNALS__;
  const label = internals?.metadata?.currentWindow?.label;
  return label ? label === MINI_LABEL : window.location.hash.startsWith("#/mini");
}

export interface MiniJobs {
  rows: JobView[];
  /** Active jobs not listed. */
  more: number;
  total: number;
}

/** Running before queued; oldest first within each, as the backend lists them. */
export function miniJobs(jobs: JobView[]): MiniJobs {
  const active = jobs.filter(isActive);
  const sorted = [...active.filter((j) => j.status === "running"), ...active.filter((j) => j.status === "queued")];
  return { rows: sorted.slice(0, MAX_JOB_ROWS), more: Math.max(0, sorted.length - MAX_JOB_ROWS), total: sorted.length };
}

/** Where "展開" takes the main window for a job. */
export function jobRoute(job: JobView): string {
  if (job.meetingId) return `/meetings/${job.meetingId}`;
  if (job.kind === "model_download") return "/models";
  if (job.kind === "backup") return "/settings";
  return "/overview";
}

/** 0..100, or null when the job cannot measure its progress. */
export function progressPercent(job: JobView): number | null {
  return job.progress === null ? null : Math.round(Math.min(1, Math.max(0, job.progress)) * 100);
}

export interface MiniOutcome {
  succeeded: JobView[];
  failed: JobView[];
}

/** How the jobs seen while the mini window was open ended. */
export function outcome(jobs: JobView[], seen: ReadonlySet<string>): MiniOutcome {
  const mine = jobs.filter((j) => seen.has(j.id));
  return {
    succeeded: mine.filter((j) => j.status === "succeeded"),
    failed: mine.filter((j) => j.status === "failed" || j.status === "interrupted"),
  };
}
