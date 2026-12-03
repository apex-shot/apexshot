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

/// The page's scrubbed lines in reading order, with the OCR noise dropped and
/// the result capped for the prompt.
fn screen_text(page: &OcrPage) -> String {
    let mut lines: Vec<&crate::TextLine> = page.lines.iter().collect();
    lines.sort_by_key(|line| (line.y, line.x));
    let text = lines
        .iter()
        .map(|line| scrub(line.text.trim()))
        .filter(|line| !line.is_empty() && reads_as_text(line))
        .collect::<Vec<_>>()
        .join("\n");
    cap_text(&text)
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
        .filter(|word| !skip.contains(&word_form(word)))
        .collect();
    while words.first().is_some_and(|word| is_stopword(word)) {
        words.remove(0);
    }
    while words.last().is_some_and(|word| is_stopword(word)) {
        words.pop();
    }
    if words.iter().filter(|word| !is_stopword(word)).count() < 2 {
        return None;
    }
    words.truncate(6);
    Some(words.join(" "))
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
    let text = screen_text(page);
    let user = build_user_prompt(suggestion, window_title, &text);
    let reply = namer.complete(SYSTEM_PROMPT, EXAMPLES, &user)?;
    let topic = topic_from_reply(&reply, &title, suggestion.app.as_deref(), &text)?;
    // Only the model's words are untrusted, so only the topic goes through the
    // readability pass; the window title leads the name as it was read.
    let topic = crate::quality::readable_name(&topic)?;
    let topic = trim_trailing_stopwords(&topic);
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

    #[test]
    fn builds_a_prompt_from_the_suggestion_and_page() {
        let page = page(&[("Second line", 0, 80), ("First line", 0, 20)]);
        let text = screen_text(&page);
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
        let text = screen_text(&OcrPage::default());
        let prompt = build_user_prompt(&suggestion(), None, &text);
        assert!(prompt.ends_with("Screen text:\n(none)"));
        assert!(prompt.contains("Window title: (unknown)"));
    }

    #[test]
    fn caps_the_page_text() {
        let long = vec!["text"; 400].join(" ");
        let page = page(&[(long.as_str(), 0, 0)]);
        let text = screen_text(&page);
        assert_eq!(text.chars().count(), MAX_PROMPT_TEXT_CHARS);
    }

    #[test]
    fn noisy_lines_are_dropped_and_clean_ones_kept() {
        let page = page(&[("cc eo rT", 0, 0), ("Settings changed saved", 0, 20)]);
        assert_eq!(screen_text(&page), "Settings changed saved");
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
