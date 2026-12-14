"""Entry point: `python -I -m meeting_engine`.

Order matters: privacy environment first, then stdio is rearranged so that
nothing but protocol lines can reach stdout (C extensions and stray prints
are redirected to stderr), then the loop runs until stdin closes.
"""

from . import privacy

privacy.apply()

import logging  # noqa: E402
import os  # noqa: E402
import sys  # noqa: E402


def _protocol_streams():
    """Take private handles on the real stdin/stdout for the protocol.

    stdout: fd 1 is pointed at stderr so anything else that writes to it
    (print, tqdm, native libraries) lands in the log instead of corrupting
    the protocol.

    stdin: fd 0 is replaced with NUL. On Windows a blocking synchronous read
    on a pipe stalls every other operation on that handle, and importing
    torch on a worker thread touches the standard input handle: with the
    read loop parked on fd 0 the import never finished. Reading through a
    duplicate while the standard handle points at NUL avoids that.
    """
    out = os.fdopen(os.dup(1), "w", encoding="utf-8", newline="\n", buffering=1)
    os.dup2(2, 1)
    sys.stdout = sys.stderr

    inp = os.fdopen(os.dup(0), "r", encoding="utf-8", newline="\n")
    nul = os.open(os.devnull, os.O_RDONLY)
    os.dup2(nul, 0)
    os.close(nul)
    sys.stdin = open(os.devnull, encoding="utf-8")

    sys.stderr.reconfigure(encoding="utf-8", errors="replace")
    return inp, out


def main() -> int:
    stdin, out = _protocol_streams()
    logging.basicConfig(
        level=os.environ.get("MEETING_ENGINE_LOG", "INFO").upper(),
        stream=sys.stderr,
        format="%(levelname)s %(name)s: %(message)s",
    )
    from . import PROTOCOL_VERSION, __version__, align, assemble, diarize, models, system, transcribe
    from .protocol import Server

    server = Server(
        out,
        {
            "ping": system.ping,
            "info": system.info,
            "probe": system.probe,
            "load_test": models.load_test,
            "transcribe": transcribe.transcribe,
            "transcribe_range": transcribe.transcribe_range,
            "align": align.align,
            "diarize": diarize.diarize,
            "assemble": assemble.assemble,
            "normalize": assemble.normalize_texts,
        },
    )
    server.send({"event": "ready", "data": {"engineVersion": __version__, "protocolVersion": PROTOCOL_VERSION, "pid": os.getpid()}})
    logging.getLogger("engine").info("ready pid=%d", os.getpid())
    server.serve(stdin)
    logging.getLogger("engine").info("stopped")
    return 0


if __name__ == "__main__":
    sys.exit(main())
