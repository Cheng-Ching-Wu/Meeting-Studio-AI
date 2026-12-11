"""Phase 0: ASR (+ optional alignment / diarization) on real hardware.

Usage:
  uv run python asr_test.py AUDIO [--model large-v3-turbo] [--compute int8_float16]
                            [--batch 8] [--device cuda] [--language zh] [--align] [--diarize]

Diarization needs HF_TOKEN in the environment and accepted Community-1 terms.
Audio is decoded in-process (soundfile/PyAV), never through torchcodec.
"""

import argparse
import gc
import json
import os

# Privacy: pyannote.audio 4.x sends telemetry by default (see PHASE0_REPORT 4.4).
os.environ["PYANNOTE_METRICS_ENABLED"] = "false"
os.environ["HF_HUB_DISABLE_TELEMETRY"] = "1"
import threading
import time

import numpy as np


class VramSampler:
    """Device-wide VRAM peak via NVML (CTranslate2 memory is invisible to torch)."""

    def __init__(self, index=0, interval=0.05):
        self.peak = None
        self.baseline = None
        self._stop = threading.Event()
        try:
            import pynvml

            pynvml.nvmlInit()
            self._h = pynvml.nvmlDeviceGetHandleByIndex(index)
            self._nv = pynvml
            self.baseline = self._used()
            self.peak = self.baseline
        except Exception:  # noqa: BLE001
            self._h = None
        self.interval = interval

    def _used(self):
        return self._nv.nvmlDeviceGetMemoryInfo(self._h).used

    def __enter__(self):
        if self._h:
            self._t = threading.Thread(target=self._run, daemon=True)
            self._t.start()
        return self

    def _run(self):
        while not self._stop.is_set():
            self.peak = max(self.peak, self._used())
            time.sleep(self.interval)

    def __exit__(self, *a):
        self._stop.set()

    def report(self):
        if self._h is None:
            return None
        return {"baseline_mb": self.baseline // 2**20, "peak_mb": self.peak // 2**20,
                "delta_mb": (self.peak - self.baseline) // 2**20}


def load_audio_16k_mono(path: str) -> np.ndarray:
    import av

    out = []
    with av.open(path) as c:
        res = av.AudioResampler(format="flt", layout="mono", rate=16000)
        for frame in c.decode(audio=0):
            for f in res.resample(frame):
                out.append(f.to_ndarray().reshape(-1))
        for f in res.resample(None):
            out.append(f.to_ndarray().reshape(-1))
    return np.concatenate(out).astype(np.float32)


MODELS_DIR = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "models")
ASR_REPOS = {
    "large-v3": "Systran/faster-whisper-large-v3",
    "large-v3-turbo": "mobiuslabsgmbh/faster-whisper-large-v3-turbo",
    "small": "Systran/faster-whisper-small",
}
ALIGN_REPOS = {"zh": "jonatasgrosman/wav2vec2-large-xlsr-53-chinese-zh-cn"}


def fetch(repo: str) -> str:
    """Download into an app-managed folder. The HF cache needs symlinks, which
    fail on Windows without Developer Mode (WinError 1314)."""
    from huggingface_hub import snapshot_download

    dest = os.path.abspath(os.path.join(MODELS_DIR, repo.replace("/", "--")))
    return snapshot_download(repo, local_dir=dest)


def free_gpu():
    gc.collect()
    try:
        import torch

        torch.cuda.empty_cache()
    except Exception:  # noqa: BLE001
        pass


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("audio")
    ap.add_argument("--model", default="large-v3-turbo")
    ap.add_argument("--compute", default="int8_float16")
    ap.add_argument("--batch", type=int, default=8)
    ap.add_argument("--device", default="cuda")
    ap.add_argument("--language", default=None)
    ap.add_argument("--align", action="store_true")
    ap.add_argument("--diarize", action="store_true")
    ap.add_argument("--out", default=None)
    a = ap.parse_args()

    import whisperx

    report = {"args": vars(a), "stages": {}}
    t0 = time.perf_counter()
    audio = load_audio_16k_mono(a.audio)
    dur = len(audio) / 16000
    report["audio_seconds"] = round(dur, 1)
    report["stages"]["decode"] = {"seconds": round(time.perf_counter() - t0, 2)}

    # --- ASR -------------------------------------------------------------
    t = time.perf_counter()
    model_path = fetch(ASR_REPOS[a.model]) if a.model in ASR_REPOS else a.model
    report["stages"]["download"] = {"seconds": round(time.perf_counter() - t, 1)}
    with VramSampler() as vs:
        t = time.perf_counter()
        model = whisperx.load_model(model_path, a.device, compute_type=a.compute, language=a.language)
        load_s = time.perf_counter() - t
        t = time.perf_counter()
        result = model.transcribe(audio, batch_size=a.batch, language=a.language)
        asr_s = time.perf_counter() - t
    report["stages"]["asr"] = {"load_seconds": round(load_s, 1), "seconds": round(asr_s, 2),
                               "rtf": round(asr_s / dur, 3), "language": result.get("language"),
                               "segments": len(result["segments"]), "vram": vs.report()}
    del model
    free_gpu()

    # --- Alignment -------------------------------------------------------
    if a.align:
        try:
            with VramSampler() as vs:
                t = time.perf_counter()
                lang = result["language"]
                name = fetch(ALIGN_REPOS[lang]) if lang in ALIGN_REPOS else None
                am, meta = whisperx.load_align_model(language_code=lang, device=a.device, model_name=name)
                result = whisperx.align(result["segments"], am, meta, audio, a.device,
                                        return_char_alignments=False)
                report["stages"]["align"] = {"seconds": round(time.perf_counter() - t, 2), "vram": vs.report(),
                                             "has_words": any("words" in s for s in result["segments"])}
            del am
            free_gpu()
        except Exception as e:  # noqa: BLE001 - alignment must degrade, not fail
            report["stages"]["align"] = {"error": f"{type(e).__name__}: {e}"[:400], "fallback": "segment timestamps"}

    # --- Diarization -----------------------------------------------------
    if a.diarize:
        token = os.environ.get("HF_TOKEN")
        if not token:
            report["stages"]["diarize"] = {"skipped": "HF_TOKEN not set"}
        else:
            try:
                import torch
                from pyannote.audio import Pipeline

                with VramSampler() as vs:
                    t = time.perf_counter()
                    # local_dir download (no HF-cache symlinks); token is read from HF_TOKEN
                    local = fetch("pyannote/speaker-diarization-community-1")
                    report["stages"]["diarize_download_s"] = round(time.perf_counter() - t, 1)
                    pipe = Pipeline.from_pretrained(local)
                    pipe.to(torch.device(a.device))
                    out = pipe({"waveform": torch.from_numpy(audio)[None, :], "sample_rate": 16000})
                    ann = getattr(out, "speaker_diarization", out)
                    turns = [{"start": round(s.start, 2), "end": round(s.end, 2), "speaker": spk}
                             for s, _, spk in ann.itertracks(yield_label=True)]
                    report["stages"]["diarize"] = {"seconds": round(time.perf_counter() - t, 2),
                                                   "speakers": sorted({x["speaker"] for x in turns}),
                                                   "turns": len(turns), "vram": vs.report()}
                import pandas as pd

                df = pd.DataFrame(turns)
                result = whisperx.assign_word_speakers(df, result)
                del pipe
                free_gpu()
            except Exception as e:  # noqa: BLE001
                report["stages"]["diarize"] = {"error": f"{type(e).__name__}: {e}"[:600]}

    report["total_seconds"] = round(time.perf_counter() - t0, 1)
    report["transcript"] = [
        {"start": round(s.get("start", 0), 2), "end": round(s.get("end", 0), 2),
         "speaker": s.get("speaker"), "text": s["text"].strip()}
        for s in result["segments"]
    ]
    js = json.dumps(report, ensure_ascii=False, indent=2)
    if a.out:
        with open(a.out, "w", encoding="utf-8") as f:
            f.write(js)
    print(js)


if __name__ == "__main__":
    main()
