// Export dialog helpers (F-11).

import type { ExportFormat, ExportOptions } from "@/types/backend";

export const EXPORT_FORMATS: { value: ExportFormat; label: string; hint: string; filter: string }[] = [
  { value: "docx", label: "Word", hint: "可直接編輯、列印或寄出", filter: "Word 文件" },
  { value: "md", label: "Markdown", hint: "貼到筆記軟體或 Git", filter: "Markdown" },
  { value: "txt", label: "純文字", hint: "任何程式都能開", filter: "純文字" },
  { value: "srt", label: "SRT 字幕", hint: "只含逐字稿，搭配影片使用", filter: "SRT 字幕" },
  { value: "json", label: "JSON", hint: "給其他程式讀取", filter: "JSON" },
];

export const DEFAULT_EXPORT: ExportOptions = {
  format: "docx",
  includeInfo: true,
  includeSummary: true,
  includeTranscript: true,
  timestamps: true,
  speakers: true,
  citations: false,
  srtLineChars: 20,
};

/** Which option controls mean something for a format. */
export function applicableOptions(format: ExportFormat) {
  const srt = format === "srt";
  return {
    content: !srt,
    timestamps: !srt,
    citations: !srt,
    srtLineChars: srt,
  };
}

/** Why the export cannot start yet, if it cannot. */
export function exportProblem(o: ExportOptions): string | null {
  if (o.format === "srt") {
    return Number.isInteger(o.srtLineChars) && o.srtLineChars >= 8 && o.srtLineChars <= 60 ? null : "字幕每行字數請設定在 8 到 60 之間";
  }
  return o.includeInfo || o.includeSummary || o.includeTranscript ? null : "請至少選一項要匯出的內容";
}
