"""Phase 0: end-to-end pipeline prototype on a real recording.

ASR (word timestamps) -> diarization -> word-level speaker assignment with
segment splitting -> OpenCC s2twp -> missed-speech detection.
Models are loaded per stage and released before the next one.

Usage:
  uv run python pipeline_test.py AUDIO [--model large-v3-turbo] [--language zh|auto]
                                 [--compute int8_float16] [--max-minutes N] [--out FILE]
"""

import argparse
import json
import os
import threading
import time

os.environ["PYANNOTE_METRICS_ENABLED"] = "false"
os.environ["HF_HUB_DISABLE_TELEMETRY"] = "1"

import numpy as np  # noqa: E402
import psutil  # noqa: E402
import torch  # noqa: E402  (also provides CUDA DLLs for CTranslate2)

from asr_test import ASR_REPOS, VramSampler, fetch, free_gpu, load_audio_16k_mono  # noqa: E402

SR = 16000


class RamPeak:
    def __init__(self):
        self.p, self.peak, self._stop = psutil.Process(), 0, threading.Event()
        threading.Thread(target=self._run, daemon=True).start()

    def _run(self):
        while not self._stop.is_set():
            self.peak = max(self.peak, self.p.memory_info().rss)
            time.sleep(0.2)


def stage_asr(audio, a):
    from faster_whisper import WhisperModel

    model = WhisperModel(fetch(ASR_REPOS[a.model]), device="cuda", compute_type=a.compute)
    kw = dict(vad_filter=True, word_timestamps=True, condition_on_previous_text=False)
    if a.language == "auto":
        kw["multilingual"] = True
    else:
        kw["language"] = a.language
    segs, info = model.transcribe(audio, **kw)
    out = []
    for s in segs:
        words = [{"start": w.start, "end": w.end, "word": w.word, "p": w.probability} for w in (s.words or [])]
        out.append({"start": s.start, "end": s.end, "text": s.text, "words": words,
                    "avg_logprob": s.avg_logprob, "no_speech_prob": s.no_speech_prob})
    del model
    free_gpu()
    return out, info.language


def stage_diarize(audio):
    from pyannote.audio import Pipeline

    pipe = Pipeline.from_pretrained(fetch("pyannote/speaker-diarization-community-1"))
    pipe.to(torch.device("cuda"))
    out = pipe({"waveform": torch.from_numpy(audio)[None, :], "sample_rate": SR})
    exc = [(s.start, s.end, spk) for s, _, spk in out.exclusive_speaker_diarization.itertracks(yield_label=True)]
    overlap = [(s.start, s.end) for s in out.speaker_diarization.get_overlap()]
    del pipe
    free_gpu()
    return exc, overlap


def speaker_at(t0, t1, turns):
    """Speaker with the largest overlap with [t0, t1]; None if nobody overlaps."""
    best, best_ov = None, 0.0
    for s, e, spk in turns:
        if e <= t0:
            continue
        if s >= t1:
            break
        ov = min(e, t1) - max(s, t0)
        if ov > best_ov:
            best, best_ov = spk, ov
    return best


def assign(asr, turns, overlaps):
    """Assign speakers per word and split segments where the speaker changes."""
    out = []
    for seg in asr:
        words = seg["words"] or [{"start": seg["start"], "end": seg["end"], "word": seg["text"], "p": None}]
        cur = None
        for w in words:
            spk = speaker_at(w["start"], w["end"], turns) or (cur["speaker"] if cur else None)
            if cur is None or spk != cur["speaker"]:
                if cur:
                    out.append(cur)
                cur = {"start": w["start"], "end": w["end"], "speaker": spk, "text": "", "probs": []}
            cur["end"] = w["end"]
            cur["text"] += w["word"]
            if w["p"] is not None:
                cur["probs"].append(w["p"])
        if cur:
            out.append(cur)
    for s in out:
        s["text"] = s["text"].strip()
        s["overlap"] = any(o0 < s["end"] and o1 > s["start"] for o0, o1 in overlaps)
        s["min_word_p"] = round(min(s["probs"]), 3) if s["probs"] else None
        del s["probs"]
    return [s for s in out if s["text"]]


def missed_speech(audio, segments, min_gap=3.0):
    """VAD speech that no transcript segment covers (possible missed recognition)."""
    from faster_whisper.vad import VadOptions, get_speech_timestamps

    speech = get_speech_timestamps(audio, VadOptions(min_silence_duration_ms=500))
    covered = np.zeros(len(audio) // 160 + 1, dtype=bool)  # 10 ms grid
    for s in segments:
        covered[int(s["start"] * 100): int(s["end"] * 100) + 1] = True
    gaps = []
    for sp in speech:
        a0, a1 = sp["start"] // 160, sp["end"] // 160
        miss = ~covered[a0:a1]
        if miss.sum() / 100 >= min_gap:
            gaps.append({"start": round(a0 / 100, 1), "end": round(a1 / 100, 1),
                         "uncovered_s": round(miss.sum() / 100, 1)})
    total_speech = sum(sp["end"] - sp["start"] for sp in speech) / SR
    return gaps, round(total_speech, 1)


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("audio")
    ap.add_argument("--model", default="large-v3-turbo")
    ap.add_argument("--compute", default="int8_float16")
    ap.add_argument("--language", default="zh")
    ap.add_argument("--max-minutes", type=float)
    ap.add_argument("--no-diarize", action="store_true")
    ap.add_argument("--out")
    a = ap.parse_args()

    import opencc

    ram = RamPeak()
    rep = {"args": vars(a), "stages": {}}
    t0 = time.perf_counter()
    audio = load_audio_16k_mono(a.audio)
    if a.max_minutes:
        audio = audio[: int(a.max_minutes * 60 * SR)]
    dur = len(audio) / SR
    rep["audio_minutes"] = round(dur / 60, 1)

    with VramSampler() as vs:
        t = time.perf_counter()
        asr, lang = stage_asr(audio, a)
        rep["stages"]["asr"] = {"seconds": round(time.perf_counter() - t, 1), "language": lang,
                                "segments": len(asr), "vram_peak_mb": vs.report()["peak_mb"]}

    turns, overlaps = [], []
    if not a.no_diarize:
        with VramSampler() as vs:
            t = time.perf_counter()
            turns, overlaps = stage_diarize(audio)
            talk = {}
            for s, e, spk in turns:
                talk[spk] = talk.get(spk, 0) + e - s
            rep["stages"]["diarize"] = {
                "seconds": round(time.perf_counter() - t, 1), "speakers": len(talk),
                "talk_share": {k: f"{v / sum(talk.values()) * 100:.1f}%" for k, v in sorted(talk.items())},
                "overlap_seconds": round(sum(e - s for s, e in overlaps), 1),
                "vram_peak_mb": vs.report()["peak_mb"]}

    t = time.perf_counter()
    segs = assign(asr, turns, overlaps)
    conv = opencc.OpenCC("s2twp")
    for s in segs:
        s["raw_text"] = s["text"]
        s["text"] = conv.convert(s["text"])
    gaps, speech_s = missed_speech(audio, segs)
    covered_speech = speech_s - sum(g["uncovered_s"] for g in gaps)
    rep["stages"]["post"] = {"seconds": round(time.perf_counter() - t, 1), "final_segments": len(segs),
                             "split_by_speaker": len(segs) - len(asr),
                             "vad_speech_minutes": round(speech_s / 60, 1),
                             "missed_regions": len(gaps),
                             "missed_minutes": round(sum(g["uncovered_s"] for g in gaps) / 60, 2),
                             "coverage": f"{covered_speech / speech_s * 100:.1f}%" if speech_s else None}
    ram._stop.set()
    rep["total_seconds"] = round(time.perf_counter() - t0, 1)
    rep["rtf"] = round(rep["total_seconds"] / dur, 3)
    rep["peak_rss_mb"] = ram.peak // 2**20
    rep["missed"] = gaps
    rep["segments"] = [{"start": round(s["start"], 2), "end": round(s["end"], 2), "speaker": s["speaker"],
                        "text": s["text"], "raw_text": s["raw_text"], "overlap": s["overlap"],
                        "min_word_p": s["min_word_p"]} for s in segs]
    if a.out:
        with open(a.out, "w", encoding="utf-8") as f:
            json.dump(rep, f, ensure_ascii=False, indent=1)
    print(json.dumps({k: v for k, v in rep.items() if k not in ("segments", "missed")}, ensure_ascii=False, indent=1))


if __name__ == "__main__":
    main()
