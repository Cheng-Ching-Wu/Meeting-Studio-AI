// Meeting import and list helpers (F-03).

import type { MeetingLanguage, SpeakerHint, SummaryDetailLevel, TranscriptStatus } from "@/types/backend";

/** Same list as SUPPORTED_EXTENSIONS in src-tauri/src/meetings/mod.rs. */
export const AUDIO_EXTENSIONS = ["mp3", "wav", "m4a", "aac", "flac", "ogg", "opus", "webm", "mp4"];

export const MEETING_STATUS_LABEL: Record<TranscriptStatus, string> = {
  none: "尚未辨識",
  queued: "等待辨識",
  processing: "辨識中",
  done: "已完成",
  failed: "辨識失敗",
};

export const SUMMARY_DETAIL_LABEL: Record<SummaryDetailLevel, string> = {
  brief: "精簡", standard: "標準", detailed: "詳細",
};

export const LANGUAGE_OPTIONS: { value: MeetingLanguage; label: string; hint: string }[] = [
  { value: "zh", label: "中文", hint: "輸出繁體中文" },
  { value: "zh-en", label: "中英混合", hint: "中文為主、夾雜英文詞句" },
  { value: "en", label: "英文", hint: "" },
  { value: "ja", label: "日文", hint: "" },
  { value: "ko", label: "韓文", hint: "" },
  { value: "auto", label: "自動偵測", hint: "依開頭 90 秒判斷，整場使用同一種語言" },
];

export function hasAudioExtension(path: string): boolean {
  const ext = path.split(/[\\/]/).pop()?.split(".").pop()?.toLowerCase() ?? "";
  return AUDIO_EXTENSIONS.includes(ext);
}

/** 「週會, 產品、Q4」 → ["週會", "產品", "Q4"], without blanks or repeats (case-insensitive). */
export function parseTags(raw: string): string[] {
  const seen = new Set<string>();
  const out: string[] = [];
  for (const t of raw.split(/[,，、;；\n]/)) {
    const tag = t.trim();
    if (!tag || seen.has(tag.toLowerCase())) continue;
    seen.add(tag.toLowerCase());
    out.push(tag);
  }
  return out;
}

/** Default meeting title: the file name without its extension. */
export function titleFromFile(fileName: string): string {
  const base = fileName.split(/[\\/]/).pop() ?? fileName;
  const dot = base.lastIndexOf(".");
  return (dot > 0 ? base.slice(0, dot) : base).trim();
}

/** Local date as YYYY-MM-DD. */
export function today(now = new Date()): string {
  const m = String(now.getMonth() + 1).padStart(2, "0");
  const d = String(now.getDate()).padStart(2, "0");
  return `${now.getFullYear()}-${m}-${d}`;
}

export type SpeakerMode = "auto" | "exact" | "range";

/** Form fields → the hint the backend checks (1–50 speakers). */
export function speakerHint(mode: SpeakerMode, count: number | null, min: number | null, max: number | null): SpeakerHint {
  if (mode === "exact" && count) return { mode: "exact", count };
  if (mode === "range" && (min || max)) return { mode: "range", min: min || null, max: max || null };
  return { mode: "auto" };
}

/** Why the speaker fields cannot be sent, or null. */
export function speakerProblem(mode: SpeakerMode, count: number | null, min: number | null, max: number | null): string | null {
  const ok = (n: number | null) => n == null || (Number.isInteger(n) && n >= 1 && n <= 50);
  if (mode === "exact" && (!count || !ok(count))) return "講者人數請填 1 到 50";
  if (mode === "range") {
    if (!ok(min) || !ok(max)) return "講者人數請填 1 到 50";
    if (min && max && min > max) return "最少人數不能大於最多人數";
  }
  return null;
}

const fileNameCollator = new Intl.Collator("zh-TW", { numeric: true, sensitivity: "base" });

export function compareAudioFileNames(a: string, b: string): number {
  return fileNameCollator.compare(a, b);
}
