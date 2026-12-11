"""JSON-lines request/response loop over stdio.

    app -> engine   {"id": "r1", "method": "probe", "params": {...}}
    engine -> app   {"id": "r1", "result": {...}}
                    {"id": "r1", "error": {"code": "...", "message": "..."}}
                    {"event": "progress", "id": "r1", "data": {...}}

Each request runs on its own thread so a long task can report progress and
be cancelled ({"id": "c1", "method": "cancel", "params": {"target": "r1"}})
while the loop keeps reading. stdout carries protocol lines only; logs go to
stderr.
"""

from __future__ import annotations

import json
import logging
import threading
import time
import traceback
from dataclasses import dataclass, field
from contextlib import contextmanager
from typing import Any, Callable, Iterator, TextIO

from .errors import Cancelled, EngineError, invalid_params

log = logging.getLogger("engine.protocol")

MAX_LINE_BYTES = 1 << 20
_HEAVY = threading.Lock()
Handler = Callable[["Context", dict[str, Any]], Any]


@dataclass
class Context:
    request_id: str
    _server: "Server"
    _cancel: threading.Event = field(default_factory=threading.Event)

    @property
    def cancelled(self) -> bool:
        return self._cancel.is_set()

    def check_cancelled(self) -> None:
        if self._cancel.is_set():
            raise Cancelled()

    def emit(self, event: str, data: dict[str, Any]) -> None:
        self._server.send({"event": event, "id": self.request_id, "data": data})

    @contextmanager
    def exclusive(self) -> Iterator[None]:
        """Hold the model/device lock: only one task loads models at a time,
        so device memory is never shared between two of them (and memory
        measurements mean something). Waiting stays cancellable."""
        announced = False
        while not _HEAVY.acquire(timeout=0.2):
            self.check_cancelled()
            if not announced:
                self.emit("progress", {"stage": "queued"})
                announced = True
        try:
            yield
        finally:
            _HEAVY.release()


class Server:
    def __init__(self, out: TextIO, handlers: dict[str, Handler]):
        self._out = out
        self._write_lock = threading.Lock()
        self._handlers = handlers
        self._active: dict[str, Context] = {}
        self._active_lock = threading.Lock()
        self._stop = threading.Event()

    # -- output -------------------------------------------------------------
    def send(self, message: dict[str, Any]) -> None:
        line = json.dumps(message, ensure_ascii=False, separators=(",", ":"))
        with self._write_lock:
            self._out.write(line + "\n")
            self._out.flush()

    def _error(self, request_id: str | None, code: str, message: str) -> None:
        self.send({"id": request_id, "error": {"code": code, "message": message}})

    # -- input --------------------------------------------------------------
    def serve(self, stdin: TextIO) -> None:
        for raw in stdin:
            if len(raw) > MAX_LINE_BYTES:
                self._error(None, "MESSAGE_TOO_LARGE", "訊息過大")
                continue
            raw = raw.strip()
            if not raw:
                continue
            self._dispatch(raw)
            if self._stop.is_set():
                break
        # stdin closed (app exited or crashed) or shutdown requested. Give
        # running handlers a moment to notice the cancel flag.
        self._cancel_all()
        deadline = time.monotonic() + 2
        while time.monotonic() < deadline:
            with self._active_lock:
                if not self._active:
                    break
            time.sleep(0.05)

    def _dispatch(self, raw: str) -> None:
        try:
            msg = json.loads(raw)
        except json.JSONDecodeError:
            self._error(None, "BAD_JSON", "無法解析的訊息")
            return
        if not isinstance(msg, dict) or not isinstance(msg.get("id"), str) or not isinstance(msg.get("method"), str):
            self._error(msg.get("id") if isinstance(msg, dict) else None, "BAD_REQUEST", "訊息格式不正確")
            return
        request_id: str = msg["id"]
        method: str = msg["method"]
        params = msg.get("params") or {}
        if not isinstance(params, dict):
            self._error(request_id, "INVALID_PARAMS", "參數必須是物件")
            return

        if method == "cancel":
            self._handle_cancel(request_id, params)
            return
        if method == "shutdown":
            # Handled inline so the read loop stops right after this line.
            self._cancel_all()
            self.send({"id": request_id, "result": {"stopping": True}})
            self._stop.set()
            return
        handler = self._handlers.get(method)
        if handler is None:
            self._error(request_id, "UNKNOWN_METHOD", f"不支援的指令：{method}")
            return

        ctx = Context(request_id, self)
        with self._active_lock:
            if request_id in self._active:
                self._error(request_id, "DUPLICATE_ID", "重複的請求編號")
                return
            self._active[request_id] = ctx
        threading.Thread(target=self._run, args=(ctx, method, handler, params), name=f"req-{method}", daemon=True).start()

    def _handle_cancel(self, request_id: str, params: dict[str, Any]) -> None:
        target = params.get("target")
        if not isinstance(target, str):
            self._error(request_id, "INVALID_PARAMS", "缺少要取消的請求編號")
            return
        with self._active_lock:
            ctx = self._active.get(target)
        if ctx is not None:
            ctx._cancel.set()
        self.send({"id": request_id, "result": {"found": ctx is not None}})

    def _cancel_all(self) -> None:
        with self._active_lock:
            for ctx in self._active.values():
                ctx._cancel.set()

    def _run(self, ctx: Context, method: str, handler: Handler, params: dict[str, Any]) -> None:
        started = time.perf_counter()
        try:
            result = handler(ctx, params)
            self.send({"id": ctx.request_id, "result": result})
            log.info("method=%s ok elapsed_ms=%d", method, (time.perf_counter() - started) * 1000)
        except EngineError as e:
            log.info("method=%s error=%s elapsed_ms=%d", method, e.code, (time.perf_counter() - started) * 1000)
            self._error(ctx.request_id, e.code, e.message)
        except Exception as e:  # noqa: BLE001 - the loop must survive handler bugs
            # Type and stack frames only: exception messages from ML
            # libraries can echo their inputs (paths, text).
            frames = "".join(traceback.format_tb(e.__traceback__))
            log.error("method=%s failed with %s\n%s", method, type(e).__name__, frames)
            self._error(ctx.request_id, "INTERNAL", "AI 引擎發生未預期的錯誤，詳細資訊已寫入記錄檔")
        finally:
            with self._active_lock:
                self._active.pop(ctx.request_id, None)


def require(params: dict[str, Any], key: str, kind: type) -> Any:
    value = params.get(key)
    # bool is a subclass of int: reject True where a number is expected.
    if not isinstance(value, kind) or (isinstance(value, bool) and kind is not bool):
        raise invalid_params(key)
    return value
