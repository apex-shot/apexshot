//! Recognition of private strings in OCR output.
//!
//! The matchers deliberately over-cover: a mask that is slightly too large is
//! harmless, while one that misses a character leaks the value. All ranges are
//! character indices (not byte offsets) so the caller can map them back to the
//! recognized character boxes.

use base64::prelude::{Engine as _, BASE64_STANDARD_NO_PAD, BASE64_URL_SAFE_NO_PAD};
use regex::Regex;
use std::ops::Range;
use std::sync::OnceLock;

fn cached(slot: &'static OnceLock<Regex>, pattern: &str) -> &'static Regex {
    slot.get_or_init(|| Regex::new(pattern).expect("private-text pattern must compile"))
}

fn email() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    cached(&RE, r"[A-Za-z0-9._%+\-]+@[A-Za-z0-9.\-]+\.[A-Za-z]{2,}")
}

fn phone() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    // `O`/`o`/`I`/`l` are allowed so common OCR digit confusions still count.
    cached(&RE, r"\+?[0-9OolI][0-9OolI().\- ]{4,}[0-9OolI]")
}

fn card() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    cached(&RE, r"\b[0-9OolI](?:[ -]?[0-9OolI]){12,18}\b")
}

fn iban() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    // Groups may be printed with a single space between them.
    cached(&RE, r"\b[A-Z]{2}[0-9]{2}(?: ?[A-Z0-9]){10,30}\b")
}

fn ipv4() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    cached(&RE, r"\b(?:[0-9]{1,3}\.){3}[0-9]{1,3}\b")
}

fn ipv6() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    cached(&RE, r"[0-9A-Fa-f:]{4,}")
}

fn spaced_email() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    // A single space may split the local part or the domain, as OCR printed
    // `al ice.roberts@exam ple.com`. The compacted run still has to be a whole
    // address, which the caller checks.
    cached(
        &RE,
        r"\b[A-Za-z0-9._%+\-]+(?: [A-Za-z0-9._%+\-]+)?@[A-Za-z0-9\-]+(?: [A-Za-z0-9\-]+)?(?:\.[A-Za-z0-9\-]+(?: [A-Za-z0-9\-]+)?)*\.[A-Za-z]{2,}\b",
    )
}

/// Body character class and length bounds of one prefixed-key family. These
/// are the classes and lengths the pattern used before the prefix moved into a
/// scanner that tolerates OCR's spacing and substitutions.
#[derive(Clone, Copy)]
enum BodyClass {
    Alphanumeric,
    AlphanumericUnderscore,
    AlphanumericDash,
    AlphanumericUnderscoreDash,
    UpperDigits,
}

struct PrefixedKey {
    prefix: &'static str,
    min_body: usize,
    max_body: usize,
    body: BodyClass,
}

const PREFIXED_KEYS: &[PrefixedKey] = &[
    PrefixedKey {
        prefix: "sk_live_",
        min_body: 16,
        max_body: usize::MAX,
        body: BodyClass::Alphanumeric,
    },
    PrefixedKey {
        prefix: "sk_test_",
        min_body: 16,
        max_body: usize::MAX,
        body: BodyClass::Alphanumeric,
    },
    PrefixedKey {
        prefix: "sk-",
        min_body: 16,
        max_body: usize::MAX,
        body: BodyClass::Alphanumeric,
    },
    PrefixedKey {
        prefix: "pk_live_",
        min_body: 16,
        max_body: usize::MAX,
        body: BodyClass::Alphanumeric,
    },
    PrefixedKey {
        prefix: "ghp_",
        min_body: 20,
        max_body: usize::MAX,
        body: BodyClass::Alphanumeric,
    },
    PrefixedKey {
        prefix: "gho_",
        min_body: 20,
        max_body: usize::MAX,
        body: BodyClass::Alphanumeric,
    },
    PrefixedKey {
        prefix: "ghu_",
        min_body: 20,
        max_body: usize::MAX,
        body: BodyClass::Alphanumeric,
    },
    PrefixedKey {
        prefix: "ghs_",
        min_body: 20,
        max_body: usize::MAX,
        body: BodyClass::Alphanumeric,
    },
    PrefixedKey {
        prefix: "ghr_",
        min_body: 20,
        max_body: usize::MAX,
        body: BodyClass::Alphanumeric,
    },
    PrefixedKey {
        prefix: "github_pat_",
        min_body: 20,
        max_body: usize::MAX,
        body: BodyClass::AlphanumericUnderscore,
    },
    PrefixedKey {
        prefix: "xoxb-",
        min_body: 10,
        max_body: usize::MAX,
        body: BodyClass::AlphanumericDash,
    },
    PrefixedKey {
        prefix: "xoxp-",
        min_body: 10,
        max_body: usize::MAX,
        body: BodyClass::AlphanumericDash,
    },
    PrefixedKey {
        prefix: "xoxa-",
        min_body: 10,
        max_body: usize::MAX,
        body: BodyClass::AlphanumericDash,
    },
    PrefixedKey {
        prefix: "xoxs-",
        min_body: 10,
        max_body: usize::MAX,
        body: BodyClass::AlphanumericDash,
    },
    PrefixedKey {
        prefix: "AKIA",
        min_body: 16,
        max_body: 16,
        body: BodyClass::UpperDigits,
    },
    PrefixedKey {
        prefix: "AIza",
        min_body: 35,
        max_body: 35,
        body: BodyClass::AlphanumericUnderscoreDash,
    },
    PrefixedKey {
        prefix: "glpat-",
        min_body: 20,
        max_body: usize::MAX,
        body: BodyClass::AlphanumericUnderscoreDash,
    },
];

/// Fold the characters OCR swaps in a prefix: `O`/`0`, and `l`/`I`/`1`.
fn fold_prefix_char(value: char) -> char {
    match value.to_ascii_lowercase() {
        '0' => 'o',
        '1' | 'l' => 'i',
        other => other,
    }
}

/// Whether `candidate` can stand in for the canonical prefix character
/// `canonical`. Prefix letters are also case-insensitive.
fn prefix_letter_matches(canonical: char, candidate: char) -> bool {
    fold_prefix_char(canonical) == fold_prefix_char(candidate)
}

fn is_word_char(value: char) -> bool {
    value.is_ascii_alphanumeric() || value == '_'
}

/// Whether `value` is what OCR may print for the canonical separator: itself,
/// whitespace, or one of the dash variants. A dropped separator is handled by
/// the empty run.
fn separator_noise(value: char, canonical: char) -> bool {
    value.is_whitespace()
        || match canonical {
            '_' => value == '_',
            '-' => matches!(
                value,
                '-' | '\u{2010}' | '\u{2011}' | '\u{2013}' | '\u{2014}' | '\u{2212}'
            ),
            _ => false,
        }
}

fn body_accepts(class: BodyClass, value: char) -> bool {
    match class {
        BodyClass::Alphanumeric => value.is_ascii_alphanumeric(),
        BodyClass::AlphanumericUnderscore => value.is_ascii_alphanumeric() || value == '_',
        BodyClass::AlphanumericDash => value.is_ascii_alphanumeric() || value == '-',
        BodyClass::AlphanumericUnderscoreDash => {
            value.is_ascii_alphanumeric() || matches!(value, '_' | '-')
        }
        BodyClass::UpperDigits => value.is_ascii_digit() || value.is_ascii_uppercase(),
    }
}

/// Try to match `key` at `start`, returning the index just past its body.
fn match_prefixed_key(chars: &[char], start: usize, key: &PrefixedKey) -> Option<usize> {
    let mut index = start;
    for canonical in key.prefix.chars() {
        if canonical == '_' || canonical == '-' {
            // OCR prints a separator as itself, a space, a dash variant, or
            // drops it, so consume whatever run it produced.
            while index < chars.len() && separator_noise(chars[index], canonical) {
                index += 1;
            }
            continue;
        }
        // OCR also splits prefix letters with spaces, as in `s k -`.
        while index < chars.len() && chars[index].is_whitespace() {
            index += 1;
        }
        if index >= chars.len() || !prefix_letter_matches(canonical, chars[index]) {
            return None;
        }
        index += 1;
    }
    let body_start = index;
    while index < chars.len() && body_accepts(key.body, chars[index]) {
        index += 1;
    }
    let body_len = index - body_start;
    if body_len < key.min_body || body_len > key.max_body {
        return None;
    }
    // The trailing boundary the pattern's `\b` enforced.
    if index < chars.len() && is_word_char(chars[index]) {
        return None;
    }
    Some(index)
}

/// Byte ranges of prefixed credentials, tolerating the spacing and substituted
/// characters OCR produces in the prefix. The body must still satisfy the
/// family's length and character-class rules.
fn prefixed_key_ranges(text: &str) -> Vec<Range<usize>> {
    let chars: Vec<char> = text.chars().collect();
    let mut offsets = Vec::with_capacity(chars.len() + 1);
    offsets.push(0usize);
    for value in &chars {
        let next = offsets.last().copied().unwrap_or(0) + value.len_utf8();
        offsets.push(next);
    }
    let mut ranges = Vec::new();
    let mut start = 0usize;
    while start < chars.len() {
        if start > 0 && is_word_char(chars[start - 1]) {
            start += 1;
            continue;
        }
        let mut end = None;
        for key in PREFIXED_KEYS {
            let first = key.prefix.chars().next().expect("a prefixed-key family");
            if !prefix_letter_matches(first, chars[start]) {
                continue;
            }
            if let Some(found) = match_prefixed_key(&chars, start, key) {
                end = Some(found);
                break;
            }
        }
        match end {
            Some(found) => {
                ranges.push(offsets[start]..offsets[found]);
                start = found;
            }
            None => start += 1,
        }
    }
    ranges
}

fn jwt() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    cached(
        &RE,
        r"\beyJ[A-Za-z0-9_\-]+\.[A-Za-z0-9_\-]+\.[A-Za-z0-9_\-]+\b",
    )
}

fn labelled_value() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    cached(
        &RE,
        r"(?i)\b(?:password|passwd|pwd|secret|token|api[ _-]?key|apikey)\b\s*[:=]\s*([^\s,;]+)",
    )
}

fn handle() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    cached(&RE, r"(?:^|[^A-Za-z0-9._%+\-])(@[A-Za-z0-9_]{2,30})\b")
}

fn long_token() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    cached(&RE, r"\b[A-Za-z0-9_\-]{24,}\b")
}

/// Which elastic matchers to run. The defaults cover only values that are very
/// likely private; a setting can opt into the noisier ones.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct SensitiveRules {
    /// Match `@name` handles. Off by default: public channels and user names
    /// on screen are indistinguishable from private ones without more context.
    pub(crate) handles: bool,
}

/// Return the character ranges of `text` that hold private values: contact
/// details, payment and account numbers, and credentials.
#[allow(dead_code)]
pub(crate) fn find_sensitive(text: &str) -> Vec<Range<usize>> {
    find_sensitive_with(text, SensitiveRules::default())
}

/// Return the character ranges of `text` that hold private values under the
/// given rules.
#[allow(dead_code)]
pub(crate) fn find_sensitive_with(text: &str, rules: SensitiveRules) -> Vec<Range<usize>> {
    find_sensitive_detailed_with(text, rules)
        .into_iter()
        .map(|(range, _)| range)
        .collect()
}

/// Return each private run in `text` under the default rules together with the
/// name of the matcher that found it, for debug logging.
pub(crate) fn find_sensitive_detailed(text: &str) -> Vec<(Range<usize>, &'static str)> {
    find_sensitive_detailed_with(text, SensitiveRules::default())
}

/// Return each private run in `text` under the given rules together with the
/// name of the matcher that found it. Overlapping runs are merged and keep the
/// first matcher's name.
pub(crate) fn find_sensitive_detailed_with(
    text: &str,
    rules: SensitiveRules,
) -> Vec<(Range<usize>, &'static str)> {
    if text.is_empty() {
        return Vec::new();
    }
    let mut bytes: Vec<(Range<usize>, &'static str)> = Vec::new();

    for matched in email().find_iter(text) {
        bytes.push((matched.range(), "email"));
    }
    for matched in spaced_email().find_iter(text) {
        // Only a run OCR split with a space is new here; a spaced match whose
        // compaction is not a whole address is a phrase, not an address.
        let mut start = matched.start();
        let mut value = matched.as_str();
        if !value.contains(' ') {
            continue;
        }
        // A space in the local part is ambiguous: OCR splits `al ice@…`, but
        // `mail jane@…` is a word before an address. A head that is a whole
        // word of letters longer than a split fragment is left out.
        if let Some((head, rest)) = value.split_once(' ') {
            if head.len() > 3
                && head.chars().all(|c| c.is_ascii_alphabetic())
                && rest.contains('@')
                && !rest[..rest.find('@').unwrap_or(0)].contains(' ')
            {
                start += head.len() + 1;
                value = rest;
            }
        }
        let compacted: String = value.chars().filter(|c| !c.is_whitespace()).collect();
        let whole = email()
            .find(&compacted)
            .is_some_and(|found| found.start() == 0 && found.end() == compacted.len());
        if whole {
            bytes.push((start..matched.end(), "email"));
        }
    }
    for matched in phone().find_iter(text) {
        let digits = normalize_digits(matched.as_str());
        if (7..=15).contains(&digits.len())
            && url_value_context(text, matched.start(), matched.end()) != Some(false)
        {
            bytes.push((matched.range(), "phone"));
        }
    }
    for matched in card().find_iter(text) {
        let digits = normalize_digits(matched.as_str());
        if (13..=19).contains(&digits.len())
            && luhn_valid(&digits)
            && url_value_context(text, matched.start(), matched.end()) != Some(false)
        {
            bytes.push((matched.range(), "card"));
        }
    }
    for matched in iban().find_iter(text) {
        if iban_valid(matched.as_str())
            && url_value_context(text, matched.start(), matched.end()) != Some(false)
        {
            bytes.push((matched.range(), "iban"));
        }
    }
    for matched in ipv4().find_iter(text) {
        if ipv4_valid(matched.as_str()) {
            bytes.push((matched.range(), "ipv4"));
        }
    }
    for matched in ipv6().find_iter(text) {
        let value = matched.as_str();
        if value.matches(':').count() >= 2
            && value.parse::<std::net::Ipv6Addr>().is_ok()
            && url_value_context(text, matched.start(), matched.end()) != Some(false)
        {
            bytes.push((matched.range(), "ipv6"));
        }
    }
    for range in prefixed_key_ranges(text) {
        bytes.push((range, "secret"));
    }
    for matched in jwt().find_iter(text) {
        bytes.push((matched.range(), "jwt"));
    }
    for matched in long_token().find_iter(text) {
        let value = matched.as_str();
        let has_upper = value.chars().any(|c| c.is_ascii_uppercase());
        let has_lower = value.chars().any(|c| c.is_ascii_lowercase());
        let has_digit = value.chars().any(|c| c.is_ascii_digit());
        if !(has_upper && has_lower && has_digit) {
            continue;
        }
        match url_value_context(text, matched.start(), matched.end()) {
            // A public parameter's value is page state, not a credential.
            Some(false) => continue,
            // A secret-named parameter is a credential wherever it appears.
            Some(true) => {
                bytes.push((matched.range(), "long_token"));
                continue;
            }
            None => {}
        }
        // Base64 of readable text, at most percent-encoded, is an encoded
        // phrase rather than a credential.
        if decodes_to_plain_text(text, matched.start(), matched.end()) {
            continue;
        }
        // Percent-encoded base64 padding marks the tail of an encoded query
        // value: the sliver a merged line lost its `?`/`&` context from.
        if has_percent_encoded_padding(text, matched.end()) {
            continue;
        }
        bytes.push((matched.range(), "long_token"));
    }
    for captures in labelled_value().captures_iter(text) {
        if let Some(value) = captures.get(1) {
            bytes.push((value.range(), "labelled_value"));
        }
    }
    if rules.handles {
        for captures in handle().captures_iter(text) {
            if let Some(value) = captures.get(1) {
                bytes.push((value.range(), "handle"));
            }
        }
    }

    bytes.sort_by(|a, b| a.0.start.cmp(&b.0.start).then(b.0.end.cmp(&a.0.end)));
    let mut merged: Vec<(Range<usize>, &'static str)> = Vec::new();
    for (range, rule) in bytes {
        if range.start >= range.end {
            continue;
        }
        match merged.last_mut() {
            Some((last, _)) if range.start <= last.end => last.end = last.end.max(range.end),
            _ => merged.push((range, rule)),
        }
    }
    merged
        .into_iter()
        .map(|(range, rule)| (char_range(text, range), rule))
        .collect()
}

/// Classify a token that starts at `start` as a URL value.
///
/// `Some(true)` is a query value whose parameter name looks secret,
/// `Some(false)` is a query value with a public name or a path segment, and
/// `None` means the token does not sit in a URL query or path.
fn url_value_kind(text: &str, start: usize) -> Option<bool> {
    let run_start = run_start(text, start);
    let run = &text[run_start..start];
    if run.ends_with('/') {
        return Some(false);
    }
    let equals = run.rfind('=')?;
    let name_part = &run[..equals];
    let name_start = name_part
        .char_indices()
        .rev()
        .find(|(_, c)| !(c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | '[' | ']')))
        .map(|(index, c)| index + c.len_utf8())
        .unwrap_or(0);
    let name = &name_part[name_start..];
    if name.is_empty() {
        return None;
    }
    let before = &run[..name_start];
    if !(before.contains('?') || before.contains('&')) {
        return None;
    }
    Some(secret_parameter(name))
}

/// Start of the character run that `start` sits in, bounded by whitespace or
/// punctuation that cannot appear in a URL.
fn run_start(text: &str, start: usize) -> usize {
    text[..start]
        .char_indices()
        .rev()
        .find(|(_, c)| {
            c.is_whitespace()
                || matches!(
                    c,
                    '"' | '\'' | '<' | '>' | '(' | ')' | '[' | ']' | '{' | '}' | ',' | ';'
                )
        })
        .map(|(index, c)| index + c.len_utf8())
        .unwrap_or(0)
}

/// Classify a token at `start..end` inside a URL-like run.
///
/// `Some(true)` means a secret-named query value, `Some(false)` means public
/// page state (a path segment or a public parameter's value), and `None` means
/// the token does not sit in a URL. The run is recognized by the markers a
/// browser status bar always shows, so it still works when OCR drops `=`
/// characters or prints them as `-` (the status-bar case we observed).
fn url_value_context(text: &str, start: usize, end: usize) -> Option<bool> {
    if let Some(kind) = url_value_kind(text, start) {
        return Some(kind);
    }
    let run = &text[run_start(text, start)..start];
    if !(run.contains("://")
        || run.contains("www.")
        || run.contains(".com/")
        || run.contains(".net/")
        || run.contains(".org/")
        || run.contains(".test/")
        || run.contains("watch?")
        || (run.contains('?') && run.contains('='))
        || (run.contains('&') && (run.contains('=') || run.contains('-'))))
    {
        return None;
    }
    // OCR often prints `=` as `-`, so a token such as `&pp-<base64>` begins
    // with the parameter name. Treat that prefix as the name.
    let token = &text[start..end];
    if let Some(dash) = token.find('-') {
        let name = &token[..dash];
        if !name.is_empty()
            && name.len() <= 24
            && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        {
            return Some(secret_parameter(name));
        }
    }
    // Anything else inside a URL run is page state, not a credential.
    Some(false)
}

/// Parameter names whose values are credentials rather than public page state.
fn secret_parameter(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "token"
            | "access_token"
            | "refresh_token"
            | "id_token"
            | "key"
            | "api_key"
            | "apikey"
            | "secret"
            | "client_secret"
            | "sig"
            | "signature"
            | "auth"
            | "authorization"
            | "session"
            | "sessionid"
            | "sid"
            | "code"
            | "password"
            | "pass"
            | "pwd"
            | "jwt"
            | "bearer"
            | "x-amz-signature"
            | "x-amz-credential"
    )
}

/// Whether the token at `start..end`, with any following percent escapes,
/// decodes to mostly printable text containing a space.
fn decodes_to_plain_text(text: &str, start: usize, end: usize) -> bool {
    let mut encoded = text[start..end].to_string();
    let mut cursor = end;
    while let Some(window) = text.get(cursor..cursor + 3) {
        let bytes = window.as_bytes();
        if bytes[0] != b'%' || !bytes[1].is_ascii_hexdigit() || !bytes[2].is_ascii_hexdigit() {
            break;
        }
        encoded.push_str(window);
        cursor += 3;
    }
    let Some(decoded) = percent_decode(&encoded) else {
        return false;
    };
    let cleaned: String = decoded
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '/' | '-' | '_'))
        .collect();
    if cleaned.len() < 8 || cleaned.len() % 4 == 1 {
        return false;
    }
    [&BASE64_URL_SAFE_NO_PAD, &BASE64_STANDARD_NO_PAD]
        .into_iter()
        .filter_map(|engine| engine.decode(cleaned.as_bytes()).ok())
        .any(|bytes| is_readable_text(&bytes))
}

fn percent_decode(value: &str) -> Option<String> {
    let bytes = value.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' && index + 2 < bytes.len() {
            if let (Some(high), Some(low)) =
                (hex_value(bytes[index + 1]), hex_value(bytes[index + 2]))
            {
                decoded.push(high * 16 + low);
                index += 3;
                continue;
            }
        }
        decoded.push(bytes[index]);
        index += 1;
    }
    String::from_utf8(decoded).ok()
}

fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn is_readable_text(bytes: &[u8]) -> bool {
    if bytes.is_empty() {
        return false;
    }
    let printable = bytes
        .iter()
        .filter(|byte| (0x20u8..=0x7e).contains(*byte))
        .count();
    printable * 10 >= bytes.len() * 9 && bytes.contains(&b' ')
}

/// Whether `end` is followed by at least one percent-encoded `=`, the padding
/// a base64 query value carries. A high-entropy run with that suffix is the
/// tail of encoded page state, not a credential.
fn has_percent_encoded_padding(text: &str, end: usize) -> bool {
    text.as_bytes().get(end..).is_some_and(|rest| {
        rest.len() >= 3
            && rest[0] == b'%'
            && rest[1].eq_ignore_ascii_case(&b'3')
            && rest[2].eq_ignore_ascii_case(&b'D')
    })
}

fn char_range(text: &str, bytes: Range<usize>) -> Range<usize> {
    let start = text[..bytes.start].chars().count();
    let end = start + text[bytes].chars().count();
    start..end
}

fn normalize_digits(value: &str) -> String {
    value
        .chars()
        .filter_map(|c| match c {
            '0'..='9' => Some(c),
            'O' | 'o' => Some('0'),
            'I' | 'l' => Some('1'),
            _ => None,
        })
        .collect()
}

fn luhn_valid(digits: &str) -> bool {
    let mut sum = 0u32;
    let mut double = false;
    for c in digits.chars().rev() {
        let Some(mut digit) = c.to_digit(10) else {
            return false;
        };
        if double {
            digit *= 2;
            if digit > 9 {
                digit -= 9;
            }
        }
        sum += digit;
        double = !double;
    }
    sum % 10 == 0
}

fn iban_valid(value: &str) -> bool {
    let compact: String = value.chars().filter(|c| !c.is_ascii_whitespace()).collect();
    if !(15..=34).contains(&compact.len()) || !compact.is_ascii() {
        return false;
    }
    let bytes = compact.as_bytes();
    let mut remainder: u32 = 0;
    for &byte in bytes[4..].iter().chain(bytes[..4].iter()) {
        let value = match byte {
            b'0'..=b'9' => u32::from(byte - b'0'),
            b'A'..=b'Z' => u32::from(byte - b'A') + 10,
            _ => return false,
        };
        remainder = if value >= 10 {
            (remainder * 100 + value) % 97
        } else {
            (remainder * 10 + value) % 97
        };
    }
    remainder == 1
}

fn ipv4_valid(value: &str) -> bool {
    let mut octets = 0;
    for part in value.split('.') {
        if part.is_empty() || part.len() > 3 || part.parse::<u8>().is_err() {
            return false;
        }
        octets += 1;
    }
    octets == 4
}

#[cfg(test)]
mod tests {
    use super::*;

    fn masked(text: &str) -> Vec<String> {
        masked_with(text, SensitiveRules::default())
    }

    fn masked_with(text: &str, rules: SensitiveRules) -> Vec<String> {
        let chars: Vec<char> = text.chars().collect();
        find_sensitive_with(text, rules)
            .into_iter()
            .map(|range| chars[range].iter().collect())
            .collect()
    }

    fn handles() -> SensitiveRules {
        SensitiveRules { handles: true }
    }

    #[test]
    fn finds_contact_details() {
        let text = "mail jane.doe+tag@example.co.uk or call +44 20 7946 0958";
        let values = masked(text);
        assert!(values
            .iter()
            .any(|value| value == "jane.doe+tag@example.co.uk"));
        assert!(values.iter().any(|value| value.contains("7946")));
    }

    #[test]
    fn phone_tolerates_ocr_digit_confusions() {
        assert!(masked("ref 555-O123")
            .iter()
            .any(|value| value == "555-O123"));
        assert!(masked("ref 555-012").is_empty());
    }

    #[test]
    fn finds_luhn_valid_cards_only() {
        assert!(masked("4111 1111 1111 1111")
            .iter()
            .any(|value| value == "4111 1111 1111 1111"));
        assert!(masked("4111 1111 1111 1112").is_empty());
    }

    #[test]
    fn finds_a_valid_iban() {
        assert!(masked("GB82WEST12345698765432")
            .iter()
            .any(|value| value == "GB82WEST12345698765432"));
        assert!(masked("GB82 WEST 1234 5698 7654 32")
            .iter()
            .any(|value| value == "GB82 WEST 1234 5698 7654 32"));
        assert!(masked("GB82WEST1234ABCD9876").is_empty());
    }

    #[test]
    fn finds_network_addresses() {
        let values = masked("host 192.168.1.20 and 2001:db8::1");
        assert!(values.iter().any(|value| value == "192.168.1.20"));
        assert!(values.iter().any(|value| value == "2001:db8::1"));
        assert!(masked("256.1.1.1").is_empty());
    }

    #[test]
    fn finds_tokens_and_credentials() {
        for text in [
            "sk_live_abcdefghijklmnopqrstuvwx",
            "ghp_0123456789abcdefghijABCDEFGHIJ",
            "AKIAIOSFODNN7EXAMPLE",
            "AIzaSyA1234567890abcdefghijklmnopqrstuv",
            "glpat-0123456789abcdefghij",
            "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxIn0.abc123",
            "Abcdefghij1234567890Klmnop",
        ] {
            assert!(!masked(text).is_empty(), "expected a match in {text:?}");
        }
    }

    #[test]
    fn finds_the_value_after_a_label() {
        assert_eq!(masked("password: hunter2"), ["hunter2"]);
        assert_eq!(masked("API key = abc123"), ["abc123"]);
    }

    #[test]
    fn finds_handles_but_not_email_local_parts() {
        assert!(masked_with("ping @sample_user now", handles())
            .iter()
            .any(|value| value == "@sample_user"));
        let email_values = masked_with("user@handle.example", handles());
        assert!(!email_values.iter().any(|value| value == "@handle"));
    }

    #[test]
    fn handles_are_opt_in() {
        for text in ["@sample_channel", "video.example.com/@sample_channel"] {
            assert!(
                masked(text).is_empty(),
                "matched {:?} by default",
                masked(text)
            );
        }
        for text in ["@sample_channel", "video.example.com/@sample_channel"] {
            assert!(
                masked_with(text, handles())
                    .iter()
                    .any(|value| value == "@sample_channel"),
                "expected a handle match in {text:?}"
            );
        }
    }

    #[test]
    fn ignores_public_query_state_in_status_bars() {
        let text =
            "https://www.video.example.com/watch?v=dQw4w9WgXcQ&pp=ygUQbWFycXVlcyBicm93bmxlZQ%3D%3D";
        assert!(masked(text).is_empty(), "matched {:?}", masked(text));
    }

    #[test]
    fn ignores_status_bar_urls_read_with_ocr_confusions() {
        // Exact lines the text pass produced on the observed clip: OCR read
        // `https` as `httos`, `u` as `v`, and every `=` as `-`.
        for text in [
            "httos://www.video.example.com/watch?v-2reQut8WNGc&pp-ygUQbWFycXVicyBicm93bmx1Z0%3D%3D",
            "httos://www.voutube.com/watch?v-2reQut8WNGc&pp-ygUQbWFycXVIcyBicm93bmxlZ0%3D%3D",
            "https://www.voutube.com/watch?v-2reQut8WNGc&pp-ygUQbWFycXVlcyBicm93bmx1Z0%3D%3D",
            "https://www.voutube.com/watch?v-a6Die8aVFn0&bo-yqUQbWFycXVicyBicm93bmxIZ0%3D%3D",
        ] {
            assert!(
                masked(text).is_empty(),
                "matched {:?} in {text:?}",
                masked(text)
            );
        }
    }

    #[test]
    fn still_masks_secret_named_values_when_ocr_prints_equals_as_dash() {
        let text = "https://api.example.test/cb?access_token-AbC123dEf456GhI789jKl012MnO";
        assert!(
            masked(text)
                .iter()
                .any(|value| value.contains("AbC123dEf456GhI789jKl012MnO")),
            "matched {:?}",
            masked(text)
        );
    }

    #[test]
    fn ignores_base64_encoded_plain_text() {
        // "meeting notes 2024 for the team", base64 and percent-encoded.
        for token in [
            "bWVldGluZyBub3RlcyAyMDI0IGZvciB0aGUgdGVhbQ",
            "bWVldGluZyBub3RlcyAyMDI0IGZvciB0aGUgdGVhbQ%3D%3D",
        ] {
            let text = format!("note {token} end");
            assert!(masked(&text).is_empty(), "matched {:?}", masked(&text));
        }
    }

    #[test]
    fn masks_only_secret_query_values() {
        assert_eq!(
            masked("https://api.example.test/oauth?access_token=AbC123dEf456GhI789jKl012MnO"),
            ["AbC123dEf456GhI789jKl012MnO"]
        );
    }

    #[test]
    fn masks_prefixed_keys_inside_urls() {
        let text = "https://example.test/cb?state=ok&api_key=sk-0123456789abcdefABCDEF";
        assert!(
            masked(text)
                .iter()
                .any(|value| value == "sk-0123456789abcdefABCDEF"),
            "matched {:?}",
            masked(text)
        );
    }

    /// Compact an OCR line to the characters the ground-truth comparison
    /// keeps: no spaces and no separator dashes.
    fn compact(value: &str) -> String {
        value
            .chars()
            .filter(|c| !c.is_whitespace() && *c != '-')
            .collect()
    }

    #[test]
    fn masks_prefixed_keys_split_by_ocr_spacing() {
        // The exact lines PP-OCRv6 produced for the token frames: the letters
        // of `sk-` are split by spaces, and the dash follows a space.
        let body = "51Hx9QmT3bw8Kd2Rf7Yp0";
        for prefix in ["sk-", "sk -", "s k -"] {
            let text = format!("token: {prefix}{body}");
            let values = masked(&text);
            let wanted = compact(&format!("sk-{body}"));
            assert!(
                values.iter().any(|value| compact(value) == wanted),
                "matched {values:?} in {text:?}"
            );
        }
    }

    #[test]
    fn masks_a_key_whose_underscore_ocr_reads_as_a_space() {
        // `ghp_...` printed as `ghp ...` in the github frame.
        let body = "7QmT3bVw8Kd2Rf7Yp0Lx9Za4Nc6Es1Tu";
        let text = format!("Deploy key: ghp {body}");
        let values = masked(&text);
        assert!(
            values
                .iter()
                .any(|value| compact(value) == format!("ghp{body}")),
            "matched {values:?} in {text:?}"
        );
    }

    #[test]
    fn masks_prefixed_keys_with_ocr_prefix_substitutions() {
        // `glpat-` read with `l` as `1`, and `AKIA` read with `I` as `1`.
        let glpat = format!("key g1pat-{}", "0123456789abcdefghij");
        assert!(
            masked(&glpat)
                .iter()
                .any(|value| value.contains("0123456789abcdefghij")),
            "matched {:?} in {glpat:?}",
            masked(&glpat)
        );
        let akia = format!("id AK1A{}", "1234567890ABCDEF");
        assert!(
            masked(&akia)
                .iter()
                .any(|value| value.contains("1234567890ABCDEF")),
            "matched {:?} in {akia:?}",
            masked(&akia)
        );
    }

    #[test]
    fn masks_an_email_ocr_split_with_spaces() {
        // The exact email line from the light 11-pixel frame.
        assert_eq!(
            masked("Email: al ice.roberts@exam ple.com"),
            ["al ice.roberts@exam ple.com"]
        );
        // A word before an address is not part of it, even with a split domain.
        assert_eq!(
            masked("mail jane.doe@exam ple.com"),
            ["jane.doe@exam ple.com"]
        );
    }

    #[test]
    fn ignores_a_base64_fragment_split_from_a_query_value() {
        // The exact line the text pass produced at 13 s on the observed clip:
        // recognition split the tail of a `pp=` value off the URL line, so the
        // `?`/`&` context was gone and only its percent-encoded base64 padding
        // remained. The decoded bytes are binary, not text.
        assert!(masked("IQbWFycXVlcyBicm93bmxIZQ%3D%3D").is_empty());
    }

    #[test]
    fn masks_plain_high_entropy_tokens_outside_urls() {
        assert_eq!(
            masked("value Abcdefghij1234567890Klmnopqrst"),
            ["Abcdefghij1234567890Klmnopqrst"]
        );
    }

    #[test]
    fn ordinary_prose_is_not_masked() {
        assert!(masked("hello world, nothing private here").is_empty());
        assert!(masked("Project meeting notes for Tuesday").is_empty());
    }
}
