// Dragging a selected stretch of audio on the multi-track lanes: a new
// drag, either edge, or the whole stretch. No DOM here.

export interface Range {
  startMs: number;
  endMs: number;
}

/** What the press started on: empty lane, an edge, or inside the selection. */
export type DragMode = "new" | "start" | "end" | "move";

/**
 * The selection while dragging from `fromMs` to `toMs`, on a timeline of
 * `totalMs`. Edges can cross each other (the range flips); a moved
 * selection keeps its length and stays on the timeline.
 */
export function dragRange(mode: DragMode, original: Range | null, fromMs: number, toMs: number, totalMs: number): Range {
  const at = clamp(toMs, 0, totalMs);
  if (mode === "new" || !original) return ordered(clamp(fromMs, 0, totalMs), at);
  if (mode === "start") return ordered(at, original.endMs);
  if (mode === "end") return ordered(original.startMs, at);
  const length = original.endMs - original.startMs;
  const start = clamp(original.startMs + (toMs - fromMs), 0, Math.max(0, totalMs - length));
  return { startMs: start, endMs: start + length };
}

function ordered(a: number, b: number): Range {
  return a <= b ? { startMs: a, endMs: b } : { startMs: b, endMs: a };
}

function clamp(v: number, lo: number, hi: number): number {
  return Math.min(hi, Math.max(lo, v));
}
