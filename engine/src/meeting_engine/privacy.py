"""Environment applied before any ML library is imported.

pyannote.audio sends usage metrics to otel.pyannote.ai unless told not to,
and huggingface_hub phones home for telemetry and update checks
(docs/PHASE0_REPORT.md 4.4). These must be set before those packages are
imported, so this module is imported first by __main__ and has no imports
of its own beyond the standard library.

The variables ask libraries not to connect; `block_network` makes sure:
the engine never needs the network (models are downloaded by the app), so
any connection or name lookup other than the loopback is refused.
"""

import os
import socket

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
    block_network()


class NetworkBlocked(OSError):
    """A connection the engine must never make."""


_LOOPBACK_NAMES = {"localhost", "::1", "0:0:0:0:0:0:0:1"}


def _is_loopback(host) -> bool:
    if host is None:
        return True  # getaddrinfo(None, port): the local host
    if isinstance(host, bytes):
        host = host.decode("ascii", "replace")
    if not isinstance(host, str):
        return False
    host = host.strip("[]").lower()
    return host in _LOOPBACK_NAMES or host.startswith("127.")


def _refuse():
    # The host is not logged: it says nothing useful and could come from data.
    raise NetworkBlocked("network access is disabled in the engine")


def _check(address) -> None:
    # Internet addresses are (host, port, ...); AF_UNIX paths are local.
    if isinstance(address, tuple) and address and not _is_loopback(address[0]):
        _refuse()


def block_network() -> None:
    """Refuse non-loopback connects, sends and name lookups in this process.

    Covers everything built on the `socket` module (urllib, requests,
    huggingface_hub, the otel exporter). Native code with its own sockets is
    not covered; the environment variables above keep those libraries off.
    """
    if getattr(socket, "_meeting_engine_blocked", False):
        return
    cls = socket.socket
    connect, connect_ex, sendto = cls.connect, cls.connect_ex, cls.sendto
    getaddrinfo = socket.getaddrinfo

    def guarded_connect(self, address):
        _check(address)
        return connect(self, address)

    def guarded_connect_ex(self, address):
        _check(address)
        return connect_ex(self, address)

    def guarded_sendto(self, data, *args):
        _check(args[-1] if args else None)
        return sendto(self, data, *args)

    def guarded_getaddrinfo(host, *args, **kwargs):
        if not _is_loopback(host):
            _refuse()
        return getaddrinfo(host, *args, **kwargs)

    cls.connect, cls.connect_ex, cls.sendto = guarded_connect, guarded_connect_ex, guarded_sendto
    socket.getaddrinfo = guarded_getaddrinfo
    socket._meeting_engine_blocked = True
