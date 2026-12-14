"""Pipeline logic that needs no models: audio reading, chunking, text
normalisation, alignment units, speaker assignment and smoothing,
hallucination flags and missed-speech detection."""

import wave

import numpy as np
import pytest

from meeting_engine import audio as A
from meeting_engine.align import script_language, split_units
from meeting_engine.assemble import (
    Intervals,
    Turns,
    assemble_segments,
    hallucination,
    missed_regions,
    smooth,
    split_by_speaker,
)
from meeting_engine.errors import EngineError
from meeting_engine.textnorm import Dictionary, normalize


# -- audio -------------------------------------------------------------------


def write_wav(path, samples, rate=16000, channels=1):
    with wave.open(str(path), "wb") as w:
        w.setnchannels(channels)
        w.setsampwidth(2)
        w.setframerate(rate)
        w.writeframes(np.asarray(samples, dtype="<i2").tobytes())


def test_wav_reads_slices(tmp_path):
    p = tmp_path / "a.wav"
    x = (np.arange(32000) % 1000).astype("<i2")
    write_wav(p, x)
    w = A.Wav(p)
    assert len(w) == 32000 and w.seconds == 2.0
    piece = w.read(0.5, 1.0)
    assert piece.dtype == np.float32 and piece.size == 8000
    assert piece[0] == pytest.approx(x[8000] / 32768)
    assert w.read(1.9, 5.0).size == 1600  # clipped at the end
    assert w.read(3.0, 4.0).size == 0


def test_wav_rejects_wrong_format(tmp_path):
    p = tmp_path / "s.wav"
    write_wav(p, np.zeros(100), rate=44100)
    with pytest.raises(EngineError) as e:
        A.Wav(p)
    assert e.value.code == "AUDIO_INVALID"
    (tmp_path / "x.wav").write_bytes(b"not a wav file at all")
    with pytest.raises(EngineError):
        A.Wav(tmp_path / "x.wav")


def test_chunks_respect_the_window():
    regions = [(0.0, 5.0), (6.0, 20.0), (21.0, 29.0), (31.0, 40.0), (41.0, 100.0)]
    assert A.build_chunks(regions) == [(0.0, 29.0), (31.0, 40.0), (41.0, 100.0)]
    assert A.split_long([(0.0, 70.0)], 30.0) == [(0.0, 70 / 3), (70 / 3, 140 / 3), (140 / 3, 70.0)]
    assert A.merge_regions([(5, 6), (0, 1), (1.02, 2)], gap=0.05) == [(0, 2), (5, 6)]


# -- text --------------------------------------------------------------------


def test_opencc_with_protection_and_rules():
    d = Dictionary.from_params(
        {
            "protect": ["台湾大哥大"],
            "replace": [
                {"term": "皮亞諾", "replacement": "Pianote"},
                {"term": "k8s", "replacement": "Kubernetes", "wholeWord": True},
            ],
        }
    )
    out = normalize("台湾大哥大的软件 https://a.tw/软件 皮亚诺 k8s k8sx", d)
    # protected term untouched, URL untouched, rule applied after conversion,
    # whole-word rule skips "k8sx"
    assert out == "台湾大哥大的軟體 https://a.tw/软件 Pianote Kubernetes k8sx"


def test_replacement_rules_never_touch_protected_terms():
    d = Dictionary.from_params({"protect": ["Meeting Studio"], "replace": [{"term": "Studio", "replacement": "工作室"}]})
    assert normalize("Meeting Studio 與 Studio", d) == "Meeting Studio 與 工作室"


def test_case_and_longest_rule_first():
    d = Dictionary.from_params(
        {
            "replace": [
                {"term": "large v3", "replacement": "Large-v3"},
                {"term": "large v3 turbo", "replacement": "Large-v3 Turbo"},
                {"term": "GPU", "replacement": "顯示卡", "caseSensitive": True},
            ]
        }
    )
    assert normalize("LARGE V3 turbo 和 gpu GPU", d) == "Large-v3 Turbo 和 gpu 顯示卡"


def test_no_conversion_when_asked():
    assert normalize("软件", Dictionary(), convert=False) == "软件"


def test_dictionary_params_are_checked():
    for bad in ({"protect": [1]}, {"replace": [{"term": "a"}]}, {"replace": "x"}, []):
        with pytest.raises(EngineError):
            Dictionary.from_params(bad)


# -- alignment units ---------------------------------------------------------


@pytest.mark.parametrize(
    "text",
    ["大家好，今天討論 Kubernetes 的部署。", " Hello, world! It's fine.", "第3季 OK嗎？", "（備註）好"],
)
def test_units_rebuild_the_text(text):
    units = split_units(text)
    assert "".join(u.text for u in units) == text.rstrip()
    assert all(u.chars for u in units)


def test_units_split_cjk_by_character_and_latin_by_word():
    units = split_units("今天用 GPU 跑，it's ok")
    assert [u.text for u in units] == ["今", "天", "用", " GPU", " 跑，", "it's", " ok"]
    assert units[3].chars == list("gpu")


def test_script_language():
    assert script_language("大家好") == "zh"
    assert script_language("hello there") == "en"
    assert script_language("今天 deploy 一下") == "zh"
    assert script_language("ありがとう") == "ja"
    assert script_language("안녕하세요") == "ko"
    assert script_language("123 ...") is None


# -- assembly ----------------------------------------------------------------


def words(*spec):
    return [{"start": s, "end": e, "word": w} for s, e, w in spec]


def test_hallucination_flags():
    assert hallucination("请不吝点赞 订阅 转发 打赏支持明镜与点点栏目", 1.2) == "boilerplate"
    assert hallucination("我們討論訂閱制的價格", 1.2) is None  # one weak phrase is real talk
    assert hallucination("好好好好好好好好", 3.1) == "repetition"
    assert hallucination("正常的一句話", 1.5) is None


def test_turns_overlap_and_nearest():
    t = Turns([[0, 5, "A"], [5, 9, "B"], [12, 15, "A"]])
    assert t.speaker_at(4.0, 6.5) == "B"
    assert t.speaker_at(9.5, 10.0) == "B"  # nobody: nearest
    assert t.speaker_at(11.5, 11.8) == "A"
    assert Turns([]).speaker_at(0, 1) is None


def test_split_and_smooth():
    segs = [
        {
            "start": 0.0,
            "end": 6.0,
            "text": "",
            "words": words((0.0, 1.0, "今天"), (1.0, 2.0, "我們"), (2.0, 2.3, "老"), (2.3, 4.0, "來看"), (4.0, 6.0, "進度")),
        }
    ]
    turns = Turns([[0, 2.0, "A"], [2.0, 2.3, "B"], [2.3, 6.0, "A"]])
    pieces = split_by_speaker(segs, turns)
    assert [p.speaker for p in pieces] == ["A", "B", "A"]
    pieces, folded = smooth(pieces)
    assert folded == 1
    assert len(pieces) == 1 and pieces[0].speaker == "A" and pieces[0].text == "今天我們老來看進度"


def test_real_turn_change_is_kept():
    segs = [
        {
            "start": 0.0,
            "end": 8.0,
            "text": "",
            "words": words((0.0, 2.0, "我覺得可以"), (2.0, 4.0, "上線"), (4.0, 6.0, "不行還要"), (6.0, 8.0, "再測")),
        }
    ]
    pieces, folded = smooth(split_by_speaker(segs, Turns([[0, 4, "A"], [4, 8, "B"]])))
    assert folded == 0 and [(p.speaker, p.text) for p in pieces] == [("A", "我覺得可以上線"), ("B", "不行還要再測")]


def test_missed_regions_need_length_and_level():
    covered = [(0.0, 10.0), (20.0, 30.0)]
    sensitive = [[0.0, 12.0], [14.0, 19.0], [25.0, 26.0]]
    loud = lambda s, e: -20.0  # noqa: E731
    quiet = lambda s, e: -58.0  # noqa: E731
    assert missed_regions(sensitive, covered, loud, -60.0) == [(14.0, 19.0)]  # 10-12 is too short
    assert missed_regions(sensitive, covered, quiet, -60.0) == []


def test_intervals():
    iv = Intervals([[0, 2], [1, 3], [5, 6]])
    assert iv.spans == [(0, 3), (5, 6)]
    assert iv.overlap(2, 5.5) == pytest.approx(1.5)
    assert iv.uncovered(-1, 7) == [(-1, 0), (3, 5), (6, 7)]


def test_assemble_end_to_end():
    asr = {
        "language": "zh",
        "mode": "zh",
        "noiseFloorDb": -60.0,
        "sensitive": [[0.0, 6.0], [10.0, 15.0]],
        "segments": [
            {"start": 0.0, "end": 3.0, "text": "我们讨论软件", "words": words((0, 1.5, "我们"), (1.5, 3.0, "讨论软件")), "avgLogprob": -0.2, "noSpeechProb": 0.01, "compressionRatio": 1.1},
            {"start": 3.0, "end": 6.0, "text": "字幕由某某提供", "words": [], "avgLogprob": -0.9, "noSpeechProb": 0.5, "compressionRatio": 1.0},
        ],
    }
    diar = {"turns": [[0, 3, "SPEAKER_01"], [3, 6, "SPEAKER_00"]], "overlaps": [[2.0, 3.0]]}
    out = assemble_segments(asr, diar, Dictionary(), lambda s, e: -20.0)
    segs = out["segments"]
    assert [s["normalizedText"] for s in segs] == ["我們討論軟體", "字幕由某某提供", "", ""]
    assert segs[0]["rawText"] == "我们讨论软件" and segs[0]["speaker"] == "SPEAKER_01"
    assert segs[0]["overlap"] is True  # 1 s of 3 s inside an overlap region
    assert segs[1]["flags"] == {"hallucination": "boilerplate"}
    # 3-6 s holds only a flagged segment and 10-15 s nothing: both count as
    # possibly missed (a flagged segment does not cover speech)
    assert segs[2]["flags"] == {"possibleMissed": True} and (segs[2]["start"], segs[2]["end"]) == (3.0, 6.0)
    assert (segs[3]["start"], segs[3]["end"]) == (10.0, 15.0)
    assert out["speakers"] == ["SPEAKER_01", "SPEAKER_00"]
    assert out["stats"]["missedRegions"] == 2


def test_assemble_without_diarization_is_one_speaker():
    asr = {"language": "en", "segments": [{"start": 0, "end": 2, "text": " Hi all", "words": words((0, 1, " Hi"), (1, 2, " all"))}]}
    out = assemble_segments(asr, None, Dictionary(), lambda s, e: -90.0)
    assert out["speakers"] == ["SPEAKER_00"]
    assert out["segments"][0]["rawText"] == "Hi all"


def test_japanese_is_not_converted():
    asr = {"language": "ja", "segments": [{"start": 0, "end": 2, "text": "会议", "words": []}]}
    out = assemble_segments(asr, None, Dictionary(), lambda s, e: -90.0)
    assert out["segments"][0]["normalizedText"] == "会议"


def test_normalize_texts_keeps_japanese_unconverted():
    from meeting_engine.assemble import normalize_texts

    r = normalize_texts(None, {"texts": ["这是测试", "これは学习です"], "dictionary": {"replace": [{"term": "測試", "replacement": "試驗"}]}})
    assert r["texts"][0] == "這是試驗"
    assert r["texts"][1] == "これは学习です"


def test_range_segments_clamp_normalise_and_flag():
    from meeting_engine.transcribe import range_segments

    raw = [
        {"start": 9.8, "end": 12.0, "text": " 这是测试 ", "avgLogprob": -0.2, "noSpeechProb": 0.1},
        {"start": 12.0, "end": 12.5, "text": "  "},
        {"start": 13.0, "end": 15.6, "text": "字幕由 Amara.org 社区提供", "compressionRatio": 1.2},
    ]
    dictionary = Dictionary.from_params({"replace": [{"term": "測試", "replacement": "試驗"}]})
    out = range_segments(raw, 10.0, 15.0, dictionary, True)
    assert [(s["start"], s["end"]) for s in out] == [(10.0, 12.0), (13.0, 15.0)]
    assert out[0]["rawText"] == "这是测试"
    assert out[0]["normalizedText"] == "這是試驗"
    assert out[0]["flags"] == {}
    assert out[1]["flags"] == {"hallucination": "boilerplate"}


def test_transcribe_range_rejects_bad_ranges(tmp_path, monkeypatch):
    from meeting_engine import transcribe as T

    monkeypatch.setattr(T, "meeting_file", lambda p, *_a, **_k: p)
    monkeypatch.setattr(T, "model_path", lambda p, *_a, **_k: p)
    base = {"audio": "a.wav", "model": "m", "language": "zh"}
    for bad in ({"start": 5, "end": 5}, {"start": -1, "end": 2}, {"start": 0, "end": 601}, {"start": True, "end": 3}):
        with pytest.raises(EngineError):
            T.transcribe_range(None, {**base, **bad})
