"""The recognition input: a 16 kHz mono 16-bit WAV written by the app with
FFmpeg (loudness-normalised, docs/PHASE0_REPORT.md 4.15).

It is memory-mapped and read a slice at a time, so a two-hour meeting does
not have to sit in RAM as float32 (~460 MB) while ASR runs (4.10).
"""

from __future__ import annotations

import struct
from dataclasses import dataclass
from pathlib import Path
from typing import Callable

import numpy as np

from .errors import EngineError

SAMPLE_RATE = 16_000
# Speech detection runs over windows of this length, then merges regions that
# touch a window border.
VAD_WINDOW_S = 600.0
# Whisper sees 30 s at a time; chunks never exceed it, so each chunk is one
# decoding window and gets its own language detection in mixed mode.
MAX_CHUNK_S = 30.0


def _bad(detail: str) -> EngineError:
    return EngineError("AUDIO_INVALID", f"辨識用的音訊檔格式不正確（{detail}），請重新執行辨識")


class Wav:
    """16 kHz mono PCM16 WAV, memory-mapped."""

    def __init__(self, path: Path):
        with open(path, "rb") as f:
            head = f.read(12)
            if len(head) < 12 or head[:4] != b"RIFF" or head[8:12] != b"WAVE":
                raise _bad("不是 WAV")
            fmt = None
            offset = 12
            while True:
                chunk = f.read(8)
                if len(chunk) < 8:
                    raise _bad("缺少資料區塊")
                cid, size = chunk[:4], struct.unpack("<I", chunk[4:])[0]
                if cid == b"fmt ":
                    fmt = struct.unpack("<HHIIHH", f.read(16))
                    f.seek(size - 16 + (size & 1), 1)
                elif cid == b"data":
                    data_offset = offset + 8
                    break
                else:
                    f.seek(size + (size & 1), 1)
                offset = f.tell()
            file_size = f.seek(0, 2)
        if fmt is None:
            raise _bad("缺少格式資訊")
        tag, channels, rate, _byte_rate, _align, bits = fmt
        if tag != 1 or channels != 1 or rate != SAMPLE_RATE or bits != 16:
            raise _bad("需要 16 kHz 單聲道 16 位元")
        # FFmpeg may leave the size field at 0xFFFFFFFF when it cannot seek
        # back; the file length is the truth either way.
        size = min(size, file_size - data_offset) if size != 0xFFFFFFFF else file_size - data_offset
        n = size // 2
        self.samples = np.memmap(path, dtype="<i2", mode="r", offset=data_offset, shape=(n,)) if n else np.zeros(0, "<i2")

    def __len__(self) -> int:
        return int(self.samples.shape[0])

    @property
    def seconds(self) -> float:
        return len(self) / SAMPLE_RATE

    def read(self, start_s: float, end_s: float) -> np.ndarray:
        a = max(0, int(start_s * SAMPLE_RATE))
        b = min(len(self), int(end_s * SAMPLE_RATE))
        if b <= a:
            return np.zeros(0, np.float32)
        return np.asarray(self.samples[a:b], dtype=np.float32) / 32768.0

    def read_all(self) -> np.ndarray:
        return self.read(0, self.seconds)


@dataclass(frozen=True)
class VadConfig:
    threshold: float
    min_silence_ms: int
    pad_ms: int
    max_speech_s: float


# Recognition: faster-whisper's defaults, with regions capped at one window.
MAIN_VAD = VadConfig(threshold=0.5, min_silence_ms=2000, pad_ms=400, max_speech_s=MAX_CHUNK_S)
# Missed-speech check: deliberately more sensitive than the main pass, so it
# can catch what the main pass dropped (4.15 decision 2).
SENSITIVE_VAD = VadConfig(threshold=0.3, min_silence_ms=500, pad_ms=100, max_speech_s=float("inf"))


def merge_regions(regions: list[tuple[float, float]], gap: float) -> list[tuple[float, float]]:
    out: list[list[float]] = []
    for s, e in sorted(regions):
        if out and s - out[-1][1] <= gap:
            out[-1][1] = max(out[-1][1], e)
        else:
            out.append([s, e])
    return [(s, e) for s, e in out]


def detect_speech(
    wav: Wav,
    configs: list[VadConfig],
    on_window: Callable[[float, float], None] = lambda done, total: None,
) -> tuple[list[list[tuple[float, float]]], float]:
    """Silero VAD over the whole file, one window at a time.

    Returns speech regions in seconds for each config, and the noise floor
    (dBFS of the quietest 20 % of 100 ms frames) for the missed-speech check.
    """
    from faster_whisper.vad import VadOptions, get_speech_timestamps

    results: list[list[tuple[float, float]]] = [[] for _ in configs]
    frame_db: list[np.ndarray] = []
    total = wav.seconds
    start = 0.0
    while start < total:
        end = min(total, start + VAD_WINDOW_S)
        audio = wav.read(start, end)
        for i, cfg in enumerate(configs):
            opts = VadOptions(
                threshold=cfg.threshold,
                min_silence_duration_ms=cfg.min_silence_ms,
                speech_pad_ms=cfg.pad_ms,
                max_speech_duration_s=cfg.max_speech_s,
            )
            for ts in get_speech_timestamps(audio, opts, sampling_rate=SAMPLE_RATE):
                results[i].append((start + ts["start"] / SAMPLE_RATE, start + ts["end"] / SAMPLE_RATE))
        frame_db.append(frame_levels(audio))
        start = end
        on_window(end, total)

    merged = []
    for cfg, regions in zip(configs, results):
        # A region cut by a window border continues in the next window.
        joined = merge_regions(regions, gap=0.05)
        merged.append(split_long(joined, cfg.max_speech_s))
    levels = np.concatenate(frame_db) if frame_db else np.zeros(0)
    floor = float(np.percentile(levels, 20)) if levels.size else -90.0
    return merged, floor


def split_long(regions: list[tuple[float, float]], max_s: float) -> list[tuple[float, float]]:
    """Joining across a window border can exceed the cap; cut evenly."""
    out = []
    for s, e in regions:
        n = max(1, int(np.ceil((e - s) / max_s - 1e-9))) if np.isfinite(max_s) else 1
        step = (e - s) / n
        out.extend((s + k * step, s + (k + 1) * step) for k in range(n))
    return out


def frame_levels(audio: np.ndarray, frame_s: float = 0.1) -> np.ndarray:
    """RMS level in dBFS per frame."""
    n = int(frame_s * SAMPLE_RATE)
    if audio.size < n:
        return np.zeros(0)
    frames = audio[: audio.size // n * n].reshape(-1, n)
    rms = np.sqrt(np.mean(frames.astype(np.float64) ** 2, axis=1))
    return 20 * np.log10(np.maximum(rms, 1e-6))


def build_chunks(regions: list[tuple[float, float]], max_s: float = MAX_CHUNK_S) -> list[tuple[float, float]]:
    """Group consecutive speech regions into decoding chunks of at most
    `max_s` seconds (a region longer than that stays on its own)."""
    chunks: list[tuple[float, float]] = []
    for s, e in regions:
        if chunks and e - chunks[-1][0] <= max_s:
            chunks[-1] = (chunks[-1][0], e)
        else:
            chunks.append((s, e))
    return chunks
