// Transcript workspace logic that does not touch the DOM (F-08).

import type { AudioPart, MeetingLanguage, Segment, Speaker } from "@/types/backend";

/** What the reader sees: the user's edit, else the normalised text, else the raw output. */
export function displayText(s: Segment): string {
  return s.editedText ?? s.normalizedText ?? s.rawText;
}

const LANGUAGES: readonly string[] = ["auto", "zh", "en", "ja", "ko", "zh-en"];

/**
 * The language to re-recognise a segment in by default: the meeting's.
 * Mixed Chinese/English stays mixed; otherwise what auto mode detected.
 */
export function meetingLanguage(language: { requested?: string; detected?: string | null } | undefined): MeetingLanguage {
  const { requested, detected } = language ?? {};
  const pick = requested === "zh-en" ? requested : (detected ?? requested);
  return pick && LANGUAGES.includes(pick) ? (pick as MeetingLanguage) : "zh";
}

/** The text the edit started from, for "back to recognised". */
export function recognisedText(s: Segment): string {
  return s.normalizedText ?? s.rawText;
}

export const SPEAKER_COLORS = 8;

/** CSS colour of a speaker, cycling through the eight theme colours. */
export function speakerColor(colorIndex: number | null | undefined): string {
  if (colorIndex == null) return "var(--muted-foreground)";
  const i = ((colorIndex % SPEAKER_COLORS) + SPEAKER_COLORS) % SPEAKER_COLORS;
  return `var(--speaker-${i + 1})`;
}

export function speakerName(s: Speaker | null | undefined): string {
  if (!s) return "未知講者";
  return s.displayName?.trim() || `講者 ${s.label}`;
}

/**
 * Index of the segment playing at `ms`: the last one that started at or
 * before it, provided it has not ended (segments are sorted by start).
 * -1 in gaps between segments.
 */
export function segmentAt(segments: readonly Segment[], ms: number): number {
  let lo = 0;
  let hi = segments.length - 1;
  let found = -1;
  while (lo <= hi) {
    const mid = (lo + hi) >> 1;
    if (segments[mid]!.startMs <= ms) {
      found = mid;
      lo = mid + 1;
    } else hi = mid - 1;
  }
  return found >= 0 && ms < segments[found]!.endMs ? found : -1;
}

/** The segment to jump to from `ms` in a direction (Shift+←/→). */
export function neighbourSegment(segments: readonly Segment[], ms: number, dir: 1 | -1): number {
  if (!segments.length) return -1;
  if (dir > 0) {
    const i = segments.findIndex((s) => s.startMs > ms + 50);
    return i;
  }
  // Back: to the start of the current segment, or the previous one when
  // already near its start (like a media player's "previous").
  for (let i = segments.length - 1; i >= 0; i--) {
    if (segments[i]!.startMs < ms - 1000) return i;
  }
  return 0;
}

export interface SpeakerSpan {
  startMs: number;
  endMs: number;
  speakerId: string;
}

/**
 * Speaker turns for the colour strip under the waveform: consecutive
 * segments of one speaker become one span, so a long meeting draws a few
 * hundred spans rather than thousands. Gaps shorter than `joinMs` are
 * bridged.
 */
export function speakerSpans(segments: readonly Segment[], joinMs = 1500): SpeakerSpan[] {
  const out: SpeakerSpan[] = [];
  for (const s of segments) {
    if (!s.speakerId) continue;
    const last = out[out.length - 1];
    if (last && last.speakerId === s.speakerId && s.startMs - last.endMs <= joinMs) {
      last.endMs = Math.max(last.endMs, s.endMs);
    } else out.push({ startMs: s.startMs, endMs: s.endMs, speakerId: s.speakerId });
  }
  return out;
}

/**
 * One undoable change to a segment. For "text", `before` / `after` are
 * `editedText` values (null = recognised text); for "speaker", speaker ids
 * (null = no speaker).
 */
export type Change =
  | { kind: "text" | "speaker"; segmentId: string; before: string | null; after: string | null }
  /** Split, merge, delete, add, re-time: rows out (`before`) and in (`after`). */
  | { kind: "segments"; segmentId: string; before: Segment[]; after: Segment[] };

/** Undo / redo of segment changes (command pattern, front-end only). */
export class History {
  private done: Change[] = [];
  private undone: Change[] = [];

  constructor(private readonly limit = 200) {}

  push(c: Change) {
    if (c.kind !== "segments" && c.before === c.after) return;
    this.done.push(c);
    if (this.done.length > this.limit) this.done.shift();
    this.undone = [];
  }

  /** The change to revert, moved to the redo side. */
  undo(): Change | null {
    const c = this.done.pop() ?? null;
    if (c) this.undone.push(c);
    return c;
  }

  redo(): Change | null {
    const c = this.undone.pop() ?? null;
    if (c) this.done.push(c);
    return c;
  }

  /** Put a change back where it was after its save failed. */
  restore(c: Change, wasUndo: boolean) {
    if (wasUndo) {
      this.undone.pop();
      this.done.push(c);
    } else {
      this.done.pop();
      this.undone.push(c);
    }
  }

  get canUndo() {
    return this.done.length > 0;
  }

  get canRedo() {
    return this.undone.length > 0;
  }

  clear() {
    this.done = [];
    this.undone = [];
  }
}

/** The `editedText` to store for what the user typed: null when it equals the recognised text. */
export function editValue(s: Segment, typed: string): string | null {
  const t = typed.trim();
  return t === recognisedText(s).trim() ? null : t;
}

/** A quality hint shown next to a segment, or null. Scores are hints, not accuracy. */
export function segmentHint(s: Segment): { label: string; tone: "warning" | "muted" } | null {
  if (s.flags?.possibleMissed) return { label: "可能漏辨識", tone: "warning" };
  if (s.flags?.hallucination) return { label: "疑似誤判", tone: "warning" };
  if (s.avgLogprob != null && s.avgLogprob < -1.0) return { label: "辨識信心低", tone: "muted" };
  return null;
}

/**
 * Parts of a merged import that have a known start, in play order. Empty
 * for a meeting made from one file: dividers mean nothing there.
 */
export function placedParts(parts: readonly AudioPart[] | null | undefined): AudioPart[] {
  const placed = (parts ?? []).filter((p) => p.offsetMs != null).sort((a, b) => a.partIndex - b.partIndex);
  return placed.length > 1 ? placed : [];
}

/** Where one part ends and the next begins, for lines on the waveform. */
export function partBoundaries(parts: readonly AudioPart[] | null | undefined): { ms: number; label: string }[] {
  return placedParts(parts)
    .slice(1)
    .map((p) => ({ ms: p.offsetMs!, label: `第 ${p.partIndex} 段` }));
}

/**
 * The part dividers to show above each segment, by segment id. A part goes
 * above the first segment that starts in it; recognition pads speech a
 * little, so a segment starting up to `slackMs` before a part's start counts
 * as that part's. A part with no segment of its own (silence, or filtered
 * out) is shown above the next segment that has one, so no file is hidden;
 * parts after the last segment are not shown.
 */
export function partDividers(
  segments: readonly Segment[],
  parts: readonly AudioPart[] | null | undefined,
  slackMs = 250,
): Map<string, AudioPart[]> {
  const placed = placedParts(parts);
  const out = new Map<string, AudioPart[]>();
  let next = 0;
  for (const s of segments) {
    const here: AudioPart[] = [];
    while (next < placed.length && placed[next]!.offsetMs! - slackMs <= s.startMs) here.push(placed[next++]!);
    if (here.length) out.set(s.id, here);
    if (next >= placed.length) break;
  }
  return out;
}
