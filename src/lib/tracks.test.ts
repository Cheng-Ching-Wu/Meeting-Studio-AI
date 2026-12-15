import { describe, expect, it } from "vitest";
import { locate, placeTracks, segmentTrack, slicePeaks, splitRange, toGlobal, totalMs, trackAt, trackColor } from "./tracks";
import type { AudioTrack } from "@/types/backend";

const track = (partIndex: number, offsetMs: number | null, durationMs: number | null): AudioTrack => ({
  partIndex,
  path: `C:/m/audio/part-0${partIndex}.wav`,
  fileName: `REC_000${partIndex}.WAV`,
  offsetMs,
  durationMs,
});

// 0–48:12 | 48:12–1:36:07 | 1:36:07–1:58:38, as in the design.
const A = 2_892_000;
const B = 2_875_000;
const C = 1_351_000;
const placed = placeTracks([track(2, A, B), track(3, A + B, C), track(1, 0, A)]);

describe("placeTracks", () => {
  it("orders by part and uses recorded offsets", () => {
    expect(placed.map((t) => [t.index, t.partIndex, t.startMs, t.endMs])).toEqual([
      [0, 1, 0, A],
      [1, 2, A, A + B],
      [2, 3, A + B, A + B + C],
    ]);
    expect(totalMs(placed)).toBe(7_118_000);
    expect(placed[1]!.color).toBe(trackColor(1));
  });

  it("estimates starts from lengths before recognition", () => {
    const estimated = placeTracks([track(1, null, 1000), track(2, null, 2500), track(3, null, null)]);
    expect(estimated.map((t) => [t.startMs, t.endMs])).toEqual([
      [0, 1000],
      [1000, 3500],
      [3500, 3500],
    ]);
  });

  it("estimates all starts when only some are known", () => {
    expect(placeTracks([track(1, 0, 1000), track(2, null, 500)]).map((t) => t.startMs)).toEqual([0, 1000]);
  });

  it("handles no tracks", () => {
    expect(placeTracks(null)).toEqual([]);
    expect(totalMs([])).toBe(0);
    expect(trackAt([], 10)).toBe(-1);
    expect(locate([], 10)).toBeNull();
  });
});

describe("meeting time ↔ track time", () => {
  it("finds the track and the time inside it", () => {
    expect(locate(placed, 0)).toEqual({ index: 0, localMs: 0 });
    expect(locate(placed, 1_000)).toEqual({ index: 0, localMs: 1_000 });
    expect(locate(placed, A + 455_000)).toEqual({ index: 1, localMs: 455_000 });
  });

  it("gives a time exactly on a boundary to the next track", () => {
    expect(locate(placed, A)).toEqual({ index: 1, localMs: 0 });
    expect(locate(placed, A - 1)).toEqual({ index: 0, localMs: A - 1 });
    expect(locate(placed, A + B)).toEqual({ index: 2, localMs: 0 });
  });

  it("keeps the end of the last track, and clamps outside the timeline", () => {
    expect(locate(placed, A + B + C)).toEqual({ index: 2, localMs: C });
    expect(locate(placed, A + B + C + 60_000)).toEqual({ index: 2, localMs: C });
    expect(locate(placed, -5_000)).toEqual({ index: 0, localMs: 0 });
  });

  it("converts back to meeting time", () => {
    expect(toGlobal(placed, 1, 455_000)).toBe(A + 455_000);
    expect(toGlobal(placed, 2, C + 10_000)).toBe(A + B + C);
    expect(toGlobal(placed, 0, -1)).toBe(0);
    expect(toGlobal(placed, 9, 100)).toBe(0);
    for (const ms of [0, 1, A - 1, A, A + 1, A + B, 7_000_000, A + B + C]) {
      const at = locate(placed, ms)!;
      expect(toGlobal(placed, at.index, at.localMs)).toBe(ms);
    }
  });
});

describe("splitRange", () => {
  it("keeps a stretch inside one track whole", () => {
    expect(splitRange(placed, 10_000, 20_000)).toEqual([{ index: 0, fromMs: 10_000, toMs: 20_000 }]);
  });

  it("cuts a stretch across a boundary", () => {
    expect(splitRange(placed, A - 3_000, A + 2_000)).toEqual([
      { index: 0, fromMs: A - 3_000, toMs: A },
      { index: 1, fromMs: 0, toMs: 2_000 },
    ]);
  });

  it("ignores empty and reversed stretches", () => {
    expect(splitRange(placed, 5_000, 5_000)).toEqual([]);
    expect(splitRange(placed, 6_000, 5_000)).toEqual([]);
  });
});

describe("slicePeaks", () => {
  const peaks = { perSecond: 10, durationMs: 3_000, data: Array.from({ length: 30 }, (_, i) => i) };
  const short = placeTracks([track(1, 0, 1_000), track(2, 1_000, 2_000)]);

  it("cuts each track's buckets from the meeting's peaks", () => {
    expect(slicePeaks(peaks, short[0]!)).toEqual([0, 1, 2, 3, 4, 5, 6, 7, 8, 9]);
    expect(slicePeaks(peaks, short[1]!)).toHaveLength(20);
    expect(slicePeaks(peaks, short[1]!)[0]).toBe(10);
  });

  it("returns nothing without peaks", () => {
    expect(slicePeaks(null, short[0]!)).toEqual([]);
    expect(slicePeaks({ perSecond: 10, durationMs: 0, data: [] }, short[0]!)).toEqual([]);
  });
});

describe("segmentTrack", () => {
  it("labels each segment with the track it starts in", () => {
    expect(segmentTrack(placed, 1_000)?.partIndex).toBe(1);
    expect(segmentTrack(placed, A + 5_000)?.partIndex).toBe(2);
    expect(segmentTrack(placed, A + B + C)?.partIndex).toBe(3);
  });

  it("gives a segment padded just before a boundary to the next track", () => {
    expect(segmentTrack(placed, A - 100)?.partIndex).toBe(2);
    expect(segmentTrack(placed, A - 1_000)?.partIndex).toBe(1);
  });

  it("returns null without tracks", () => {
    expect(segmentTrack([], 0)).toBeNull();
  });
});
