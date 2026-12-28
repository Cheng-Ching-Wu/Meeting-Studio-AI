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

/** Block kinds in the template editor. */
export const BLOCK_INFO: Record<ExportBlockKind, { label: string; title: string; hint: string }> = {
  info: { label: "會議資訊", title: "會議資訊", hint: "日期、長度、講者、標籤" },
  decisions: { label: "決議", title: "決議事項", hint: "摘要裡已確認的決議" },
  summary: { label: "摘要", title: "摘要", hint: "摘要的各個區塊；另外放了「決議」時不重複列出" },
  notes: { label: "備註", title: "備註", hint: "會議的備註" },
  transcript: { label: "逐字稿", title: "逐字稿", hint: "目前版本的逐字稿" },
  text: { label: "固定文字", title: "說明", hint: "每次匯出都相同的文字" },
};

/** The kinds that can still be added: each once, fixed text any number of times. */
export function addableBlocks(blocks: { kind: ExportBlockKind }[]): ExportBlockKind[] {
  return (Object.keys(BLOCK_INFO) as ExportBlockKind[]).filter((k) => k === "text" || !blocks.some((b) => b.kind === k));
}

// What the export dialog opens with. It also reads and writes these keys itself.
export const OPTIONS_KEY = "export.options";
export const TEMPLATE_KEY = "export.template";

export const rememberedTemplate = () => localStorage.getItem(TEMPLATE_KEY) ?? "";

export function rememberTemplate(t: ExportTemplate) {
  let options: Partial<ExportOptions> = {};
  try {
    options = JSON.parse(localStorage.getItem(OPTIONS_KEY) ?? "{}");
  } catch {
    // Unreadable: the dialog fills in its defaults.
  }
  localStorage.setItem(OPTIONS_KEY, JSON.stringify({ ...options, ...templateDefaults(t) }));
  localStorage.setItem(TEMPLATE_KEY, t.id);
}

export const forgetTemplate = () => localStorage.removeItem(TEMPLATE_KEY);
