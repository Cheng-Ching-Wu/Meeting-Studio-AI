//! Cloud words → transcript segments, following the engine's `assemble.py`
//! where it applies:
//!
//! 1. Words are cut into sentences (end punctuation, long pauses, length
//!    caps); a provider's speaker turn can run for minutes, so turns alone
//!    are too long to read and edit.
//! 2. A sentence is split where the speaker changes; fragments shorter than
//!    about a second or two characters are folded into a neighbour from the
//!    same sentence (`smooth`, as in the engine).
//! 3. Known subtitle boilerplate is flagged, never deleted.
//! 4. Text is normalised (OpenCC s2twp + dictionary); the raw text is kept.
//!
//! "Possible missed speech" needs the engine's VAD and is left out
//! (docs/CLOUD_DEFAULT_PLAN.md §9).

use serde_json::{Map, Value, json};

use super::{Recognition, Word};
use crate::meetings::store::{SegmentOut, TranscriptFile};
use crate::textnorm::{self, Dictionary};

const FRAGMENT_MS: u64 = 1000;
const FRAGMENT_CHARS: usize = 2;
/// A pause this long always starts a new sentence.
const PAUSE_MS: u64 = 1500;
/// Past this length a sentence ends at the next comma…
const SOFT_MAX_MS: u64 = 15_000;
/// …and past this one at the next word.
const HARD_MAX_MS: u64 = 30_000;
const SINGLE_SPEAKER: &str = "SPEAKER_00";

const STRONG_PHRASES: &[&str] = &[
    "字幕由", "字幕提供", "字幕製作", "字幕制作", "字幕志願者", "字幕志愿者",
    "明鏡", "明镜", "點點欄目", "点点栏目", "請不吝", "请不吝", "amara.org",
];
const WEAK_PHRASES: &[&str] = &[
    "訂閱", "订阅", "點讚", "點贊", "点赞", "轉發", "转发", "打賞", "打赏",
    "感謝觀看", "感谢观看", "謝謝觀看", "谢谢观看", "thank you for watching", "subscribe",
];

fn boilerplate(text: &str) -> bool {
    let t = text.to_lowercase();
    STRONG_PHRASES.iter().any(|p| t.contains(p)) || WEAK_PHRASES.iter().filter(|p| t.contains(*p)).count() >= 2
}

fn content_chars(text: &str) -> usize {
    text.chars().filter(|c| c.is_alphanumeric()).count()
}

fn ends_sentence(text: &str) -> bool {
    let mut chars = text.trim_end().chars().rev();
    match chars.next() {
        Some('。' | '！' | '？' | '!' | '?' | '…' | '；' | ';') => true,
        // "3." inside a number is not an end; "done." is.
        Some('.') => !chars.next().is_some_and(|c| c.is_ascii_digit()),
        _ => false,
    }
}

fn ends_clause(text: &str) -> bool {
    matches!(text.trim_end().chars().next_back(), Some('，' | ',' | '、' | '：' | ':'))
}

/// Joins provider words: no space inside CJK text, one between Latin words.
fn join(words: &[&Word]) -> String {
    let mut out = String::new();
    for w in words {
        let text = w.text.trim();
        if text.is_empty() {
            continue;
        }
        let space = match (out.chars().next_back(), text.chars().next()) {
            (Some(a), Some(b)) => {
                (a.is_ascii_alphanumeric() || matches!(a, ',' | '.' | '!' | '?' | ';' | ':' | ')' | '%'))
                    && (b.is_ascii_alphanumeric() || b == '(')
            }
            _ => false,
        };
        if space {
            out.push(' ');
        }
        out.push_str(text);
    }
    out
}

fn sentences(words: &[Word]) -> Vec<Vec<&Word>> {
    let mut out: Vec<Vec<&Word>> = Vec::new();
    let mut cur: Vec<&Word> = Vec::new();
    for w in words {
        if let (Some(first), Some(prev)) = (cur.first(), cur.last()) {
            let length = w.end_ms.saturating_sub(first.start_ms);
            let cut = ends_sentence(&prev.text)
                || w.start_ms.saturating_sub(prev.end_ms) >= PAUSE_MS
                || length > HARD_MAX_MS
                || (length > SOFT_MAX_MS && ends_clause(&prev.text));
            if cut {
                out.push(std::mem::take(&mut cur));
            }
        }
        cur.push(w);
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

struct Piece<'a> {
    speaker: String,
    words: Vec<&'a Word>,
}

impl Piece<'_> {
    fn start(&self) -> u64 {
        self.words[0].start_ms
    }
    fn end(&self) -> u64 {
        self.words[self.words.len() - 1].end_ms
    }
    fn short(&self) -> bool {
        self.end() - self.start() < FRAGMENT_MS || content_chars(&join(&self.words)) < FRAGMENT_CHARS
    }
}

fn split_by_speaker<'a>(sentence: &[&'a Word], speaker: &dyn Fn(&Word) -> String) -> Vec<Piece<'a>> {
    let mut pieces: Vec<Piece> = Vec::new();
    for w in sentence {
        let spk = speaker(w);
        match pieces.last_mut() {
            Some(p) if p.speaker == spk => p.words.push(w),
            _ => pieces.push(Piece { speaker: spk, words: vec![w] }),
        }
    }
    pieces
}

/// Fold fragments into the longer neighbour, then join neighbours that now
/// share a speaker (the engine's `smooth`, within one sentence). Returns
/// how many fragments were folded.
fn smooth(group: &mut Vec<Piece>) -> usize {
    let mut folded = 0;
    while group.len() > 1 {
        let Some(k) = group.iter().position(Piece::short) else { break };
        let piece = group.remove(k);
        let prev_len = (k > 0).then(|| group[k - 1].end() - group[k - 1].start());
        let next_len = (k < group.len()).then(|| group[k].end() - group[k].start());
        // Ties go to the earlier piece, as `max` keeps the first in the engine.
        match (prev_len, next_len) {
            (Some(p), Some(n)) if n > p => {
                group[k].words.splice(0..0, piece.words);
            }
            (Some(_), _) => group[k - 1].words.extend(piece.words),
            (None, _) => {
                group[k].words.splice(0..0, piece.words);
            }
        }
        folded += 1;
        let mut m = 0;
        while m + 1 < group.len() {
            if group[m].speaker == group[m + 1].speaker {
                let next = group.remove(m + 1);
                group[m].words.extend(next.words);
            } else {
                m += 1;
            }
        }
    }
    folded
}

/// Our transcript from a provider's words; also the stats for the job log.
pub fn assemble(r: &Recognition, dictionary: &Dictionary) -> (TranscriptFile, Value) {
    let mut words: Vec<Word> = r.words.iter().filter(|w| !w.text.trim().is_empty()).cloned().collect();
    words.sort_by_key(|w| (w.start_ms, w.end_ms));

    // A word the provider left unlabelled goes to the speaker before it (or
    // the first one after it, at the start).
    let mut last = words.iter().find_map(|w| w.speaker.clone());
    for w in &mut words {
        match &w.speaker {
            Some(s) => last = Some(s.clone()),
            None => w.speaker = last.clone(),
        }
    }
    // Provider labels (A, B / 0, 1) → SPEAKER_00…, in order of first word;
    // without diarization everyone is one speaker.
    let mut labels: Vec<String> = Vec::new();
    for w in &words {
        if let Some(s) = &w.speaker
            && !labels.contains(s)
        {
            labels.push(s.clone());
        }
    }
    let speaker_of = |w: &Word| -> String {
        match &w.speaker {
            Some(s) => format!("SPEAKER_{:02}", labels.iter().position(|l| l == s).unwrap_or(0)),
            None => SINGLE_SPEAKER.to_string(),
        }
    };

    let language = super::our_language(r.language.as_deref());
    let convert_meeting = !matches!(language.as_deref(), Some("ja" | "ko"));
    let sentences = sentences(&words);
    let (mut split, mut folded, mut flagged) = (0, 0, 0);
    let mut segments = Vec::new();
    for sentence in &sentences {
        let mut group = split_by_speaker(sentence, &speaker_of);
        split += group.len() - 1;
        folded += smooth(&mut group);
        for p in &group {
            let raw = join(&p.words);
            let raw = raw.trim();
            if raw.is_empty() {
                continue;
            }
            let mut flags = Map::new();
            if boilerplate(raw) {
                flags.insert("hallucination".into(), json!("boilerplate"));
                flagged += 1;
            }
            let scores: Vec<f64> = p.words.iter().filter_map(|w| w.confidence).filter(|c| *c > 0.0).collect();
            // Mean word confidence as a log probability, so the "low
            // confidence" hint (avgLogprob < -1, about 37 %) still applies.
            let avg_logprob = (!scores.is_empty()).then(|| (scores.iter().sum::<f64>() / scores.len() as f64).ln());
            let convert = convert_meeting && !matches!(textnorm::script_language(raw), Some("ja" | "ko"));
            segments.push(SegmentOut {
                start: p.start() as f64 / 1000.0,
                end: p.end() as f64 / 1000.0,
                speaker: Some(p.speaker.clone()),
                raw_text: raw.to_string(),
                normalized_text: textnorm::normalize(raw, dictionary, convert),
                avg_logprob,
                no_speech_prob: None,
                overlap: false,
                flags,
            });
        }
    }

    let mut speakers: Vec<String> = Vec::new();
    for s in &segments {
        if let Some(spk) = &s.speaker
            && !speakers.contains(spk)
        {
            speakers.push(spk.clone());
        }
    }
    let stats = json!({
        "provider": r.provider.as_str(),
        "words": words.len(),
        "sentences": sentences.len(),
        "segments": segments.len(),
        "splitBySpeaker": split,
        "foldedFragments": folded,
        "hallucinationFlagged": flagged,
        "speakers": speakers.len(),
    });
    (TranscriptFile { segments, speakers }, stats)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cloud_asr::ProviderId;

    fn w(text: &str, start: u64, end: u64, speaker: Option<&str>) -> Word {
        Word { text: text.into(), start_ms: start, end_ms: end, speaker: speaker.map(str::to_string), confidence: Some(0.9) }
    }

    fn recognition(words: Vec<Word>, language: &str) -> Recognition {
        Recognition { provider: ProviderId::AssemblyAi, model: None, language: Some(language.into()), audio_ms: None, words }
    }

    #[test]
    fn sentences_become_segments_with_speakers_and_traditional_text() {
        let raw = include_str!("../../tests/fixtures/cloud_asr/assemblyai_completed.json");
        let crate::cloud_asr::Poll::Done(r) = super::super::assemblyai::parse(&serde_json::from_str(raw).unwrap()).unwrap()
        else {
            panic!()
        };
        let (t, stats) = assemble(&r, &Dictionary::default());
        let texts: Vec<_> = t.segments.iter().map(|s| (s.speaker.as_deref(), s.raw_text.as_str(), s.normalized_text.as_str())).collect();
        assert_eq!(
            texts,
            vec![
                (Some("SPEAKER_00"), "大家好，我们开始开会。", "大家好，我們開始開會。"),
                (Some("SPEAKER_01"), "好的。", "好的。"),
                (Some("SPEAKER_01"), "今天讨论API的进度。", "今天討論API的進度。"),
            ]
        );
        assert_eq!(t.speakers, vec!["SPEAKER_00", "SPEAKER_01"]);
        assert_eq!(t.segments[0].start, 0.24);
        assert_eq!(t.segments[0].end, 1.9);
        assert!(t.segments[0].avg_logprob.unwrap() < 0.0);
        assert_eq!(stats["segments"], 3);
    }

    #[test]
    fn long_turns_are_cut_at_pauses_and_length() {
        let mut words = Vec::new();
        // 40 s of words with no punctuation, then a pause.
        for i in 0..40 {
            words.push(w("字", i * 1000, i * 1000 + 900, Some("A")));
        }
        words.push(w("後", 43_000, 43_500, Some("A")));
        let (t, _) = assemble(&recognition(words, "zh"), &Dictionary::default());
        assert!(t.segments.len() >= 3, "{:?}", t.segments.iter().map(|s| (s.start, s.end)).collect::<Vec<_>>());
        assert!(t.segments.iter().all(|s| s.end - s.start <= 31.0));
        assert_eq!(t.segments.last().unwrap().raw_text, "後");
    }

    #[test]
    fn a_short_interjection_inside_a_sentence_is_folded() {
        // B's 0.3 s "嗯" in the middle of A's sentence is an overlap artefact.
        let words = vec![
            w("我們", 0, 1200, Some("A")),
            w("嗯", 1200, 1500, Some("B")),
            w("下週", 1500, 2200, Some("A")),
            w("交付。", 2200, 3000, Some("A")),
        ];
        let (t, stats) = assemble(&recognition(words, "zh"), &Dictionary::default());
        assert_eq!(t.segments.len(), 1);
        assert_eq!(t.segments[0].raw_text, "我們嗯下週交付。");
        assert_eq!(t.speakers, vec!["SPEAKER_00"]);
        assert_eq!(stats["foldedFragments"], 1);
    }

    #[test]
    fn without_diarization_everyone_is_one_speaker() {
        let words = vec![w("Hello,", 0, 400, None), w("world.", 400, 900, None), w("Next", 2600, 3000, None)];
        let (t, _) = assemble(&recognition(words, "en"), &Dictionary::default());
        assert_eq!(t.segments.len(), 2);
        assert_eq!(t.segments[0].raw_text, "Hello, world.");
        assert_eq!(t.speakers, vec![SINGLE_SPEAKER]);
    }

    #[test]
    fn boilerplate_is_flagged_and_japanese_is_not_converted() {
        let words = vec![w("字幕由某某提供。", 0, 2000, Some("A")), w("会议です。", 3000, 4500, Some("A"))];
        let (t, _) = assemble(&recognition(words, "zh"), &Dictionary::default());
        assert_eq!(t.segments[0].flags.get("hallucination"), Some(&json!("boilerplate")));
        assert_eq!(t.segments[1].normalized_text, "会议です。");
    }

    #[test]
    fn joins_latin_and_cjk() {
        let a = w("用", 0, 1, None);
        let b = w("Large-v3", 0, 1, None);
        let c = w("Turbo", 0, 1, None);
        let d = w("模型", 0, 1, None);
        assert_eq!(join(&[&a, &b, &c, &d]), "用Large-v3 Turbo模型");
        assert!(ends_sentence("好。") && ends_sentence("done.") && !ends_sentence("3.") && !ends_sentence("好，"));
    }
}
