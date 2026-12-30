const LINE_BREAKS: [char; 7] = [
    '\n', '\r', '\u{b}', '\u{c}', '\u{85}', '\u{2028}', '\u{2029}',
];

pub fn quote(text: &str) -> String {
    if text.is_empty() {
        return ">\n".to_string();
    }
    let text = text.replace("\r\n", "\n");
    text.strip_suffix(LINE_BREAKS)
        .unwrap_or(&text)
        .split(LINE_BREAKS)
        .map(|line| format!("> {}\n", line.replace(is_unquotable, "")))
        .collect()
}

pub fn on_one_line(text: &str) -> String {
    text.replace("\r\n", " ")
        .replace(LINE_BREAKS, " ")
        .replace(is_unquotable, "")
}

fn is_unquotable(c: char) -> bool {
    let reorders_text = matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}');
    reorders_text || (c.is_control() && c != '\t')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_line_is_quoted_whatever_breaks_it() {
        assert_eq!(quote("a\nb\r\nc\rd\n"), "> a\n> b\n> c\n> d\n");
        assert_eq!(
            quote("a\u{b}b\u{c}c\u{85}d\u{2028}e\u{2029}f"),
            "> a\n> b\n> c\n> d\n> e\n> f\n"
        );
        assert_eq!(quote("a\n\nb"), "> a\n> \n> b\n");
        assert_eq!(quote(""), ">\n");
    }

    #[test]
    fn code_and_all_scripts_stay_as_they_are() {
        let line = "\tif x { é漢 مرحبا 👩\u{200d}🚀 } `y`";
        assert_eq!(quote(line), format!("> {line}\n"));
        assert_eq!(on_one_line(line), line);
        assert_eq!(quote("\u{1b}[31mred\u{7}"), "> [31mred\n");
    }

    #[test]
    fn no_character_reorders_the_text_around_it() {
        assert_eq!(quote("a\u{202e}b\u{2066}c\u{2069}"), "> abc\n");
        assert_eq!(on_one_line("a\u{202a}b\u{202c}"), "ab");
        assert_eq!(quote("a\u{200f}b"), "> a\u{200f}b\n");
    }

    #[test]
    fn a_field_stays_on_one_line() {
        assert_eq!(on_one_line("a\r\nb\u{2028}c\u{1b}d"), "a b cd");
    }
}
