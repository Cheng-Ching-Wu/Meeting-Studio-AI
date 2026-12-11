import io
import json
import threading
import time

from meeting_engine.errors import EngineError
from meeting_engine.protocol import Server
from meeting_engine.system import binary_compatible


def run(lines, handlers, wait=0.3):
    out = io.StringIO()
    server = Server(out, handlers)
    server.serve(io.StringIO("".join(l + "\n" for l in lines)))
    time.sleep(wait)
    return [json.loads(l) for l in out.getvalue().splitlines()]


def by_id(msgs, rid):
    return [m for m in msgs if m.get("id") == rid and "event" not in m]


def test_result_and_errors():
    def boom(_c, _p):
        raise RuntimeError("secret transcript text")

    def refuse(_c, _p):
        raise EngineError("MODEL_MISSING", "找不到模型")

    msgs = run(
        [
            '{"id":"a","method":"echo","params":{"x":1}}',
            '{"id":"b","method":"boom"}',
            '{"id":"c","method":"refuse"}',
            '{"id":"d","method":"missing"}',
            "garbage",
            '{"id":"e","method":"echo","params":[1]}',
        ],
        {"echo": lambda _c, p: p, "boom": boom, "refuse": refuse},
    )
    assert by_id(msgs, "a")[0]["result"] == {"x": 1}
    err = by_id(msgs, "b")[0]["error"]
    assert err["code"] == "INTERNAL" and "secret" not in err["message"]
    assert by_id(msgs, "c")[0]["error"] == {"code": "MODEL_MISSING", "message": "找不到模型"}
    assert by_id(msgs, "d")[0]["error"]["code"] == "UNKNOWN_METHOD"
    assert by_id(msgs, None)[0]["error"]["code"] == "BAD_JSON"
    assert by_id(msgs, "e")[0]["error"]["code"] == "INVALID_PARAMS"


def test_cancel_and_progress():
    started = threading.Event()

    def slow(ctx, _p):
        ctx.emit("progress", {"stage": "start"})
        started.set()
        for _ in range(200):
            ctx.check_cancelled()
            time.sleep(0.01)
        return "finished"

    class Feed(io.StringIO):
        def __iter__(self):
            yield '{"id":"s","method":"slow"}\n'
            started.wait(2)
            yield '{"id":"k","method":"cancel","params":{"target":"s"}}\n'
            yield '{"id":"q","method":"shutdown"}\n'

    out = io.StringIO()
    Server(out, {"slow": slow}).serve(Feed())
    msgs = [json.loads(l) for l in out.getvalue().splitlines()]
    assert {"event": "progress", "id": "s", "data": {"stage": "start"}} in msgs
    assert by_id(msgs, "k")[0]["result"] == {"found": True}
    assert by_id(msgs, "s")[0]["error"]["code"] == "CANCELLED"
    assert by_id(msgs, "q")[0]["result"] == {"stopping": True}


def test_binary_compatible():
    arch = ["sm_75", "sm_80", "sm_86", "sm_90", "sm_120"]
    assert binary_compatible(8, 9, arch)  # Ada runs sm_86 code
    assert binary_compatible(12, 0, arch)
    assert not binary_compatible(6, 1, arch)
    assert not binary_compatible(10, 0, ["sm_90", "sm_120"])


def test_exclusive_serializes_and_cancels_waiters():
    inside = threading.Event()
    release = threading.Event()
    order = []

    def heavy(ctx, p):
        with ctx.exclusive():
            order.append(p["n"])
            inside.set()
            release.wait(2)
        return p["n"]

    class Feed(io.StringIO):
        def __iter__(self):
            yield '{"id":"h1","method":"heavy","params":{"n":1}}\n'
            inside.wait(2)
            yield '{"id":"h2","method":"heavy","params":{"n":2}}\n'
            time.sleep(0.5)  # h2 is now waiting for the lock
            yield '{"id":"k","method":"cancel","params":{"target":"h2"}}\n'
            time.sleep(0.5)
            release.set()
            time.sleep(0.2)
            yield '{"id":"q","method":"shutdown"}\n'

    out = io.StringIO()
    Server(out, {"heavy": heavy}).serve(Feed())
    msgs = [json.loads(l) for l in out.getvalue().splitlines()]
    assert {"event": "progress", "id": "h2", "data": {"stage": "queued"}} in msgs
    assert by_id(msgs, "h2")[0]["error"]["code"] == "CANCELLED"
    assert by_id(msgs, "h1")[0]["result"] == 1
    assert order == [1]
