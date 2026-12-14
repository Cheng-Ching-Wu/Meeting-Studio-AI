import { describe, expect, it } from "vitest";
import { formatClockPrecise, parseClock } from "./format";
import { applyReplace, joinText, mergeSegments, newSegmentAfter, sortSegments, splitSegment, timeProblem } from "./segments";
import type { Segment } from "@/types/backend";

function seg(id: string, startMs: number, endMs: number, text = "", extra: Partial<Segment> = {}): Segment {
  return {
    id,
    seq: 0,
    speakerId: "a",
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
    ...extra,
  };
}

describe("segments", () => {
  it("joins Chinese without and English with a space", () => {
    expect(joinText("大家好", "開始吧")).toBe("大家好開始吧");
    expect(joinText("Hello.", " world")).toBe("Hello. world");
    expect(joinText("用 API", "來做")).toBe("用 API來做");
    expect(joinText("", "x")).toBe("x");
  });

  it("splits at the playhead when it is inside, else by the text", () => {
    const s = seg("s", 1000, 5000, "大家好開始吧", { flags: { aligned: "zh" } });
    const [a, b] = splitSegment(s, "大家好開始吧", 3, 2500, "n")!;
    expect([a.id, a.startMs, a.endMs, a.rawText]).toEqual(["s", 1000, 2500, "大家好"]);
    expect([b.id, b.startMs, b.endMs, b.rawText]).toEqual(["n", 2500, 5000, "開始吧"]);
    expect(b.flags).toEqual({ aligned: "zh", split: true });
    expect(splitSegment(s, "大家好開始吧", 3, 9000, "n")![0].endMs).toBe(3000);
    expect(splitSegment(s, "大家好開始吧", 0, null, "n")).toBeNull();
    // A typed edit is split too.
    expect(splitSegment(s, "改過 的文字", 2, null, "n")!.map((p) => p.rawText)).toEqual(["改過", "的文字"]);
  });

  it("merges two segments, keeping edits and dropping the placeholder flag", () => {
    const a = seg("a", 0, 1000, "大家好", { editedText: "大家早", isEdited: true, avgLogprob: -0.2 });
    const b = seg("b", 1000, 3000, "", { flags: { possibleMissed: true }, normalizedText: null });
    const m = mergeSegments(a, b);
    expect([m.id, m.startMs, m.endMs, m.editedText, m.flags]).toEqual(["a", 0, 3000, "大家早", null]);
    const plain = mergeSegments(seg("a", 0, 1, "Hi"), seg("b", 1, 2, "there"));
    expect([plain.normalizedText, plain.editedText, plain.isEdited]).toEqual(["Hi there", null, false]);
  });

  it("adds a segment in the gap or after the last one", () => {
    const a = seg("a", 0, 1000);
    expect([newSegmentAfter(a, seg("b", 4000, 5000), "n").endMs]).toEqual([4000]);
    expect(newSegmentAfter(a, seg("b", 1200, 5000), "n").endMs).toBe(3000);
    expect(newSegmentAfter(a, undefined, "n").flags).toEqual({ manual: true });
  });

  it("orders and numbers like the backend", () => {
    const list = sortSegments([seg("c", 5, 6), seg("b", 0, 2), seg("a", 0, 2)]);
    expect(list.map((s) => [s.id, s.seq])).toEqual([["a", 1], ["b", 2], ["c", 3]]);
    const after = applyReplace(list, [list[1]!], [seg("x", 1, 3)]);
    expect(after.map((s) => s.id)).toEqual(["a", "x", "c"]);
  });

  it("reads and checks times", () => {
    expect(parseClock("01:02.5")).toBe(62500);
    expect(parseClock("1:00:00")).toBe(3600000);
    expect(parseClock("75.2")).toBe(75200);
    expect(parseClock("1:75")).toBeNull();
    expect(parseClock("1.5:00")).toBeNull();
    expect(parseClock("abc")).toBeNull();
    expect(formatClockPrecise(62549)).toBe("01:02.5");
    expect(timeProblem(2000, 1000, null)).toMatch("晚於");
    expect(timeProblem(0, 1000, 500)).toBeNull();
    expect(timeProblem(null, 1, null)).toMatch("格式");
  });
});
