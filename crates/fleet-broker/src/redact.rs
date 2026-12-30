use std::sync::Arc;

use base64::Engine;
use base64::engine::general_purpose::{STANDARD, STANDARD_NO_PAD, URL_SAFE};
use bytes::Bytes;
use zeroize::Zeroizing;

use crate::SHORTEST_VALUE;

const MASK: u8 = b'*';
const BYTES_OF_A_BASE64_GROUP: usize = 3;

#[derive(Clone)]
pub struct Forms {
    all: Arc<Vec<Zeroizing<Vec<u8>>>>,
    first_bytes: [bool; 256],
}

impl Forms {
    pub fn of(value: &str) -> Forms {
        let mut forms = Vec::new();
        for text in std::iter::once(value.to_string()).chain(packed_inside(value)) {
            let written = written_forms(&text).into_iter();
            forms.extend(written.map(|f| Zeroizing::new(f.into_bytes())));
        }
        forms.sort_by(|a, b| b.len().cmp(&a.len()).then_with(|| a.cmp(b)));
        forms.dedup();
        let mut first_bytes = [false; 256];
        for form in &forms {
            first_bytes[usize::from(form[0])] = true;
        }
        Forms {
            all: Arc::new(forms),
            first_bytes,
        }
    }

    fn starts(&self, byte: u8) -> bool {
        self.first_bytes[usize::from(byte)]
    }

    pub fn mask(&self, text: &mut [u8]) {
        let mut at = 0;
        while at < text.len() {
            if !self.starts(text[at]) {
                at += 1;
                continue;
            }
            let found = self.all.iter().find(|form| text[at..].starts_with(form));
            let length = found.map_or(0, |form| form.len());
            text[at..at + length].fill(MASK);
            at += length.max(1);
        }
    }

    pub fn masked(&self, text: &str) -> String {
        let mut bytes = text.as_bytes().to_vec();
        self.mask(&mut bytes);
        String::from_utf8_lossy(&bytes).into_owned()
    }

    fn mask_what_is_whole(&self, text: &mut [u8]) -> usize {
        let mut at = 0;
        while at < text.len() {
            if !self.starts(text[at]) {
                at += 1;
                continue;
            }
            let left = &text[at..];
            let may_go_on =
                |form: &Zeroizing<Vec<u8>>| form.len() > left.len() && form.starts_with(left);
            if self.all.iter().any(may_go_on) {
                break;
            }
            let found = self.all.iter().find(|form| left.starts_with(form));
            let length = found.map_or(0, |form| form.len());
            text[at..at + length].fill(MASK);
            at += length.max(1);
        }
        at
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

fn written_forms(value: &str) -> Vec<String> {
    let percent = |all: bool, lower: bool| -> String {
        let one = |b: u8| match b {
            b if !all && (b.is_ascii_alphanumeric() || b"-_.~".contains(&b)) => {
                char::from(b).to_string()
            }
            b if lower => format!("%{b:02x}"),
            b => format!("%{b:02X}"),
        };
        value.bytes().map(one).collect()
    };
    let json = value.replace('\\', "\\\\").replace('"', "\\\"");
    let html = value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    let go_json = json
        .replace('&', "\\u0026")
        .replace('<', "\\u003c")
        .replace('>', "\\u003e");
    let mut forms = vec![
        value.to_string(),
        json.replace('/', "\\/"),
        json,
        html.replace('"', "&quot;").replace('\'', "&#39;"),
        html.replace('"', "&#34;").replace('\'', "&#39;"),
        html,
        percent(false, false),
        percent(false, true),
        percent(true, false),
        percent(true, true),
        go_json,
    ];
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
        for form in written_forms(value) {
            let text = format!("[{form}]");
            for at in 0..=text.len() {
                let shown = through(value, &[&text[..at], &text[at..]]);
                assert_eq!(shown.len(), text.len());
                assert_eq!(shown.trim_matches(['[', ']', '*']), "", "{form} at {at}");
            }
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
