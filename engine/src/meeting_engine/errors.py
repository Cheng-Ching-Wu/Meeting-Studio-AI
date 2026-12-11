"""Errors that cross the protocol boundary.

`code` is stable and machine-readable; `message` is shown to the user in
Traditional Chinese and must never contain transcript text or credentials.
"""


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
