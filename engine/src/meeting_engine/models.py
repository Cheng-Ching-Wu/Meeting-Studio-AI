"""Model load tests: load a downloaded model and run it once on synthetic
audio, measuring time and device memory. Proves the files load on this
machine, which hashes alone cannot.

Model folders are given by the app and must lie inside the models
directory it configured (MEETING_ENGINE_MODELS_DIR).
"""

from __future__ import annotations

import gc
import os
import time
from datetime import datetime, timezone
from pathlib import Path
from typing import Any

from .errors import EngineError, invalid_params
from .protocol import Context, require

SAMPLE_RATE = 16_000


def model_path(raw: str) -> Path:
    root = os.environ.get("MEETING_ENGINE_MODELS_DIR")
    if not root:
        raise EngineError("CONFIG", "AI 引擎未設定模型資料夾")
    path = Path(raw).resolve()
    if not path.is_relative_to(Path(root).resolve()) or not path.is_dir():
        raise invalid_params("path")
    return path


def synthetic_audio(seconds: float = 6.0):
    """Quiet noise with a few voiced-like harmonic bursts. Content does not
    matter: the point is to push real tensors through every layer."""
    import numpy as np

    rng = np.random.default_rng(0)
    t = np.arange(int(seconds * SAMPLE_RATE)) / SAMPLE_RATE
    audio = 0.01 * rng.standard_normal(t.size)
    for start, f0 in ((0.5, 140.0), (2.5, 210.0), (4.2, 120.0)):
        mask = (t >= start) & (t < start + 1.2)
        tone = sum(np.sin(2 * np.pi * f0 * k * t) / k for k in range(1, 6))
        audio[mask] += 0.2 * tone[mask]
    return audio.astype("float32")


def _is_oom(e: BaseException) -> bool:
    text = str(e).lower()
    return "out of memory" in text or type(e).__name__ == "OutOfMemoryError"


def load_test(ctx: Context, params: dict[str, Any]) -> dict[str, Any]:
    with ctx.exclusive():
        return _load_test(ctx, params)


def _load_test(ctx: Context, params: dict[str, Any]) -> dict[str, Any]:
    kind = require(params, "kind", str)
    path = model_path(require(params, "path", str))
    device = require(params, "device", str)
    compute_type = params.get("computeType")
    language = params.get("language")
    if device not in ("cuda", "cpu"):
        raise invalid_params("device")

    import torch  # first: puts the CUDA DLLs on the path for CTranslate2

    if device == "cuda" and not torch.cuda.is_available():
        raise EngineError("CUDA_UNAVAILABLE", "這台電腦沒有可用的 CUDA 裝置，請改用 CPU 測試")

    def free_vram() -> int | None:
        return int(torch.cuda.mem_get_info()[0]) if device == "cuda" else None

    audio = synthetic_audio()
    model = None
    lowest = before = free_vram()
    try:
        ctx.emit("progress", {"stage": "load"})
        started = time.perf_counter()
        model = _load(kind, path, device, compute_type, language, torch)
        load_ms = (time.perf_counter() - started) * 1000
        after_load = free_vram()
        if after_load is not None and lowest is not None:
            lowest = min(lowest, after_load)
        ctx.check_cancelled()

        ctx.emit("progress", {"stage": "run"})
        started = time.perf_counter()
        _run(kind, model, audio, device, language, torch)
        run_ms = (time.perf_counter() - started) * 1000
        after_run = free_vram()
        if after_run is not None and lowest is not None:
            lowest = min(lowest, after_run)
    except EngineError:
        raise
    except Exception as e:  # noqa: BLE001 - classify, never echo library messages
        if _is_oom(e):
            raise EngineError(
                "OUT_OF_MEMORY",
                "顯示記憶體不足，無法載入此模型。請關閉其他佔用顯示卡的程式，或改用較小的模型或 CPU",
            ) from e
        raise EngineError("MODEL_LOAD_FAILED", "模型無法載入或執行，檔案可能不完整，請執行校驗或重新下載") from e
    finally:
        del model
        gc.collect()
        if device == "cuda":
            torch.cuda.empty_cache()

    return {
        "ok": True,
        "kind": kind,
        "device": device,
        "deviceName": torch.cuda.get_device_name() if device == "cuda" else None,
        "computeType": compute_type,
        "loadMs": round(load_ms),
        "runMs": round(run_ms),
        "audioSeconds": len(audio) / SAMPLE_RATE,
        # Drop in free device memory while the model was loaded (whole card:
        # includes allocator overhead, which is what actually limits us).
        "vramUsedBytes": (before - lowest) if before is not None and lowest is not None else None,
        "testedAt": datetime.now(timezone.utc).isoformat(),
    }


def _load(kind: str, path: Path, device: str, compute_type: str | None, language: str | None, torch: Any) -> Any:
    if kind == "asr":
        from faster_whisper import WhisperModel

        return WhisperModel(str(path), device=device, compute_type=compute_type or "default", local_files_only=True)
    if kind == "diarization":
        from pyannote.audio import Pipeline

        pipe = Pipeline.from_pretrained(str(path))
        if pipe is None:
            raise EngineError("MODEL_LOAD_FAILED", "講者分離模型無法載入，請重新下載")
        return pipe.to(torch.device(device))
    if kind == "alignment":
        import whisperx

        if not language:
            raise invalid_params("language")
        model, metadata = whisperx.load_align_model(
            language_code=language, device=device, model_name=str(path), model_cache_only=True
        )
        return (model, metadata)
    raise invalid_params("kind")


def _run(kind: str, model: Any, audio: Any, device: str, language: str | None, torch: Any) -> None:
    if kind == "asr":
        segments, _info = model.transcribe(audio, language="zh", beam_size=1, vad_filter=False, condition_on_previous_text=False)
        for _ in segments:  # the generator does the work
            pass
    elif kind == "diarization":
        waveform = torch.from_numpy(audio).unsqueeze(0)
        model({"waveform": waveform, "sample_rate": SAMPLE_RATE})
    elif kind == "alignment":
        align_model, _meta = model
        with torch.inference_mode():
            align_model(torch.from_numpy(audio).unsqueeze(0).to(device))
