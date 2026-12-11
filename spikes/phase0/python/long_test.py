"""Phase 0: 2-hour ASR stress test (time, VRAM, RAM, stability)."""
import json, sys, threading, time
import torch  # noqa: F401  (CUDA DLLs for CTranslate2)
import psutil
from asr_test import ASR_REPOS, VramSampler, fetch, load_audio_16k_mono
from faster_whisper import WhisperModel

proc, peak_rss, stop = psutil.Process(), [0], threading.Event()
def ram():
    while not stop.is_set():
        peak_rss[0] = max(peak_rss[0], proc.memory_info().rss); time.sleep(0.2)
threading.Thread(target=ram, daemon=True).start()

t0 = time.perf_counter()
audio = load_audio_16k_mono(sys.argv[1]); dur = len(audio) / 16000
model = WhisperModel(fetch(ASR_REPOS["large-v3-turbo"]), device="cuda", compute_type="int8_float16")
with VramSampler() as vs:
    t = time.perf_counter(); n = 0; last = 0
    segs, info = model.transcribe(audio, multilingual=True, vad_filter=True, condition_on_previous_text=False)
    for s in segs:
        n += 1; last = s.end
        if n % 200 == 0:
            print(f"  {s.end/dur*100:5.1f}%  {s.end/60:6.1f} min  elapsed {time.perf_counter()-t:6.0f}s", flush=True)
    asr = time.perf_counter() - t
stop.set()
r = {"audio_hours": round(dur/3600, 2), "segments": n, "last_end_min": round(last/60, 1),
     "asr_seconds": round(asr, 1), "rtf": round(asr/dur, 3), "vram": vs.report(),
     "peak_rss_mb": peak_rss[0]//2**20, "total_seconds": round(time.perf_counter()-t0, 1)}
print(json.dumps(r, indent=1)); open("../out/long_2h.json", "w").write(json.dumps(r, indent=1))
