import { describe, expect, it } from "vitest";
import { compareVersions, diffText } from "./versions";
import type { Segment, Speaker } from "@/types/backend";

function seg(id: string, startMs: number, endMs: number, text: string, speakerId: string | null = "a"): Segment {
  return {
    id,
    seq: startMs,
    speakerId,
    startMs,
    endMs,
    rawText: text,
    normalizedText: text,
    editedText: null,
    avgLogprob: null,
    noSpeechProb: null,
    isOverlap: false,
    flags: null,
    isEdited: false,
  };
}

const sp = (id: string, label: string, displayName: string | null = null): Speaker => ({ id, label, displayName, colorIndex: 0 });

describe("versions", () => {
  it("pairs segments by time and finds what changed", () => {
    const speakers = new Map([["a", sp("a", "A")], ["b", sp("b", "B")]]);
    const older = [seg("1", 0, 1000, "大家好"), seg("2", 1000, 2000, "開始吧"), seg("3", 5000, 6000, "散會")];
    const newer = [
      { ...seg("1b", 0, 1000, "大家好"), editedText: "大家早" },
      seg("2b", 1100, 2050, "開始吧", "b"),
      seg("4b", 3000, 4000, "新的一段"),
    ];
    const rows = compareVersions(older, newer, speakers, speakers);
    expect(rows.map((r) => r.kind)).toEqual(["changed", "changed", "added", "removed"]);
    expect([rows[0]!.textChanged, rows[0]!.speakerChanged]).toEqual([true, false]);
    expect([rows[1]!.textChanged, rows[1]!.speakerChanged]).toEqual([false, true]);
    expect(rows[3]!.a?.id).toBe("3");
  });

  it("does not call two speaker rows with the same name a change", () => {
    const a = new Map([["x", sp("x", "A", "王經理")]]);
    const b = new Map([["y", sp("y", "C", "王經理")]]);
    const rows = compareVersions([seg("1", 0, 1000, "好", "x")], [seg("2", 0, 1000, "好", "y")], a, b);
    expect(rows[0]!.kind).toBe("same");
  });

  it("highlights the characters that changed", () => {
    expect(diffText("今天開會", "今天開大會")).toEqual([
      { text: "今天開", op: "same" },
      { text: "大", op: "ins" },
      { text: "會", op: "same" },
    ]);
    expect(diffText("abc", "")).toEqual([{ text: "abc", op: "del" }]);
    expect(diffText("abcd", "wxyz", 4)).toEqual([
      { text: "abcd", op: "del" },
      { text: "wxyz", op: "ins" },
    ]);
  });
});
