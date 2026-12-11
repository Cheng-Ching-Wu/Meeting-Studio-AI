"""Phase 0: ASR speed on CPU only (no NVIDIA GPU scenario).

Usage: uv run python cpu_asr_test.py AUDIO [model] [compute_type] [threads]
"""

import json
import os
import sys
import threading
import time

os.environ["CUDA_VISIBLE_DEVICES"] = ""  # make sure nothing silently uses the GPU

import psutil  # noqa: E402
from faster_whisper import WhisperModel  # noqa: E402

from asr_test import ASR_REPOS, fetch, load_audio_16k_mono  # noqa: E402

audio_path = sys.argv[1]
model_name = sys.argv[2] if len(sys.argv) > 2 else "large-v3-turbo"
compute = sys.argv[3] if len(sys.argv) > 3 else "int8"
threads = int(sys.argv[4]) if len(sys.argv) > 4 else psutil.cpu_count(logical=False)

proc, peak, stop = psutil.Process(), [0], threading.Event()


def watch():
    while not stop.is_set():
        peak[0] = max(peak[0], proc.memory_info().rss)
        time.sleep(0.2)


threading.Thread(target=watch, daemon=True).start()

audio = load_audio_16k_mono(audio_path)
dur = len(audio) / 16000
t = time.perf_counter()
model = WhisperModel(fetch(ASR_REPOS[model_name]), device="cpu", compute_type=compute, cpu_threads=threads)
load_s = time.perf_counter() - t

t = time.perf_counter()
segs, info = model.transcribe(audio, multilingual=True, vad_filter=True, condition_on_previous_text=False)
segs = list(segs)
asr_s = time.perf_counter() - t
stop.set()

r = {
    "model": model_name, "compute": compute, "threads": threads,
    "audio_seconds": round(dur, 1), "load_seconds": round(load_s, 1),
    "asr_seconds": round(asr_s, 1), "rtf": round(asr_s / dur, 3),
    "est_2h_minutes": round(asr_s / dur * 7200 / 60, 1),
    "peak_rss_mb": peak[0] // 2**20, "segments": len(segs),
    "sample": [s.text.strip() for s in segs[:6]],
}
print(json.dumps(r, ensure_ascii=False, indent=1))
