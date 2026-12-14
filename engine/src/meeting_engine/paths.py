"""Paths the app hands to the engine.

The engine only touches two folders, both configured by the app when it
starts the process: the models folder (read) and the meetings folder (read
and write, for a meeting's work files). Anything else is refused.
"""

from __future__ import annotations

import json
import os
from pathlib import Path
from typing import Any

from .errors import EngineError, invalid_params


def _root(var: str) -> Path:
    root = os.environ.get(var)
    if not root:
        raise EngineError("CONFIG", "AI 引擎缺少必要的資料夾設定")
    return Path(root).resolve()


def _within(raw: str, root: Path, name: str) -> Path:
    path = Path(raw).resolve()
    if not path.is_relative_to(root):
        raise invalid_params(name)
    return path


def model_path(raw: str, name: str = "path") -> Path:
    """A downloaded model folder inside MEETING_ENGINE_MODELS_DIR."""
    path = _within(raw, _root("MEETING_ENGINE_MODELS_DIR"), name)
    if not path.is_dir():
        raise invalid_params(name)
    return path


def meeting_file(raw: str, name: str, *, must_exist: bool) -> Path:
    """A file in a meeting folder inside MEETING_ENGINE_MEETINGS_DIR."""
    path = _within(raw, _root("MEETING_ENGINE_MEETINGS_DIR"), name)
    if must_exist and not path.is_file():
        raise invalid_params(name)
    if not must_exist and not path.parent.is_dir():
        raise invalid_params(name)
    return path


def read_json(path: Path) -> Any:
    with open(path, encoding="utf-8") as f:
        return json.load(f)


def write_json(path: Path, data: Any) -> None:
    """Write atomically: readers see the old file or the new one, never half."""
    tmp = path.with_name(path.name + ".tmp")
    with open(tmp, "w", encoding="utf-8") as f:
        json.dump(data, f, ensure_ascii=False, separators=(",", ":"))
    os.replace(tmp, path)
