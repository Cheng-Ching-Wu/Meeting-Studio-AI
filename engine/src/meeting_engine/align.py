"""`align`: word / character timestamps by CTC forced alignment with a
wav2vec2 model (F-05).

WhisperX's `align()` is not used: it splits sentences with nltk punkt and
downloads punkt from the internet when it is missing, which the engine must
never do. The alignment itself (wav2vec2 emissions + CTC forced alignment)
is the same method, done here one segment at a time from the memory-mapped
audio.

Segments whose script has no alignment model (or that fail to align) keep
the word timestamps Whisper produced; nothing is lost, only less precise.
"""

from __future__ import annotations

import json
import time
import unicodedata
from dataclasses import dataclass, field
from pathlib import Path
from typing import Any

import numpy as np

from . import audio as A
from .device import VramPeak, release, resolve, torch_device
from .errors import classify, invalid_params
from .paths import meeting_file, model_path, read_json, write_json
from .protocol import Context, require

ALIGN_LANGUAGES = ("zh", "en")
MIN_SAMPLES = 400  # wav2vec2's shortest input


def script_language(text: str) -> str | None:
    """Language of a segment by its script: what decides which alignment
    model can read it. Mixed meetings carry no per-segment language from
    Whisper, and the script is what matters here anyway."""
    has_cjk = has_latin = False
    for ch in text:
        o = ord(ch)
        if 0x3040 <= o <= 0x30FF:
            return "ja"
        if 0xAC00 <= o <= 0xD7AF or 0x1100 <= o <= 0x11FF:
            return "ko"
        if 0x4E00 <= o <= 0x9FFF or 0x3400 <= o <= 0x4DBF:
            has_cjk = True
        elif ch.isascii() and ch.isalpha():
            has_latin = True
    if has_cjk:
        return "zh"
    if has_latin:
        return "en"
    return None


def _is_punct(ch: str) -> bool:
    return unicodedata.category(ch)[0] in "PSZC"


def _is_cjk(ch: str) -> bool:
    o = ord(ch)
    return 0x4E00 <= o <= 0x9FFF or 0x3400 <= o <= 0x4DBF or 0xF900 <= o <= 0xFAFF


@dataclass
class Unit:
    """One timed unit: a CJK character or a run of letters / digits.
    `text` carries the spacing and punctuation around it, so joining every
    unit's text gives back the segment text."""

    text: str
    chars: list[str] = field(default_factory=list)


def split_units(text: str) -> list[Unit]:
    units: list[Unit] = []
    pending = ""  # whitespace / punctuation waiting for the next unit
    i = 0
    n = len(text)
    while i < n:
        ch = text[i]
        if ch.isspace():
            pending += ch
            i += 1
            continue
        if _is_punct(ch) and not (ch == "'" and units and i + 1 < n and text[i + 1].isalpha()):
            # Punctuation belongs to the unit before it, unless a space came first.
            if units and not pending:
                units[-1].text += ch
            else:
                pending += ch
            i += 1
            continue
        if _is_cjk(ch):
            units.append(Unit(pending + ch, [ch]))
            pending = ""
            i += 1
            continue
        # A run of letters / digits (and inner apostrophes): one word.
        j = i
        while j < n and not text[j].isspace() and not _is_cjk(text[j]) and (not _is_punct(text[j]) or (text[j] == "'" and j + 1 < n and text[j + 1].isalpha())):
            j += 1
        word = text[i:j]
        units.append(Unit(pending + word, list(word.lower())))
        pending = ""
        i = j
    if pending and units:
        units[-1].text += pending.rstrip()
    return units


class Aligner:
    def __init__(self, model_dir: Path, device: Any, torch: Any):
        from transformers import Wav2Vec2ForCTC

        self.torch = torch
        self.device = device
        self.model = Wav2Vec2ForCTC.from_pretrained(str(model_dir), local_files_only=True).to(device).eval()
        with open(model_dir / "vocab.json", encoding="utf-8") as f:
            vocab = json.load(f)
        self.vocab = {k.lower(): v for k, v in vocab.items()}
        self.blank = self.vocab.get("<pad>", self.vocab.get("[pad]", 0))
        self.wildcard = max(self.vocab.values()) + 1
        self._t2s = None

    def token(self, ch: str) -> int:
        if ch in self.vocab:
            return self.vocab[ch]
        if _is_cjk(ch):
            # Whisper sometimes writes Traditional characters; the Chinese
            # model's vocabulary is Simplified.
            if self._t2s is None:
                import opencc

                self._t2s = opencc.OpenCC("t2s")
            simple = self._t2s.convert(ch)
            if len(simple) == 1 and simple in self.vocab:
                return self.vocab[simple]
        return self.wildcard

    def align(self, wav: A.Wav, seg: dict[str, Any]) -> list[dict[str, Any]] | None:
        torch = self.torch
        from torchaudio.functional import forced_align, merge_tokens

        units = split_units(seg["text"])
        tokens: list[int] = []
        owner: list[int] = []  # unit index per token; -1 for word separators
        separator = self.vocab.get("|")
        for ui, u in enumerate(units):
            # wav2vec2 models with a word delimiter expect it between words.
            if separator is not None and tokens and u.text[:1].isspace():
                tokens.append(separator)
                owner.append(-1)
            for ch in u.chars:
                tokens.append(self.token(ch))
                owner.append(ui)
        if not tokens or all(t in (self.wildcard, separator) for t in tokens):
            return None
        piece = wav.read(seg["start"], seg["end"])
        if piece.size == 0:
            return None
        if piece.size < MIN_SAMPLES:
            piece = np.pad(piece, (0, MIN_SAMPLES - piece.size))
        with torch.inference_mode():
            logits = self.model(torch.from_numpy(piece)[None].to(self.device)).logits
            emission = torch.log_softmax(logits.float(), dim=-1)[0].cpu()
        if self.wildcard in tokens:
            mask = torch.ones(emission.size(1), dtype=torch.bool)
            mask[self.blank] = False
            emission = torch.cat([emission, emission[:, mask].max(dim=1).values[:, None]], dim=1)
        frames = emission.size(0)
        repeats = sum(1 for a, b in zip(tokens, tokens[1:]) if a == b)
        if frames < len(tokens) + repeats:
            return None
        try:
            labels, scores = forced_align(emission[None], torch.tensor([tokens], dtype=torch.int32), blank=self.blank)
        except RuntimeError:
            return None
        spans = merge_tokens(labels[0], scores[0].exp(), blank=self.blank)
        if len(spans) != len(tokens):
            return None
        frame_s = piece.size / A.SAMPLE_RATE / frames
        start = seg["start"]
        words: list[dict[str, Any]] = []
        for ui, u in enumerate(units):
            mine = [sp for sp, o in zip(spans, owner) if o == ui]
            if not mine:
                continue
            words.append(
                {
                    "start": round(start + mine[0].start * frame_s, 3),
                    "end": round(start + mine[-1].end * frame_s, 3),
                    "word": u.text,
                    "p": round(sum(sp.score for sp in mine) / len(mine), 3),
                }
            )
        return words


def align(ctx: Context, params: dict[str, Any]) -> dict[str, Any]:
    audio_path = meeting_file(require(params, "audio", str), "audio", must_exist=True)
    asr_path = meeting_file(require(params, "asr", str), "asr", must_exist=True)
    out_path = meeting_file(require(params, "out", str), "out", must_exist=False)
    raw_models = params.get("models") or {}
    if not isinstance(raw_models, dict):
        raise invalid_params("models")
    models = {}
    for lang, p in raw_models.items():
        if lang not in ALIGN_LANGUAGES or not isinstance(p, str):
            raise invalid_params("models")
        models[lang] = model_path(p, "models")

    with ctx.exclusive():
        device, index, torch = resolve(params)
        dev = torch_device(torch, device, index)
        data = read_json(asr_path)
        segments: list[dict[str, Any]] = data["segments"]
        wav = A.Wav(audio_path)
        langs = [script_language(s["text"]) for s in segments]
        stats: dict[str, Any] = {"aligned": 0, "failed": 0, "noModel": 0, "byLanguage": {}}
        total = sum(1 for lang in langs if lang in models)
        done = 0
        last_emit = 0.0
        timings: dict[str, int] = {"loadMs": 0, "runMs": 0}
        with VramPeak(torch, device, index) as vram:
            for lang in ALIGN_LANGUAGES:
                todo = [i for i, sl in enumerate(langs) if sl == lang]
                if not todo or lang not in models:
                    continue
                ctx.emit("progress", {"stage": "load_model", "language": lang})
                aligner = None
                try:
                    started = time.perf_counter()
                    try:
                        aligner = Aligner(models[lang], dev, torch)
                    except Exception as e:  # noqa: BLE001
                        raise classify(e, device, "load") from e
                    timings["loadMs"] += round((time.perf_counter() - started) * 1000)
                    started = time.perf_counter()
                    for i in todo:
                        ctx.check_cancelled()
                        try:
                            words = aligner.align(wav, segments[i])
                        except Exception as e:  # noqa: BLE001
                            raise classify(e, device, "run") from e
                        if words:
                            segments[i]["words"] = words
                            segments[i]["aligned"] = lang
                            stats["aligned"] += 1
                            stats["byLanguage"][lang] = stats["byLanguage"].get(lang, 0) + 1
                        else:
                            stats["failed"] += 1
                        done += 1
                        if time.monotonic() - last_emit >= 0.5:
                            last_emit = time.monotonic()
                            ctx.emit("progress", {"stage": "align", "done": done, "total": total})
                    timings["runMs"] += round((time.perf_counter() - started) * 1000)
                finally:
                    del aligner
                    release(torch, device)
        stats["noModel"] = sum(1 for sl in langs if sl not in models)
        write_json(out_path, data)
        return {**stats, "segments": len(segments), "device": device, "vramUsedBytes": vram.used_bytes, **timings}
