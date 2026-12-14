import { describe, expect, it } from "vitest";
import {
  displayText,
  editValue,
  History,
  meetingLanguage,
  neighbourSegment,
  segmentAt,
  segmentHint,
  speakerColor,
  speakerName,
  speakerSpans,
} from "./transcript";
import type { Segment } from "@/types/backend";

function seg(startMs: number, endMs: number, speakerId: string | null = "a", extra: Partial<Segment> = {}): Segment {
  return {
    id: `s${startMs}`,
    seq: startMs,
    speakerId,
    startMs,
    endMs,
    rawText: "开始",
    normalizedText: "開始",
    editedText: null,
    avgLogprob: -0.2,
    noSpeechProb: 0.01,
    isOverlap: false,
    flags: null,
    isEdited: false,
    ...extra,
  };
}

describe("transcript", () => {
  const list = [seg(0, 1000), seg(1000, 2000, "b"), seg(3000, 4000)];

  it("shows the edit first, then the normalised text, then the raw output", () => {
    expect(displayText(seg(0, 1))).toBe("開始");
    expect(displayText(seg(0, 1, "a", { editedText: "開會" }))).toBe("開會");
    expect(displayText(seg(0, 1, "a", { normalizedText: null }))).toBe("开始");
  });

  it("finds the segment playing, and none in a gap", () => {
    expect(segmentAt(list, 0)).toBe(0);
    expect(segmentAt(list, 1000)).toBe(1);
    expect(segmentAt(list, 2500)).toBe(-1);
    expect(segmentAt(list, 3999)).toBe(2);
    expect(segmentAt(list, 4000)).toBe(-1);
    expect(segmentAt([], 10)).toBe(-1);
  });

  it("jumps between segments like a media player", () => {
    expect(neighbourSegment(list, 500, 1)).toBe(1);
    expect(neighbourSegment(list, 3500, 1)).toBe(-1);
    expect(neighbourSegment(list, 3500, -1)).toBe(1); // within 1 s of its start: previous
    expect(neighbourSegment(list, 3000 + 1500, -1)).toBe(2); // later on: its own start
  });

  it("joins one speaker's consecutive segments into one span", () => {
    const spans = speakerSpans([seg(0, 1000), seg(1500, 2000), seg(2000, 2500, "b"), seg(9000, 9500, "b"), seg(9500, 9600, null)]);
    expect(spans).toEqual([
      { startMs: 0, endMs: 2000, speakerId: "a" },
      { startMs: 2000, endMs: 2500, speakerId: "b" },
      { startMs: 9000, endMs: 9500, speakerId: "b" },
    ]);
  });

  it("cycles speaker colours and names unnamed speakers by label", () => {
    expect(speakerColor(0)).toBe("var(--speaker-1)");
    expect(speakerColor(9)).toBe("var(--speaker-2)");
    expect(speakerColor(null)).toBe("var(--muted-foreground)");
    expect(speakerName({ id: "x", label: "B", displayName: null, colorIndex: 1 })).toBe("講者 B");
    expect(speakerName({ id: "x", label: "B", displayName: " 王經理 ", colorIndex: 1 })).toBe("王經理");
  });

  it("stores no edit when the text is back to what was recognised", () => {
    expect(editValue(seg(0, 1), " 開始 ")).toBeNull();
    expect(editValue(seg(0, 1), "開會")).toBe("開會");
  });

  it("undoes and redoes, and a new change clears redo", () => {
    const h = new History(2);
    h.push({ kind: "text", segmentId: "a", before: null, after: "x" });
    h.push({ kind: "text", segmentId: "a", before: "x", after: "x" }); // no-op
    h.push({ kind: "text", segmentId: "b", before: null, after: "y" });
    h.push({ kind: "text", segmentId: "c", before: null, after: "z" }); // drops the oldest
    expect(h.undo()?.segmentId).toBe("c");
    expect(h.canRedo).toBe(true);
    expect(h.redo()?.segmentId).toBe("c");
    expect(h.undo()?.segmentId).toBe("c");
    h.push({ kind: "text", segmentId: "d", before: null, after: "w" });
    expect(h.canRedo).toBe(false);
    expect(h.undo()?.segmentId).toBe("d");
    expect(h.undo()?.segmentId).toBe("b");
    expect(h.undo()).toBeNull();
  });

  it("puts a change back when its save failed", () => {
    const h = new History();
    h.push({ kind: "text", segmentId: "a", before: null, after: "x" });
    const c = h.undo()!;
    h.restore(c, true);
    expect(h.canUndo).toBe(true);
    expect(h.canRedo).toBe(false);
  });

  it("flags segments worth checking", () => {
    expect(segmentHint(seg(0, 1, null, { flags: { possibleMissed: true } }))?.label).toBe("可能漏辨識");
    expect(segmentHint(seg(0, 1, "a", { flags: { hallucination: "repetition" } }))?.label).toBe("疑似誤判");
    expect(segmentHint(seg(0, 1, "a", { avgLogprob: -1.4 }))?.tone).toBe("muted");
    expect(segmentHint(seg(0, 1))).toBeNull();
  });

  it("re-recognises in the meeting's language by default", () => {
    expect(meetingLanguage({ requested: "auto", detected: "en" })).toBe("en");
    expect(meetingLanguage({ requested: "zh-en", detected: null })).toBe("zh-en");
    expect(meetingLanguage({ requested: "ja" })).toBe("ja");
    expect(meetingLanguage({ requested: "auto", detected: "fr" })).toBe("zh");
    expect(meetingLanguage(undefined)).toBe("zh");
  });
});
