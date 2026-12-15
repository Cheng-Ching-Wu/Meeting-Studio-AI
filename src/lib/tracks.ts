// A meeting kept as tracks: one file per part, laid end to end on the
// meeting's timeline (docs/MULTI_FILE_IMPORT_PLAN.md §5). The transcript,
// waveform peaks and summary citations all use that timeline; these helpers
// map it to a track and the time inside it, and back. No DOM here.

import type { AudioTrack, Peaks } from "@/types/backend";

/** A track placed on the meeting's timeline. */
export interface PlacedTrack {
  /** Position in play order, from 0. */
  index: number;
  /** From 1, as stored. */
  partIndex: number;
  path: string;
  fileName: string;
  startMs: number;
  endMs: number;
  /** CSS colour, e.g. var(--speaker-2). */
  color: string;
}

/** Track colours follow the speaker palette, as in the design. */
const TRACK_COLORS = 8;

export function trackColor(index: number): string {
  return `var(--speaker-${(index % TRACK_COLORS) + 1})`;
}

/**
 * Tracks in play order with their place on the timeline. Recognition
 * records each part's real start; before it has run, starts are estimated
 * by adding up the lengths (the container's claim, which may be off).
 */
export function placeTracks(tracks: readonly AudioTrack[] | null | undefined): PlacedTrack[] {
  const sorted = [...(tracks ?? [])].sort((a, b) => a.partIndex - b.partIndex);
  const known = sorted.length > 0 && sorted.every((t) => t.offsetMs != null);
  let at = 0;
  return sorted.map((t, index) => {
    const startMs = known ? t.offsetMs! : at;
    const endMs = startMs + Math.max(0, t.durationMs ?? 0);
    at = endMs;
    return { index, partIndex: t.partIndex, path: t.path, fileName: t.fileName, startMs, endMs, color: trackColor(index) };
  });
}

export function totalMs(tracks: readonly PlacedTrack[]): number {
  return tracks.length ? tracks[tracks.length - 1]!.endMs : 0;
}

/**
 * Index of the track that plays at `ms`: the last one starting at or before
 * it, so a time exactly on a boundary belongs to the next track. Before the
 * first track it is 0, past the end the last; -1 only without tracks.
 */
export function trackAt(tracks: readonly PlacedTrack[], ms: number): number {
  let lo = 0;
  let hi = tracks.length - 1;
  let found = tracks.length ? 0 : -1;
  while (lo <= hi) {
    const mid = (lo + hi) >> 1;
    if (tracks[mid]!.startMs <= ms) {
      found = mid;
      lo = mid + 1;
    } else hi = mid - 1;
  }
  return found;
}

/** The track at `ms` and the time inside it, kept within that track. */
export function locate(tracks: readonly PlacedTrack[], ms: number): { index: number; localMs: number } | null {
  const index = trackAt(tracks, ms);
  if (index < 0) return null;
  const t = tracks[index]!;
  return { index, localMs: clamp(ms - t.startMs, 0, t.endMs - t.startMs) };
}

/** Meeting time for a time inside a track. */
export function toGlobal(tracks: readonly PlacedTrack[], index: number, localMs: number): number {
  const t = tracks[index];
  if (!t) return 0;
  return t.startMs + clamp(localMs, 0, t.endMs - t.startMs);
}

/**
 * The track a transcript segment belongs to ("軌 N" beside it). Recognition
 * pads speech a little, so a segment starting up to `slackMs` before a track
 * counts as that track's, as the merged-import dividers do.
 */
export function segmentTrack(tracks: readonly PlacedTrack[], startMs: number, slackMs = 250): PlacedTrack | null {
  return tracks[trackAt(tracks, startMs + slackMs)] ?? null;
}

/** A stretch of the timeline cut at track boundaries, in each track's own time. */
export function splitRange(
  tracks: readonly PlacedTrack[],
  startMs: number,
  endMs: number,
): { index: number; fromMs: number; toMs: number }[] {
  const out: { index: number; fromMs: number; toMs: number }[] = [];
  if (endMs <= startMs) return out;
  for (const t of tracks) {
    const from = Math.max(startMs, t.startMs);
    const to = Math.min(endMs, t.endMs);
    if (to > from) out.push({ index: t.index, fromMs: from - t.startMs, toMs: to - t.startMs });
  }
  return out;
}

/** The waveform buckets of one track, cut from the meeting's peaks. */
export function slicePeaks(peaks: Peaks | null | undefined, track: PlacedTrack): number[] {
  if (!peaks || !peaks.data.length || peaks.perSecond <= 0) return [];
  const from = Math.max(0, Math.floor((track.startMs / 1000) * peaks.perSecond));
  const to = Math.min(peaks.data.length, Math.ceil((track.endMs / 1000) * peaks.perSecond));
  return to > from ? peaks.data.slice(from, to) : [];
}

/** "音軌 2": a track's name in the player and the transcript ("軌 2" there). */
export function trackLabel(track: PlacedTrack): string {
  return `音軌 ${track.partIndex}`;
}

function clamp(v: number, lo: number, hi: number): number {
  return Math.min(hi, Math.max(lo, v));
}
