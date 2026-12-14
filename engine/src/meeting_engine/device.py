"""Device selection and memory measurement for the pipeline stages.

Which device to use is decided by the app from the compatibility probe;
this only checks that the choice is possible here.
"""

from __future__ import annotations

import gc
import threading
from typing import Any

from .errors import EngineError, invalid_params


def resolve(params: dict[str, Any]) -> tuple[str, int, Any]:
    """Returns (device, index, torch). Imports torch first, which also puts
    the CUDA DLLs on the path for CTranslate2 (PHASE0 4.3)."""
    device = params.get("device")
    index = params.get("deviceIndex", 0)
    if device not in ("cuda", "cpu"):
        raise invalid_params("device")
    if not isinstance(index, int) or isinstance(index, bool) or index < 0:
        raise invalid_params("deviceIndex")
    import torch

    if device == "cuda" and (not torch.cuda.is_available() or index >= torch.cuda.device_count()):
        raise EngineError("CUDA_UNAVAILABLE", "找不到可用的顯示卡，請到「模型管理」重新執行相容性測試，或改用 CPU")
    return device, index, torch


def torch_device(torch: Any, device: str, index: int) -> Any:
    return torch.device(f"cuda:{index}" if device == "cuda" else "cpu")


def release(torch: Any, device: str) -> None:
    gc.collect()
    if device == "cuda":
        torch.cuda.empty_cache()


class VramPeak:
    """Largest drop in free memory on the card while the block runs: whole
    card, allocator overhead included, which is what limits us."""

    def __init__(self, torch: Any, device: str, index: int, interval: float = 0.25):
        self._torch = torch
        self._on = device == "cuda"
        self._index = index
        self._interval = interval
        self._stop = threading.Event()
        self.before: int | None = None
        self.lowest: int | None = None

    def _free(self) -> int:
        return int(self._torch.cuda.mem_get_info(self._index)[0])

    def _run(self) -> None:
        while not self._stop.wait(self._interval):
            self.sample()

    def sample(self) -> None:
        if not self._on:
            return
        try:
            free = self._free()
        except Exception:  # noqa: BLE001 - measurement only
            return
        self.lowest = free if self.lowest is None else min(self.lowest, free)

    def __enter__(self) -> "VramPeak":
        if self._on:
            self.before = self._free()
            self.lowest = self.before
            threading.Thread(target=self._run, name="vram-peak", daemon=True).start()
        return self

    def __exit__(self, *exc: object) -> None:
        self.sample()
        self._stop.set()

    @property
    def used_bytes(self) -> int | None:
        if self.before is None or self.lowest is None:
            return None
        return self.before - self.lowest
