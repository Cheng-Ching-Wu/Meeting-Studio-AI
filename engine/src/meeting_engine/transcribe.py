"""`transcribe`: speech detection and recognition (F-05).

1. Silero VAD over the whole file (main pass and a more sensitive pass
   kept for the missed-speech check).
2. Speech regions are grouped into chunks of at most 30 s, and each chunk is
   decoded on its own with faster-whisper. Mixed Chinese/English decodes
   every chunk with per-segment language detection (PHASE0 4.1).
3. Progress is saved to a checkpoint every few seconds; a retry with the
   same inputs continues after the last finished chunk.

Output (`out`): detected language, speech regions and segments with word
timestamps, as JSON. Nothing is logged about the text.
"""

from __future__ import annotations

import os
import time
from pathlib import Path
from typing import Any

from . import audio as A
from .align import script_language
from .assemble import hallucination
from .device import VramPeak, release, resolve
from .errors import EngineError, classify, invalid_params
from .paths import meeting_file, model_path, read_json, write_json
from .protocol import Context, require
from .textnorm import Dictionary, normalize

LANGUAGES = ("auto", "zh", "en", "ja", "ko", "zh-en")
CHECKPOINT_EVERY_S = 15.0
MAX_PROMPT_CHARS = 400
# Auto mode decides once, from the first speech, instead of per chunk: a
# few English words in a Chinese meeting must not flip the whole chunk.
DETECT_SECONDS = 90.0


def transcribe(ctx: Context, params: dict[str, Any]) -> dict[str, Any]:
    audio_path = meeting_file(require(params, "audio", str), "audio", must_exist=True)
    out_path = meeting_file(require(params, "out", str), "out", must_exist=False)
    ckpt_path = meeting_file(require(params, "checkpoint", str), "checkpoint", must_exist=False)
    model_dir = model_path(require(params, "model", str), "model")
    language = require(params, "language", str)
    if language not in LANGUAGES:
        raise invalid_params("language")
    compute_type = params.get("computeType") or "default"
    prompt = params.get("prompt") or None
    if prompt is not None and (not isinstance(prompt, str) or len(prompt) > MAX_PROMPT_CHARS):
        raise invalid_params("prompt")

    with ctx.exclusive():
        device, index, torch = resolve(params)
        stat = audio_path.stat()
        fingerprint = {
            "model": model_dir.name,
            "computeType": compute_type,
            "device": device,
            "language": language,
            "prompt": prompt,
            "audioBytes": stat.st_size,
            "audioMtimeNs": stat.st_mtime_ns,
        }
        state = _load_checkpoint(ckpt_path, fingerprint)
        wav = A.Wav(audio_path)

        if state.get("vad") is None:
            ctx.emit("progress", {"stage": "vad", "done": 0, "total": wav.seconds})

            def on_window(done: float, total: float) -> None:
                ctx.check_cancelled()
                ctx.emit("progress", {"stage": "vad", "done": done, "total": total})

            (speech, sensitive), floor = A.detect_speech(wav, [A.MAIN_VAD, A.SENSITIVE_VAD], on_window)
            state["vad"] = {"speech": _r(speech), "sensitive": _r(sensitive), "noiseFloorDb": round(floor, 1)}
            write_json(ckpt_path, state)

        chunks = A.build_chunks([tuple(r) for r in state["vad"]["speech"]])
        speech_total = sum(e - s for s, e in chunks)
        resumed = state["done"]
        timings: dict[str, int] = {}
        model = None
        try:
            with VramPeak(torch, device, index) as vram:
                if resumed < len(chunks):
                    ctx.emit("progress", {"stage": "load_model"})
                    started = time.perf_counter()
                    model = _load_model(model_dir, device, index, compute_type)
                    timings["loadMs"] = round((time.perf_counter() - started) * 1000)
                    ctx.check_cancelled()
                    started = time.perf_counter()
                    _decode(ctx, model, wav, chunks, language, prompt, state, ckpt_path, speech_total, device)
                    timings["runMs"] = round((time.perf_counter() - started) * 1000)
        finally:
            del model
            release(torch, device)

        result = {
            "language": state.get("language"),
            "languageProbability": state.get("languageProbability"),
            "mode": language,
            "durationSeconds": round(wav.seconds, 3),
            "speech": state["vad"]["speech"],
            "sensitive": state["vad"]["sensitive"],
            "noiseFloorDb": state["vad"]["noiseFloorDb"],
            "segments": state["segments"],
        }
        write_json(out_path, result)
        return {
            "segments": len(state["segments"]),
            "chunks": len(chunks),
            "resumedChunks": resumed,
            "language": state.get("language"),
            "speechSeconds": round(speech_total, 1),
            "device": device,
            "computeType": compute_type,
            "vramUsedBytes": vram.used_bytes,
            **timings,
        }


def _r(regions: list[tuple[float, float]]) -> list[list[float]]:
    return [[round(s, 3), round(e, 3)] for s, e in regions]


def _load_checkpoint(path: Path, fingerprint: dict[str, Any]) -> dict[str, Any]:
    fresh = {"fingerprint": fingerprint, "vad": None, "language": None, "languageProbability": None, "done": 0, "segments": []}
    if not path.is_file():
        return fresh
    try:
        saved = read_json(path)
    except (OSError, ValueError):
        return fresh
    if not isinstance(saved, dict) or saved.get("fingerprint") != fingerprint:
        return fresh
    return saved


def _load_model(model_dir: Path, device: str, index: int, compute_type: str) -> Any:
    from faster_whisper import WhisperModel

    try:
        return WhisperModel(
            str(model_dir),
            device=device,
            device_index=index,
            compute_type=compute_type,
            # Roughly the physical cores; CTranslate2's default (4) leaves most
            # of a desktop CPU idle.
            cpu_threads=max(1, (os.cpu_count() or 2) // 2) if device == "cpu" else 0,
            local_files_only=True,
        )
    except Exception as e:  # noqa: BLE001
        raise classify(e, device, "load") from e


def _decode(
    ctx: Context,
    model: Any,
    wav: A.Wav,
    chunks: list[tuple[float, float]],
    mode: str,
    prompt: str | None,
    state: dict[str, Any],
    ckpt_path: Path,
    speech_total: float,
    device: str,
) -> None:
    if mode == "auto" and state["language"] is None and chunks:
        state["language"], state["languageProbability"] = _detect_language(model, wav, chunks, device)
    elif mode not in ("auto", "zh-en"):
        state["language"] = mode

    if mode == "zh-en":
        language, multilingual = None, True
    else:
        language, multilingual = state["language"], False

    done_seconds = sum(e - s for s, e in chunks[: state["done"]])
    last_save = time.monotonic()
    for i in range(state["done"], len(chunks)):
        ctx.check_cancelled()
        start, end = chunks[i]
        piece = wav.read(start, end)
        try:
            segments, _info = model.transcribe(
                piece,
                language=language,
                multilingual=multilingual,
                task="transcribe",
                beam_size=5,
                vad_filter=False,
                word_timestamps=True,
                condition_on_previous_text=False,
                initial_prompt=prompt,
            )
            for seg in segments:
                ctx.check_cancelled()
                state["segments"].append(_segment(seg, start, end))
        except EngineError:
            raise
        except Exception as e:  # noqa: BLE001
            raise classify(e, device, "run") from e
        state["done"] = i + 1
        done_seconds += end - start
        ctx.emit("progress", {"stage": "transcribe", "done": round(done_seconds, 1), "total": round(speech_total, 1)})
        if time.monotonic() - last_save >= CHECKPOINT_EVERY_S:
            write_json(ckpt_path, state)
            last_save = time.monotonic()
    write_json(ckpt_path, state)


def _detect_language(model: Any, wav: A.Wav, chunks: list[tuple[float, float]], device: str) -> tuple[str, float]:
    import numpy as np

    pieces, total = [], 0.0
    for s, e in chunks:
        pieces.append(wav.read(s, e))
        total += e - s
        if total >= DETECT_SECONDS:
            break
    segments = max(1, min(3, int(total // 30) + 1))
    try:
        lang, prob, _all = model.detect_language(np.concatenate(pieces), language_detection_segments=segments)
    except Exception as e:  # noqa: BLE001
        raise classify(e, device, "run") from e
    return lang, round(float(prob), 3)


def _segment(seg: Any, offset: float, chunk_end: float) -> dict[str, Any]:
    def t(x: float) -> float:
        # Whisper can place a timestamp a little past the audio it was given.
        return round(min(offset + x, chunk_end), 3)

    return {
        "start": t(seg.start),
        "end": t(seg.end),
        "text": seg.text,
        "words": [{"start": t(w.start), "end": t(w.end), "word": w.word, "p": round(w.probability, 3)} for w in seg.words or []],
        "avgLogprob": round(seg.avg_logprob, 4),
        "noSpeechProb": round(seg.no_speech_prob, 4),
        "compressionRatio": round(seg.compression_ratio, 3),
    }


# -- re-recognising one stretch (F-05) -----------------------------------------

RANGE_MAX_SECONDS = 600.0
# A little audio either side, so a word cut at the edge is still heard.
RANGE_PAD_SECONDS = 0.3


def transcribe_range(ctx: Context, params: dict[str, Any]) -> dict[str, Any]:
    """`transcribe_range`: recognise one stretch of the meeting again, e.g. a
    region flagged as possibly missed, or a segment in the wrong language.

    Unlike `transcribe` there is no speech detection (the main pass may be
    what missed it) and no files: the segments come back in the response,
    already normalised, for the user to review before anything is saved."""
    audio_path = meeting_file(require(params, "audio", str), "audio", must_exist=True)
    model_dir = model_path(require(params, "model", str), "model")
    language = require(params, "language", str)
    if language not in LANGUAGES:
        raise invalid_params("language")
    start, end = _seconds(params, "start"), _seconds(params, "end")
    if not (0 <= start < end) or end - start > RANGE_MAX_SECONDS:
        raise invalid_params("start/end")
    compute_type = params.get("computeType") or "default"
    prompt = params.get("prompt") or None
    if prompt is not None and (not isinstance(prompt, str) or len(prompt) > MAX_PROMPT_CHARS):
        raise invalid_params("prompt")
    convert = params.get("convert", True)
    if not isinstance(convert, bool):
        raise invalid_params("convert")
    dictionary = Dictionary.from_params(params.get("dictionary"))

    wav = A.Wav(audio_path)
    lo = max(0.0, start - RANGE_PAD_SECONDS)
    hi = min(wav.seconds, end + RANGE_PAD_SECONDS)
    if hi <= lo:
        raise invalid_params("start/end")

    with ctx.exclusive():
        device, index, torch = resolve(params)
        model = None
        try:
            ctx.emit("progress", {"stage": "load_model"})
            model = _load_model(model_dir, device, index, compute_type)
            ctx.check_cancelled()
            ctx.emit("progress", {"stage": "transcribe"})
            piece = wav.read(lo, hi)
            if language == "auto":
                lang, multilingual = None, False
            elif language == "zh-en":
                lang, multilingual = None, True
            else:
                lang, multilingual = language, False
            try:
                segments, info = model.transcribe(
                    piece,
                    language=lang,
                    multilingual=multilingual,
                    task="transcribe",
                    beam_size=5,
                    vad_filter=False,
                    word_timestamps=True,
                    condition_on_previous_text=False,
                    initial_prompt=prompt,
                )
                raw = []
                for seg in segments:
                    ctx.check_cancelled()
                    raw.append(_segment(seg, lo, hi))
            except EngineError:
                raise
            except Exception as e:  # noqa: BLE001
                raise classify(e, device, "run") from e
        finally:
            del model
            release(torch, device)

    out = range_segments(raw, start, end, dictionary, convert)
    return {"language": getattr(info, "language", None), "segments": out}


def _seconds(params: dict[str, Any], key: str) -> float:
    value = params.get(key)
    if isinstance(value, bool) or not isinstance(value, (int, float)):
        raise invalid_params(key)
    return float(value)


def range_segments(
    raw: list[dict[str, Any]],
    start: float,
    end: float,
    dictionary: Dictionary,
    convert: bool,
) -> list[dict[str, Any]]:
    """Whisper's segments for a range, kept inside the range asked for and
    normalised as `assemble` would. Likely hallucinations are flagged, not
    dropped: the user decides."""
    out = []
    for s in raw:
        text = (s.get("text") or "").strip()
        if not text:
            continue
        a = min(max(float(s["start"]), start), end)
        b = min(max(float(s["end"]), a), end)
        flags: dict[str, Any] = {}
        reason = hallucination(text, s.get("compressionRatio"))
        if reason:
            flags["hallucination"] = reason
        out.append(
            {
                "start": round(a, 3),
                "end": round(b, 3),
                "rawText": text,
                "normalizedText": normalize(text, dictionary, convert and script_language(text) not in ("ja", "ko")),
                "avgLogprob": s.get("avgLogprob"),
                "noSpeechProb": s.get("noSpeechProb"),
                "flags": flags,
            }
        )
    return out
