"""Errors that cross the protocol boundary.

`code` is stable and machine-readable; `message` is shown to the user in
Traditional Chinese and must never contain transcript text or credentials.
"""

import logging
import traceback
from pathlib import PurePath

log = logging.getLogger("engine.errors")


class EngineError(Exception):
    def __init__(self, code: str, message: str):
        super().__init__(message)
        self.code = code
        self.message = message


class Cancelled(EngineError):
    def __init__(self) -> None:
        super().__init__("CANCELLED", "已取消")


def invalid_params(detail: str) -> EngineError:
    return EngineError("INVALID_PARAMS", f"參數不正確：{detail}")


def is_oom(e: BaseException) -> bool:
    text = str(e).lower()
    return "out of memory" in text or type(e).__name__ == "OutOfMemoryError"


def out_of_memory(device: str) -> EngineError:
    if device == "cuda":
        return EngineError(
            "OUT_OF_MEMORY",
            "顯示記憶體不足。請關閉其他佔用顯示卡的程式後重試，或改用較小的模型或 CPU",
        )
    return EngineError("OUT_OF_MEMORY", "記憶體不足。請關閉其他程式後重試，或改用較小的模型")


def classify(e: Exception, device: str, failed: str) -> EngineError:
    """Turn a library exception into a user-facing error without echoing
    its message (it may contain paths or text)."""
    if isinstance(e, EngineError):
        return e
    if is_oom(e):
        return out_of_memory(device)
    # Exception type and code locations only: the message may hold text.
    frames = traceback.extract_tb(e.__traceback__)[-4:]
    where = " <- ".join(f"{PurePath(f.filename).name}:{f.lineno}" for f in reversed(frames))
    log.error("%s failed: %s at %s", failed, type(e).__name__, where)
    return EngineError("MODEL_LOAD_FAILED" if failed == "load" else "INFERENCE_FAILED", _FAILED[failed])


_FAILED = {
    "load": "模型無法載入，檔案可能不完整，請到「模型管理」執行校驗或重新下載",
    "run": "AI 引擎處理音訊時發生錯誤，詳細資訊已寫入記錄檔",
}
