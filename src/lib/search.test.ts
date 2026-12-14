import { describe, expect, it } from "vitest";
import { filterSegments, findMatches, highlightParts, matchesBySegment, NO_FILTER, replaceText } from "./search";
import type { Segment } from "@/types/backend";

function seg(id: string, startMs: number, endMs: number, text: string, extra: Partial<Segment> = {}): Segment {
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

const list = [
  seg("1", 0, 1000, "用 API 呼叫 api"),
  seg("2", 1000, 2000, "原文", { editedText: "改過的 Api", isEdited: true, speakerId: "b" }),
  seg("3", 2000, 3000, "沒有", { speakerId: null }),
];

describe("search", () => {
  it("finds every occurrence in the shown text, ignoring case", () => {
    const m = findMatches(list, "api");
    expect(m.map((x) => [x.segmentId, x.start])).toEqual([["1", 2], ["1", 9], ["2", 4]]);
    expect(findMatches(list, "")).toEqual([]);
    // Edited text is what is searched, not the recognised one.
    expect(findMatches(list, "原文")).toEqual([]);
  });

  it("cuts text into highlighted parts", () => {
    const m = matchesBySegment(findMatches(list, "api"));
    expect(m.get("2")?.[0]?.index).toBe(2);
    expect(highlightParts("用 API 呼叫 api", m.get("1"))).toEqual([
      { text: "用 ", match: -1 },
      { text: "API", match: 0 },
      { text: " 呼叫 ", match: -1 },
      { text: "api", match: 1 },
    ]);
    expect(highlightParts("沒有", m.get("3"))).toEqual([{ text: "沒有", match: -1 }]);
  });

  it("replaces one occurrence or all of them", () => {
    expect(replaceText("用 API 呼叫 api", "api", "介面")).toBe("用 介面 呼叫 介面");
    expect(replaceText("用 API 呼叫 api", "api", "介面", 9)).toBe("用 API 呼叫 介面");
    expect(replaceText("aaa", "aa", "b")).toBe("ba");
  });

  it("filters by speaker, time and matches", () => {
    const ids = (f: Partial<typeof NO_FILTER>) => filterSegments(list, { ...NO_FILTER, ...f }, findMatches(list, "api")).map((s) => s.id);
    expect(ids({})).toEqual(["1", "2", "3"]);
    expect(ids({ speakers: ["b", ""] })).toEqual(["2", "3"]);
    expect(ids({ fromMs: 1000 })).toEqual(["2", "3"]);
    expect(ids({ toMs: 1000 })).toEqual(["1"]);
    expect(ids({ matchesOnly: true })).toEqual(["1", "2"]);
  });
});
