// Structural segment edits (F-08), as pure functions: each one is "remove
// these rows, insert those", which is also what the backend takes, and its
// undo is the same with the sides swapped.

import type { Segment, SegmentFlags } from "@/types/backend";
import { displayText } from "./transcript";

/** Shortest part a split leaves on either side. */
export const MIN_PART_MS = 100;
/** Length of a segment added where there is no gap to fill. */
export const NEW_SEGMENT_MS = 2000;

/** The order the backend numbers segments in: start, end, then id. */
export function sortSegments(list: Segment[]): Segment[] {
  return [...list]
    .sort((a, b) => a.startMs - b.startMs || a.endMs - b.endMs || (a.id < b.id ? -1 : a.id > b.id ? 1 : 0))
    .map((s, i) => (s.seq === i + 1 ? s : { ...s, seq: i + 1 }));
}

export function applyReplace(list: Segment[], remove: Segment[], insert: Segment[]): Segment[] {
  const gone = new Set(remove.map((s) => s.id));
  return sortSegments([...list.filter((s) => !gone.has(s.id)), ...insert]);
}

const LATIN = /[A-Za-z0-9]/;
const LATIN_END = /[A-Za-z0-9.,!?;:)'"%]/;

/** Two texts as one: a space only between Latin words, none for Chinese. */
export function joinText(a: string, b: string): string {
  const x = a.trimEnd();
  const y = b.trimStart();
  if (!x || !y) return x + y;
  return LATIN_END.test(x.at(-1)!) && LATIN.test(y[0]!) ? `${x} ${y}` : x + y;
}

function withoutPlaceholder(flags: SegmentFlags | null, extra: SegmentFlags = {}): SegmentFlags | null {
  const { possibleMissed: _, ...rest } = flags ?? {};
  const out = { ...rest, ...extra };
  return Object.keys(out).length ? out : null;
}

/**
 * Split at `caret` in `text` (what is on screen, possibly being edited).
 * The cut goes at `atMs` (e.g. the playhead) when it falls inside the
 * segment, else in proportion to the text. Null when a side would be empty.
 */
export function splitSegment(s: Segment, text: string, caret: number, atMs: number | null, newId: string): [Segment, Segment] | null {
  const left = text.slice(0, caret).trim();
  const right = text.slice(caret).trim();
  if (!left || !right) return null;
  const lo = s.startMs + MIN_PART_MS;
  const hi = s.endMs - MIN_PART_MS;
  let cut: number;
  if (atMs !== null && atMs >= lo && atMs <= hi) cut = atMs;
  else cut = Math.round(s.startMs + ((s.endMs - s.startMs) * caret) / Math.max(1, text.length));
  cut = Math.min(Math.max(cut, Math.min(lo, s.endMs)), Math.max(hi, s.startMs));
  const part = (id: string, t: string, startMs: number, endMs: number): Segment => ({
    ...s,
    id,
    startMs,
    endMs,
    rawText: t,
    normalizedText: t,
    editedText: null,
    isEdited: false,
    flags: withoutPlaceholder(s.flags, { split: true }),
  });
  return [part(s.id, left, s.startMs, cut), part(newId, right, cut, s.endMs)];
}

/** `a` and the segment after it as one, keeping `a`'s id and speaker. */
export function mergeSegments(a: Segment, b: Segment): Segment {
  const edited = a.isEdited || b.isEdited ? joinText(displayText(a), displayText(b)) : null;
  const normalized = joinText(a.normalizedText ?? a.rawText, b.normalizedText ?? b.rawText);
  const shown = edited ?? normalized;
  const scores = [a.avgLogprob, b.avgLogprob].filter((x): x is number => x != null);
  return {
    ...a,
    startMs: Math.min(a.startMs, b.startMs),
    endMs: Math.max(a.endMs, b.endMs),
    rawText: joinText(a.rawText, b.rawText),
    normalizedText: normalized,
    editedText: edited,
    isEdited: edited !== null,
    avgLogprob: scores.length ? Math.min(...scores) : null,
    isOverlap: a.isOverlap || b.isOverlap,
    flags: shown ? withoutPlaceholder({ ...b.flags, ...a.flags }) : { ...b.flags, ...a.flags },
  };
}

/** An empty segment after `after`, filling the gap to `next` when there is one. */
export function newSegmentAfter(after: Segment, next: Segment | undefined, id: string): Segment {
  const start = after.endMs;
  const gap = next ? next.startMs - start : 0;
  return {
    id,
    seq: after.seq + 1,
    speakerId: after.speakerId,
    startMs: start,
    endMs: gap >= 500 ? next!.startMs : start + NEW_SEGMENT_MS,
    rawText: "",
    normalizedText: null,
    editedText: null,
    avgLogprob: null,
    noSpeechProb: null,
    isOverlap: false,
    flags: { manual: true },
    isEdited: false,
  };
}

/** Why a start / end pair cannot be saved, or null. */
export function timeProblem(startMs: number | null, endMs: number | null, durationMs: number | null): string | null {
  if (startMs === null || endMs === null) return "請用「分:秒」格式，例如 01:23.4";
  if (endMs <= startMs) return "結束時間必須晚於開始時間";
  if (durationMs !== null && startMs > durationMs) return "開始時間超過錄音長度";
  return null;
}
