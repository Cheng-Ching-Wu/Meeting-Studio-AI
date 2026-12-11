"""Phase 0: verify the inference stack actually works on this machine.

Each check is independent; a failure is recorded, not fatal.
"""

import importlib.metadata as md
import json
import time
import traceback
import warnings

results: dict = {"versions": {}, "checks": {}, "warnings": []}


def check(name):
    def deco(fn):
        t = time.perf_counter()
        try:
            with warnings.catch_warnings(record=True) as w:
                warnings.simplefilter("always")
                results["checks"][name] = {"ok": True, "detail": fn()}
                for x in w:
                    results["warnings"].append(f"{name}: {x.category.__name__}: {str(x.message)[:300]}")
        except Exception as e:  # noqa: BLE001
            results["checks"][name] = {
                "ok": False,
                "error": f"{type(e).__name__}: {e}"[:600],
                "trace": traceback.format_exc().splitlines()[-4:],
            }
        results["checks"][name]["seconds"] = round(time.perf_counter() - t, 2)
        return fn

    return deco


for pkg in ["torch", "torchaudio", "torchcodec", "ctranslate2", "faster-whisper", "whisperx",
            "pyannote.audio", "silero-vad", "opencc", "onnxruntime", "transformers"]:
    try:
        results["versions"][pkg] = md.version(pkg)
    except md.PackageNotFoundError:
        results["versions"][pkg] = None


@check("torch_cuda")
def _():
    import torch

    d = {"cuda_available": torch.cuda.is_available(), "torch_cuda": torch.version.cuda,
         "cudnn": torch.backends.cudnn.version()}
    if d["cuda_available"]:
        d["devices"] = []
        for i in range(torch.cuda.device_count()):
            p = torch.cuda.get_device_properties(i)
            d["devices"].append({"name": p.name, "cc": f"{p.major}.{p.minor}", "total_mem": p.total_memory})
        d["arch_list"] = torch.cuda.get_arch_list()
        # real kernel launch, not just a flag
        x = torch.randn(1024, 1024, device="cuda", dtype=torch.float16)
        d["matmul_ok"] = bool(torch.isfinite((x @ x).sum()).item())
        free, total = torch.cuda.mem_get_info()
        d["mem_free"], d["mem_total"] = free, total
    return d


@check("ctranslate2_cuda")
def _():
    import ctranslate2

    n = ctranslate2.get_cuda_device_count()
    d = {"cuda_devices": n}
    if n:
        d["compute_types_cuda"] = sorted(ctranslate2.get_supported_compute_types("cuda"))
    d["compute_types_cpu"] = sorted(ctranslate2.get_supported_compute_types("cpu"))
    return d


@check("opencc_s2twp")
def _():
    import opencc

    conv = opencc.OpenCC("s2twp")
    src = "这个软件的内存和网络设置需要在服务器上调整，请发邮件到 dev@example.com 查看 https://github.com/foo"
    return {"in": src, "out": conv.convert(src)}


@check("silero_vad_import")
def _():
    from silero_vad import load_silero_vad

    load_silero_vad()
    return "loaded"


@check("pyannote_import")
def _():
    import pyannote.audio  # noqa: F401
    from pyannote.audio import Pipeline  # noqa: F401

    return "imported"


@check("whisperx_import")
def _():
    import whisperx  # noqa: F401

    return "imported"


print(json.dumps(results, ensure_ascii=False, indent=2))
