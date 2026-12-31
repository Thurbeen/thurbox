use std::ops::RangeInclusive;
use std::sync::Arc;

use base64::Engine;
use base64::engine::general_purpose::{STANDARD, STANDARD_NO_PAD, URL_SAFE};
use bytes::Bytes;
use zeroize::Zeroizing;

use crate::SHORTEST_VALUE;

const MASK: u8 = b'*';
const BYTES_OF_A_BASE64_GROUP: usize = 3;
const STARTS_OF_AN_ESCAPE: &[u8] = b"%&\\+";
const MOST_DIGITS_OF_AN_HTML_NUMBER: usize = 7;
const LONGEST_SPELLING_OF_A_BYTE: usize = "&#x".len() + MOST_DIGITS_OF_AN_HTML_NUMBER + ";".len();

#[derive(Clone)]
pub struct Forms {
    all: Arc<Vec<Zeroizing<Vec<u8>>>>,
    first_bytes: [bool; 256],
}

impl Forms {
    pub fn of(value: &str) -> Forms {
        let mut forms = Vec::new();
        for text in std::iter::once(value.to_string()).chain(packed_inside(value)) {
            let packed = packed_forms(&text).into_iter().chain([text]);
            forms.extend(packed.map(|f| Zeroizing::new(f.into_bytes())));
        }
        forms.sort_by(|a, b| b.len().cmp(&a.len()).then_with(|| a.cmp(b)));
        forms.dedup();
        let mut first_bytes = [false; 256];
        for byte in forms.iter().map(|form| &form[0]).chain(STARTS_OF_AN_ESCAPE) {
            first_bytes[usize::from(*byte)] = true;
        }
        Forms {
            all: Arc::new(forms),
            first_bytes,
        }
    }

    fn starts(&self, byte: u8) -> bool {
        self.first_bytes[usize::from(byte)]
    }

    fn longest_at_the_start_of(&self, text: &[u8]) -> Found {
        let mut longest = Found::default();
        let mut known_starts = [None; 256];
        for form in self.all.iter() {
            let first = form[0];
            let can_start = *known_starts[usize::from(first)]
                .get_or_insert_with(|| can_start_with(first, text));
            if !can_start {
                continue;
            }
            let found = spelled_at_the_start_of(text, form);
            longest.length = longest.length.max(found.length);
            longest.may_go_on |= found.may_go_on;
        }
        longest
    }

    pub fn mask(&self, text: &mut [u8]) {
        self.mask_until(text, |_| false);
    }

    pub fn masked(&self, text: &str) -> String {
        let mut bytes = text.as_bytes().to_vec();
        self.mask(&mut bytes);
        String::from_utf8_lossy(&bytes).into_owned()
    }

    fn mask_what_is_whole(&self, text: &mut [u8]) -> usize {
        self.mask_until(text, |found| found.may_go_on)
    }

    fn mask_until(&self, text: &mut [u8], stops: impl Fn(&Found) -> bool) -> usize {
        let mut at = 0;
        while at < text.len() {
            if !self.starts(text[at]) {
                at += 1;
                continue;
            }
            let found = self.longest_at_the_start_of(&text[at..]);
            if stops(&found) {
                break;
            }
            text[at..at + found.length].fill(MASK);
            at += found.length.max(1);
        }
        at
    }
}

#[derive(Default)]
struct Found {
    length: usize,
    may_go_on: bool,
}

fn can_start_with(byte: u8, text: &[u8]) -> bool {
    text.len() < LONGEST_SPELLING_OF_A_BYTE || !spellings(byte, text, &mut false).is_empty()
}

fn spelled_at_the_start_of(text: &[u8], form: &[u8]) -> Found {
    let mut may_go_on = false;
    let mut ends = spellings(form[0], text, &mut may_go_on);
    for byte in &form[1..] {
        if ends.is_empty() {
            break;
        }
        let mut next = Vec::new();
        for end in ends {
            for length in spellings(*byte, &text[end..], &mut may_go_on) {
                if !next.contains(&(end + length)) {
                    next.push(end + length);
                }
            }
        }
        ends = next;
    }
    Found {
        length: ends.into_iter().max().unwrap_or(0),
        may_go_on,
    }
}

fn spellings(byte: u8, text: &[u8], may_go_on: &mut bool) -> Vec<usize> {
    let Some(first) = text.first() else {
        *may_go_on = true;
        return Vec::new();
    };
    if !STARTS_OF_AN_ESCAPE.contains(first) {
        return if *first == byte { vec![1] } else { Vec::new() };
    }
    let mut lengths = Vec::new();
    let mut as_written = |spelling: &[u8]| {
        if text.starts_with(spelling) {
            lengths.push(spelling.len());
        } else if spelling.starts_with(text) {
            *may_go_on = true;
        }
    };
    as_written(&[byte]);
    if byte.is_ascii_punctuation() {
        as_written(&[b'\\', byte]);
    }
    match byte {
        b' ' => as_written(b"+"),
        b'&' => as_written(b"&amp;"),
        b'<' => as_written(b"&lt;"),
        b'>' => as_written(b"&gt;"),
        b'"' => as_written(b"&quot;"),
        b'\'' => as_written(b"&apos;"),
        _ => {}
    }
    for number in [
        Number::of("%", 16, 2..=2, ""),
        Number::of("\\u", 16, 4..=4, ""),
        Number::of("\\x", 16, 2..=2, ""),
        Number::of("&#", 10, 1..=MOST_DIGITS_OF_AN_HTML_NUMBER, ";"),
        Number::of("&#x", 16, 1..=MOST_DIGITS_OF_AN_HTML_NUMBER, ";"),
        Number::of("&#X", 16, 1..=MOST_DIGITS_OF_AN_HTML_NUMBER, ";"),
    ] {
        lengths.extend(number.length_of(byte, text, may_go_on));
    }
    lengths
}

struct Number {
    before: &'static str,
    radix: u32,
    digits: RangeInclusive<usize>,
    after: &'static str,
}

impl Number {
    fn of(
        before: &'static str,
        radix: u32,
        digits: RangeInclusive<usize>,
        after: &'static str,
    ) -> Number {
        Number {
            before,
            radix,
            digits,
            after,
        }
    }

    fn length_of(&self, byte: u8, text: &[u8], may_go_on: &mut bool) -> Option<usize> {
        let Some(rest) = text.strip_prefix(self.before.as_bytes()) else {
            *may_go_on |= self.before.as_bytes().starts_with(text);
            return None;
        };
        let most = *self.digits.end();
        let is_digit = |b: &&u8| char::from(**b).is_digit(self.radix);
        let count = rest.iter().take(most).take_while(is_digit).count();
        let (digits, rest) = rest.split_at(count);
        if rest.is_empty() && (count < most || !self.after.is_empty()) {
            *may_go_on = true;
            return None;
        }
        let digits = std::str::from_utf8(digits).ok()?;
        let is_the_byte = self.digits.contains(&count)
            && u32::from_str_radix(digits, self.radix) == Ok(u32::from(byte))
            && rest.starts_with(self.after.as_bytes());
        is_the_byte.then_some(self.before.len() + count + self.after.len())
    }
}

fn packed_inside(value: &str) -> Vec<String> {
    let Some(text) = STANDARD
        .decode(value)
        .or_else(|_| STANDARD_NO_PAD.decode(value))
        .ok()
        .and_then(|bytes| String::from_utf8(bytes).ok())
        .filter(|text| text.bytes().all(|b| b == b' ' || b.is_ascii_graphic()))
    else {
        return Vec::new();
    };
    let password = text
        .split_once(':')
        .map(|(_, password)| password.to_string());
    std::iter::once(text)
        .chain(password)
        .filter(|t| t.len() >= SHORTEST_VALUE)
        .collect()
}

fn packed_forms(value: &str) -> Vec<String> {
    let mut forms = Vec::new();
    for bytes_before in 0..BYTES_OF_A_BASE64_GROUP {
        for engine in [&STANDARD, &URL_SAFE] {
            forms.extend(inside_base64(engine, bytes_before, value));
        }
    }
    forms
}

fn inside_base64(engine: &impl Engine, bytes_before: usize, value: &str) -> [String; 3] {
    let mut bytes = Zeroizing::new(vec![0; bytes_before]);
    bytes.extend_from_slice(value.as_bytes());
    let whole_groups = bytes.len() - bytes.len() % BYTES_OF_A_BASE64_GROUP;
    let shared_with_the_text_before = [0, 2, 3][bytes_before];
    let without_the_start =
        |bytes: &[u8]| engine.encode(bytes).split_off(shared_with_the_text_before);
    let at_the_end = without_the_start(&bytes);
    let unpadded = at_the_end.trim_end_matches('=').to_string();
    [
        without_the_start(&bytes[..whole_groups]),
        unpadded,
        at_the_end,
    ]
}

pub struct Redactor {
    forms: Forms,
    kept_back: Vec<u8>,
}

impl Redactor {
    pub fn new(forms: Forms) -> Redactor {
        Redactor {
            forms,
            kept_back: Vec::new(),
        }
    }

    pub fn next(&mut self, chunk: &[u8]) -> Bytes {
        let mut text = std::mem::take(&mut self.kept_back);
        text.extend_from_slice(chunk);
        let safe = self.forms.mask_what_is_whole(&mut text);
        self.kept_back = text.split_off(safe);
        Bytes::from(text)
    }

    pub fn rest(&mut self) -> Bytes {
        let mut text = std::mem::take(&mut self.kept_back);
        self.forms.mask(&mut text);
        Bytes::from(text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn through(value: &str, chunks: &[&str]) -> String {
        let mut redactor = Redactor::new(Forms::of(value));
        let mut out = Vec::new();
        for chunk in chunks {
            out.extend_from_slice(&redactor.next(chunk.as_bytes()));
        }
        out.extend_from_slice(&redactor.rest());
        String::from_utf8(out).unwrap()
    }

    #[test]
    fn a_value_is_masked_wherever_the_chunks_split_it() {
        let value = "aab-secret";
        let text = "x aaab-secret, aab-secre and aab-secret";
        let whole = "x a**********, aab-secre and **********";
        for at in 0..=text.len() {
            let chunks = [&text[..at], &text[at..]];
            assert_eq!(through(value, &chunks), whole, "split at {at}");
        }
        let single: Vec<String> = text.chars().map(String::from).collect();
        let single: Vec<&str> = single.iter().map(String::as_str).collect();
        assert_eq!(through(value, &single), whole);
    }

    #[test]
    fn text_that_cannot_start_the_value_is_not_kept_back() {
        let mut redactor = Redactor::new(Forms::of("aab-secret"));
        assert_eq!(redactor.next(b"data: 1\n\n"), "data: 1\n\n");
        assert_eq!(redactor.next(b"data: a"), "data: ");
        assert_eq!(redactor.next(b"b\n"), "ab\n");
    }

    #[test]
    fn the_usual_encodings_of_a_value_are_masked_wherever_they_are_split() {
        let value = "a\"b/c\\d+e=<&>'f";
        for form in [
            r#"a"b/c\d+e=<&>'f"#,
            r#"a\"b/c\\d+e=<&>'f"#,
            r#"a\"b\/c\\d+e=<&>'f"#,
            r#"a\"b/c\\d+e=\u003c\u0026\u003e'f"#,
            r#"a\u0022b\u002Fc\u005Cd\u002Be\u003D\u003C\u0026\u003E\u0027f"#,
            r#"a\x22b/c\\d+e=\x3c\x26\x3e\'f"#,
            r#"a"b/c\d+e=&lt;&amp;&gt;'f"#,
            r#"a&quot;b/c\d+e=&lt;&amp;&gt;&#39;f"#,
            r#"a&#34;b/c\d+e=&lt;&amp;&gt;&#39;f"#,
            r#"a&quot;b/c\d+e=&lt;&amp;&gt;&#x27;f"#,
            r#"a&quot;b/c\d+e=&lt;&amp;&gt;&#X27;f"#,
            r#"a&quot;b/c\d+e=&lt;&amp;&gt;&#039;f"#,
            r#"a&quot;b/c\d+e=&lt;&amp;&gt;&apos;f"#,
            r#"a&quot;b&#x2F;c\d+e&#x3D;&lt;&amp;&gt;&#39;f"#,
            r#"a&#34;b/c\d&#43;e=&#60;&#38;&#62;&#39;f"#,
            r#"&#x61;&#x22;&#x62;&#x2f;&#x63;&#x5c;&#x64;&#x2b;&#x65;&#x3d;&#x3c;&#x26;&#x3e;&#x27;&#x66;"#,
            "a%22b%2Fc%5Cd%2Be%3D%3C%26%3E%27f",
            "a%22b%2fc%5cd%2be%3d%3c%26%3e%27f",
            "a%22b/c%5Cd+e=%3C&%3E'f",
            "%61%22%62%2F%63%5C%64%2B%65%3D%3C%26%3E%27%66",
        ] {
            let text = format!("[{form}]");
            for at in 0..=text.len() {
                let shown = through(value, &[&text[..at], &text[at..]]);
                assert_eq!(shown.len(), text.len());
                assert_eq!(shown.trim_matches(['[', ']', '*']), "", "{form} at {at}");
            }
        }
    }

    #[test]
    fn a_base64_form_is_masked_also_when_a_url_escapes_it() {
        let value = "made>up?password~~";
        let packed = STANDARD.encode(value);
        let escaped = packed
            .replace('+', "%2B")
            .replace('/', "%2F")
            .replace('=', "%3D");
        assert_eq!(through(value, &[&escaped]), "*".repeat(escaped.len()));
    }

    #[test]
    fn an_escape_of_other_text_passes_unchanged() {
        let text = r#"{"note":"100% of a\nb &amp; c &#39; d &#0000000000039; %zz \u00e9"}"#;
        for at in 0..=text.len() {
            assert_eq!(through("aab-secret", &[&text[..at], &text[at..]]), text);
        }
    }

    #[test]
    fn the_password_inside_a_basic_value_is_masked() {
        let value = STANDARD.encode("shop-user:made-up-password");
        assert_eq!(
            through(&value, &["user shop-user, password made-up-password"]),
            format!("user shop-user, password {}", "*".repeat(16))
        );
    }

    #[test]
    fn a_value_inside_a_longer_base64_text_is_masked() {
        let value = "made-up-password";
        for before in ["", "u", "us", "user:"] {
            let packed = STANDARD.encode(format!("{before}{value}!!"));
            let shown = through(value, &[&packed[..9], &packed[9..]]);
            let masked = shown.matches('*').count();
            assert!(masked >= value.len(), "{before:?}: {packed} {shown}");
        }
    }

    #[test]
    fn the_end_of_a_base64_text_shows_nothing_of_the_value() {
        for value in ["made-up-", "made-up-p", "made-up-pa"] {
            for packed in [STANDARD.encode(value), STANDARD_NO_PAD.encode(value)] {
                assert_eq!(through(value, &[&packed]), "*".repeat(packed.len()));
            }
            for (before, shared) in [("u", 2), ("us", 3), ("user:", 7)] {
                let packed = STANDARD.encode(format!("{before}{value}"));
                let shown = through(value, &[&packed]);
                assert_eq!(shown[shared..], "*".repeat(packed.len() - shared));
            }
        }
    }

    #[test]
    fn a_short_form_at_the_end_of_a_chunk_does_not_hide_the_start_of_a_longer_one() {
        let value = STANDARD.encode("shop-user:made-up-password");
        for at in 0..=value.len() {
            assert_eq!(
                through(&value, &[&value[..at], &value[at..]]),
                "*".repeat(value.len()),
                "split at {at}"
            );
        }
    }

    #[test]
    fn a_byte_that_starts_no_form_is_compared_with_none() {
        let forms = Forms::of(&STANDARD.encode("shop-user:made-up-password"));
        let started = (0..=u8::MAX).filter(|b| forms.starts(*b)).count();
        assert!((1..=20).contains(&started), "{started}");
        for form in forms.all.iter() {
            assert!(forms.starts(form[0]));
        }
    }
}
