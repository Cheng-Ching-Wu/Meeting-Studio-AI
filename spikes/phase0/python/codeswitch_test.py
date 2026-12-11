"""Phase 0: compare ASR strategies on code-switched (zh/en) audio.

WhisperX batched mode detects language once per file and dropped whole
sentences of the other language. This compares faster-whisper strategies.
"""

import json
import sys
import time

# CTranslate2 needs cuBLAS/cuDNN DLLs; on Windows they come from the torch wheel
# and are only on the DLL search path after torch is imported.
import torch  # noqa: F401

from asr_test import ASR_REPOS, VramSampler, fetch, load_audio_16k_mono

audio = load_audio_16k_mono(sys.argv[1])
model_name = sys.argv[2] if len(sys.argv) > 2 else "large-v3-turbo"

from faster_whisper import BatchedInferencePipeline, WhisperModel  # noqa: E402

path = fetch(ASR_REPOS[model_name])
model = WhisperModel(path, device="cuda", compute_type="int8_float16")
batched = BatchedInferencePipeline(model)

strategies = {
    "seq_multilingual": lambda: model.transcribe(audio, multilingual=True, vad_filter=True,
                                                 condition_on_previous_text=False),
    "seq_zh": lambda: model.transcribe(audio, language="zh", vad_filter=True, condition_on_previous_text=False),
    "batched_multilingual_8": lambda: batched.transcribe(audio, multilingual=True, batch_size=8),
    "batched_zh_8": lambda: batched.transcribe(audio, language="zh", batch_size=8),
}
if len(sys.argv) > 3:
    strategies = {k: v for k, v in strategies.items() if k in sys.argv[3].split(",")}

out = {}
for name, fn in strategies.items():
    with VramSampler() as vs:
        t = time.perf_counter()
        segs, info = fn()
        segs = list(segs)
        dt = time.perf_counter() - t
    out[name] = {"seconds": round(dt, 2), "rtf": round(dt / (len(audio) / 16000), 3), "vram": vs.report(),
                 "segments": [[round(s.start, 2), round(s.end, 2), s.text.strip()] for s in segs]}

print(json.dumps(out, ensure_ascii=False, indent=1))
