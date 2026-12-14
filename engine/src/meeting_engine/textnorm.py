"""Text normalisation: Simplified → Traditional (Taiwan) and the user's
dictionary (F-07).

Order:
1. Protected spans (URLs, e-mail addresses, inline code, the dictionary's
   "protect" terms) are swapped for private-use placeholders, which OpenCC
   leaves alone, and put back after conversion.
2. OpenCC s2twp (phrase-level, Taiwan wording: 软件 → 軟體).
3. Replacement rules, written by the user in Traditional Chinese, so they
   run after conversion (and before the protected spans come back). Longest
   term first, so a longer rule wins over a rule for part of it.
"""

from __future__ import annotations

import re
import threading
from dataclasses import dataclass
from typing import Any

from .errors import invalid_params

_PUA_BASE = 0xE000
_PUA_MAX = 0x1800  # U+E000..U+F7FF
_AUTO_PROTECT = re.compile(
    r"`[^`\n]+`"  # inline code
    r"|(?:https?://|www\.)[^\s<>\"'，。！？、；）」』]+"  # URLs (may contain CJK paths)
    r"|[A-Za-z0-9._%+-]+@[A-Za-z0-9.-]+\.[A-Za-z]{2,}"  # e-mail
)
_WORDISH = re.compile(r"\w", re.UNICODE)

_converter = None
_converter_lock = threading.Lock()


def _opencc():
    global _converter
    with _converter_lock:
        if _converter is None:
            import opencc

            _converter = opencc.OpenCC("s2twp")
        return _converter


@dataclass(frozen=True)
class Rule:
    term: str
    replacement: str
    case_sensitive: bool = False
    whole_word: bool = False

    def pattern(self) -> re.Pattern[str]:
        body = re.escape(self.term)
        # "Whole word" only means something next to letters and digits; CJK
        # text has no word boundaries to respect.
        if self.whole_word:
            if _WORDISH.match(self.term[0]) and self.term[0].isascii():
                body = r"(?<![A-Za-z0-9_])" + body
            if _WORDISH.match(self.term[-1]) and self.term[-1].isascii():
                body = body + r"(?![A-Za-z0-9_])"
        return re.compile(body, 0 if self.case_sensitive else re.IGNORECASE)


@dataclass(frozen=True)
class Dictionary:
    protect: tuple[str, ...] = ()
    replace: tuple[Rule, ...] = ()

    @staticmethod
    def from_params(raw: Any) -> "Dictionary":
        if raw is None:
            return Dictionary()
        if not isinstance(raw, dict):
            raise invalid_params("dictionary")
        protect = raw.get("protect") or []
        replace = raw.get("replace") or []
        if not isinstance(protect, list) or not all(isinstance(t, str) and t for t in protect):
            raise invalid_params("dictionary.protect")
        rules = []
        if not isinstance(replace, list):
            raise invalid_params("dictionary.replace")
        for r in replace:
            if not isinstance(r, dict) or not isinstance(r.get("term"), str) or not r["term"]:
                raise invalid_params("dictionary.replace")
            if not isinstance(r.get("replacement"), str):
                raise invalid_params("dictionary.replace")
            rules.append(
                Rule(
                    r["term"],
                    r["replacement"],
                    bool(r.get("caseSensitive", False)),
                    bool(r.get("wholeWord", False)),
                )
            )
        # Longest first: "Large-v3 Turbo" must win over "Large-v3".
        protect.sort(key=len, reverse=True)
        rules.sort(key=lambda r: len(r.term), reverse=True)
        return Dictionary(tuple(protect), tuple(rules))


class _Protector:
    def __init__(self) -> None:
        self.saved: list[str] = []

    def hold(self, text: str) -> str:
        if len(self.saved) >= _PUA_MAX:
            return text
        self.saved.append(text)
        return chr(_PUA_BASE + len(self.saved) - 1)

    def restore(self, text: str) -> str:
        if not self.saved:
            return text
        return re.sub(
            "[-]",
            lambda m: self.saved[ord(m.group()) - _PUA_BASE] if ord(m.group()) - _PUA_BASE < len(self.saved) else m.group(),
            text,
        )


def normalize(text: str, dictionary: Dictionary, convert: bool = True) -> str:
    if not text:
        return text
    p = _Protector()
    # Text that already contains private-use characters is left as it is;
    # placeholders could not be told apart from it.
    if not re.search("[-]", text):
        for term in dictionary.protect:
            text = text.replace(term, p.hold(term)) if term in text else text
        text = _AUTO_PROTECT.sub(lambda m: p.hold(m.group()), text)
    if convert:
        text = _opencc().convert(text)
    # Replacements run while protected spans are still placeholders, so they
    # cannot change those either.
    for rule in dictionary.replace:
        text = rule.pattern().sub(lambda _m, r=rule.replacement: r, text)
    return p.restore(text)
