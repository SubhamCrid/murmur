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
        if rule.remove_fillers {
            s = dedupe_word_stutters(&s);
        }
        s = apply_spoken_formatting(&s);
        if rule.auto_capitalize && rule.tone != TonePreset::Technical {
            s = fix_pronoun_i_casing(&s);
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

    text = apply_dictionary(&text, dictionary);
    if !rule.raw_mode && rule.tone != TonePreset::Technical {
        text = normalize_mid_sentence_caps(&text, dictionary);
    }

    text = collapse_whitespace_preserving_newlines(&text);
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

/// Prepares raw dictation for the Local AI model without destructively running
/// heuristic self-correction cuts beforehand—so the LLM can decide semantically
/// which word, clause, or opening span the speaker canceled.
pub fn prepare_for_ai_refinement(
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

    let mut text = if rule.remove_fillers && !rule.raw_mode {
        strip_fillers(&trimmed)
    } else {
        trimmed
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

    text = apply_dictionary(&text, dictionary);
    text = apply_spoken_formatting(&text);
    text = collapse_whitespace_preserving_newlines(&text);
    (text, expanded_snippet)
}

/// Finalizes Local AI output by enforcing dictionary casing, stripping any
/// explicit reset/correction markers the small LLM left behind, and applying rule toggles.
pub fn finalize_ai_output(
    ai_text: &str,
    dictionary: &[DictionaryEntry],
    rule: &ResolvedRule,
) -> String {
    let mut text = ai_text.trim().to_string();
    if rule.resolve_corrections {
        text = resolve_inline_corrections(&text);
    }
    if rule.remove_fillers {
        text = dedupe_word_stutters(&text);
    }
    text = apply_dictionary(&text, dictionary);
    if rule.tone != TonePreset::Technical {
        text = normalize_mid_sentence_caps(&text, dictionary);
    }
    if rule.auto_capitalize && rule.tone != TonePreset::Technical {
        text = fix_pronoun_i_casing(&text);
    }
    text = collapse_whitespace_preserving_newlines(&text);
    if rule.strip_trailing_period {
        text = text.trim_end_matches('.').to_string();
    }
    text
}

/// Fast classifier for Smart Auto mode: decides whether a dictation actually benefits from
/// running the local LLM, or whether deterministic Rust cleanup already produces clean output.
pub fn needs_ai_refinement(raw: &str, rule: &ResolvedRule) -> bool {
    if rule.raw_mode {
        return false;
    }
    let words: Vec<&str> = raw.split_whitespace().collect();
    if words.is_empty() {
        return false;
    }
    let lower = raw.to_lowercase();
    let has_complex_cue = [
        "bullet",
        "numbered list",
        "first ",
        "second ",
        "third ",
        "actually",
        "wait no",
        "no wait",
        "no no",
        "cut ",
        "scratch ",
        "forget ",
        "ignore ",
        "skip ",
        "erase ",
        "never mind",
        "nevermind",
        "my bad",
        "instead",
        "i mean",
        "or rather",
        "kind of ",
        "you know",
    ]
    .iter()
    .any(|pat| lower.contains(pat));

    if words.len() <= 5 && !has_complex_cue {
        return false;
    }
    has_complex_cue || rule.tone == TonePreset::Formal
}

/// Handles common Command Mode transforms deterministically in <1 ms with 0 MB LLM overhead.
pub fn try_deterministic_command(selected: &str, instruction: &str) -> Option<String> {
    let trimmed_sel = selected.trim();
    if trimmed_sel.is_empty() {
        return None;
    }
    let cmd = instruction
        .trim()
        .trim_end_matches(['.', '!', '?'])
        .to_lowercase();

    if matches!(
        cmd.as_str(),
        "uppercase" | "make uppercase" | "all caps" | "make this all caps" | "capitalize all"
    ) {
        return Some(trimmed_sel.to_uppercase());
    }
    if matches!(
        cmd.as_str(),
        "lowercase" | "make lowercase" | "all lowercase" | "lower case"
    ) {
        return Some(trimmed_sel.to_lowercase());
    }
    if matches!(cmd.as_str(), "title case" | "make title case" | "capitalize") {
        let titled = trimmed_sel
            .split_whitespace()
            .map(|w| {
                let mut chs = w.chars();
                match chs.next() {
                    Some(first) => {
                        let mut out = first.to_uppercase().to_string();
                        out.push_str(&chs.as_str().to_lowercase());
                        out
                    }
                    None => String::new(),
                }
            })
            .collect::<Vec<_>>()
            .join(" ");
        return Some(titled);
    }
    if matches!(cmd.as_str(), "snake case" | "make snake case" | "to snake case") {
        let words = split_identifier_words(trimmed_sel);
        if !words.is_empty() {
            return Some(words.into_iter().map(|w| w.to_lowercase()).collect::<Vec<_>>().join("_"));
        }
    }
    if matches!(cmd.as_str(), "camel case" | "make camel case" | "to camel case") {
        let words = split_identifier_words(trimmed_sel);
        if !words.is_empty() {
            let mut out = String::new();
            for (i, w) in words.into_iter().enumerate() {
                if i == 0 {
                    out.push_str(&w.to_lowercase());
                } else {
                    let mut chs = w.chars();
                    if let Some(first) = chs.next() {
                        out.extend(first.to_uppercase());
                        out.push_str(&chs.as_str().to_lowercase());
                    }
                }
            }
            return Some(out);
        }
    }
    if matches!(cmd.as_str(), "sort lines" | "alphabetize" | "sort alphabetically") {
        let mut lines: Vec<&str> = trimmed_sel
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .collect();
        if lines.len() > 1 {
            lines.sort_by_key(|a| a.to_lowercase());
            return Some(lines.join("\n"));
        }
    }
    if matches!(
        cmd.as_str(),
        "bullet list" | "make this a bullet list" | "bullet this" | "turn into bullets"
    ) {
        let items: Vec<String> = if trimmed_sel.contains('\n') {
            trimmed_sel
                .lines()
                .map(str::trim)
                .filter(|l| !l.is_empty())
                .map(|l| format!("- {}", l.trim_start_matches(['-', '*', '•', ' '])))
                .collect()
        } else {
            trimmed_sel
                .split([',', ';'])
                .map(str::trim)
                .filter(|l| !l.is_empty())
                .map(|l| format!("- {l}"))
                .collect()
        };
        if !items.is_empty() {
            return Some(items.join("\n"));
        }
    }
    if matches!(cmd.as_str(), "trim whitespace" | "clean whitespace") {
        return Some(collapse_whitespace(trimmed_sel));
    }

    None
}

fn split_identifier_words(s: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut current = String::new();
    for ch in s.chars() {
        if !ch.is_alphanumeric() {
            if !current.is_empty() {
                words.push(std::mem::take(&mut current));
            }
        } else if ch.is_uppercase()
            && !current.is_empty()
            && current.chars().last().is_some_and(|c| c.is_lowercase())
        {
            words.push(std::mem::take(&mut current));
            current.push(ch);
        } else {
            current.push(ch);
        }
    }
    if !current.is_empty() {
        words.push(current);
    }
    words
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

fn collapse_whitespace_preserving_newlines(s: &str) -> String {
    let normalized = s.replace("\r\n", "\n");
    normalized
        .split('\n')
        .map(collapse_whitespace)
        .collect::<Vec<_>>()
        .join("\n")
        .trim()
        .to_string()
}

fn dedupe_word_stutters(input: &str) -> String {
    let tokens: Vec<&str> = input.split_whitespace().collect();
    if tokens.len() < 2 {
        return input.to_string();
    }
    let mut out: Vec<&str> = Vec::with_capacity(tokens.len());
    let mut prev_norm = String::new();
    for tok in tokens {
        let norm = tok
            .trim_matches(|c: char| !c.is_alphanumeric())
            .to_lowercase();
        let has_punct = tok.ends_with(['.', ',', '!', '?', ';', ':']);
        if !norm.is_empty() && norm == prev_norm && !has_punct {
            continue;
        }
        prev_norm = if has_punct { String::new() } else { norm };
        out.push(tok);
    }

    // Collapse immediate 2-word phrase stutters (e.g. "focus on Focus on" -> "focus on").
    let mut final_out: Vec<&str> = Vec::with_capacity(out.len());
    let mut i = 0;
    while i < out.len() {
        if i + 3 < out.len() {
            let norm = |s: &str| {
                s.trim_matches(|c: char| !c.is_alphanumeric())
                    .to_lowercase()
            };
            let no_mid_punct = !out[i].ends_with(['.', '!', '?'])
                && !out[i + 1].ends_with(['.', ',', '!', '?']);
            if no_mid_punct
                && norm(out[i]) == norm(out[i + 2])
                && norm(out[i + 1]) == norm(out[i + 3])
                && !norm(out[i]).is_empty()
            {
                final_out.push(out[i]);
                final_out.push(out[i + 1]);
                i += 4;
                continue;
            }
        }
        final_out.push(out[i]);
        i += 1;
    }

    final_out.join(" ")
}

fn apply_spoken_formatting(input: &str) -> String {
    let mut s = input.to_string();
    for (pat, rep) in [
        ("new paragraph,", "\n\n"),
        ("new paragraph.", "\n\n"),
        ("new paragraph", "\n\n"),
        ("new line,", "\n"),
        ("new line.", "\n"),
        ("new line", "\n"),
        ("bullet point,", "\n- "),
        ("bullet point", "\n- "),
    ] {
        let (next, _) = replace_case_insensitive_phrase(&s, pat, rep);
        s = next;
    }
    s
}

fn apply_dictionary(input: &str, dictionary: &[DictionaryEntry]) -> String {
    let mut text = input.to_string();
    for d in dictionary.iter().filter(|d| d.enabled) {
        let term = d.term.trim();
        if term.is_empty() {
            continue;
        }
        let (replaced, _) = replace_case_insensitive_phrase(&text, term, term);
        text = replaced;

        for alias in d.hint.split([',', ';']).map(str::trim).filter(|a| !a.is_empty()) {
            let (replaced, _) = replace_case_insensitive_phrase(&text, alias, term);
            text = replaced;
        }
    }

    // Phonetic / near-spelling pass for single-word terms (>= 5 chars) not yet matched.
    let single_terms: Vec<(&str, String)> = dictionary
        .iter()
        .filter(|d| d.enabled)
        .map(|d| d.term.trim())
        .filter(|t| t.len() >= 5 && !t.contains(' '))
        .map(|t| (t, soundex(t)))
        .collect();

    if single_terms.is_empty() {
        return text;
    }

    text.split('\n')
        .map(|line| {
            line.split_whitespace()
                .map(|tok| {
                    let prefix_len = tok
                        .find(|c: char| c.is_alphanumeric())
                        .unwrap_or(tok.len());
                    let suffix_start = tok
                        .rfind(|c: char| c.is_alphanumeric())
                        .map_or(prefix_len, |idx| {
                            idx + tok[idx..].chars().next().map_or(1, char::len_utf8)
                        });
                    if suffix_start <= prefix_len {
                        return tok.to_string();
                    }
                    let core = &tok[prefix_len..suffix_start];
                    if core.len() < 4 {
                        return tok.to_string();
                    }
                    let core_lower = core.to_lowercase();
                    let core_sdx = soundex(core);
                    for (term, term_sdx) in &single_terms {
                        let term_lower = term.to_lowercase();
                        if core_lower == term_lower {
                            return tok.to_string();
                        }
                        let dist = levenshtein(&core_lower, &term_lower);
                        let max_dist = if term.len() >= 8 { 2 } else { 1 };
                        if dist <= max_dist || (!core_sdx.is_empty() && core_sdx == *term_sdx && dist <= 3) {
                            return format!("{}{term}{}", &tok[..prefix_len], &tok[suffix_start..]);
                        }
                    }
                    tok.to_string()
                })
                .collect::<Vec<_>>()
                .join(" ")
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn soundex(word: &str) -> String {
    let mut chars = word
        .chars()
        .filter(|c| c.is_ascii_alphabetic())
        .map(|c| c.to_ascii_uppercase());
    let Some(first) = chars.next() else {
        return String::new();
    };
    let code = |c: char| -> Option<char> {
        match c {
            'B' | 'F' | 'P' | 'V' => Some('1'),
            'C' | 'G' | 'J' | 'K' | 'Q' | 'S' | 'X' | 'Z' => Some('2'),
            'D' | 'T' => Some('3'),
            'L' => Some('4'),
            'M' | 'N' => Some('5'),
            'R' => Some('6'),
            _ => None,
        }
    };
    let mut out = String::with_capacity(4);
    out.push(first);
    let mut last_code = code(first);
    for ch in chars {
        if out.len() == 4 {
            break;
        }
        let c = code(ch);
        if let Some(digit) = c
            && Some(digit) != last_code
        {
            out.push(digit);
        }
        if !matches!(ch, 'H' | 'W') {
            last_code = c;
        }
    }
    while out.len() < 4 {
        out.push('0');
    }
    out
}

fn levenshtein(a: &str, b: &str) -> usize {
    let a_chars: Vec<char> = a.chars().collect();
    let b_chars: Vec<char> = b.chars().collect();
    let mut prev: Vec<usize> = (0..=b_chars.len()).collect();
    let mut curr = vec![0usize; b_chars.len() + 1];
    for (i, &ac) in a_chars.iter().enumerate() {
        curr[0] = i + 1;
        for (j, &bc) in b_chars.iter().enumerate() {
            let cost = usize::from(ac != bc);
            curr[j + 1] = (curr[j] + 1).min(prev[j + 1] + 1).min(prev[j] + cost);
        }
        std::mem::swap(&mut prev, &mut curr);
    }
    prev[b_chars.len()]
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
    let mut best_reset_end: Option<usize> = None;
    for (phrase, min_prefix_words) in [
        ("scratch all that", 0usize),
        ("scratch that", 0),
        ("cut all that", 0),
        ("cut it off", 2),
        ("cut there", 2),
        ("forget all that", 0),
        ("forget that", 2),
        ("ignore all that", 0),
        ("erase all that", 0),
        ("erase that", 2),
        ("start over", 2),
        ("never mind", 2),
        ("nevermind", 2),
        ("no no no", 2),
    ] {
        if let Some(idx) = find_last_word_boundary_phrase(&lower, phrase) {
            let prefix_words = input[..idx].split_whitespace().count();
            let mut end = idx + phrase.len();
            // Consume any extra repeated "no"s (e.g. "no no no no") right after the phrase.
            if phrase == "no no no" {
                while lower[end..].starts_with(" no") {
                    end += 3;
                }
            }
            if prefix_words >= min_prefix_words
                && best_reset_end.is_none_or(|prev| end > prev)
            {
                best_reset_end = Some(end);
            }
        }
    }
    if let Some(end) = best_reset_end {
        let after = input[end..].trim_start_matches([',', '.', '!', '?', ' ']);
        if !after.is_empty() {
            return capitalize_first_ascii(after);
        }
    }
    for marker in [
        "no actually, ",
        "no actually ",
        "no, actually, ",
        "no, actually ",
        "wait no, ",
        "wait no ",
        "no wait, ",
        "no wait ",
        "actually make it ",
        "cut that, ",
        "cut that. ",
        "cut that ",
        "my bad. ",
        "my bad, ",
        "my bad ",
        "i mean ",
    ] {
        if let Some(idx) = lower.find(marker) {
            let sent_start = input[..idx]
                .rfind(['.', '!', '?'])
                .map_or(0, |p| p + 1);
            let earlier_sentences = input[..sent_start].trim();
            let prefix = input[sent_start..idx].trim_matches([',', ' ']);
            let replacement = input[idx + marker.len()..].trim();
            if !replacement.is_empty() {
                let prefix_words: Vec<&str> = prefix.split_whitespace().collect();
                let clause_head = replacement
                    .split([',', ';', '.'])
                    .next()
                    .unwrap_or(replacement)
                    .trim();
                let head_words = clause_head.split_whitespace().count();
                let current_fixed = if head_words > 0 && head_words <= 3 && prefix_words.len() > head_words + 1 {
                    let kept = prefix_words[..prefix_words.len() - head_words].join(" ");
                    format!("{kept} {replacement}")
                } else if !earlier_sentences.is_empty() {
                    capitalize_first_ascii(replacement)
                } else {
                    replacement.to_string()
                };
                return if earlier_sentences.is_empty() {
                    current_fixed
                } else {
                    format!("{earlier_sentences} {current_fixed}")
                };
            }
        }
    }
    input.to_string()
}

fn capitalize_first_ascii(s: &str) -> String {
    let mut chs = s.chars();
    let Some(first) = chs.next() else {
        return String::new();
    };
    let mut out = String::with_capacity(s.len());
    out.push(first.to_ascii_uppercase());
    out.push_str(chs.as_str());
    out
}

fn find_last_word_boundary_phrase(lower_haystack: &str, lower_phrase: &str) -> Option<usize> {
    let mut search_end = lower_haystack.len();
    while let Some(pos) = lower_haystack[..search_end].rfind(lower_phrase) {
        let end = pos + lower_phrase.len();
        let left_ok = pos == 0
            || !lower_haystack[..pos]
                .chars()
                .next_back()
                .is_some_and(char::is_alphanumeric);
        let right_ok = end == lower_haystack.len()
            || !lower_haystack[end..]
                .chars()
                .next()
                .is_some_and(char::is_alphanumeric);
        if left_ok && right_ok {
            return Some(pos);
        }
        search_end = pos;
    }
    None
}

fn fix_pronoun_i_casing(input: &str) -> String {
    let mut s = input.to_string();
    for (pat, rep) in [
        ("i", "I"),
        ("i'm", "I'm"),
        ("i've", "I've"),
        ("i'd", "I'd"),
        ("i'll", "I'll"),
    ] {
        let (next, _) = replace_case_insensitive_phrase(&s, pat, rep);
        s = next;
    }
    s
}

/// Lowercases Moonshine's stray mid-sentence capitals on common non-proper-noun words
/// (e.g. "miss it Then we... This week") while leaving sentence starts, acronyms,
/// dictionary terms, days/months, and proper nouns capitalized.
fn normalize_mid_sentence_caps(input: &str, dictionary: &[DictionaryEntry]) -> String {
    const COMMON_LOWER_WORDS: &[&str] = &[
        "a", "an", "and", "or", "but", "so", "yet", "nor", "for", "if", "then", "than", "that",
        "this", "these", "those", "the", "my", "our", "your", "their", "his", "her", "its", "we",
        "we'll", "we've", "we're", "we'd", "you", "you'll", "you've", "you're", "they", "they'll",
        "they're", "he", "she", "it", "it's", "there", "here", "where", "when", "while", "why",
        "how", "what", "which", "who", "whom", "whose", "because", "since", "although", "though",
        "unless", "until", "after", "before", "during", "through", "between", "among", "about",
        "above", "below", "under", "over", "into", "onto", "from", "with", "without", "within",
        "against", "at", "by", "in", "on", "of", "to", "as", "is", "are", "was", "were", "be",
        "been", "being", "am", "can", "could", "will", "would", "should", "shall", "may", "might",
        "must", "do", "does", "did", "have", "has", "had", "get", "got", "give", "put", "make",
        "take", "keep", "let", "tell", "think", "know", "see", "want", "need", "try", "go",
        "come", "look", "use", "find", "work", "act", "acting", "also", "just", "only", "even",
        "still", "already", "now", "soon", "later", "very", "much", "more", "most", "some", "any",
        "every", "all", "both", "each", "few", "many", "such", "no", "not", "yes", "well",
    ];

    let dict_terms: Vec<String> = dictionary
        .iter()
        .filter(|d| d.enabled)
        .map(|d| d.term.trim().to_lowercase())
        .filter(|t| !t.is_empty())
        .collect();

    input
        .split('\n')
        .map(|line| {
            let tokens: Vec<&str> = line.split_whitespace().collect();
            let mut out = Vec::with_capacity(tokens.len());
            let mut at_sentence_start = true;

            for tok in tokens {
                let is_all_caps = tok
                    .chars()
                    .filter(|c| c.is_alphabetic())
                    .all(|c| c.is_uppercase())
                    && tok.chars().filter(|c| c.is_alphabetic()).count() > 1;
                let core_lower = tok
                    .trim_matches(|c: char| !c.is_alphanumeric() && c != '\'')
                    .to_lowercase();
                let in_dict = dict_terms.iter().any(|dt| dt == &core_lower);

                let fixed = if !at_sentence_start
                    && !is_all_caps
                    && !in_dict
                    && tok.chars().next().is_some_and(|c| c.is_ascii_uppercase())
                    && COMMON_LOWER_WORDS.contains(&core_lower.as_str())
                {
                    let mut chs = tok.chars();
                    let first = chs.next().unwrap();
                    let mut s = String::with_capacity(tok.len());
                    s.push(first.to_ascii_lowercase());
                    s.push_str(chs.as_str());
                    s
                } else {
                    tok.to_string()
                };

                at_sentence_start = tok.ends_with(['.', '!', '?', ':']);
                out.push(fixed);
            }
            out.join(" ")
        })
        .collect::<Vec<_>>()
        .join("\n")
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

    #[test]
    fn phonetic_dictionary_spoken_formatting_and_fast_commands() {
        let dict = vec![DictionaryEntry {
            id: 1,
            term: "Kubernetes".into(),
            hint: "cube ernetes, k8s".into(),
            enabled: true,
        }];
        let rule = ResolvedRule::from_settings(&AppSettings::default());
        let (out, _) = refine_transcript(
            "the the deployment on k8s new line bullet point check Kubernetis",
            &dict,
            &[],
            &rule,
        );
        assert!(out.contains("Kubernetes"));
        assert!(out.contains("\n- check Kubernetes"));
        assert!(!out.to_lowercase().contains("the the"));

        assert_eq!(
            try_deterministic_command("hello world", "snake case").as_deref(),
            Some("hello_world")
        );
        assert_eq!(
            try_deterministic_command("alpha, beta, gamma", "bullet list").as_deref(),
            Some("- alpha\n- beta\n- gamma")
        );
        assert!(!needs_ai_refinement("sounds good", &rule));
        assert!(needs_ai_refinement(
            "we should first check the logs and then actually wait no restart the service",
            &rule
        ));

        let (cut_out, _) = refine_transcript(
            "So I need you to tell me what to do here. I don't know cut all that. Let's talk about this on the meeting.",
            &[],
            &[],
            &rule,
        );
        assert_eq!(cut_out, "Let's talk about this on the meeting.");

        let (sent_cut, _) = refine_transcript(
            "First sentence stays. Second one is wrong my bad the real second sentence.",
            &[],
            &[],
            &rule,
        );
        assert_eq!(
            sent_cut,
            "First sentence stays. The real second sentence."
        );

        let (nm_cut, _) = refine_transcript(
            "So i need you to tell me what to do i don't know never mind let's talk about this.",
            &[],
            &[],
            &rule,
        );
        assert_eq!(nm_cut, "Let's talk about this.");

        let (cut_off, _) = refine_transcript(
            "So i need you to tell me how to approach this cut it off i need you to tell me how to present it.",
            &[],
            &[],
            &rule,
        );
        assert_eq!(cut_off, "I need you to tell me how to present it.");

        let (row9, _) = refine_transcript(
            "I think we should get it done by tomorrow morning if by any chance we miss it Then we can give it by Friday This week or next week's Thursday.",
            &[],
            &[],
            &rule,
        );
        assert_eq!(
            row9,
            "I think we should get it done by tomorrow morning if by any chance we miss it then we can give it by Friday this week or next week's Thursday."
        );
        assert!(!needs_ai_refinement(
            "I think we should get it done by tomorrow morning if by any chance we miss it Then we can give it by Friday This week or next week's Thursday.",
            &rule
        ));

        let (partial_swap, _) = refine_transcript(
            "Send the email to Bob, no actually Sarah, and attach the Q3 deck.",
            &[],
            &[],
            &rule,
        );
        assert_eq!(
            partial_swap,
            "Send the email to Sarah, and attach the Q3 deck."
        );

        let (no_reset, _) = refine_transcript(
            "So i need you to tell me what to do here and i don't know no no no no Let's talk about this on the meeting.",
            &[],
            &[],
            &rule,
        );
        assert_eq!(no_reset, "Let's talk about this on the meeting.");
    }
}
