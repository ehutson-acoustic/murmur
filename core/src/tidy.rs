//! Local, deterministic tidy-up for when Claude produces no result (offline, not
//! signed in, timed out, cleanup off, or a short dictation). No network, no model.
//!
//! Conservative by design: it only removes things that carry no meaning.
//! - Hesitation fillers: um, uh, er, erm, uhm, hmm, mm (and stretched spellings such
//!   as "umm", "uhh"), whole words only, with the commas, ellipses and dashes whisper
//!   attaches to them.
//! - Immediate stutters of a few short function words ("I I think", "the the").
//! - The mess removal leaves: doubled spaces, a doubled or dangling comma, a space
//!   before punctuation, a sentence that now starts in lower case.
//!
//! It never touches "like", "you know", "so", "actually", "I mean", "right", "well",
//! and it does not try to resolve self-corrections ("Friday, no wait, Monday"):
//! those need judgement and would change meaning.
//!
//! Language: only applied for English (`en`, `en-US`, ...). "um" is a German
//! preposition and "er" a German and Dutch pronoun; with `auto` the language is
//! unknown until whisper decides, so for anything but English the text is returned
//! untouched rather than risk deleting real words.

use crate::config::Config;
use crate::log;

/// Short function words that are doubled by stuttering and almost never legitimately.
/// Left out on purpose: "had had", "that that", "is is" ("what it is is"), "so so",
/// "very very", "my my", "he he" (laughter), "in in" / "on on" ("log in in the
/// morning"), "you you", and anything with digits ("2 2").
const STUTTER_WORDS: [&str; 12] = [
    "i", "the", "a", "an", "to", "of", "and", "but", "or", "we", "they", "it",
];

/// Tidies `text` for `language` (the `language` config value). Returns the input
/// unchanged when there is nothing to do, when the language is not English, or when
/// tidying would leave nothing (a dictation that is only "Um.").
pub fn tidy(text: &str, language: &str) -> String {
    if !is_english(language) {
        return text.to_string();
    }
    let out = text
        .split('\n')
        .map(tidy_line)
        .collect::<Vec<_>>()
        .join("\n");
    if out.trim().is_empty() && !text.trim().is_empty() {
        return text.to_string();
    }
    out
}

/// What the engine pastes when Claude is not used: the locally tidied `raw`
/// transcript when `local_tidy` is on, otherwise `prepared` as before. `raw` is
/// tidied rather than `prepared` so replacement snippets are never altered; the
/// engine applies the replacement rules afterwards.
pub fn without_claude(cfg: &Config, raw: &str, prepared: &str) -> String {
    if !cfg.local_tidy {
        return prepared.to_string();
    }
    let tidied = tidy(raw, &cfg.language);
    if tidied == raw {
        log!("local tidy: nothing to change");
    } else {
        log!("local tidy: used instead of Claude");
    }
    tidied
}

fn is_english(language: &str) -> bool {
    let l = language.trim().to_ascii_lowercase();
    l == "en" || l.starts_with("en-") || l.starts_with("en_")
}

/// One whitespace-separated word split into leading punctuation, the word itself
/// (letters, digits, inner hyphens and apostrophes) and trailing punctuation.
#[derive(Debug, Clone)]
struct Tok {
    lead: String,
    core: String,
    trail: String,
}

impl Tok {
    fn render(&self) -> String {
        format!("{}{}{}", self.lead, self.core, self.trail)
    }
}

fn is_hesitation_punct(c: char) -> bool {
    matches!(c, ',' | ';' | '-' | '–' | '—' | '…')
}

fn is_quote(c: char) -> bool {
    matches!(c, '"' | '“' | '”' | '‘' | '’' | '\'')
}

fn is_terminal(c: char) -> bool {
    matches!(c, '.' | '!' | '?' | ':')
}

fn has_terminal(s: &str) -> bool {
    s.chars().any(is_terminal)
}

/// A sentence ends here: full stop, question or exclamation mark (not an ellipsis,
/// which is a pause), possibly inside closing quotes.
fn ends_sentence(trail: &str) -> bool {
    let t = trail.trim_end_matches(is_quote);
    t.ends_with(['.', '!', '?']) && !t.ends_with("..")
}

fn tokenize(body: &str) -> Vec<Tok> {
    let mut toks: Vec<Tok> = Vec::new();
    for word in body.split_whitespace() {
        let Some(start) = word.find(char::is_alphanumeric) else {
            // Punctuation on its own ("ship ."): attach it to the word before.
            if let Some(prev) = toks.last_mut()
                && word.chars().all(|c| ",.;:!?…".contains(c))
            {
                prev.trail.push_str(word);
            } else {
                toks.push(Tok {
                    lead: word.to_string(),
                    core: String::new(),
                    trail: String::new(),
                });
            }
            continue;
        };
        let end = word
            .char_indices()
            .rev()
            .find(|(_, c)| c.is_alphanumeric())
            .map(|(i, c)| i + c.len_utf8())
            .unwrap_or(word.len());
        toks.push(Tok {
            lead: word[..start].to_string(),
            core: word[start..end].to_string(),
            trail: word[end..].to_string(),
        });
    }
    toks
}

/// Hesitation sounds only. "err" is a real word and "uh-huh" / "mm-hmm" contain a
/// hyphen, so neither matches.
fn is_filler_word(core: &str) -> bool {
    let w = core.to_ascii_lowercase();
    if !core.is_ascii() {
        return false;
    }
    let b = w.as_bytes();
    let only = |rest: &[u8], c: u8| rest.iter().all(|&x| x == c);
    match b {
        [b'e', b'r'] => true,
        [b'e', b'r', rest @ ..] => b[2] == b'm' && only(rest, b'm'),
        [b'u', b'm', rest @ ..] => only(rest, b'm'),
        [b'u', b'h', rest @ ..] => only(rest, b'h') || (b[2] == b'm' && only(&b[3..], b'm')),
        [b'h', b'm', b'm', rest @ ..] => only(rest, b'm'),
        [b'm', b'm', rest @ ..] => only(rest, b'm'),
        _ => false,
    }
}

/// Returns what remains of `punct` after removing hesitation marks (commas, ellipses
/// of two or more dots, dashes), or None if it holds anything else that is not in
/// `keep` (brackets, symbols): then the token is left alone.
fn kept_punct(punct: &str, keep: fn(char) -> bool) -> Option<String> {
    let chars: Vec<char> = punct.chars().collect();
    let mut kept = String::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c == '.' && chars.get(i + 1) == Some(&'.') {
            while chars.get(i) == Some(&'.') {
                i += 1;
            }
            continue;
        }
        if is_hesitation_punct(c) {
            // dropped
        } else if keep(c) {
            kept.push(c);
        } else {
            return None;
        }
        i += 1;
    }
    Some(kept)
}

fn removable_filler(t: &Tok) -> Option<(String, String)> {
    if !is_filler_word(&t.core) {
        return None;
    }
    let lead = kept_punct(&t.lead, is_quote)?;
    let trail = kept_punct(&t.trail, |c| is_quote(c) || is_terminal(c))?;
    Some((lead, trail))
}

fn capitalise(core: &mut String) {
    let mut chars = core.chars();
    let Some(first) = chars.next() else { return };
    // Skip "iPhone", "eBay": a lower-case start with capitals inside is a name.
    if !first.is_lowercase() || chars.as_str().chars().any(char::is_uppercase) {
        return;
    }
    let mut up = first.to_uppercase();
    if let (Some(u), None) = (up.next(), up.next()) {
        *core = format!("{u}{}", chars.as_str());
    }
}

fn tidy_line(line: &str) -> String {
    let body_start = line.len() - line.trim_start().len();
    let body_end = line.trim_end().len().max(body_start);
    let body = &line[body_start..body_end];
    if body.is_empty() {
        return line.to_string();
    }

    let mut changed = false;
    let mut out: Vec<Tok> = Vec::new();
    let mut pending_cap = false;
    let mut pending_lead = String::new();

    for mut tok in tokenize(body) {
        let Some((lead, trail)) = removable_filler(&tok) else {
            if !pending_lead.is_empty() || pending_cap {
                tok.lead = format!("{pending_lead}{}", tok.lead.trim_start_matches([',', ';']));
                if pending_cap {
                    capitalise(&mut tok.core);
                }
                pending_lead.clear();
                pending_cap = false;
            }
            out.push(tok);
            continue;
        };
        changed = true;
        pending_lead.push_str(&lead);
        let sentence_start = out.last().is_none_or(|p| ends_sentence(&p.trail));
        if sentence_start {
            pending_cap = true;
        }
        let n = out.len();
        if n > 0 {
            // "we should, uh, ship": the comma before the filler would dangle. Keep it
            // after a sentence-opening word ("Well, um, I think" -> "Well, I think").
            let opener = n == 1 || ends_sentence(&out[n - 2].trail);
            let prev = &mut out[n - 1];
            if trail.is_empty() {
                if prev.trail.ends_with(',') && !opener {
                    prev.trail.pop();
                }
            } else {
                // "I was, um." -> "I was."
                prev.trail = prev.trail.trim_end_matches(',').to_string();
                if !has_terminal(&prev.trail) {
                    prev.trail.push_str(&trail);
                }
            }
        }
    }

    // Immediate stutters: "I I think", "the, the". A hesitation comma between is
    // fine; a full stop or ellipsis means two separate utterances, so keep both.
    let mut i = 0;
    while i + 1 < out.len() {
        let (a, b) = (&out[i], &out[i + 1]);
        let same = a.core.eq_ignore_ascii_case(&b.core)
            && STUTTER_WORDS.contains(&a.core.to_ascii_lowercase().as_str());
        if same && a.lead.is_empty() && b.lead.is_empty() && matches!(a.trail.as_str(), "" | ",") {
            out[i].trail = out[i + 1].trail.clone();
            out.remove(i + 1);
            changed = true;
        } else {
            i += 1;
        }
    }

    if !changed {
        return line.to_string();
    }
    let words: Vec<String> = out.iter().map(Tok::render).collect();
    format!(
        "{}{}{}",
        &line[..body_start],
        words.join(" "),
        &line[body_end..]
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(s: &str) -> String {
        tidy(s, "en")
    }

    #[test]
    fn removes_leading_filler_and_capitalises() {
        assert_eq!(
            t("Um, so I think we should go."),
            "So I think we should go."
        );
        assert_eq!(t("Uh, hello"), "Hello");
        assert_eq!(t("Um... so yeah"), "So yeah");
        assert_eq!(t("Um, uh, so yeah"), "So yeah");
        assert_eq!(t("Hmm, interesting."), "Interesting.");
    }

    #[test]
    fn spec_examples() {
        assert_eq!(t("Um, so I think"), "So I think");
        assert_eq!(t("we should, uh, ship"), "we should ship");
        assert_eq!(
            t("Um, so I think we should, uh, ship the release on Friday."),
            "So I think we should ship the release on Friday."
        );
    }

    #[test]
    fn removes_mid_sentence_fillers() {
        assert_eq!(t("we should uh ship it"), "we should ship it");
        assert_eq!(t("we should uh, ship it"), "we should ship it");
        assert_eq!(t("we should, uh ship it"), "we should ship it");
        assert_eq!(t("it was... um... fine"), "it was... fine");
        assert_eq!(t("it was - um - fine"), "it was - - fine");
    }

    #[test]
    fn keeps_comma_after_sentence_opening_word() {
        assert_eq!(t("Well, um, I think so."), "Well, I think so.");
        assert_eq!(t("Done. So, uh, next."), "Done. So, next.");
    }

    #[test]
    fn filler_before_sentence_end_hands_over_the_punctuation() {
        assert_eq!(t("I was done, um."), "I was done.");
        assert_eq!(t("Is it ready, uh?"), "Is it ready?");
        assert_eq!(t("Done. Um. Next."), "Done. Next.");
        assert_eq!(
            t("He said \"fine, um\" and left"),
            "He said \"fine\" and left"
        );
    }

    #[test]
    fn capitalises_only_after_a_sentence_start_filler() {
        assert_eq!(t("Done. Uh, we go."), "Done. We go.");
        assert_eq!(t("Done. Um, iPhone first."), "Done. iPhone first.");
        // Mid-sentence filler never changes the case of what follows.
        assert_eq!(t("we go uh Monday"), "we go Monday");
    }

    #[test]
    fn variants_and_case() {
        for f in [
            "um", "UM", "Um", "umm", "ummm", "uh", "uhh", "uhhh", "er", "erm", "ermm", "uhm",
            "uhmm", "hmm", "hmmm", "mm", "mmm",
        ] {
            assert_eq!(t(&format!("we {f} go")), "we go", "{f}");
        }
    }

    #[test]
    fn whole_words_only() {
        for s in [
            "the umbrella",
            "an error occurred",
            "err on the side of caution",
            "hummus and humming",
            "mmhmm",
            "uh-huh",
            "Mm-hmm, sure",
            "her term",
            "summer",
            "the drum, um-brella",
            "yum",
            "ermine",
        ] {
            let out = t(s);
            // "um-brella" has a hyphenated core, so it stays too.
            assert_eq!(out, s);
        }
    }

    #[test]
    fn leaves_other_hesitations_alone() {
        for s in [
            "I mean, you know, it is like, actually fine.",
            "Well, so, right, okay.",
            "Friday, no wait, Monday.",
            "It was, like, really good",
        ] {
            assert_eq!(t(s), s);
        }
    }

    #[test]
    fn collapses_function_word_stutters() {
        assert_eq!(t("I I think so"), "I think so");
        assert_eq!(t("I, I think so"), "I think so");
        assert_eq!(t("the the cat"), "the cat");
        assert_eq!(t("The the cat"), "The cat");
        assert_eq!(t("I I I think"), "I think");
        assert_eq!(
            t("we we should and and go to to the shop"),
            "we should and go to the shop"
        );
        assert_eq!(t("I um I think"), "I think");
        assert_eq!(t("I, um, I think"), "I think");
    }

    #[test]
    fn keeps_legitimate_doubles() {
        for s in [
            "He had had enough.",
            "I know that that is wrong.",
            "It is very very good.",
            "What it is is clear.",
            "So so.",
            "Call 2 2 times",
            "my my, look at that",
            "he he he",
            "Log in in the morning",
            "I. I think",
            "I... I think",
            "the \"the\" key",
            "Bye bye.",
        ] {
            assert_eq!(t(s), s);
        }
    }

    #[test]
    fn repairs_spacing_around_removed_fillers() {
        assert_eq!(t("we  should   uh   ship"), "we should ship");
        assert_eq!(t("we should uh , ship"), "we should ship");
        assert_eq!(t("Um , so"), "So");
        assert_eq!(t("ship it uh ."), "ship it.");
        assert_eq!(t(",um so"), "So");
        assert_eq!(t("so,um,I think"), "so,um,I think"); // not whitespace-separated: untouched
    }

    #[test]
    fn untouched_text_is_byte_identical() {
        for s in [
            "",
            " ",
            "\n",
            "Hello, world.",
            "  indented\ttext  with   odd   spacing  ",
            "line one\n\nline  two \r\n",
            "naïve café — “quoted” 日本語 😀",
            "price is $5,000.00 (approx.)",
        ] {
            assert_eq!(t(s), s, "{s:?}");
        }
    }

    #[test]
    fn only_changed_lines_are_normalised() {
        assert_eq!(
            t("  keep   this\n  um, change   this\n\ttabs\tstay"),
            "  keep   this\n  Change this\n\ttabs\tstay"
        );
        assert_eq!(t("a b, um, c\r\nc  d\r\n"), "a b c\r\nc  d\r\n");
    }

    #[test]
    fn multi_line_each_line_is_a_sentence_start() {
        assert_eq!(t("First.\nUm, second.\nThird."), "First.\nSecond.\nThird.");
    }

    #[test]
    fn unicode_is_safe() {
        assert_eq!(t("Um, café ouvert à Zürich"), "Café ouvert à Zürich");
        assert_eq!(t("日本語 um 日本語"), "日本語 日本語");
        assert_eq!(t("Um, élan"), "Élan");
        assert_eq!(t("Um, ßtraße"), "ßtraße"); // single-char uppercase only
        assert_eq!(t("go 😀 uh 😀"), "go 😀 😀");
        assert_eq!(t("um… so"), "So");
    }

    #[test]
    fn brackets_and_odd_punctuation_are_left_alone() {
        assert_eq!(t("a (um) b"), "a (um) b");
        assert_eq!(t("a um) b"), "a um) b");
        assert_eq!(t("a um/uh b"), "a um/uh b");
    }

    #[test]
    fn leading_quote_moves_to_the_next_word() {
        assert_eq!(t("\"Um, so\" he said"), "\"So\" he said");
    }

    #[test]
    fn only_fillers_returns_the_input() {
        assert_eq!(t("Um."), "Um.");
        assert_eq!(t("Um, uh..."), "Um, uh...");
        assert_eq!(t("uh"), "uh");
    }

    #[test]
    fn language_gate() {
        assert_eq!(tidy("Um, so", "de"), "Um, so");
        assert_eq!(tidy("um Haus", "de"), "um Haus");
        assert_eq!(tidy("Um, so", "auto"), "Um, so");
        assert_eq!(tidy("Um, so", ""), "Um, so");
        assert_eq!(tidy("Um, so", "en"), "So");
        assert_eq!(tidy("Um, so", "EN"), "So");
        assert_eq!(tidy("Um, so", "en-US"), "So");
        assert_eq!(tidy("Um, so", "en_GB"), "So");
        assert_eq!(tidy("Um, so", "english"), "Um, so");
    }

    #[test]
    fn idempotent() {
        for s in [
            "Um, so I think we should, uh, ship the release on Friday.",
            "I, I think the the plan is, um, fine... uh, mostly.",
            "Well, um, I think so.",
        ] {
            let once = t(s);
            assert_eq!(t(&once), once, "{s:?}");
        }
    }

    #[test]
    fn without_claude_follows_the_setting() {
        let mut cfg = Config::default();
        assert_eq!(without_claude(&cfg, "Um, hi", "Um, hi"), "Hi");
        // Tidies the raw text, so replacement snippets in `prepared` are not touched.
        assert_eq!(without_claude(&cfg, "Um, sig", "Um, um sig"), "Sig");
        cfg.local_tidy = false;
        assert_eq!(without_claude(&cfg, "Um, hi", "Um, hi"), "Um, hi");
        cfg.local_tidy = true;
        cfg.language = "de".into();
        assert_eq!(without_claude(&cfg, "Um, hi", "Um, hi"), "Um, hi");
    }
}
