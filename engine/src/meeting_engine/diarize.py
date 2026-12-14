"""`diarize`: who spoke when, with pyannote Community-1 (F-06).

The whole meeting is processed in one pass so speaker labels stay
consistent from start to end. Audio is handed to pyannote as a waveform
(no torchcodec, PHASE0 4.5). No embeddings or voiceprints are written out.
"""

from __future__ import annotations

import time
import warnings
from typing import Any

from . import audio as A
from .device import VramPeak, release, resolve, torch_device
from .errors import EngineError, classify, invalid_params
from .paths import meeting_file, model_path, write_json
from .protocol import Context, require

# pyannote's step names → our stage keys. Steps it reports that are not
# listed here are passed through without a fraction.
_STEPS = {"segmentation": "segmentation", "embeddings": "embeddings"}


def _count(params: dict[str, Any], key: str) -> int | None:
    v = params.get(key)
    if v is None:
        return None
    if not isinstance(v, int) or isinstance(v, bool) or not 1 <= v <= 50:
        raise invalid_params(key)
    return v


def diarize(ctx: Context, params: dict[str, Any]) -> dict[str, Any]:
    audio_path = meeting_file(require(params, "audio", str), "audio", must_exist=True)
    out_path = meeting_file(require(params, "out", str), "out", must_exist=False)
    model_dir = model_path(require(params, "model", str), "model")
    num = _count(params, "numSpeakers")
    lo = _count(params, "minSpeakers")
    hi = _count(params, "maxSpeakers")
    if lo is not None and hi is not None and lo > hi:
        raise invalid_params("minSpeakers")

    with ctx.exclusive():
        device, index, torch = resolve(params)
        wav = A.Wav(audio_path)
        pipe = None
        timings: dict[str, int] = {}
        try:
            with VramPeak(torch, device, index) as vram:
                ctx.emit("progress", {"stage": "load_model"})
                started = time.perf_counter()
                try:
                    with warnings.catch_warnings():
                        # pyannote warns at import that torchcodec cannot load;
                        # we never use it (audio goes in as a waveform).
                        warnings.filterwarnings("ignore", message=r"(?s).*torchcodec")
                        from pyannote.audio import Pipeline

                    pipe = Pipeline.from_pretrained(str(model_dir))
                    if pipe is None:
                        raise EngineError("MODEL_LOAD_FAILED", "講者分離模型無法載入，請到「模型管理」重新下載")
                    pipe.to(torch_device(torch, device, index))
                except Exception as e:  # noqa: BLE001
                    raise classify(e, device, "load") from e
                timings["loadMs"] = round((time.perf_counter() - started) * 1000)
                ctx.check_cancelled()

                waveform = torch.from_numpy(wav.read_all())[None, :]

                def hook(step: str, _artifact: Any, file: Any = None, total: int | None = None, completed: int | None = None) -> None:
                    # Called from inside pyannote: raising here is how a
                    # cancel stops it between batches.
                    ctx.check_cancelled()
                    data: dict[str, Any] = {"stage": _STEPS.get(step, step)}
                    if total and completed is not None:
                        # pyannote passes numpy integers; JSON needs ints.
                        data.update(done=int(completed), total=int(total))
                    ctx.emit("progress", data)

                started = time.perf_counter()
                kwargs = {"num_speakers": num} if num else {"min_speakers": lo, "max_speakers": hi}
                try:
                    output = pipe({"waveform": waveform, "sample_rate": A.SAMPLE_RATE}, hook=hook, **kwargs)
                except EngineError:
                    raise
                except Exception as e:  # noqa: BLE001
                    raise classify(e, device, "run") from e
                timings["runMs"] = round((time.perf_counter() - started) * 1000)
                del waveform
        finally:
            del pipe
            release(torch, device)

        turns = [
            [round(seg.start, 3), round(seg.end, 3), str(label)]
            for seg, _, label in output.exclusive_speaker_diarization.itertracks(yield_label=True)
        ]
        overlaps = [[round(s.start, 3), round(s.end, 3)] for s in output.speaker_diarization.get_overlap()]
        talk: dict[str, float] = {}
        for s, e, label in turns:
            talk[label] = talk.get(label, 0.0) + e - s
        write_json(out_path, {"turns": turns, "overlaps": overlaps})
        return {
            "speakers": len(talk),
            "turns": len(turns),
            "overlapSeconds": round(sum(e - s for s, e in overlaps), 1),
            "device": device,
            "vramUsedBytes": vram.used_bytes,
            **timings,
        }
