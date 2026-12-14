import { describe, expect, it } from "vitest";
import { hasAudioExtension, parseTags, speakerHint, speakerProblem, titleFromFile, today } from "./meetings";

describe("meetings", () => {
  it("accepts the promised audio formats only", () => {
    expect(hasAudioExtension("C:\\錄音\\週會.M4A")).toBe(true);
    expect(hasAudioExtension("/tmp/a.opus")).toBe(true);
    expect(hasAudioExtension("C:\\docs\\notes.txt")).toBe(false);
    expect(hasAudioExtension("C:\\noext")).toBe(false);
  });

  it("splits tags on common separators and drops repeats", () => {
    expect(parseTags("週會, 產品、Q4；q4\n ")).toEqual(["週會", "產品", "Q4"]);
    expect(parseTags("")).toEqual([]);
  });

  it("titles a meeting after its file", () => {
    expect(titleFromFile("C:\\rec\\2026-12-14 週會.final.mp3")).toBe("2026-12-14 週會.final");
    expect(titleFromFile(".hidden")).toBe(".hidden");
  });

  it("formats the local date", () => {
    expect(today(new Date(2026, 0, 5))).toBe("2026-01-05");
  });

  it("turns the speaker fields into a hint and checks them", () => {
    expect(speakerHint("auto", 3, null, null)).toEqual({ mode: "auto" });
    expect(speakerHint("exact", 3, null, null)).toEqual({ mode: "exact", count: 3 });
    expect(speakerHint("range", null, 2, null)).toEqual({ mode: "range", min: 2, max: null });
    expect(speakerHint("range", null, null, null)).toEqual({ mode: "auto" });
    expect(speakerProblem("exact", null, null, null)).not.toBeNull();
    expect(speakerProblem("exact", 51, null, null)).not.toBeNull();
    expect(speakerProblem("range", null, 5, 2)).toBe("最少人數不能大於最多人數");
    expect(speakerProblem("range", null, 2, 5)).toBeNull();
    expect(speakerProblem("auto", null, null, null)).toBeNull();
  });
});
