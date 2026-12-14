"""`assemble`: turn recognition + diarization into transcript segments.

1. Speakers are assigned per word; a segment is split where the speaker
   changes (PHASE0 4.15 D).
2. Smoothing: fragments shorter than about a second or two characters are
   folded into the neighbouring piece (they come from overlapping speech);
   words no speaker turn covers go to the nearest speaker in time.
3. Likely hallucinations (known subtitle boilerplate, runaway repetition)
   are flagged, never deleted.
4. Text is normalised (OpenCC s2twp + dictionary); the raw model text is
   kept alongside.
5. Possible missed speech: stretches the sensitive VAD heard that no
   segment covers, louder than the noise floor, become empty placeholder
   segments flagged `possibleMissed` (F-05).

CPU only and quick, so it does not take the model lock.
"""

from __future__ import annotations

import bisect
from dataclasses import dataclass, field
from typing import Any

from . import audio as A
from .align import script_language
from .errors import invalid_params
from .paths import meeting_file, read_json, write_json
from .protocol import Context, require
from .textnorm import Dictionary, normalize

FRAGMENT_SECONDS = 1.0
FRAGMENT_CHARS = 2
OVERLAP_MIN_SECONDS = 0.5
MISSED_MIN_SECONDS = 3.0
MISSED_ABOVE_FLOOR_DB = 6.0
MAX_COMPRESSION_RATIO = 2.4
SINGLE_SPEAKER = "SPEAKER_00"

# Subtitle credits and video-platform boilerplate Whisper invents on noise
# (PHASE0 4.15 B). Strong phrases are enough on their own; weak ones could
# be real meeting talk ("訂閱制"), so two are needed.
STRONG_PHRASES = (
    "字幕由", "字幕提供", "字幕製作", "字幕制作", "字幕志願者", "字幕志愿者",
    "明鏡", "明镜", "點點欄目", "点点栏目", "請不吝", "请不吝", "amara.org",
)
WEAK_PHRASES = (
    "訂閱", "订阅", "點讚", "點贊", "点赞", "轉發", "转发", "打賞", "打赏",
    "感謝觀看", "感谢观看", "謝謝觀看", "谢谢观看", "thank you for watching", "subscribe",
)


def hallucination(text: str, compression_ratio: float | None) -> str | None:
    t = text.lower()
    if any(p in t for p in STRONG_PHRASES) or sum(p in t for p in WEAK_PHRASES) >= 2:
        return "boilerplate"
    if compression_ratio is not None and compression_ratio > MAX_COMPRESSION_RATIO:
        return "repetition"
    return None


def content_chars(text: str) -> int:
    return sum(1 for ch in text if ch.isalnum())


class Turns:
    """Exclusive speaker turns (non-overlapping), sorted by start."""

    def __init__(self, turns: list[list[Any]]):
        self.turns = sorted((float(s), float(e), str(spk)) for s, e, spk in turns if e > s)
        self.starts = [t[0] for t in self.turns]

    def __bool__(self) -> bool:
        return bool(self.turns)

    def speaker_at(self, t0: float, t1: float) -> str | None:
        """Speaker with the most overlap with [t0, t1]; the nearest one in
        time when nobody overlaps."""
        if not self.turns:
            return None
        i = bisect.bisect_right(self.starts, t1)
        best, best_ov = None, 0.0
        j = i - 1
        while j >= 0:
            s, e, spk = self.turns[j]
            if e <= t0:
                break
            ov = min(e, t1) - max(s, t0)
            if ov > best_ov:
                best, best_ov = spk, ov
            j -= 1
        if best is not None:
            return best
        # Nearest: the turn ending before t0 or the one starting after t1.
        candidates = []
        if i - 1 >= 0:
            candidates.append((t0 - self.turns[i - 1][1], self.turns[i - 1][2]))
        if i < len(self.turns):
            candidates.append((self.turns[i][0] - t1, self.turns[i][2]))
        return min(candidates)[1] if candidates else None


class Intervals:
    """Disjoint intervals (overlapping input is merged)."""

    def __init__(self, spans: list[list[float]]):
        self.spans = A.merge_regions([(float(s), float(e)) for s, e in spans if e > s], gap=0.0)
        self.starts = [s for s, _ in self.spans]
        self.ends = [e for _, e in self.spans]

    def overlap(self, t0: float, t1: float) -> float:
        total = 0.0
        j = bisect.bisect_right(self.starts, t1) - 1
        while j >= 0 and self.spans[j][1] > t0:
            s, e = self.spans[j]
            total += max(0.0, min(e, t1) - max(s, t0))
            j -= 1
        return total

    def uncovered(self, s: float, e: float) -> list[tuple[float, float]]:
        """Parts of [s, e] outside every interval."""
        out = []
        cursor = s
        k = bisect.bisect_right(self.ends, s)
        while k < len(self.spans) and self.spans[k][0] < e:
            cs, ce = self.spans[k]
            if cs > cursor:
                out.append((cursor, min(cs, e)))
            cursor = max(cursor, ce)
            k += 1
        if cursor < e:
            out.append((cursor, e))
        return out


@dataclass
class Piece:
    parent: int
    speaker: str | None
    words: list[dict[str, Any]] = field(default_factory=list)

    @property
    def start(self) -> float:
        return self.words[0]["start"]

    @property
    def end(self) -> float:
        return self.words[-1]["end"]

    @property
    def text(self) -> str:
        return "".join(w["word"] for w in self.words)


def clean_words(seg: dict[str, Any]) -> list[dict[str, Any]]:
    """Words inside their segment and in order; a segment without words
    becomes one word spanning it."""
    s0, s1 = float(seg["start"]), float(seg["end"])
    words = seg.get("words") or []
    if not words:
        return [{"start": s0, "end": max(s0, s1), "word": seg["text"]}]
    out = []
    last = s0
    for w in words:
        start = min(max(float(w.get("start", last)), last, s0), s1)
        end = min(max(float(w.get("end", start)), start), s1)
        out.append({"start": start, "end": end, "word": w["word"]})
        last = start
    return out


def split_by_speaker(segments: list[dict[str, Any]], turns: Turns) -> list[Piece]:
    pieces: list[Piece] = []
    for idx, seg in enumerate(segments):
        cur: Piece | None = None
        for w in clean_words(seg):
            spk = turns.speaker_at(w["start"], max(w["end"], w["start"] + 0.01)) if turns else SINGLE_SPEAKER
            if cur is None or spk != cur.speaker:
                cur = Piece(idx, spk)
                pieces.append(cur)
            cur.words.append(w)
    return pieces


def smooth(pieces: list[Piece]) -> tuple[list[Piece], int]:
    """Fold fragments into a neighbour from the same original segment, then
    join neighbours that now share a speaker. Returns (pieces, folded)."""
    folded = 0
    out: list[Piece] = []
    i = 0
    while i < len(pieces):
        j = i
        while j < len(pieces) and pieces[j].parent == pieces[i].parent:
            j += 1
        group = pieces[i:j]
        while len(group) > 1:
            k = next(
                (
                    n
                    for n, p in enumerate(group)
                    if p.end - p.start < FRAGMENT_SECONDS or content_chars(p.text) < FRAGMENT_CHARS
                ),
                None,
            )
            if k is None:
                break
            prev = group[k - 1] if k > 0 else None
            nxt = group[k + 1] if k + 1 < len(group) else None
            target = max((p for p in (prev, nxt) if p is not None), key=lambda p: p.end - p.start)
            if target is prev:
                prev.words.extend(group[k].words)
            else:
                nxt.words[:0] = group[k].words
            del group[k]
            folded += 1
            # Join neighbours that now have the same speaker.
            m = 0
            while m + 1 < len(group):
                if group[m].speaker == group[m + 1].speaker:
                    group[m].words.extend(group[m + 1].words)
                    del group[m + 1]
                else:
                    m += 1
        out.extend(group)
        i = j
    return out, folded


def missed_regions(
    sensitive: list[list[float]],
    covered: list[tuple[float, float]],
    level_db: Any,
    floor_db: float,
) -> list[tuple[float, float]]:
    """Speech the sensitive VAD heard that no kept segment covers, at least
    MISSED_MIN_SECONDS long and louder than the noise floor."""
    kept = Intervals([list(c) for c in covered])
    out = []
    for region in sensitive:
        gaps = A.merge_regions(kept.uncovered(float(region[0]), float(region[1])), gap=0.5)
        for s, e in gaps:
            if e - s >= MISSED_MIN_SECONDS and level_db(s, e) >= floor_db + MISSED_ABOVE_FLOOR_DB:
                out.append((s, e))
    return out


def assemble_segments(
    asr: dict[str, Any],
    diarization: dict[str, Any] | None,
    dictionary: Dictionary,
    level_db: Any,
) -> dict[str, Any]:
    segments = asr["segments"]
    turns = Turns(diarization["turns"]) if diarization else Turns([])
    overlaps = Intervals(diarization["overlaps"]) if diarization else Intervals([])
    meeting_lang = asr.get("language")
    convert_meeting = meeting_lang not in ("ja", "ko") and asr.get("mode") not in ("ja", "ko")

    pieces = split_by_speaker(segments, turns)
    split = len(pieces) - len(segments)
    pieces, folded = smooth(pieces)

    out: list[dict[str, Any]] = []
    covered: list[tuple[float, float]] = []
    flagged = 0
    overlap_count = 0
    for p in pieces:
        raw = p.text.strip()
        if not raw:
            continue
        parent = segments[p.parent]
        flags: dict[str, Any] = {}
        reason = hallucination(raw, parent.get("compressionRatio"))
        if reason:
            flags["hallucination"] = reason
            flagged += 1
        else:
            covered.append((p.start, p.end))
        dur = p.end - p.start
        ov = overlaps.overlap(p.start, p.end) if dur > 0 else 0.0
        is_overlap = ov >= OVERLAP_MIN_SECONDS or (dur > 0 and ov >= dur / 2)
        overlap_count += is_overlap
        if parent.get("aligned"):
            flags["aligned"] = parent["aligned"]
        convert = convert_meeting and script_language(raw) not in ("ja", "ko")
        out.append(
            {
                "start": round(p.start, 3),
                "end": round(p.end, 3),
                "speaker": p.speaker,
                "rawText": raw,
                "normalizedText": normalize(raw, dictionary, convert),
                "avgLogprob": parent.get("avgLogprob"),
                "noSpeechProb": parent.get("noSpeechProb"),
                "overlap": bool(is_overlap),
                "flags": flags,
            }
        )

    missed = missed_regions(asr.get("sensitive") or [], covered, level_db, float(asr.get("noiseFloorDb", -90.0)))
    for s, e in missed:
        out.append(
            {
                "start": round(s, 3),
                "end": round(e, 3),
                "speaker": turns.speaker_at(s, e) if turns else None,
                "rawText": "",
                "normalizedText": "",
                "avgLogprob": None,
                "noSpeechProb": None,
                "overlap": False,
                "flags": {"possibleMissed": True},
            }
        )
    out.sort(key=lambda s: (s["start"], s["end"]))

    speakers: list[str] = []
    for s in out:
        if s["speaker"] is not None and s["speaker"] not in speakers and not s["flags"].get("possibleMissed"):
            speakers.append(s["speaker"])
    for s in out:  # a placeholder's speaker must exist too
        if s["speaker"] is not None and s["speaker"] not in speakers:
            speakers.append(s["speaker"])

    speech = sum(float(e) - float(s) for s, e in asr.get("sensitive") or [])
    missed_s = sum(e - s for s, e in missed)
    return {
        "segments": out,
        "speakers": speakers,
        "stats": {
            "asrSegments": len(segments),
            "segments": sum(1 for s in out if not s["flags"].get("possibleMissed")),
            "splitBySpeaker": split,
            "foldedFragments": folded,
            "hallucinationFlagged": flagged,
            "overlapSegments": overlap_count,
            "missedRegions": len(missed),
            "missedSeconds": round(missed_s, 1),
            "speechSeconds": round(speech, 1),
            "speechCoverage": round(1 - missed_s / speech, 4) if speech else None,
            "speakers": len(speakers),
        },
    }


def assemble(ctx: Context, params: dict[str, Any]) -> dict[str, Any]:
    audio_path = meeting_file(require(params, "audio", str), "audio", must_exist=True)
    asr_path = meeting_file(require(params, "asr", str), "asr", must_exist=True)
    out_path = meeting_file(require(params, "out", str), "out", must_exist=False)
    diar_raw = params.get("diarization")
    if diar_raw is not None and not isinstance(diar_raw, str):
        raise invalid_params("diarization")
    diar_path = meeting_file(diar_raw, "diarization", must_exist=True) if diar_raw else None
    dictionary = Dictionary.from_params(params.get("dictionary"))

    ctx.emit("progress", {"stage": "assemble"})
    asr = read_json(asr_path)
    diarization = read_json(diar_path) if diar_path else None
    wav = A.Wav(audio_path)

    def level_db(s: float, e: float) -> float:
        levels = A.frame_levels(wav.read(s, e))
        return float(levels.mean()) if levels.size else -90.0

    result = assemble_segments(asr, diarization, dictionary, level_db)
    result["language"] = asr.get("language")
    write_json(out_path, result)
    return result["stats"]


def normalize_texts(_ctx: Context, params: dict[str, Any]) -> dict[str, Any]:
    """`normalize`: the same normalisation for arbitrary texts, e.g. to
    preview dictionary changes or re-apply it to a transcript. With
    `convert`, Japanese and Korean texts are still left unconverted, as in
    `assemble`."""
    texts = params.get("texts")
    if not isinstance(texts, list) or not all(isinstance(t, str) for t in texts) or len(texts) > 20_000:
        raise invalid_params("texts")
    convert = params.get("convert", True)
    if not isinstance(convert, bool):
        raise invalid_params("convert")
    dictionary = Dictionary.from_params(params.get("dictionary"))
    return {
        "texts": [normalize(t, dictionary, convert and script_language(t) not in ("ja", "ko")) for t in texts]
    }
