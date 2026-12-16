//! Text normalisation in Rust, the same as the engine's `textnorm.py`, for
//! transcripts that never pass through the engine (cloud transcription).
//!
//! Order:
//! 1. Protected spans (URLs, e-mail addresses, inline code, the dictionary's
//!    "protect" terms) are swapped for private-use placeholders, which OpenCC
//!    leaves alone, and put back after conversion.
//! 2. OpenCC s2twp (phrase-level, Taiwan wording: 软件 → 軟體).
//! 3. Replacement rules, written in Traditional Chinese, so they run after
//!    conversion (and before the protected spans come back). Longest term
//!    first, so a longer rule wins over a rule for part of it.

mod opencc;

use std::sync::OnceLock;

use regex::{Regex, RegexBuilder};
use serde_json::Value;

const PUA_BASE: u32 = 0xE000;
const PUA_MAX: usize = 0x1800; // U+E000..U+F7FF

fn is_placeholder(c: char) -> bool {
    (PUA_BASE..PUA_BASE + PUA_MAX as u32).contains(&(c as u32))
}

fn auto_protect() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(concat!(
            r"`[^`\n]+`",                                         // inline code
            r#"|(?:https?://|www\.)[^\s<>"'，。！？、；）」』]+"#, // URLs (may contain CJK paths)
            r"|[A-Za-z0-9._%+-]+@[A-Za-z0-9.-]+\.[A-Za-z]{2,}",   // e-mail
        ))
        .expect("valid pattern")
    })
}

fn wordish_ascii(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

#[derive(Debug, Clone)]
pub struct Rule {
    pattern: Regex,
    replacement: String,
    /// Only for terms that start/end with an ASCII letter or digit; CJK text
    /// has no word boundaries to respect.
    bound_start: bool,
    bound_end: bool,
}

impl Rule {
    fn new(term: &str, replacement: &str, case_sensitive: bool, whole_word: bool) -> Option<Self> {
        let pattern = RegexBuilder::new(&regex::escape(term)).case_insensitive(!case_sensitive).build().ok()?;
        let first = term.chars().next()?;
        let last = term.chars().next_back()?;
        Some(Rule {
            pattern,
            replacement: replacement.to_string(),
            bound_start: whole_word && wordish_ascii(first),
            bound_end: whole_word && wordish_ascii(last),
        })
    }

    fn apply(&self, text: &str) -> String {
        let mut out = String::with_capacity(text.len());
        let mut copied = 0;
        let mut at = 0;
        while let Some(m) = self.pattern.find_at(text, at) {
            let before_ok = !self.bound_start || !text[..m.start()].chars().next_back().is_some_and(wordish_ascii);
            let after_ok = !self.bound_end || !text[m.end()..].chars().next().is_some_and(wordish_ascii);
            if before_ok && after_ok && !m.is_empty() {
                out.push_str(&text[copied..m.start()]);
                out.push_str(&self.replacement);
                copied = m.end();
                at = m.end();
            } else {
                // Try again one character later, as a look-behind would.
                match text[m.start()..].chars().next() {
                    Some(c) => at = m.start() + c.len_utf8(),
                    None => break,
                }
            }
            if at > text.len() {
                break;
            }
        }
        out.push_str(&text[copied..]);
        out
    }
}

/// The user's dictionary, from `vocabulary::Dictionary::rules`
/// (`{"protect": [...], "replace": [{term, replacement, caseSensitive, wholeWord}]}`).
#[derive(Debug, Clone, Default)]
pub struct Dictionary {
    protect: Vec<String>,
    replace: Vec<Rule>,
}

impl Dictionary {
    pub fn from_rules(raw: &Value) -> Self {
        let mut protect: Vec<String> = raw
            .get("protect")
            .and_then(Value::as_array)
            .map(|a| a.iter().filter_map(Value::as_str).filter(|t| !t.is_empty()).map(str::to_string).collect())
            .unwrap_or_default();
        let mut rules: Vec<(usize, Rule)> = raw
            .get("replace")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(|r| {
                        let term = r.get("term")?.as_str().filter(|t| !t.is_empty())?;
                        let replacement = r.get("replacement")?.as_str()?;
                        let case = r.get("caseSensitive").and_then(Value::as_bool).unwrap_or(false);
                        let whole = r.get("wholeWord").and_then(Value::as_bool).unwrap_or(false);
                        Some((term.chars().count(), Rule::new(term, replacement, case, whole)?))
                    })
                    .collect()
            })
            .unwrap_or_default();
        // Longest first (stable): "Large-v3 Turbo" must win over "Large-v3".
        protect.sort_by_key(|t| std::cmp::Reverse(t.chars().count()));
        rules.sort_by_key(|(n, _)| std::cmp::Reverse(*n));
        Dictionary { protect, replace: rules.into_iter().map(|(_, r)| r).collect() }
    }
}

#[derive(Default)]
struct Protector {
    saved: Vec<String>,
}

impl Protector {
    fn hold(&mut self, text: &str) -> String {
        if self.saved.len() >= PUA_MAX {
            return text.to_string();
        }
        self.saved.push(text.to_string());
        char::from_u32(PUA_BASE + self.saved.len() as u32 - 1).map(String::from).unwrap_or_default()
    }

    fn restore(&self, text: &str) -> String {
        if self.saved.is_empty() {
            return text.to_string();
        }
        text.chars()
            .map(|c| match self.saved.get((c as u32).wrapping_sub(PUA_BASE) as usize) {
                Some(s) if is_placeholder(c) => s.clone(),
                _ => c.to_string(),
            })
            .collect()
    }
}

pub fn normalize(text: &str, dictionary: &Dictionary, convert: bool) -> String {
    if text.is_empty() {
        return String::new();
    }
    let mut p = Protector::default();
    let mut text = text.to_string();
    // Text that already contains private-use characters is left as it is;
    // placeholders could not be told apart from it.
    if !text.chars().any(is_placeholder) {
        for term in &dictionary.protect {
            if text.contains(term.as_str()) {
                let placeholder = p.hold(term);
                text = text.replace(term.as_str(), &placeholder);
            }
        }
        text = auto_protect().replace_all(&text, |c: &regex::Captures| p.hold(&c[0])).into_owned();
    }
    if convert {
        text = opencc::S2twp::get().convert(&text);
    }
    // Replacements run while protected spans are still placeholders, so they
    // cannot change those either.
    for rule in &dictionary.replace {
        text = rule.apply(&text);
    }
    p.restore(&text)
}

/// Language of a text by its script (the engine's `align.script_language`).
pub fn script_language(text: &str) -> Option<&'static str> {
    let (mut cjk, mut latin) = (false, false);
    for ch in text.chars() {
        let o = ch as u32;
        if (0x3040..=0x30FF).contains(&o) {
            return Some("ja");
        }
        if (0xAC00..=0xD7AF).contains(&o) || (0x1100..=0x11FF).contains(&o) {
            return Some("ko");
        }
        if (0x4E00..=0x9FFF).contains(&o) || (0x3400..=0x4DBF).contains(&o) {
            cjk = true;
        } else if ch.is_ascii_alphabetic() {
            latin = true;
        }
    }
    if cjk {
        Some("zh")
    } else if latin {
        Some("en")
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn dict(raw: Value) -> Dictionary {
        Dictionary::from_rules(&raw)
    }

    #[test]
    fn converts_to_taiwan_wording() {
        let d = Dictionary::default();
        assert_eq!(normalize("这个软件的信息", &d, true), "這個軟體的資訊");
        assert_eq!(normalize("这个软件", &d, false), "这个软件");
        assert_eq!(normalize("", &d, true), "");
    }

    #[test]
    fn protects_urls_terms_and_code() {
        let d = dict(json!({ "protect": ["软件园"] }));
        assert_eq!(normalize("软件园在 https://example.com/软件 里", &d, true), "软件园在 https://example.com/软件 裡");
        assert_eq!(normalize("运行 `ls 软件` 后", &d, true), "執行 `ls 软件` 後");
    }

    #[test]
    fn replacements_longest_first_and_whole_word() {
        let d = dict(json!({ "replace": [
            { "term": "Large", "replacement": "大", "caseSensitive": false, "wholeWord": true },
            { "term": "Large-v3 Turbo", "replacement": "Turbo 模型", "caseSensitive": true, "wholeWord": false },
        ]}));
        assert_eq!(normalize("用 Large-v3 Turbo 還是 large？", &d, false), "用 Turbo 模型 還是 大？");
        assert_eq!(normalize("Larger 不換", &d, false), "Larger 不換");
        assert_eq!(normalize("xLarge Large", &d, false), "xLarge 大");
    }

    #[test]
    fn placeholders_in_input_disable_protection() {
        let d = dict(json!({ "protect": ["软件"] }));
        assert_eq!(normalize("\u{E000}软件", &d, true), "\u{E000}軟體");
    }

    /// The engine converts with Python OpenCC; cloud transcripts must read the
    /// same. Pairs were generated by `opencc.OpenCC("s2twp")` from the engine
    /// environment: dictionary phrases, every character, and meeting sentences.
    #[test]
    fn matches_python_opencc() {
        let pairs: Vec<(String, String)> =
            serde_json::from_str(include_str!("../tests/fixtures/opencc_s2twp.json")).unwrap();
        let cc = opencc::S2twp::get();
        let diffs: Vec<_> = pairs.iter().map(|(s, t)| (s, t, cc.convert(s))).filter(|(_, t, got)| *t != got).collect();
        assert!(diffs.is_empty(), "{} of {} differ, e.g. {:?}", diffs.len(), pairs.len(), &diffs[..diffs.len().min(5)]);
    }

    #[test]
    fn scripts() {
        assert_eq!(script_language("こんにちは"), Some("ja"));
        assert_eq!(script_language("안녕"), Some("ko"));
        assert_eq!(script_language("OK 好"), Some("zh"));
        assert_eq!(script_language("OK"), Some("en"));
        assert_eq!(script_language("123"), None);
    }
}

