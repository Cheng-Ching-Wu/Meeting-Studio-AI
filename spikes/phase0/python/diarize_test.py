"""Phase 0: Community-1 diarization detail, speaker-count options, long audio.

Usage: uv run python diarize_test.py AUDIO [--num N | --min N --max N] [--cpu] [--turns]
"""

import argparse
import json
import os
import threading
import time

os.environ["PYANNOTE_METRICS_ENABLED"] = "false"
os.environ["HF_HUB_DISABLE_TELEMETRY"] = "1"

import psutil  # noqa: E402
import torch  # noqa: E402
from pyannote.audio import Pipeline  # noqa: E402

from asr_test import VramSampler, fetch, load_audio_16k_mono  # noqa: E402

ap = argparse.ArgumentParser()
ap.add_argument("audio")
ap.add_argument("--num", type=int)
ap.add_argument("--min", type=int)
ap.add_argument("--max", type=int)
ap.add_argument("--cpu", action="store_true")
ap.add_argument("--turns", action="store_true")
a = ap.parse_args()

proc, peak, stop = psutil.Process(), [0], threading.Event()


def watch():
    while not stop.is_set():
        peak[0] = max(peak[0], proc.memory_info().rss)
        time.sleep(0.2)


threading.Thread(target=watch, daemon=True).start()

audio = load_audio_16k_mono(a.audio)
dur = len(audio) / 16000
device = torch.device("cpu" if a.cpu else "cuda")
pipe = Pipeline.from_pretrained(fetch("pyannote/speaker-diarization-community-1"))
pipe.to(device)

kw = {k: v for k, v in {"num_speakers": a.num, "min_speakers": a.min, "max_speakers": a.max}.items() if v}
with VramSampler() as vs:
    t = time.perf_counter()
    out = pipe({"waveform": torch.from_numpy(audio)[None, :], "sample_rate": 16000}, **kw)
    secs = time.perf_counter() - t
stop.set()


def turns(ann):
    return [(round(s.start, 2), round(s.end, 2), spk) for s, _, spk in ann.itertracks(yield_label=True)]


reg, exc = turns(out.speaker_diarization), turns(out.exclusive_speaker_diarization)
overlap = out.speaker_diarization.get_overlap().duration()
talk = {}
for s, e, spk in exc:
    talk[spk] = talk.get(spk, 0) + (e - s)
r = {
    "audio_seconds": round(dur, 1), "device": str(device), "options": kw,
    "seconds": round(secs, 1), "rtf": round(secs / dur, 4),
    "speakers": sorted({x[2] for x in reg}), "turns": len(reg), "exclusive_turns": len(exc),
    "overlap_seconds": round(overlap, 1),
    "talk_share": {k: f"{v / sum(talk.values()) * 100:.1f}%" for k, v in sorted(talk.items())},
    "vram": vs.report(), "peak_rss_mb": peak[0] // 2**20,
}
if a.turns:
    r["exclusive"] = exc
print(json.dumps(r, ensure_ascii=False, indent=1))
