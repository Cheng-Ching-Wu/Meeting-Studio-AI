"""Environment applied before any ML library is imported.

pyannote.audio sends usage metrics to otel.pyannote.ai unless told not to,
and huggingface_hub phones home for telemetry and update checks
(docs/PHASE0_REPORT.md 4.4). These must be set before those packages are
imported, so this module is imported first by __main__ and has no imports
of its own beyond the standard library.
"""

import os

PRIVACY_ENV = {
    "PYANNOTE_METRICS_ENABLED": "false",
    "HF_HUB_DISABLE_TELEMETRY": "1",
    "HF_HUB_OFFLINE": "1",
    "HF_HUB_DISABLE_IMPLICIT_TOKEN": "1",
    "HF_HUB_DISABLE_PROGRESS_BARS": "1",
    "TRANSFORMERS_OFFLINE": "1",
    "DO_NOT_TRACK": "1",
    "DISABLE_TELEMETRY": "1",
    "WANDB_DISABLED": "true",
    "TQDM_DISABLE": "1",
    # Device indices then match NVML / the hardware report.
    "CUDA_DEVICE_ORDER": "PCI_BUS_ID",
}


def apply() -> None:
    for key, value in PRIVACY_ENV.items():
        os.environ[key] = value
    # Never inherit a token from the parent environment: credentials are
    # passed per request by the app, from Windows Credential Manager.
    for key in ("HF_TOKEN", "HUGGING_FACE_HUB_TOKEN"):
        os.environ.pop(key, None)
