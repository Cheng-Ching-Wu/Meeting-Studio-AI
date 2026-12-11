"""Phase 0: waveform peaks for a long file, computed off the UI thread."""
import json, sys, time, wave
import numpy as np
t = time.perf_counter()
with wave.open(sys.argv[1]) as w:
    sr, n = w.getframerate(), w.getnframes()
    x = np.frombuffer(w.readframes(n), dtype=np.int16)
spp = sr // 100                     # 100 peaks per second
x = x[: len(x) // spp * spp].reshape(-1, spp)
peaks = np.stack([x.min(1), x.max(1)], 1).astype(np.float32) / 32768
out = sys.argv[2]
with open(out, "w") as f:
    json.dump({"sample_rate": sr, "peaks_per_second": 100, "length": len(peaks),
               "data": np.round(peaks.reshape(-1), 3).tolist()}, f, separators=(",", ":"))
import os
print(f"{n/sr/3600:.2f} h -> {len(peaks)} peak pairs in {time.perf_counter()-t:.1f}s, json {os.path.getsize(out)/2**20:.1f} MB")
