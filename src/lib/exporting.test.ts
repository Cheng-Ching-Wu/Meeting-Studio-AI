import { describe, expect, it } from "vitest";
import { applicableOptions, DEFAULT_EXPORT, exportProblem } from "./exporting";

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
});
