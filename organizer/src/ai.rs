//! Optional AI naming: the prompt a small local model gets and the cleanup of
//! its reply. The model only ever sees text that naming already scrubbed,
//! never the image.
//!
//! The window title already names the capture. The model only adds the topic
//! the title is missing, and what it adds has to come from the screen text.

use crate::naming::{sanitize_stem, NameSource, NameStyle, NameSuggestion, MAX_STEM_CHARS};
use crate::secrets::{find_secrets, scrub};
use crate::sensitive::contains_explicit;
use crate::OcrPage;

/// Something that can answer one naming prompt, such as a local model server.
pub trait AiNamer {
    /// The model's raw reply, or None when it failed or ran out of time.
    ///
    /// `examples` are the few-shot user/assistant turns sent before `user`, so
    /// every request opens with the same prompt prefix.
    fn complete(&self, system: &str, examples: &[(&str, &str)], user: &str) -> Option<String>;
}

pub const SYSTEM_PROMPT: &str = "You help name screenshot files. The file name already starts with the window title. Your job is to add the specific topic the title is missing.
You get the app, the window title, and text read from the screen by OCR, which has errors.
Reply with 2 to 6 words saying what this screenshot shows: the error, setting, message, article, product, or task.
- Use words that appear in the screen text.
- Do not repeat the app name or the window title.
- Never invent names, dates, prices, or numbers.
- Skip menus, sidebars, toolbars, and buttons.
- If the screen text adds nothing clear to the title, reply: none
Reply with the words only.";

/// Few-shot turns sent before the real request: one topic, one topic from an
/// error, and one screen with nothing to add.
pub const EXAMPLES: &[(&str, &str)] = &[
    (
        "App: Firefox\nWindow title: Pull requests · acme/web\nScreen text:\n\
Fix login redirect loop on Safari\nopened 2 days ago by jdoe\n\
Some checks were not successful\n1 failing check",
        "Login redirect loop fix failing check",
    ),
    (
        "App: Terminal\nWindow title: bash\nScreen text:\n$ cargo build --release\n\
error[E0425]: cannot find value `config` in this scope\n\
error: could not compile `server`",
        "Cargo build error config not found",
    ),
    (
        "App: Files\nWindow title: Downloads\nScreen text:\nName Size Modified\n\
Today Yesterday",
        "none",
    ),
];

/// Longest on-screen text sent to the model, in characters.
pub const MAX_PROMPT_TEXT_CHARS: usize = 400;

/// Words a topic does not have to prove on its own; they carry no subject.
const STOPWORDS: &[&str] = &[
    "a", "an", "and", "or", "of", "for", "to", "in", "on", "at", "by", "with", "from", "is", "are",
    "was", "be", "this", "that", "it", "its", "your", "you", "my", "our", "new", "about", "into",
    "over", "after", "before", "not", "no", "via", "vs",
];

/// Build the user message from the rule-based suggestion and the page text.
pub fn build_user_prompt(
    suggestion: &NameSuggestion,
    window_title: Option<&str>,
    screen_text: &str,
) -> String {
    let mut lines: Vec<String> = Vec::new();
    if let Some(app) = &suggestion.app {
        lines.push(format!("App: {app}"));
    }
    lines.push(format!("Window title: {}", title_subject(window_title)));
    lines.push("Screen text:".to_string());
    lines.push(if screen_text.is_empty() {
        "(none)".to_string()
    } else {
        screen_text.to_string()
    });
    lines.join("\n")
}

/// The window title without the app name it ends with, scrubbed, or
/// `(unknown)` when there is no usable title.
fn title_subject(window_title: Option<&str>) -> String {
    let subject = window_title
        .map(|title| scrub(&crate::naming::split_window_title(title).0))
        .map(|subject| subject.trim().to_string())
        .unwrap_or_default();
    if subject.is_empty() {
        "(unknown)".to_string()
    } else {
        subject
    }
}

/// The page's scrubbed lines in reading order, with a split negation repaired
/// and nothing else changed.
fn screen_lines(page: &OcrPage) -> Vec<String> {
    let mut lines: Vec<&crate::TextLine> = page.lines.iter().collect();
    lines.sort_by_key(|line| (line.y, line.x));
    lines
        .iter()
        .map(|line| join_split_negation(&scrub(line.text.trim())))
        .filter(|line| !line.is_empty())
        .collect()
}

/// The page's scrubbed lines with the OCR noise dropped and the result capped
/// for the prompt.
fn screen_text(lines: &[String]) -> String {
    let text = lines
        .iter()
        .filter(|line| reads_as_text(line.as_str()))
        .map(|line| line.as_str())
        .collect::<Vec<_>>()
        .join("\n");
    cap_text(&text)
}

/// Repair the OCR split "N ot activated" into "Not activated" on one line.
fn join_split_negation(line: &str) -> String {
    let tokens: Vec<&str> = line.split_whitespace().collect();
    let split = |window: &[&str]| {
        matches!(window[0], "N" | "n")
            && window[1].eq_ignore_ascii_case("ot")
            && word_form(window[2]) == "activated"
    };
    if !tokens.windows(3).any(|window| split(window)) {
        return line.to_string();
    }
    let mut out: Vec<String> = Vec::with_capacity(tokens.len());
    let mut index = 0;
    while index < tokens.len() {
        if index + 2 < tokens.len() && split(&tokens[index..index + 3]) {
            let initial = if tokens[index] == "N" { 'N' } else { 'n' };
            out.push(format!("{initial}ot"));
            index += 2;
        } else {
            out.push(tokens[index].to_string());
            index += 1;
        }
    }
    out.join(" ")
}

/// True when a line looks like text rather than OCR noise: at least two good
/// tokens, and good tokens for most of the line.
fn reads_as_text(line: &str) -> bool {
    let tokens: Vec<&str> = line.split_whitespace().collect();
    if tokens.is_empty() {
        return false;
    }
    let good = tokens.iter().filter(|token| is_good_token(token)).count();
    good >= 2 && good * 10 >= tokens.len() * 7
}

/// A token a real line of text could hold: a number, or a word with a vowel
/// that is not an up-and-down capital run a small model reads as noise.
fn is_good_token(token: &str) -> bool {
    if !token.is_empty() && token.chars().all(|c| c.is_ascii_digit()) {
        return true;
    }
    // The checks below only know Latin script; text in another script is
    // trusted to Tesseract's own confidence cut.
    if token.chars().any(|c| c.is_alphabetic() && !c.is_ascii()) {
        return true;
    }
    let letters: Vec<char> = token.chars().filter(|c| c.is_ascii_alphabetic()).collect();
    if letters.len() < 2 {
        return false;
    }
    if !letters
        .iter()
        .any(|c| matches!(c.to_ascii_lowercase(), 'a' | 'e' | 'i' | 'o' | 'u' | 'y'))
    {
        return false;
    }
    // "aBC" style runs come from misread badges and icons.
    !letters.windows(3).any(|run| {
        run[0].is_ascii_lowercase() && run[1].is_ascii_uppercase() && run[2].is_ascii_uppercase()
    })
}

/// Keep at most `MAX_PROMPT_TEXT_CHARS` characters, ending on a line break
/// when there is one.
fn cap_text(text: &str) -> String {
    if text.chars().count() <= MAX_PROMPT_TEXT_CHARS {
        return text.to_string();
    }
    let cut: String = text.chars().take(MAX_PROMPT_TEXT_CHARS).collect();
    match cut.rfind('\n') {
        Some(at) => cut[..at].to_string(),
        None => cut,
    }
}

/// The usable words in a model reply, or None when it cannot be used.
pub fn clean_reply(raw: &str) -> Option<String> {
    let mut text = raw.lines().map(str::trim).find(|line| !line.is_empty())?;
    text = strip_label(text);
    text = strip_wrapping(text);
    text = strip_extension(text);
    // The model says "none" when the text is too garbled to name.
    if text.eq_ignore_ascii_case("none") {
        return None;
    }
    if !find_secrets(text).is_empty() || contains_explicit(text) {
        return None;
    }
    let text = join_split_negation(text);
    // OCR reads badges and icons as stray letters ("nader dabit O post"); a
    // lone letter is noise unless it is a real one-letter word.
    let words: Vec<&str> = text
        .split_whitespace()
        // A filename on screen can lend the reply a pixel-density marker; the
        // organizer adds the capture's own marker back itself.
        .map(strip_density_marker)
        .filter(|word| !word.is_empty())
        .filter(|word| {
            let mut chars = word.chars();
            match (chars.next(), chars.next()) {
                (Some(only), None) => {
                    only.is_ascii_digit() || matches!(only, 'a' | 'A' | 'I' | '&' | '+')
                }
                _ => true,
            }
        })
        .collect();
    if !(1..=8).contains(&words.len()) {
        return None;
    }
    Some(words.join(" "))
}

/// The topic a model reply adds to the window title, or None when it cannot
/// be used: "none", ungrounded words, or only what the title already says.
pub fn topic_from_reply(
    raw: &str,
    title_subject: &str,
    app: Option<&str>,
    screen_text: &str,
) -> Option<String> {
    let reply = clean_reply(raw)?;
    let reply_states = state_signature(&word_states(&reply));

    // A topic has to come from the scene: most of its content words appear in
    // the screen text, or in the title the model was told to extend.
    let source = format!("{screen_text} {title_subject}").to_lowercase();
    let content: Vec<&str> = reply
        .split_whitespace()
        .filter(|word| word.chars().count() >= 3 && !is_stopword(word))
        .collect();
    let grounded = content
        .iter()
        .filter(|word| grounded_in(word, &source))
        .count();
    if !content.is_empty() && grounded * 4 < content.len() * 3 {
        return None;
    }

    // Never repeat the app or the window title: the name already has them.
    let skip: Vec<String> = title_subject
        .split_whitespace()
        .chain(app.into_iter().flat_map(str::split_whitespace))
        .map(word_form)
        .collect();
    let mut words: Vec<&str> = reply
        .split_whitespace()
        .filter(|word| is_negation_word(word) || !skip.contains(&word_form(word)))
        .collect();
    while words
        .first()
        .is_some_and(|word| is_stopword(word) && !is_negation_word(word))
    {
        words.remove(0);
    }
    while words.last().is_some_and(|word| is_stopword(word)) {
        words.pop();
    }
    if words.iter().filter(|word| !is_stopword(word)).count() < 2 {
        return None;
    }
    words.truncate(6);
    let topic = words.join(" ");
    if state_signature(&word_states(&topic)) != reply_states {
        return None;
    }
    Some(topic)
}

/// True when a content word starts somewhere in the lowercased source, by its
/// first five lowercase characters (the whole word when it is shorter).
fn grounded_in(word: &str, source: &str) -> bool {
    let head: String = word.to_lowercase().chars().take(5).collect();
    source.contains(&head)
}

/// `stem` without filler words left dangling at its end, e.g. after the
/// quality pass dropped the word that followed them.
pub(crate) fn trim_trailing_stopwords(stem: &str) -> String {
    let mut words: Vec<&str> = stem.split_whitespace().collect();
    while words.last().is_some_and(|word| is_stopword(word)) {
        words.pop();
    }
    words.join(" ")
}

fn is_stopword(word: &str) -> bool {
    let lower = word.to_lowercase();
    STOPWORDS.contains(&lower.as_str())
}

/// A word lowercased, with everything but its letters and digits dropped.
fn word_form(word: &str) -> String {
    word.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

/// True for an exact "not" or "no", the words that carry a negation.
fn is_negation_word(word: &str) -> bool {
    matches!(word_form(word).as_str(), "not" | "no")
}

/// How the surrounding words state a token: negated, unresolved, or plain.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Polarity {
    Positive,
    Negative,
    Unknown,
}

/// Words that negate the "activated" right after them.
const ACTIVATION_NEGATORS: &[&str] = &[
    "isnt", "wasnt", "arent", "werent", "dont", "doesnt", "didnt", "hasnt", "havent", "hadnt",
    "wont", "cant", "couldnt", "shouldnt", "wouldnt", "cannot",
];

/// Words that leave the "activated" right after them unresolved.
const ACTIVATION_UNKNOWNS: &[&str] = &["n", "ot", "nt", "no", "maybe"];

/// Words that only follow a negator as grammar, not as a negated subject.
const NEGATION_FILLERS: &[&str] = &["not", "no", "yet", "currently", "only"];

/// The clauses a line holds: a newline or a sentence separator ends context.
fn clauses(text: &str) -> impl Iterator<Item = &str> {
    text.split(" - ")
        .flat_map(|part| part.split(['\n', '.', '!', '?', ';']))
}

/// Every token with the state its immediate context gives it.
fn word_states(text: &str) -> Vec<(String, Polarity)> {
    let mut states = Vec::new();
    for clause in clauses(text) {
        let tokens: Vec<String> = clause
            .split(|c: char| !c.is_alphanumeric() && !matches!(c, '\'' | '\u{2019}'))
            .map(word_form)
            .filter(|token| !token.is_empty())
            .collect();
        for (index, token) in tokens.iter().enumerate() {
            let previous = index
                .checked_sub(1)
                .map(|previous| tokens[previous].as_str());
            let before = index
                .checked_sub(2)
                .map(|previous| tokens[previous].as_str());
            let polarity = if token.as_str() == "activated" {
                activation_polarity(previous, before)
            } else if previous.is_some_and(|word| matches!(word, "not" | "no"))
                && !NEGATION_FILLERS.contains(&token.as_str())
            {
                Polarity::Negative
            } else {
                Polarity::Positive
            };
            states.push((token.clone(), polarity));
        }
    }
    states
}

fn activation_polarity(previous: Option<&str>, before: Option<&str>) -> Polarity {
    match previous {
        Some("not") => Polarity::Negative,
        Some(word) if ACTIVATION_NEGATORS.contains(&word) => Polarity::Negative,
        Some(word)
            if matches!(word, "yet" | "currently") && before.is_some_and(|word| word == "not") =>
        {
            Polarity::Negative
        }
        Some(word) if ACTIVATION_UNKNOWNS.contains(&word) => Polarity::Unknown,
        _ => Polarity::Positive,
    }
}

/// The state-bearing tokens: every "activated" and every negative or unknown
/// token, in order.
fn state_signature(states: &[(String, Polarity)]) -> Vec<(String, Polarity)> {
    states
        .iter()
        .filter(|state| state.0.as_str() == "activated" || state.1 != Polarity::Positive)
        .cloned()
        .collect()
}

/// The ordered states in `states` for token names the topic tracks.
fn tracked_states(
    states: &[(String, Polarity)],
    tracked: &[(String, Polarity)],
) -> Vec<(String, Polarity)> {
    states
        .iter()
        .filter(|state| {
            tracked
                .iter()
                .any(|entry| entry.0.as_str() == state.0.as_str())
        })
        .cloned()
        .collect()
}

/// True when every state-bearing topic token has a matching definite state at
/// least once on the screen.
fn states_supported(topic: &str, evidence: &str) -> bool {
    let observed = word_states(evidence);
    for (token, polarity) in word_states(topic) {
        let tracked = token.as_str() == "activated"
            || polarity != Polarity::Positive
            || observed
                .iter()
                .any(|state| state.0.as_str() == token.as_str() && state.1 != Polarity::Positive);
        if !tracked {
            continue;
        }
        if polarity == Polarity::Unknown {
            return false;
        }
        let matches: Vec<Polarity> = observed
            .iter()
            .filter(|state| state.0.as_str() == token.as_str())
            .map(|state| state.1)
            .collect();
        if matches.is_empty() || matches.iter().any(|state| *state != polarity) {
            return false;
        }
    }
    true
}

/// The one activation status a settings capture states outright, or None when
/// no single line is exactly that sentence or the screen is not definite.
pub(crate) fn studio_activation_topic(page: &OcrPage) -> Option<&'static str> {
    let lines = screen_lines(page);
    let topic = lines.iter().find_map(|line| {
        let words: Vec<String> = line
            .split_whitespace()
            .map(word_form)
            .filter(|word| !word.is_empty())
            .collect();
        let words: Vec<&str> = words.iter().map(String::as_str).collect();
        match words.as_slice() {
            ["not", "activated", "on", "this", "device"] => Some("Studio not activated"),
            ["activated", "on", "this", "device"] => Some("Studio activated"),
            _ => None,
        }
    })?;
    let evidence = lines.join("\n");
    states_supported(topic, &evidence).then_some(topic)
}

/// True when the rendered name keeps every state-bearing topic word.
fn states_preserved(tracked: &[(String, Polarity)], styled: &str, stem: &str) -> bool {
    if tracked.is_empty() {
        return true;
    }
    tracked_states(&word_states(styled), tracked) == tracked_states(&word_states(stem), tracked)
}

/// `word` without a trailing "@2x"-style marker.
pub fn strip_density_marker(mut word: &str) -> &str {
    // Repeat: a name saved twice can carry "@2x@2x".
    while let Some(at) = word.rfind('@') {
        let marker = &word[at + 1..];
        match marker.strip_suffix(['x', 'X']) {
            Some(digits) if !digits.is_empty() && digits.chars().all(|c| c.is_ascii_digit()) => {
                word = &word[..at];
            }
            _ => break,
        }
    }
    word
}

/// Drop a leading "Filename:"-style label, ignoring case.
fn strip_label(text: &str) -> &str {
    for label in ["file name:", "filename:", "name:", "title:"] {
        if let Some(prefix) = text.get(..label.len()) {
            if prefix.eq_ignore_ascii_case(label) {
                return text[label.len()..].trim();
            }
        }
    }
    text
}

/// Drop quotes, backticks, and asterisks around the reply.
fn strip_wrapping(mut text: &str) -> &str {
    loop {
        let next = text.trim_matches(|c| {
            matches!(
                c,
                '"' | '\'' | '`' | '*' | '\u{201c}' | '\u{201d}' | '\u{2018}' | '\u{2019}'
            )
        });
        if next == text {
            return text;
        }
        text = next;
    }
}

/// Drop a trailing file extension, ignoring case.
fn strip_extension(text: &str) -> &str {
    for extension in [".png", ".jpg", ".jpeg", ".webp"] {
        if let Some(head) = strip_suffix_ignore_case(text, extension) {
            if !head.is_empty() {
                return head;
            }
        }
    }
    text
}

fn strip_suffix_ignore_case<'a>(text: &'a str, suffix: &str) -> Option<&'a str> {
    let start = text.len().checked_sub(suffix.len())?;
    let tail = text.get(start..)?;
    tail.eq_ignore_ascii_case(suffix).then(|| &text[..start])
}

/// The name the model adds to the rule-based one, or None when it fails, the
/// reply is unusable, or it says nothing the title does not.
pub fn ai_name(
    namer: &dyn AiNamer,
    suggestion: &NameSuggestion,
    window_title: Option<&str>,
    page: &OcrPage,
    style: NameStyle,
    day: &str,
) -> Option<String> {
    if suggestion.sensitivity.withholds_text() || !is_thin(suggestion) {
        return None;
    }
    let title = title_subject(window_title);
    let lines = screen_lines(page);
    let text = screen_text(&lines);
    let user = build_user_prompt(suggestion, window_title, &text);
    let reply = namer.complete(SYSTEM_PROMPT, EXAMPLES, &user)?;
    let topic = topic_from_reply(&reply, &title, suggestion.app.as_deref(), &text)?;
    let topic_states = state_signature(&word_states(&topic));
    // Only the model's words are untrusted, so only the topic goes through the
    // readability pass; the window title leads the name as it was read.
    let topic = crate::quality::readable_name(&topic)?;
    let topic = trim_trailing_stopwords(&topic);
    if state_signature(&word_states(&topic)) != topic_states {
        return None;
    }
    // The name keeps whatever the rule-based pass settled on.
    let base = match suggestion.source {
        NameSource::WindowTitle => crate::naming::name_base(&title, suggestion.app.as_deref()),
        NameSource::AppOnly => suggestion.app.clone(),
        _ => None,
    };
    let subject = match base {
        Some(base) => format!("{base} - {topic}"),
        None => topic.clone(),
    };
    let styled = crate::naming::styled_subject(
        &subject,
        suggestion.app.as_deref(),
        suggestion.source,
        style,
        day,
    );
    let stem = sanitize_stem(&styled, MAX_STEM_CHARS);
    let evidence = lines.join("\n");
    if !states_supported(&topic, &evidence) || !states_preserved(&topic_states, &styled, &stem) {
        return None;
    }
    // A cut long enough to leave the topic with one word is not worth a
    // rename: the title alone is a better name than a broken one.
    let lowered = stem.to_lowercase();
    let kept = topic
        .split_whitespace()
        .filter(|word| lowered.contains(&word.to_lowercase()))
        .count();
    if kept < 2 {
        return None;
    }
    Some(stem)
}

/// Words a window title needs before the model has nothing to add to it.
pub const DESCRIPTIVE_TITLE_WORDS: usize = 5;

/// True when the rule-based name says too little and the model may help: a
/// short or generic window title, an on-screen heading, or a fallback. A
/// title like `JaPrado. on X: "I really hope the parents got closure"`
/// already names the content, and the model only repeats it.
pub fn is_thin(suggestion: &NameSuggestion) -> bool {
    if suggestion.source != NameSource::WindowTitle {
        return true;
    }
    let app = suggestion.app.as_deref().unwrap_or("").to_lowercase();
    let words = suggestion
        .stem
        .split_whitespace()
        .filter(|word| {
            let letters = word.chars().filter(|c| c.is_alphanumeric()).count();
            letters >= 2 && word.to_lowercase() != app
        })
        .count();
    words < DESCRIPTIVE_TITLE_WORDS
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sensitive::Sensitivity;
    use crate::TextLine;
    use std::cell::Cell;

    struct Fixed(Option<String>);

    impl AiNamer for Fixed {
        fn complete(
            &self,
            _system: &str,
            _examples: &[(&str, &str)],
            _user: &str,
        ) -> Option<String> {
            self.0.clone()
        }
    }

    struct Counting {
        reply: Option<String>,
        calls: Cell<u32>,
    }

    impl AiNamer for Counting {
        fn complete(
            &self,
            _system: &str,
            _examples: &[(&str, &str)],
            _user: &str,
        ) -> Option<String> {
            self.calls.set(self.calls.get() + 1);
            self.reply.clone()
        }
    }

    fn suggestion() -> NameSuggestion {
        NameSuggestion {
            stem: "Home X".to_string(),
            app: Some("Chrome".to_string()),
            site: Some("x.com".to_string()),
            source: NameSource::WindowTitle,
            sensitivity: Sensitivity::Normal,
        }
    }

    fn page(lines: &[(&str, i32, i32)]) -> OcrPage {
        OcrPage {
            image_width: 1200,
            image_height: 800,
            lines: lines
                .iter()
                .map(|(text, x, y)| TextLine::new(*text, *x, *y, 600, 16))
                .collect(),
        }
    }

    fn named(reply: &str, page: &OcrPage) -> Option<String> {
        ai_name(
            &Fixed(Some(reply.to_string())),
            &suggestion(),
            Some("Home / X"),
            page,
            NameStyle::Clean,
            "2026-12-04",
        )
    }

    #[test]
    fn builds_a_prompt_from_the_suggestion_and_page() {
        let page = page(&[("Second line", 0, 80), ("First line", 0, 20)]);
        let text = screen_text(&screen_lines(&page));
        let prompt = build_user_prompt(&suggestion(), Some("Home / X"), &text);
        assert!(prompt.contains("App: Chrome"));
        assert!(!prompt.contains("Site:"));
        assert!(prompt.contains("Window title: Home / X"));
        assert!(prompt.contains("Screen text:\nFirst line\nSecond line"));
    }

    #[test]
    fn a_navigation_label_gives_way_to_the_page_subject() {
        let namer = Fixed(Some("Speed 1 announcement cost revealed".into()));
        let page = page(&[
            ("Speed 1 announcement cost revealed", 0, 40),
            ("Comments 12", 0, 80),
        ]);
        let name = ai_name(
            &namer,
            &suggestion(),
            Some("Home / X - Google Chrome"),
            &page,
            NameStyle::Clean,
            "2026-11-27",
        );
        assert_eq!(
            name.as_deref(),
            Some("X - Speed 1 announcement cost revealed")
        );
    }

    #[test]
    fn an_empty_page_says_none() {
        let text = screen_text(&screen_lines(&OcrPage::default()));
        let prompt = build_user_prompt(&suggestion(), None, &text);
        assert!(prompt.ends_with("Screen text:\n(none)"));
        assert!(prompt.contains("Window title: (unknown)"));
    }

    #[test]
    fn caps_the_page_text() {
        let long = vec!["text"; 400].join(" ");
        let page = page(&[(long.as_str(), 0, 0)]);
        let text = screen_text(&screen_lines(&page));
        assert_eq!(text.chars().count(), MAX_PROMPT_TEXT_CHARS);
    }

    #[test]
    fn noisy_lines_are_dropped_and_clean_ones_kept() {
        let page = page(&[("cc eo rT", 0, 0), ("Settings changed saved", 0, 20)]);
        assert_eq!(screen_text(&screen_lines(&page)), "Settings changed saved");
    }

    #[test]
    fn cleans_a_reply() {
        assert_eq!(
            clean_reply("WhalePanda post on earning ohms").as_deref(),
            Some("WhalePanda post on earning ohms")
        );
        assert_eq!(
            clean_reply("Filename: \"Quarterly sales report.png\"").as_deref(),
            Some("Quarterly sales report")
        );
        assert_eq!(
            clean_reply("\n\n  **Release notes for v2**  \nextra").as_deref(),
            Some("Release notes for v2")
        );
        assert_eq!(clean_reply("Hi").as_deref(), Some("Hi"));
        assert_eq!(
            clean_reply("one two three four five six seven eight nine"),
            None
        );
        assert_eq!(clean_reply("Login for jane@example.com page"), None);
        assert_eq!(clean_reply("nude photo set"), None);
        assert_eq!(clean_reply(""), None);
    }

    #[test]
    fn skips_the_model_for_a_private_window() {
        let namer = Counting {
            reply: Some("Quarterly sales review deck".to_string()),
            calls: Cell::new(0),
        };
        let mut private = suggestion();
        private.sensitivity = Sensitivity::PrivateWindow;
        let name = ai_name(
            &namer,
            &private,
            Some("Home / X"),
            &OcrPage::default(),
            NameStyle::Clean,
            "2026-11-27",
        );
        assert_eq!(name, None);
        assert_eq!(namer.calls.get(), 0);
    }

    #[test]
    fn composes_the_window_title_and_the_topic() {
        let namer = Fixed(Some("Face scan failed no masks yet".into()));
        let page = page(&[("Face scan failed", 0, 0), ("no masks yet", 0, 20)]);
        let mut record = suggestion();
        record.stem = "ApexShot Recording Editor".to_string();
        record.app = None;
        record.site = None;
        let name = ai_name(
            &namer,
            &record,
            Some("ApexShot Recording Editor"),
            &page,
            NameStyle::Clean,
            "2026-11-27",
        );
        assert_eq!(
            name.as_deref(),
            Some("ApexShot Recording Editor - Face scan failed no masks yet")
        );
    }

    #[test]
    fn dated_style_keeps_the_date_prefix() {
        let namer = Fixed(Some("Face scan failed no masks yet".into()));
        let page = page(&[("Face scan failed", 0, 0), ("no masks yet", 0, 20)]);
        let mut record = suggestion();
        record.stem = "ApexShot Settings".to_string();
        record.app = None;
        record.site = None;
        let name = ai_name(
            &namer,
            &record,
            Some("ApexShot Settings"),
            &page,
            NameStyle::Dated,
            "2026-11-27",
        );
        assert_eq!(
            name.as_deref(),
            Some("2026-11-27 ApexShot Settings - Face scan failed no masks yet")
        );
    }

    #[test]
    fn returns_none_when_the_model_fails() {
        let namer = Fixed(None);
        let name = ai_name(
            &namer,
            &suggestion(),
            Some("Home / X"),
            &OcrPage::default(),
            NameStyle::Clean,
            "2026-11-27",
        );
        assert_eq!(name, None);
    }

    #[test]
    fn a_none_reply_adds_no_topic() {
        assert_eq!(
            topic_from_reply("none", "ApexShot Settings", None, ""),
            None
        );
        assert_eq!(
            topic_from_reply("None", "ApexShot Settings", None, ""),
            None
        );
    }

    #[test]
    fn an_ungrounded_topic_is_refused() {
        assert_eq!(
            topic_from_reply(
                "Gmail inbox email thread",
                "ApexShot Settings",
                None,
                "Appearance and shortcuts\nDark theme enabled"
            ),
            None
        );
    }

    #[test]
    fn a_topic_that_only_repeats_the_title_is_refused() {
        assert_eq!(
            topic_from_reply(
                "Performance report on search results",
                "Performance on Search results",
                None,
                ""
            ),
            None
        );
    }

    #[test]
    fn a_grounded_topic_is_kept() {
        assert_eq!(
            topic_from_reply(
                "Face scan failed no masks yet",
                "ApexShot Recording Editor",
                None,
                "Face scan failed\nno masks yet"
            )
            .as_deref(),
            Some("Face scan failed no masks yet")
        );
    }

    #[test]
    fn an_ungrounded_reply_over_noise_is_rejected() {
        let namer = Fixed(Some("TOM Bil heading".into()));
        let page = page(&[
            ("TOM Bil QCc y Crarannchatc", 0, 0),
            ("Plain body text here", 0, 40),
        ]);
        let mut thin = suggestion();
        thin.source = NameSource::Fallback;
        assert_eq!(
            ai_name(&namer, &thin, None, &page, NameStyle::Clean, "2026-12-03"),
            None
        );
    }

    #[test]
    fn lines_in_other_scripts_are_kept() {
        assert!(reads_as_text("Настройки записи экрана"));
        assert!(reads_as_text("スクリーンショット 設定"));
        assert!(!reads_as_text("TOM Bil QCc y Crarannchatc"));
    }

    #[test]
    fn a_dangling_filler_word_is_trimmed() {
        assert_eq!(
            trim_trailing_stopwords("ApexShot Settings - names setting screenshots with"),
            "ApexShot Settings - names setting screenshots"
        );
        assert_eq!(trim_trailing_stopwords("Login required"), "Login required");
    }

    #[test]
    fn a_split_negation_is_joined_within_its_line() {
        for (line, expected) in [
            (
                "N ot activated on this device",
                "Not activated on this device",
            ),
            (
                "n ot activated on this device",
                "not activated on this device",
            ),
            (
                "N ot activated, on this device.",
                "Not activated, on this device.",
            ),
            (
                "Not activated on this device",
                "Not activated on this device",
            ),
            ("N ot active on this device", "N ot active on this device"),
            ("n ot", "n ot"),
        ] {
            assert_eq!(join_split_negation(line), expected, "{line}");
        }
    }

    #[test]
    fn activation_claims_must_match_the_screen() {
        let cases = [
            (
                "Not activated on this device",
                "Not activated on this device",
                Some("X - Not activated on this device"),
            ),
            (
                "N ot activated on this device",
                "Not activated on this device",
                Some("X - Not activated on this device"),
            ),
            (
                "Not activated on this device",
                "N ot activated on this device",
                Some("X - Not activated on this device"),
            ),
            (
                "Not activated on this device",
                "Activated on this device",
                None,
            ),
            (
                "N ot activated on this device",
                "Activated on this device",
                None,
            ),
            (
                "N ot activated on this device",
                "Activated/on this device",
                None,
            ),
            (
                "Activated on this device",
                "Not activated on this device",
                None,
            ),
            (
                "Activated on this device",
                "Activated on this device",
                Some("X - Activated on this device"),
            ),
        ];
        for (screen, reply, expected) in cases {
            let page = page(&[(screen, 0, 0)]);
            assert_eq!(
                named(reply, &page).as_deref(),
                expected,
                "{screen} / {reply}"
            );
        }
    }

    #[test]
    fn unresolved_or_mixed_activation_cannot_license_a_state() {
        let unresolved = page(&[("ot activated on this device", 0, 0)]);
        let mixed = page(&[
            ("Activated on this device", 0, 0),
            ("Not activated on this device", 0, 20),
        ]);
        for screen in [&unresolved, &mixed] {
            assert_eq!(named("Activated on this device", screen), None);
            assert_eq!(named("Not activated on this device", screen), None);
        }
        let loose = page(&[("Activation settings page", 0, 0)]);
        assert_eq!(named("Activated settings page", &loose), None);
    }

    #[test]
    fn an_unrelated_grounded_topic_ignores_a_negative_state() {
        let page = page(&[
            ("Not activated on this device", 0, 0),
            ("Notifications settings page", 0, 20),
        ]);
        assert_eq!(
            named("Notifications settings page", &page).as_deref(),
            Some("X - Notifications settings page")
        );
    }

    #[test]
    fn a_negative_line_past_the_prompt_cap_still_blocks_a_positive_claim() {
        let filler = "Activation settings saved for the account ".repeat(12);
        let page = page(&[
            ("Activated settings saved", 0, 0),
            (filler.as_str(), 0, 10),
            ("Not activated on this device", 0, 20),
        ]);
        assert_eq!(named("Activated settings saved", &page), None);
    }

    #[test]
    fn a_noisy_negative_line_still_blocks_a_positive_claim() {
        let page = page(&[
            ("N ot activated c c", 0, 0),
            ("Activated settings saved", 0, 20),
        ]);
        assert_eq!(named("Activated settings saved", &page), None);
    }

    #[test]
    fn a_cap_that_clips_the_state_is_refused() {
        let mut long_app = suggestion();
        long_app.app = Some("ApexShot Capture Editor Suite".to_string());
        let page = page(&[
            ("Not activated on this device", 0, 0),
            ("Device settings page", 0, 20),
        ]);
        let namer = Fixed(Some("device settings not activated".into()));
        assert_eq!(
            ai_name(
                &namer,
                &long_app,
                Some("Home / X"),
                &page,
                NameStyle::ByApp,
                "2026-12-04",
            ),
            None
        );
    }

    #[test]
    fn immediate_negation_in_the_screen_is_preserved() {
        let cases = [
            (
                "No masks detected in the scan",
                "No masks detected in the scan",
                Some("X - No masks detected in the scan"),
            ),
            (
                "No masks detected in the scan",
                "Masks detected in the scan",
                None,
            ),
            (
                "Face scan failed no masks yet",
                "Face scan failed no masks yet",
                Some("X - Face scan failed no masks yet"),
            ),
        ];
        for (screen, reply, expected) in cases {
            let page = page(&[(screen, 0, 0)]);
            assert_eq!(
                named(reply, &page).as_deref(),
                expected,
                "{screen} / {reply}"
            );
        }
    }

    #[test]
    fn a_leading_not_is_kept_and_a_lost_state_is_refused() {
        assert_eq!(
            topic_from_reply(
                "Not activated on this device",
                "ApexShot Settings",
                None,
                "Not activated on this device"
            )
            .as_deref(),
            Some("Not activated on this device")
        );
        assert_eq!(
            topic_from_reply(
                "Not activated prompt dialog",
                "Not activated settings",
                None,
                "Not activated prompt dialog"
            ),
            None
        );
        assert_eq!(
            topic_from_reply(
                "Not prompt activated dialog",
                "Prompt",
                None,
                "Not prompt activated dialog"
            ),
            None
        );
    }

    #[test]
    fn a_dedup_that_drops_the_state_word_is_refused() {
        let mut record = suggestion();
        record.stem = "Not activated settings".to_string();
        let page = page(&[("Not activated prompt dialog", 0, 0)]);
        let namer = Fixed(Some("Not activated prompt dialog".into()));
        assert_eq!(
            ai_name(
                &namer,
                &record,
                Some("Not activated settings - Chrome"),
                &page,
                NameStyle::Clean,
                "2026-12-04",
            ),
            None
        );
    }

    #[test]
    fn a_positive_title_over_unrelated_text_is_kept() {
        let page = page(&[("Search results found", 0, 0)]);
        assert_eq!(
            named("Search results found", &page).as_deref(),
            Some("X - Search results found")
        );
    }

    #[test]
    fn studio_status_comes_from_one_exact_line() {
        let status = |lines: &[&str]| {
            let page = page(
                &lines
                    .iter()
                    .enumerate()
                    .map(|(index, line)| (*line, 0, index as i32 * 20))
                    .collect::<Vec<_>>(),
            );
            studio_activation_topic(&page)
        };
        assert_eq!(
            status(&["Not activated on this device"]),
            Some("Studio not activated")
        );
        assert_eq!(
            status(&["N ot activated on this device"]),
            Some("Studio not activated")
        );
        assert_eq!(
            status(&["N'ot activated on this device"]),
            Some("Studio not activated")
        );
        assert_eq!(
            status(&["N\u{2019}ot activated on this device"]),
            Some("Studio not activated")
        );
        assert_eq!(
            status(&["Activated on this device"]),
            Some("Studio activated")
        );
        assert_eq!(
            status(&["Activated on this device", "Not activated on this device"]),
            None
        );
        assert_eq!(
            status(&["Not activated on this device", "Activated on this device"]),
            None
        );
        assert_eq!(status(&["ot activated on this device"]), None);
        assert_eq!(status(&["License not activated on this device yet"]), None);
        assert_eq!(status(&["Not activated", "on this device"]), None);
    }
}

#[cfg(test)]
mod thin_tests {
    use super::*;
    use crate::sensitive::Sensitivity;

    fn titled(stem: &str, app: Option<&str>) -> NameSuggestion {
        NameSuggestion {
            stem: stem.to_string(),
            app: app.map(str::to_string),
            site: None,
            source: NameSource::WindowTitle,
            sensitivity: Sensitivity::Normal,
        }
    }

    #[test]
    fn short_titles_are_thin_and_descriptive_ones_are_not() {
        assert!(is_thin(&titled("Home X", Some("Chrome"))));
        assert!(is_thin(&titled("ApexShot Settings", None)));
        assert!(!is_thin(&titled(
            "JaPrado. on X I really hope the parents got closure",
            Some("Chrome")
        )));
    }

    #[test]
    fn headings_and_fallbacks_are_always_thin() {
        let mut suggestion = titled("A very long and quite descriptive heading here", None);
        suggestion.source = NameSource::Heading;
        assert!(is_thin(&suggestion));
    }

    #[test]
    fn a_single_letter_subject_is_thin() {
        assert!(is_thin(&titled("X", Some("Chrome"))));
    }

    #[test]
    fn a_none_reply_keeps_the_rule_based_name() {
        assert_eq!(clean_reply("none"), None);
        assert_eq!(clean_reply("None"), None);
        assert!(clean_reply("None of the invoices are overdue").is_some());
    }

    #[test]
    fn a_one_word_reply_adds_no_topic() {
        assert_eq!(clean_reply("Hi").as_deref(), Some("Hi"));
        assert_eq!(topic_from_reply("Hi", "ApexShot Settings", None, ""), None);
    }

    #[test]
    fn density_markers_from_the_screen_are_dropped() {
        assert_eq!(
            clean_reply("ApexShot Settings screenshot@2x").as_deref(),
            Some("ApexShot Settings screenshot")
        );
        assert_eq!(strip_density_marker("shot@3X"), "shot");
        assert_eq!(strip_density_marker("shot@2x@2x"), "shot");
        assert_eq!(strip_density_marker("me@example"), "me@example");
    }

    #[test]
    fn stray_ocr_letters_are_dropped() {
        assert_eq!(
            clean_reply("nader dabit O post about software").as_deref(),
            Some("nader dabit post about software")
        );
        assert_eq!(
            clean_reply("I love a 4 K screen").as_deref(),
            Some("I love a 4 screen")
        );
    }
}
