import { describe, expect, it } from "vitest";
import type { ExportTemplate } from "@/types/backend";
import { applicableOptions, DEFAULT_EXPORT, exportProblem, isAdjusted, previewViews, templateDefaults, templateInput } from "./exporting";

const brief: ExportTemplate = {
  id: "brief", isBuiltin: true, isDefault: false, name: "摘要速覽", description: "",
  blocks: [{ kind: "summary", title: "摘要", text: "" }],
  look: "plain", infoStyle: "list", decisionStyle: "list", lineStyle: "segments",
  speakers: false, timestamps: true, citations: false, fontPt: 11, pageNumbers: false,
};

describe("exporting", () => {
  it("needs some content, and a sane subtitle width", () => {
    expect(exportProblem(DEFAULT_EXPORT)).toBeNull();
    expect(exportProblem({ ...DEFAULT_EXPORT, includeInfo: false, includeSummary: false, includeTranscript: false })).toBeTruthy();
    expect(exportProblem({ ...DEFAULT_EXPORT, format: "srt", includeInfo: false, includeSummary: false, includeTranscript: false })).toBeNull();
    expect(exportProblem({ ...DEFAULT_EXPORT, format: "srt", srtLineChars: 7 })).toBeTruthy();
    expect(exportProblem({ ...DEFAULT_EXPORT, format: "srt", srtLineChars: 12.5 })).toBeTruthy();
  });

  it("shows only the options a format uses", () => {
    expect(applicableOptions("srt")).toEqual({ content: false, timestamps: false, citations: false, srtLineChars: true });
    expect(applicableOptions("docx").srtLineChars).toBe(false);
  });

  it("counts only the content the template has", () => {
    const o = { ...DEFAULT_EXPORT, ...templateDefaults(brief), template: templateInput(brief) };
    expect(o.template).not.toHaveProperty("id");
    expect(exportProblem(o)).toBeNull();
    expect(exportProblem({ ...o, includeSummary: false })).toBeTruthy();
    expect(exportProblem({ ...o, includeSummary: false, format: "json" })).toBeNull();
    expect(isAdjusted(o, brief)).toBe(false);
    expect(isAdjusted({ ...o, speakers: true }, brief)).toBe(true);
    expect(isAdjusted({ ...o, includeTranscript: false }, brief), "the template has no transcript").toBe(false);
  });

  it("knows which previews a format has", () => {
    expect(previewViews("docx")).toEqual({ layout: true, raw: false });
    expect(previewViews("md")).toEqual({ layout: true, raw: true });
    expect(previewViews("txt")).toEqual({ layout: false, raw: true });
  });
});
