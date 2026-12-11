"""Engine identity and the inference compatibility probe.

`probe` answers "can this machine actually run our models on the GPU?" by
running real work, not by reading the GPU name: a CUDA matmul checked
against the CPU result, plus what CTranslate2 (faster-whisper's backend)
can use. Results are facts about this machine; the app decides what to
recommend from them.
"""

from __future__ import annotations

import importlib.metadata as md
import platform
import sys
import time
from typing import Any

from . import PROTOCOL_VERSION, __version__
from .protocol import Context

PACKAGES = ("torch", "ctranslate2", "faster-whisper", "whisperx", "pyannote.audio", "silero-vad", "opencc", "av")


def _version(dist: str) -> str | None:
    try:
        return md.version(dist)
    except md.PackageNotFoundError:
        return None


def ping(_ctx: Context, _params: dict[str, Any]) -> dict[str, Any]:
    return {"pong": True}


def info(_ctx: Context, _params: dict[str, Any]) -> dict[str, Any]:
    # Metadata only: importing torch here would cost seconds and ~1 GB of RAM.
    return {
        "engineVersion": __version__,
        "protocolVersion": PROTOCOL_VERSION,
        "python": platform.python_version(),
        "executable": sys.executable,
        "packages": {name: _version(name) for name in PACKAGES},
    }


def binary_compatible(major: int, minor: int, arch_list: list[str]) -> bool:
    """CUDA cubins run on GPUs of the same major version and an equal or
    newer minor version: sm_86 code runs on an sm_89 card, not on sm_80."""
    for arch in arch_list:
        if not arch.startswith("sm_"):
            continue
        digits = arch[3:].rstrip("abf")
        if len(digits) < 2 or not digits.isdigit():
            continue
        a_major, a_minor = int(digits[:-1]), int(digits[-1])
        if a_major == major and a_minor <= minor:
            return True
    return False


def _matmul_check(torch: Any, device: str) -> dict[str, Any]:
    """Time a matmul on `device` and verify it against a float64 CPU result."""
    gen = torch.Generator().manual_seed(0)
    a = torch.randn(512, 512, generator=gen)
    b = torch.randn(512, 512, generator=gen)
    reference = (a.double() @ b.double()).float()
    dtype = torch.float16 if device.startswith("cuda") else torch.float32
    da, db = a.to(device, dtype), b.to(device, dtype)
    (da @ db)  # warm-up (kernel selection, context creation)
    if device.startswith("cuda"):
        torch.cuda.synchronize(device)
    started = time.perf_counter()
    out = da @ db
    if device.startswith("cuda"):
        torch.cuda.synchronize(device)
    elapsed_ms = (time.perf_counter() - started) * 1000
    err = (out.float().cpu() - reference).abs().max().item()
    # fp16 over 512-term dot products of N(0,1) inputs: ~0.1 is normal; wrong
    # kernels or a broken driver give garbage orders of magnitude larger.
    tolerance = 0.5 if dtype == torch.float16 else 1e-2
    return {"ok": bool(err < tolerance), "maxAbsError": err, "elapsedMs": round(elapsed_ms, 3), "dtype": str(dtype).removeprefix("torch.")}


def probe(ctx: Context, params: dict[str, Any]) -> dict[str, Any]:
    with ctx.exclusive():
        return _probe(ctx, params)


def _probe(ctx: Context, _params: dict[str, Any]) -> dict[str, Any]:
    timings: dict[str, float] = {}
    started = time.perf_counter()
    ctx.emit("progress", {"stage": "import_torch"})
    import torch  # must precede ctranslate2: it puts the cuBLAS/cuDNN DLLs on the path (PHASE0 4.3)

    timings["importTorchMs"] = round((time.perf_counter() - started) * 1000)
    ctx.check_cancelled()

    cuda_built = torch.version.cuda
    cuda_available = bool(torch.cuda.is_available())
    arch_list = torch.cuda.get_arch_list() if cuda_available else []
    devices: list[dict[str, Any]] = []
    if cuda_available:
        for i in range(torch.cuda.device_count()):
            ctx.check_cancelled()
            ctx.emit("progress", {"stage": "cuda_device", "index": i})
            props = torch.cuda.get_device_properties(i)
            cc = f"{props.major}.{props.minor}"
            entry: dict[str, Any] = {
                "index": i,
                "name": props.name,
                "uuid": str(getattr(props, "uuid", "")) or None,
                "computeCapability": cc,
                "totalMemory": int(props.total_memory),
                # Whether torch ships binary kernels this GPU can run; if not,
                # PTX JIT may still work. The matmul check settles it either way.
                "binaryCompatible": binary_compatible(props.major, props.minor, arch_list),
            }
            try:
                free, total = torch.cuda.mem_get_info(i)
                entry["freeMemory"] = int(free)
                entry["matmul"] = _matmul_check(torch, f"cuda:{i}")
            except Exception as e:  # noqa: BLE001 - report, don't crash the probe
                entry["matmul"] = {"ok": False, "error": type(e).__name__}
            finally:
                torch.cuda.empty_cache()
            devices.append(entry)

    ctx.check_cancelled()
    ctx.emit("progress", {"stage": "cpu"})
    cpu_check = _matmul_check(torch, "cpu")

    ctx.emit("progress", {"stage": "ctranslate2"})
    ct2: dict[str, Any] = {"version": _version("ctranslate2")}
    try:
        import ctranslate2

        ct2["cudaDeviceCount"] = int(ctranslate2.get_cuda_device_count())
        ct2["cpuComputeTypes"] = sorted(ctranslate2.get_supported_compute_types("cpu"))
        ct2["cudaComputeTypes"] = [
            sorted(ctranslate2.get_supported_compute_types("cuda", i)) for i in range(ct2["cudaDeviceCount"])
        ]
    except Exception as e:  # noqa: BLE001
        ct2["error"] = type(e).__name__

    timings["totalMs"] = round((time.perf_counter() - started) * 1000)
    return {
        "torch": {
            "version": torch.__version__,
            "cudaBuild": cuda_built,
            "cudnn": torch.backends.cudnn.version() if cuda_available else None,
            "cudaAvailable": cuda_available,
            "archList": arch_list,
        },
        "cudaDevices": devices,
        "cpu": {"threads": torch.get_num_threads(), "matmul": cpu_check},
        "ctranslate2": ct2,
        "timings": timings,
    }
