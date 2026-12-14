// Search, replace and filters for the transcript workspace (F-08), as pure
// functions over what the reader sees (`displayText`). Matching is literal
// and ignores case.

import type { Segment } from "@/types/backend";
import { displayText } from "./transcript";

export interface Match {
  segmentId: string;
  /** Character offsets in the segment's display text. */
  start: number;
  end: number;
}

/** Every occurrence, in transcript order. */
export function findMatches(segments: Segment[], query: string): Match[] {
  if (!query) return [];
  const q = query.toLowerCase();
  const out: Match[] = [];
  for (const s of segments) {
    const text = displayText(s).toLowerCase();
    for (let i = text.indexOf(q); i !== -1; i = text.indexOf(q, i + q.length)) {
      out.push({ segmentId: s.id, start: i, end: i + q.length });
    }
  }
  return out;
}

export interface Part {
  text: string;
  /** Index into the matches list, or -1 for plain text. */
  match: number;
}

/** Matches grouped by segment, each with its index in the whole list. */
export function matchesBySegment(matches: Match[]): Map<string, (Match & { index: number })[]> {
  const out = new Map<string, (Match & { index: number })[]>();
  matches.forEach((m, index) => {
    const list = out.get(m.segmentId);
    if (list) list.push({ ...m, index });
    else out.set(m.segmentId, [{ ...m, index }]);
  });
  return out;
}

/** A segment's text cut into plain and matched parts, for highlighting. */
export function highlightParts(text: string, matches: (Match & { index: number })[] | undefined): Part[] {
  const parts: Part[] = [];
  let at = 0;
  for (const m of matches ?? []) {
    if (m.start < at) continue;
    if (m.start > at) parts.push({ text: text.slice(at, m.start), match: -1 });
    parts.push({ text: text.slice(m.start, m.end), match: m.index });
    at = m.end;
  }
  if (at < text.length || !parts.length) parts.push({ text: text.slice(at), match: -1 });
  return parts;
}

/** Replace one occurrence (at `start`) or, without `start`, all of them. */
export function replaceText(text: string, query: string, replacement: string, start?: number): string {
  if (!query) return text;
  if (start !== undefined) return text.slice(0, start) + replacement + text.slice(start + query.length);
  const q = query.toLowerCase();
  const lower = text.toLowerCase();
  let out = "";
  let at = 0;
  for (let i = lower.indexOf(q); i !== -1; i = lower.indexOf(q, at)) {
    out += text.slice(at, i) + replacement;
    at = i + q.length;
  }
  return out + text.slice(at);
}

export interface Filter {
  /** Speaker ids to show; empty shows everyone. "" stands for no speaker. */
  speakers: string[];
  fromMs: number | null;
  toMs: number | null;
  /** Only segments with a search match. */
  matchesOnly: boolean;
}

export const NO_FILTER: Filter = { speakers: [], fromMs: null, toMs: null, matchesOnly: false };

export function isFiltered(f: Filter): boolean {
  return f.speakers.length > 0 || f.fromMs !== null || f.toMs !== null || f.matchesOnly;
}

/** The segments to list: by speaker, overlapping the time range, with a match. */
export function filterSegments(segments: Segment[], f: Filter, matches: Match[]): Segment[] {
  if (!isFiltered(f)) return segments;
  const hit = f.matchesOnly ? new Set(matches.map((m) => m.segmentId)) : null;
  return segments.filter(
    (s) =>
      (f.speakers.length === 0 || f.speakers.includes(s.speakerId ?? "")) &&
      (f.fromMs === null || s.endMs > f.fromMs) &&
      (f.toMs === null || s.startMs < f.toMs) &&
      (!hit || hit.has(s.id)),
  );
}
