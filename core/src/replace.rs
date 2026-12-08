//! User-defined replacements: deterministic corrections ("jira" -> "Jira") and
//! snippets ("insert signature" -> a multi-line block). Whisper's vocabulary hint
//! and Claude's style instructions are only suggestions; these rules are exact.
//!
//! Matching rules:
//! - Case-insensitive (per-character Unicode lowercase), on whole words: a match
//!   may not touch a letter, digit or underscore on a side where the trigger itself
//!   starts or ends with one. So "it" does not match inside "item", and a trigger
//!   such as "c++" still works.
//! - Spaces in the trigger match any run of whitespace in the text.
//! - Leftmost match wins; at one position the longest trigger wins, then the
//!   earlier rule. The replacement is inserted literally and never rescanned, so
//!   rules do not chain within one pass.
//! - Punctuation next to a match is kept ("Use jira." -> "Use Jira."), with one
//!   exception: a single `. , ; : ! ?` right after the match is dropped when the
//!   replacement is multi-line or itself ends in `. ! ?`, because the snippet is
//!   already complete ("Insert signature." -> the signature, not "signature.").
//! - A match that is already part of the replacement text in place is left alone,
//!   so a rule whose `to` contains its `from` ("acoustic" -> "Acoustic Connect")
//!   does not grow on a second pass.

use std::borrow::Cow;

use serde::{Deserialize, Serialize};

/// One rule: when `from` is heard, write `to`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Replacement {
    pub from: String,
    pub to: String,
}

struct Rule {
    /// Folded trigger with single spaces.
    pat: Vec<char>,
    to: Vec<char>,
    /// Offsets in `to` where the trigger occurs, for the already-replaced check.
    self_at: Vec<usize>,
    left_edge: bool,
    right_edge: bool,
    eat_punct: bool,
}

fn fold(c: char) -> char {
    c.to_lowercase().next().unwrap_or(c)
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

fn is_punct(c: char) -> bool {
    matches!(c, '.' | ',' | ';' | ':' | '!' | '?')
}

/// Matches `pat` (folded, single spaces) against folded `text` at `i`; returns the end.
fn match_at(text: &[char], mut i: usize, pat: &[char]) -> Option<usize> {
    for &p in pat {
        if p == ' ' {
            if !text.get(i)?.is_whitespace() {
                return None;
            }
            while text.get(i).is_some_and(|c| c.is_whitespace()) {
                i += 1;
            }
        } else {
            if *text.get(i)? != p {
                return None;
            }
            i += 1;
        }
    }
    Some(i)
}

fn compile(rules: &[Replacement]) -> Vec<Rule> {
    rules
        .iter()
        .filter_map(|r| {
            let words: Vec<&str> = r.from.split_whitespace().collect();
            if words.is_empty() {
                return None;
            }
            let pat: Vec<char> = words.join(" ").chars().map(fold).collect();
            let to: Vec<char> = r.to.chars().collect();
            let to_folded: Vec<char> = to.iter().copied().map(fold).collect();
            let self_at = (0..to_folded.len())
                .filter(|&k| match_at(&to_folded, k, &pat).is_some())
                .collect();
            let last = to.last().copied();
            Some(Rule {
                left_edge: is_word(pat[0]),
                right_edge: is_word(pat[pat.len() - 1]),
                eat_punct: r.to.contains('\n')
                    || last.is_some_and(|c| matches!(c, '.' | '!' | '?')),
                pat,
                to,
                self_at,
            })
        })
        .collect()
}

/// Applies the rules to `text`. Returns the text unchanged (borrowed) when no rule
/// is usable or none matches.
/// The pass that runs before cleanup: spelling corrections only. A multi-line
/// replacement is a snippet (a signature, a template); Claude would tidy or reflow
/// it, so it waits for the pass after cleanup, where it is inserted untouched.
pub fn apply_before_cleanup<'a>(rules: &[Replacement], text: &'a str) -> Cow<'a, str> {
    if rules.iter().all(|r| !r.to.contains('\n')) {
        return apply(rules, text);
    }
    let corrections: Vec<Replacement> = rules
        .iter()
        .filter(|r| !r.to.contains('\n'))
        .cloned()
        .collect();
    Cow::Owned(apply(&corrections, text).into_owned())
}

pub fn apply<'a>(rules: &[Replacement], text: &'a str) -> Cow<'a, str> {
    let rules = compile(rules);
    if rules.is_empty() {
        return Cow::Borrowed(text);
    }
    let chars: Vec<char> = text.chars().collect();
    let folded: Vec<char> = chars.iter().copied().map(fold).collect();
    let mut out = String::with_capacity(text.len());
    let mut changed = false;
    let mut i = 0;
    while i < chars.len() {
        match best_match(&rules, &chars, &folded, i) {
            Some((rule, end)) => {
                if already_in_place(rule, &chars, i) {
                    out.extend(&chars[i..end]);
                } else {
                    changed = true;
                    out.extend(&rule.to);
                    // Swallow one sentence mark after a complete snippet.
                    let single = chars.get(end + 1).is_none_or(|&c| !is_punct(c));
                    if rule.eat_punct && single && chars.get(end).is_some_and(|&c| is_punct(c)) {
                        i = end + 1;
                        continue;
                    }
                }
                i = end;
            }
            None => {
                out.push(chars[i]);
                i += 1;
            }
        }
    }
    if changed {
        Cow::Owned(out)
    } else {
        Cow::Borrowed(text)
    }
}

/// The longest (then earliest) rule that matches on word boundaries at `i`.
fn best_match<'r>(
    rules: &'r [Rule],
    chars: &[char],
    folded: &[char],
    i: usize,
) -> Option<(&'r Rule, usize)> {
    let before_ok = i == 0 || !is_word(chars[i - 1]);
    let mut best: Option<(&Rule, usize)> = None;
    for rule in rules {
        if rule.left_edge && !before_ok {
            continue;
        }
        let Some(end) = match_at(folded, i, &rule.pat) else {
            continue;
        };
        if rule.right_edge && chars.get(end).is_some_and(|&c| is_word(c)) {
            continue;
        }
        // The longer match in the text wins; equal lengths keep the earlier rule.
        if best.is_none_or(|(_, bend)| end > bend) {
            best = Some((rule, end));
        }
    }
    best
}

/// True when the text around the match at `i` already spells the replacement.
fn already_in_place(rule: &Rule, chars: &[char], i: usize) -> bool {
    rule.self_at.iter().any(|&k| {
        i >= k
            && chars
                .get(i - k..i - k + rule.to.len())
                .is_some_and(|w| w == rule.to)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(from: &str, to: &str) -> Replacement {
        Replacement {
            from: from.into(),
            to: to.into(),
        }
    }

    fn run(rules: &[Replacement], text: &str) -> String {
        apply(rules, text).into_owned()
    }

    #[test]
    fn no_rules_borrows_the_input() {
        assert!(matches!(apply(&[], "hello"), Cow::Borrowed("hello")));
        assert!(matches!(apply(&[r("x", "y")], "hello"), Cow::Borrowed(_)));
    }

    #[test]
    fn matches_case_insensitively() {
        let rules = [r("jira", "Jira")];
        assert_eq!(
            run(&rules, "open JIRA and jira and Jira"),
            "open Jira and Jira and Jira"
        );
    }

    #[test]
    fn keeps_adjacent_punctuation() {
        let rules = [r("jira", "Jira")];
        assert_eq!(run(&rules, "Use jira."), "Use Jira.");
        assert_eq!(
            run(&rules, "(jira), jira! \"jira\""),
            "(Jira), Jira! \"Jira\""
        );
        assert_eq!(run(&rules, "jira's board"), "Jira's board");
    }

    #[test]
    fn whole_words_only() {
        let rules = [r("it", "IT")];
        assert_eq!(
            run(&rules, "it item bit it_x it2 it."),
            "IT item bit it_x it2 IT."
        );
    }

    #[test]
    fn phrase_spaces_match_any_whitespace() {
        let rules = [r("  acoustic   connect ", "Acoustic Connect")];
        assert_eq!(
            run(&rules, "an acoustic \n connect demo"),
            "an Acoustic Connect demo"
        );
    }

    #[test]
    fn non_word_edges_need_no_boundary() {
        let rules = [r("c++", "C++")];
        assert_eq!(
            run(&rules, "i write c++ daily, not c+++"),
            "i write C++ daily, not C+++"
        );
    }

    #[test]
    fn longest_trigger_wins() {
        let rules = [r("acoustic", "A"), r("acoustic connect", "AC")];
        assert_eq!(run(&rules, "acoustic connect and acoustic"), "AC and A");
        let rules = [r("acoustic connect", "AC"), r("acoustic", "A")];
        assert_eq!(run(&rules, "acoustic connect and acoustic"), "AC and A");
    }

    #[test]
    fn leftmost_overlap_wins_and_ties_use_first_rule() {
        let rules = [r("a b", "X"), r("b c", "Y")];
        assert_eq!(run(&rules, "a b c"), "X c");
        let rules = [r("Jira", "first"), r("jira", "second")];
        assert_eq!(run(&rules, "jira"), "first");
    }

    #[test]
    fn empty_triggers_are_ignored() {
        let rules = [r("", "x"), r("   ", "y"), r("a", "b")];
        assert_eq!(run(&rules, "a cat"), "b cat");
        assert_eq!(run(&[r("", "x")], "text"), "text");
    }

    #[test]
    fn empty_replacement_deletes() {
        assert_eq!(run(&[r("um", "")], "so um yes"), "so  yes");
    }

    #[test]
    fn replacement_is_literal() {
        let rules = [r("price", "$1 \\n .* (x)")];
        assert_eq!(run(&rules, "the price"), "the $1 \\n .* (x)");
        assert_eq!(run(&[r("a.c", "X")], "abc a.c"), "abc X");
    }

    #[test]
    fn snippet_swallows_one_trailing_mark() {
        let sig = "Best,\nEric";
        let rules = [r("insert signature", sig)];
        assert_eq!(run(&rules, "Insert signature."), sig);
        assert_eq!(
            run(&rules, "Thanks. Insert signature, bye"),
            format!("Thanks. {sig} bye")
        );
        // Ellipsis and question marks in a run are left alone.
        assert_eq!(run(&rules, "insert signature..."), format!("{sig}..."));
        let rules = [r("my email address", "me@example.com")];
        assert_eq!(
            run(&rules, "Send it to my email address."),
            "Send it to me@example.com."
        );
    }

    #[test]
    fn replacement_ending_in_a_stop_absorbs_the_mark() {
        let rules = [r("thanks", "Thanks.")];
        assert_eq!(run(&rules, "thanks."), "Thanks.");
        assert_eq!(run(&rules, "thanks, bob"), "Thanks. bob");
    }

    #[test]
    fn multi_line_replacement() {
        let rules = [r("address", "1 Main St\nSpringfield\n")];
        assert_eq!(
            run(&rules, "my address ok"),
            "my 1 Main St\nSpringfield\n ok"
        );
    }

    #[test]
    fn unicode_text_and_triggers() {
        let rules = [r("münchen", "München"), r("straße", "Str.")];
        assert_eq!(
            run(&rules, "in MÜNCHEN, Hauptstraße"),
            "in München, Hauptstraße"
        );
        assert_eq!(run(&rules, "die Straße"), "die Str.");
        let rules = [r("café", "Café")];
        assert_eq!(
            run(&rules, "un café, cafés, ÇAFÉ x CAFÉ"),
            "un Café, cafés, ÇAFÉ x Café"
        );
        let rules = [r("日本", "Japan")];
        assert_eq!(run(&rules, "我去日本。"), "我去日本。");
        let rules = [r("😀", "smile")];
        assert_eq!(run(&rules, "a 😀 b"), "a smile b");
    }

    #[test]
    fn idempotent_when_to_contains_from() {
        let rules = [r("acoustic", "Acoustic Connect"), r("jira", "Jira")];
        let once = run(&rules, "I use acoustic and jira.");
        assert_eq!(once, "I use Acoustic Connect and Jira.");
        assert_eq!(run(&rules, &once), once);
        assert_eq!(run(&rules, "Acoustic Connect"), "Acoustic Connect");
        // A bare occurrence next to a full one is still replaced.
        assert_eq!(
            run(&rules, "Acoustic Connect, acoustic"),
            "Acoustic Connect, Acoustic Connect"
        );
    }

    #[test]
    fn idempotent_for_snippets() {
        let rules = [r("sig", "Best, sig team\nsig")];
        let once = run(&rules, "x sig.");
        assert_eq!(once, "x Best, sig team\nsig");
        assert_eq!(run(&rules, &once), once);
    }

    #[test]
    fn second_pass_after_rephrasing() {
        let rules = [r("acoustic connect", "Acoustic Connect")];
        // Claude re-cased the text: the second pass puts the spelling back.
        assert_eq!(
            run(&rules, "We use acoustic Connect."),
            "We use Acoustic Connect."
        );
    }

    #[test]
    fn rules_do_not_chain_within_a_pass() {
        let rules = [r("a", "b"), r("b", "c")];
        assert_eq!(run(&rules, "a b"), "b c");
    }

    #[test]
    fn empty_text_and_whole_text_matches() {
        let rules = [r("a", "b")];
        assert_eq!(run(&rules, ""), "");
        assert_eq!(run(&rules, "A"), "b");
    }

    #[test]
    fn snippets_wait_until_after_cleanup() {
        let rules = [
            Replacement {
                from: "jira".into(),
                to: "Jira".into(),
            },
            Replacement {
                from: "insert signature".into(),
                to: "Best,\nEric".into(),
            },
        ];
        let before = apply_before_cleanup(&rules, "open jira then insert signature");
        assert_eq!(before, "open Jira then insert signature");
        assert_eq!(apply(&rules, &before), "open Jira then Best,\nEric");
    }
}
