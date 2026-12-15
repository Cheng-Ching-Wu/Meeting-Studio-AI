import { describe, expect, it } from "vitest";
import { dragRange } from "./selection";

const sel = { startMs: 10_000, endMs: 20_000 };
const total = 60_000;

describe("dragRange", () => {
  it("makes a new selection either way", () => {
    expect(dragRange("new", null, 5_000, 8_000, total)).toEqual({ startMs: 5_000, endMs: 8_000 });
    expect(dragRange("new", sel, 8_000, 5_000, total)).toEqual({ startMs: 5_000, endMs: 8_000 });
    expect(dragRange("new", null, 50_000, 90_000, total)).toEqual({ startMs: 50_000, endMs: 60_000 });
  });

  it("moves one edge and keeps the other", () => {
    expect(dragRange("start", sel, 10_000, 12_000, total)).toEqual({ startMs: 12_000, endMs: 20_000 });
    expect(dragRange("end", sel, 20_000, 25_000, total)).toEqual({ startMs: 10_000, endMs: 25_000 });
  });

  it("flips when an edge crosses the other", () => {
    expect(dragRange("start", sel, 10_000, 26_000, total)).toEqual({ startMs: 20_000, endMs: 26_000 });
    expect(dragRange("end", sel, 20_000, 4_000, total)).toEqual({ startMs: 4_000, endMs: 10_000 });
  });

  it("keeps edges on the timeline", () => {
    expect(dragRange("start", sel, 10_000, -3_000, total)).toEqual({ startMs: 0, endMs: 20_000 });
    expect(dragRange("end", sel, 20_000, 99_000, total)).toEqual({ startMs: 10_000, endMs: 60_000 });
  });

  it("moves the whole selection, keeping its length within the timeline", () => {
    expect(dragRange("move", sel, 15_000, 18_000, total)).toEqual({ startMs: 13_000, endMs: 23_000 });
    expect(dragRange("move", sel, 15_000, 0, total)).toEqual({ startMs: 0, endMs: 10_000 });
    expect(dragRange("move", sel, 15_000, 80_000, total)).toEqual({ startMs: 50_000, endMs: 60_000 });
  });

  it("starts fresh when there is nothing to adjust", () => {
    expect(dragRange("move", null, 15_000, 18_000, total)).toEqual({ startMs: 15_000, endMs: 18_000 });
  });
});
