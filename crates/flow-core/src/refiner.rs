use os_bridge::{ActiveContext, PasteShortcut};

use crate::config::{AppRule, AppSettings, DictationMode, DictionaryEntry, SnippetEntry, TonePreset};

#[derive(Debug, Clone)]
pub struct ResolvedRule {
    pub tone: TonePreset,
    pub raw_mode: bool,
    pub remove_fillers: bool,
    pub resolve_corrections: bool,
    pub auto_capitalize: bool,
    pub strip_trailing_period: bool,
    pub paste_shortcut: PasteShortcut,
}

impl ResolvedRule {
    pub fn from_settings(settings: &AppSettings) -> Self {
        Self {
            tone: TonePreset::Neutral,
            raw_mode: settings.mode == DictationMode::Raw,
            remove_fillers: settings.remove_fillers,
            resolve_corrections: settings.resolve_corrections,
            auto_capitalize: settings.auto_capitalize,
            strip_trailing_period: false,
            paste_shortcut: settings.default_paste_shortcut,
        }
    }
}

pub fn match_app_rule(
    ctx: &ActiveContext,
    rules: &[AppRule],
    settings: &AppSettings,
) -> ResolvedRule {
    let proc_lower = ctx.process_name.to_lowercase();
    let title_lower = ctx.window_title.to_lowercase();

    let mut best: Option<(u8, &AppRule)> = None;
    for r in rules.iter().filter(|r| r.enabled) {
        let rp = r.process_pattern.trim().to_lowercase();
        let rt = r.title_pattern.trim().to_lowercase();
        let proc_ok = rp.is_empty() || proc_lower.contains(&rp);
        let title_ok = rt.is_empty() || title_lower.contains(&rt);
        if proc_ok && title_ok {
            let score = (!rp.is_empty() as u8) + (!rt.is_empty() as u8) * 2;
            if best.is_none_or(|(s, _)| score > s) {
                best = Some((score, r));
            }
        }
    }

    match best {
        Some((_, r)) => ResolvedRule {
            tone: r.tone_preset,
            raw_mode: settings.mode == DictationMode::Raw || r.raw_mode,
            remove_fillers: settings.remove_fillers && r.remove_fillers,
            resolve_corrections: settings.resolve_corrections,
            auto_capitalize: settings.auto_capitalize && r.auto_capitalize,
            strip_trailing_period: r.strip_trailing_period,
            paste_shortcut: r.paste_shortcut,
        },
        None => ResolvedRule::from_settings(settings),
    }
}

pub fn refine_transcript(
    raw: &str,
    dictionary: &[DictionaryEntry],
    snippets: &[SnippetEntry],
    rule: &ResolvedRule,
) -> (String, bool) {
    let trimmed = collapse_whitespace(raw);
    if trimmed.is_empty() {
        return (String::new(), false);
    }

    let normalized_trigger = trimmed
        .trim_end_matches(['.', '!', '?'])
        .trim()
        .to_lowercase();
    for s in snippets.iter().filter(|s| s.enabled) {
        let trig = s.trigger_phrase.trim().to_lowercase();
        if !trig.is_empty()
            && (normalized_trigger == trig || normalized_trigger == format!("insert {trig}"))
        {
            return (s.replacement_text.clone(), true);
        }
    }

    let mut text = if rule.raw_mode {
        trimmed
    } else {
        let mut s = trimmed;
        if rule.remove_fillers {
            s = strip_fillers(&s);
        }
        if rule.resolve_corrections {
            s = resolve_inline_corrections(&s);
        }
        s
    };

    let mut expanded_snippet = false;
    for s in snippets.iter().filter(|s| s.enabled) {
        let trig = s.trigger_phrase.trim();
        if !trig.is_empty() {
            let (replaced, changed) =
                replace_case_insensitive_phrase(&text, trig, &s.replacement_text);
            if changed {
                text = replaced;
                expanded_snippet = true;
            }
        }
    }

    for d in dictionary.iter().filter(|d| d.enabled) {
        let term = d.term.trim();
        if !term.is_empty() {
            let (replaced, _) = replace_case_insensitive_phrase(&text, term, term);
            text = replaced;
        }
    }

    text = collapse_whitespace(&text);
    if !rule.raw_mode && !expanded_snippet {
        text = apply_punctuation_and_tone(
            &text,
            rule.tone,
            rule.auto_capitalize,
            rule.strip_trailing_period,
        );
    }

    (text, expanded_snippet)
}

pub fn should_prepend_space(preceding: Option<&str>, outgoing: &str) -> bool {
    let Some(out_first) = outgoing.chars().next() else {
        return false;
    };
    if out_first.is_whitespace()
        || matches!(
            out_first,
            '.' | ',' | '!' | '?' | ';' | ':' | ')' | ']' | '}' | '%' | '…'
        )
    {
        return false;
    }

    let Some(prev_str) = preceding else {
        return false;
    };
    let Some(last) = prev_str.chars().next_back() else {
        return false;
    };
    if last.is_whitespace()
        || matches!(
            last,
            '(' | '[' | '{' | '<' | '“' | '‘' | '«' | '„' | '/' | '\\' | '@' | '#' | '$' | '-' | '_'
        )
    {
        return false;
    }

    if matches!(last, '"' | '\'') {
        let before_last = prev_str.chars().rev().nth(1);
        return !before_last.is_none_or(|c| c.is_whitespace() || matches!(c, '(' | '[' | '{' | '<'));
    }

    true
}

pub fn apply_boundary_spacing(preceding: Option<&str>, outgoing: &str) -> String {
    if should_prepend_space(preceding, outgoing) {
        format!(" {outgoing}")
    } else {
        outgoing.to_string()
    }
}

fn collapse_whitespace(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn strip_fillers(input: &str) -> String {
    const SINGLE_FILLERS: &[&str] = &["um", "uh", "erm", "uhm", "ah", "hmm"];
    let mut out = Vec::new();
    let tokens: Vec<&str> = input.split_whitespace().collect();
    for (i, tok) in tokens.iter().enumerate() {
        let stripped = tok
            .trim_matches(|c: char| !c.is_alphanumeric())
            .to_lowercase();
        if SINGLE_FILLERS.contains(&stripped.as_str()) {
            continue;
        }
        if i == 0 && (stripped == "so" || stripped == "well") && tok.ends_with(',') {
            continue;
        }
        out.push(*tok);
    }
    out.join(" ")
}

fn resolve_inline_corrections(input: &str) -> String {
    let lower = input.to_lowercase();
    if let Some(idx) = lower.rfind("scratch that") {
        let after = input[idx + "scratch that".len()..].trim_start_matches([',', '.', ' ']);
        if !after.is_empty() {
            return after.to_string();
        }
    }
    for marker in [
        "wait no, ",
        "wait no ",
        "no wait, ",
        "no wait ",
        "actually make it ",
        "i mean ",
    ] {
        if let Some(idx) = lower.find(marker) {
            let prefix = input[..idx].trim_end_matches([',', ' ']);
            let replacement = input[idx + marker.len()..].trim();
            if !replacement.is_empty() {
                let prefix_words: Vec<&str> = prefix.split_whitespace().collect();
                let repl_words = replacement.split_whitespace().count();
                if prefix_words.len() > repl_words + 1 && repl_words <= 3 {
                    let kept = prefix_words[..prefix_words.len() - repl_words].join(" ");
                    return format!("{kept} {replacement}");
                }
                return replacement.to_string();
            }
        }
    }
    input.to_string()
}

fn apply_punctuation_and_tone(
    input: &str,
    tone: TonePreset,
    auto_capitalize: bool,
    strip_trailing_period: bool,
) -> String {
    if input.is_empty() {
        return String::new();
    }

    let normalized = if tone == TonePreset::Formal {
        expand_formal_contractions(input)
    } else {
        input.to_string()
    };

    let mut out = if auto_capitalize && !is_identifier_like(&normalized) {
        let mut chars = normalized.chars();
        let first = chars.next().unwrap();
        let mut s = String::with_capacity(normalized.len() + 1);
        if first.is_ascii_alphabetic() {
            s.push(first.to_ascii_uppercase());
        } else {
            s.push(first);
        }
        s.push_str(chars.as_str());
        s
    } else {
        normalized
    };

    let word_count = out.split_whitespace().count();
    let ends_punct = out.ends_with(['.', '!', '?', ':', ';']);

    match tone {
        TonePreset::Casual => {
            out = out.trim_end_matches('.').to_string();
        }
        TonePreset::Neutral => {
            if !ends_punct && word_count >= 4 {
                out.push('.');
            }
        }
        TonePreset::Formal => {
            if !ends_punct && word_count >= 2 {
                out.push('.');
            }
        }
        TonePreset::Technical => {
            if !ends_punct && word_count >= 5 && !is_identifier_like(&out) {
                out.push('.');
            }
        }
    }

    if strip_trailing_period {
        out = out.trim_end_matches('.').to_string();
    }

    out
}

fn is_identifier_like(s: &str) -> bool {
    let first = s.split_whitespace().next().unwrap_or("");
    first.contains('_')
        || first.contains('/')
        || first.contains('\\')
        || first.starts_with("--")
        || first.chars().skip(1).any(|c| c.is_ascii_uppercase())
}

fn expand_formal_contractions(input: &str) -> String {
    let mut s = input.to_string();
    for (pat, rep) in [
        ("gonna", "going to"),
        ("wanna", "want to"),
        ("gotta", "got to"),
        ("kinda", "kind of"),
    ] {
        let (next, _) = replace_case_insensitive_phrase(&s, pat, rep);
        s = next;
    }
    s
}

fn replace_case_insensitive_phrase(
    haystack: &str,
    phrase: &str,
    replacement: &str,
) -> (String, bool) {
    let lower_h = haystack.to_lowercase();
    let lower_n = phrase.to_lowercase();
    if lower_n.is_empty() || !lower_h.contains(&lower_n) {
        return (haystack.to_string(), false);
    }

    let mut result = String::with_capacity(haystack.len());
    let mut cursor = 0;
    let mut changed = false;

    while let Some(pos) = lower_h[cursor..].find(&lower_n) {
        let abs = cursor + pos;
        let end = abs + lower_n.len();
        let left_ok = abs == 0
            || !haystack[..abs]
                .chars()
                .next_back()
                .is_some_and(char::is_alphanumeric);
        let right_ok = end == haystack.len()
            || !haystack[end..]
                .chars()
                .next()
                .is_some_and(char::is_alphanumeric);

        if left_ok && right_ok {
            result.push_str(&haystack[cursor..abs]);
            result.push_str(replacement);
            changed = true;
            cursor = end;
        } else {
            let next_char_len = haystack[abs..].chars().next().map_or(1, char::len_utf8);
            result.push_str(&haystack[cursor..abs + next_char_len]);
            cursor = abs + next_char_len;
        }
    }
    result.push_str(&haystack[cursor..]);
    (result, changed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cleans_fillers_applies_dictionary_corrections_and_tone() {
        let dict = vec![DictionaryEntry {
            id: 1,
            term: "Moonshine Voice".into(),
            hint: String::new(),
            enabled: true,
        }];
        let formal = ResolvedRule {
            tone: TonePreset::Formal,
            ..ResolvedRule::from_settings(&AppSettings::default())
        };
        let (out, expanded) =
            refine_transcript("um gonna test moonshine voice", &dict, &[], &formal);
        assert!(!expanded);
        assert_eq!(out, "Going to test Moonshine Voice.");

        let casual = ResolvedRule {
            tone: TonePreset::Casual,
            ..ResolvedRule::from_settings(&AppSettings::default())
        };
        let (out_casual, _) = refine_transcript("uh sounds good to me.", &[], &[], &casual);
        assert_eq!(out_casual, "Sounds good to me");

        let neutral = ResolvedRule::from_settings(&AppSettings::default());
        let (corrected, _) =
            refine_transcript("let us meet at 3pm wait no 4pm", &[], &[], &neutral);
        assert_eq!(corrected, "Let us meet at 4pm.");
    }

    #[test]
    fn respects_rule_toggles_and_disabled_rules() {
        let settings = AppSettings::default();
        let rules = vec![AppRule {
            id: 1,
            process_pattern: "Slack.exe".into(),
            title_pattern: String::new(),
            tone_preset: TonePreset::Casual,
            enabled: false,
            raw_mode: false,
            remove_fillers: true,
            auto_capitalize: true,
            strip_trailing_period: true,
            paste_shortcut: PasteShortcut::CtrlV,
        }];
        let ctx = ActiveContext {
            process_name: "Slack.exe".into(),
            window_title: "general".into(),
        };
        let matched = match_app_rule(&ctx, &rules, &settings);
        assert_eq!(matched.tone, TonePreset::Neutral);

        let no_period = ResolvedRule {
            strip_trailing_period: true,
            remove_fillers: false,
            ..ResolvedRule::from_settings(&settings)
        };
        let (out, _) = refine_transcript("um sounds great today.", &[], &[], &no_period);
        assert_eq!(out, "Um sounds great today");
    }

    #[test]
    fn expands_voice_snippets() {
        let snippets = vec![SnippetEntry {
            id: 1,
            trigger_phrase: "my calendly".into(),
            replacement_text: "https://cal.example.com".into(),
            enabled: true,
        }];
        let rule = ResolvedRule::from_settings(&AppSettings::default());
        let (out, expanded) = refine_transcript("Insert my calendly.", &[], &snippets, &rule);
        assert!(expanded);
        assert_eq!(out, "https://cal.example.com");
    }

    #[test]
    fn boundary_spacing_adds_space_only_when_needed() {
        assert_eq!(
            apply_boundary_spacing(Some("t."), "After that get the work done."),
            " After that get the work done."
        );
        assert_eq!(apply_boundary_spacing(Some("lo"), "world"), " world");
        assert_eq!(apply_boundary_spacing(Some("a,"), "then"), " then");
        assert_eq!(apply_boundary_spacing(Some("a)"), "and"), " and");
        assert_eq!(apply_boundary_spacing(Some("o\""), "Next"), " Next");
        assert_eq!(apply_boundary_spacing(None, "Hello."), "Hello.");
        assert_eq!(apply_boundary_spacing(Some(""), "Hello."), "Hello.");
        assert_eq!(apply_boundary_spacing(Some(". "), "After"), "After");
        assert_eq!(apply_boundary_spacing(Some(".\n"), "After"), "After");
        assert_eq!(apply_boundary_spacing(Some("\r\n"), "After"), "After");
        assert_eq!(apply_boundary_spacing(Some(" ("), "hello"), "hello");
        assert_eq!(apply_boundary_spacing(Some("src/"), "main.rs"), "main.rs");
        assert_eq!(apply_boundary_spacing(Some("@"), "alice"), "alice");
        assert_eq!(apply_boundary_spacing(Some("d \""), "Hello"), "Hello");
        assert_eq!(apply_boundary_spacing(Some("\""), "Hello"), "Hello");
        assert_eq!(apply_boundary_spacing(Some("t."), "!"), "!");
        assert_eq!(apply_boundary_spacing(Some("t."), ""), "");
    }
}
