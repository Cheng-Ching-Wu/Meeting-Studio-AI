// Comparing two transcript versions (F-08). Versions copied from one
// another keep segment times, so segments are paired by time; a new
// recognition run cuts segments differently and shows as removed/added.

import { displayText, speakerName } from "@/lib/transcript";
import type { Segment, Speaker, TranscriptVersion } from "@/types/backend";

export interface DiffRow {
  /** In the older version. */
  a: Segment | null;
  /** In the newer version. */
  b: Segment | null;
  kind: "same" | "changed" | "removed" | "added";
  textChanged: boolean;
  speakerChanged: boolean;
}

/** Pair segments of two versions whose start and end are within `tolMs`. */
export function compareVersions(
  a: readonly Segment[],
  b: readonly Segment[],
  speakersA: Map<string, Speaker>,
  speakersB: Map<string, Speaker>,
  tolMs = 300,
): DiffRow[] {
  const rows: DiffRow[] = [];
  let i = 0;
  let j = 0;
  const name = (s: Segment, m: Map<string, Speaker>) => (s.speakerId ? speakerName(m.get(s.speakerId)) : "");
  while (i < a.length || j < b.length) {
    const x = a[i];
    const y = b[j];
    if (x && y && Math.abs(x.startMs - y.startMs) <= tolMs && Math.abs(x.endMs - y.endMs) <= tolMs) {
      const textChanged = displayText(x).trim() !== displayText(y).trim();
      const speakerChanged = x.speakerId !== y.speakerId && name(x, speakersA) !== name(y, speakersB);
      rows.push({ a: x, b: y, kind: textChanged || speakerChanged ? "changed" : "same", textChanged, speakerChanged });
      i++;
      j++;
    } else if (x && (!y || x.startMs <= y.startMs)) {
      rows.push({ a: x, b: null, kind: "removed", textChanged: true, speakerChanged: false });
      i++;
    } else if (y) {
      rows.push({ a: null, b: y, kind: "added", textChanged: true, speakerChanged: false });
      j++;
    }
  }
  return rows;
}

export interface TextPiece {
  text: string;
  op: "same" | "del" | "ins";
}

/** Character diff for highlighting an edit. Long, very different texts fall back to delete + insert. */
export function diffText(a: string, b: string, maxCells = 250_000): TextPiece[] {
  const x = [...a];
  const y = [...b];
  if (x.length * y.length > maxCells) return pieces([...(a ? [{ text: a, op: "del" as const }] : []), ...(b ? [{ text: b, op: "ins" as const }] : [])]);
  // LCS table, then walk it back.
  const w = y.length + 1;
  const t = new Uint32Array((x.length + 1) * w);
  for (let i = x.length - 1; i >= 0; i--) {
    for (let j = y.length - 1; j >= 0; j--) {
      t[i * w + j] = x[i] === y[j] ? t[(i + 1) * w + j + 1]! + 1 : Math.max(t[(i + 1) * w + j]!, t[i * w + j + 1]!);
    }
  }
  const out: TextPiece[] = [];
  let i = 0;
  let j = 0;
  while (i < x.length && j < y.length) {
    if (x[i] === y[j]) {
      out.push({ text: x[i]!, op: "same" });
      i++;
      j++;
    } else if (t[(i + 1) * w + j]! >= t[i * w + j + 1]!) {
      out.push({ text: x[i]!, op: "del" });
      i++;
    } else {
      out.push({ text: y[j]!, op: "ins" });
      j++;
    }
  }
  while (i < x.length) out.push({ text: x[i++]!, op: "del" });
  while (j < y.length) out.push({ text: y[j++]!, op: "ins" });
  return pieces(out);
}

/** Join neighbours with the same op. */
function pieces(list: TextPiece[]): TextPiece[] {
  const out: TextPiece[] = [];
  for (const p of list) {
    const last = out[out.length - 1];
    if (last && last.op === p.op) last.text += p.text;
    else out.push({ ...p });
  }
  return out;
}

export const VERSION_SOURCE_LABEL: Record<TranscriptVersion["source"], string> = {
  asr: "語音辨識",
  reprocess: "重新辨識",
  rediarize: "重新講者分離",
  dictionary: "套用字典",
  manual: "手動修改",
};
