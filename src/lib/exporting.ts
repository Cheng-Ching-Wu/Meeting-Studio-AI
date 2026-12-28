// Export dialog helpers (F-11).

import type { ExportBlockKind, ExportFormat, ExportOptions, ExportTemplate, ExportTemplateInput } from "@/types/backend";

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

/** Which previews a format has. */
export function previewViews(format: ExportFormat) {
  return { layout: format === "docx" || format === "md", raw: format !== "docx" };
}

export const usesTemplate = (format: ExportFormat) => format !== "srt" && format !== "json";

type ContentKey = "includeInfo" | "includeSummary" | "includeTranscript";
const CONTENT_BLOCKS: Record<ContentKey, ExportBlockKind[]> = {
  includeInfo: ["info", "notes"],
  includeSummary: ["summary", "decisions"],
  includeTranscript: ["transcript"],
};

/** Whether a template has anything the content option turns on or off. */
export function hasContent(t: ExportTemplateInput, key: ContentKey): boolean {
  return t.blocks.some((b) => CONTENT_BLOCKS[key].includes(b.kind));
}

/** The options a template starts with. */
export function templateDefaults(t: ExportTemplateInput) {
  return {
    includeInfo: true,
    includeSummary: true,
    includeTranscript: true,
    speakers: t.speakers,
    timestamps: t.timestamps,
    citations: t.citations,
  };
}

/** Whether this export differs from what its template starts with. */
export function isAdjusted(o: ExportOptions, t: ExportTemplateInput): boolean {
  return Object.entries(templateDefaults(t)).some(([k, v]) => {
    if (k in CONTENT_BLOCKS && !hasContent(t, k as ContentKey)) return false;
    return o[k as keyof ExportOptions] !== v;
  });
}

/** The template without its identity, as sent with an export. */
export function templateInput({ id: _id, isBuiltin: _builtin, isDefault: _default, ...input }: ExportTemplate): ExportTemplateInput {
  return input;
}

/** Why the export cannot start yet, if it cannot. */
export function exportProblem(o: ExportOptions): string | null {
  if (o.format === "srt") {
    return Number.isInteger(o.srtLineChars) && o.srtLineChars >= 8 && o.srtLineChars <= 60 ? null : "字幕每行字數請設定在 8 到 60 之間";
  }
  const t = usesTemplate(o.format) ? o.template : undefined;
  const keys = Object.keys(CONTENT_BLOCKS) as ContentKey[];
  const some = keys.some((k) => o[k] && (!t || hasContent(t, k))) || !!t?.blocks.some((b) => b.kind === "text");
  return some ? null : "請至少選一項要匯出的內容";
}
