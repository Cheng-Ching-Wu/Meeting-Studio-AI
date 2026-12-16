//! OpenCC `s2twp`, reimplemented so cloud transcripts convert exactly like
//! the engine's (PyPI `opencc` 1.4.2), with the same dictionaries
//! (`src/textnorm_data/`, dumped from the engine; see its README).
//!
//! The algorithm follows OpenCC's C++ `Converter`:
//! 1. normalisation: the text is converted with CJK_Compatibility_Ideographs;
//! 2. segmentation (`mmseg`): forward maximum matching against the phrase
//!    dictionaries; matched phrases become their own segments, runs of
//!    unmatched characters one segment each;
//! 3. each conversion in the chain converts every segment on its own, again
//!    by forward maximum matching, taking an entry's first value.
//!
//! Dictionary groups match as in OpenCC: `union` takes the longest match of
//! any member (the first member on a tie), `short_circuit` the first member
//! that matches at all.

use std::collections::HashMap;
use std::sync::OnceLock;

struct Dict {
    map: HashMap<&'static str, &'static str>,
    max_chars: usize,
}

impl Dict {
    /// OpenCC text format: `key<TAB>value [value …]` per line.
    fn parse(text: &'static str) -> Dict {
        let mut map = HashMap::new();
        let mut max_chars = 0;
        for line in text.lines() {
            let line = line.trim_end_matches('\r');
            let Some((key, values)) = line.split_once('\t') else { continue };
            let Some(first) = values.split(' ').find(|v| !v.is_empty()) else { continue };
            if key.is_empty() {
                continue;
            }
            max_chars = max_chars.max(key.chars().count());
            map.entry(key).or_insert(first);
        }
        Dict { map, max_chars }
    }

    /// Longest key that `text` starts with: (its byte length, the value).
    fn match_prefix(&self, text: &str) -> Option<(usize, &'static str)> {
        let ends: Vec<usize> = text.char_indices().skip(1).map(|(i, _)| i).chain([text.len()]).take(self.max_chars).collect();
        ends.iter().rev().find_map(|&end| self.map.get(&text[..end]).map(|v| (end, *v)))
    }
}

enum Matcher {
    One(&'static Dict),
    Union(Vec<Matcher>),
    ShortCircuit(Vec<Matcher>),
}

impl Matcher {
    fn match_prefix(&self, text: &str) -> Option<(usize, &'static str)> {
        match self {
            Matcher::One(d) => d.match_prefix(text),
            Matcher::Union(ms) => ms.iter().filter_map(|m| m.match_prefix(text)).fold(None, |best, cur| match best {
                Some((len, _)) if len >= cur.0 => best,
                _ => Some(cur),
            }),
            Matcher::ShortCircuit(ms) => ms.iter().find_map(|m| m.match_prefix(text)),
        }
    }

    /// Forward maximum matching; unmatched characters are copied.
    fn convert(&self, text: &str) -> String {
        let mut out = String::with_capacity(text.len());
        let mut at = 0;
        while at < text.len() {
            let rest = &text[at..];
            match self.match_prefix(rest) {
                Some((len, value)) => {
                    out.push_str(value);
                    at += len;
                }
                None => {
                    let c = rest.chars().next().expect("not empty");
                    out.push(c);
                    at += c.len_utf8();
                }
            }
        }
        out
    }

    fn segment<'a>(&self, text: &'a str) -> Vec<&'a str> {
        let mut segments = Vec::new();
        let (mut start, mut at) = (0, 0);
        while at < text.len() {
            match self.match_prefix(&text[at..]) {
                Some((len, _)) => {
                    if at > start {
                        segments.push(&text[start..at]);
                    }
                    segments.push(&text[at..at + len]);
                    at += len;
                    start = at;
                }
                None => at += text[at..].chars().next().expect("not empty").len_utf8(),
            }
        }
        if at > start {
            segments.push(&text[start..at]);
        }
        segments
    }
}

pub struct S2twp {
    normalization: Matcher,
    segmentation: Matcher,
    chain: Vec<Matcher>,
}

macro_rules! dict {
    ($name:literal) => {{
        static D: OnceLock<Dict> = OnceLock::new();
        D.get_or_init(|| Dict::parse(include_str!(concat!("../textnorm_data/", $name, ".txt"))))
    }};
}

impl S2twp {
    fn new() -> Self {
        let st_phrases = || {
            Matcher::Union(vec![Matcher::One(dict!("STPhrases")), Matcher::One(dict!("STPhrases_GeneratedFromRegionalPhrases"))])
        };
        S2twp {
            normalization: Matcher::One(dict!("CJK_Compatibility_Ideographs")),
            segmentation: st_phrases(),
            chain: vec![
                Matcher::ShortCircuit(vec![st_phrases(), Matcher::One(dict!("STCharacters"))]),
                Matcher::ShortCircuit(vec![
                    Matcher::One(dict!("TWPhrases")),
                    Matcher::One(dict!("TWVariantsPhrases")),
                    Matcher::One(dict!("TWVariants")),
                ]),
            ],
        }
    }

    pub fn get() -> &'static S2twp {
        static CC: OnceLock<S2twp> = OnceLock::new();
        CC.get_or_init(S2twp::new)
    }

    pub fn convert(&self, text: &str) -> String {
        let normalized = self.normalization.convert(text);
        let mut segments: Vec<String> = self.segmentation.segment(&normalized).into_iter().map(str::to_string).collect();
        for conversion in &self.chain {
            for s in &mut segments {
                *s = conversion.convert(s);
            }
        }
        segments.concat()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dict(text: &'static str) -> &'static Dict {
        Box::leak(Box::new(Dict::parse(text)))
    }

    #[test]
    fn longest_match_and_first_value() {
        let d = dict("a\tA\nab\tAB X\n");
        let m = Matcher::One(d);
        assert_eq!(m.convert("abac"), "ABAc");
        assert_eq!(m.segment("cabca"), vec!["c", "ab", "c", "a"]);
    }

    #[test]
    fn union_takes_the_longest_short_circuit_the_first() {
        let short = dict("a\t1\n");
        let long = dict("ab\t2\n");
        assert_eq!(Matcher::Union(vec![Matcher::One(short), Matcher::One(long)]).convert("ab"), "2");
        assert_eq!(Matcher::ShortCircuit(vec![Matcher::One(short), Matcher::One(long)]).convert("ab"), "1b");
    }

    #[test]
    fn keeps_meeting_wording() {
        let cc = S2twp::get();
        assert_eq!(cc.convert("通过了这个提案"), "通過了這個提案");
        assert_eq!(cc.convert("面向对象编程的软件"), "物件導向程式設計的軟體");
    }
}
