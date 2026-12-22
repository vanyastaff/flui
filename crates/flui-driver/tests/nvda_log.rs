//! What NVDA says, read from its log at the level `io`.
//!
//! A record is a line that names its level, its place in NVDA's code and the time, then its
//! message; that of an utterance is `Speaking [...]`, the sequence as Python writes a list: the
//! texts as string literals, and among them the commands to the voice, written as calls
//! (`LangChangeCommand ('en_US')`), whose own literals nobody hears.

/// The utterances among `lines`, whole lines of the log.
pub fn utterances(lines: &str) -> Vec<String> {
    lines
        .lines()
        .filter_map(|line| line.strip_prefix("Speaking ["))
        .map(|sequence| texts(sequence).join(" "))
        .collect()
}

/// The texts of a sequence, past its opening bracket.
fn texts(sequence: &str) -> Vec<String> {
    let mut texts = Vec::new();
    // How many calls the reading is inside of.
    let mut depth = 0_usize;
    let mut rest = sequence.chars();
    while let Some(c) = rest.next() {
        match c {
            '(' => depth += 1,
            ')' => depth = depth.saturating_sub(1),
            '\'' | '"' => {
                let text = literal(&mut rest, c);
                if depth == 0 {
                    texts.push(text);
                }
            }
            _ => {}
        }
    }
    texts
}

/// A Python string literal up to its closing `quote`, which `rest` is left past.
fn literal(rest: &mut std::str::Chars<'_>, quote: char) -> String {
    let mut text = String::new();
    while let Some(c) = rest.next() {
        match c {
            c if c == quote => break,
            '\\' => match rest.next() {
                Some('n' | 'r' | 't') => text.push(' '),
                Some(code @ ('x' | 'u' | 'U')) => {
                    let digits = match code {
                        'x' => 2,
                        'u' => 4,
                        _ => 8,
                    };
                    let number: String = rest.by_ref().take(digits).collect();
                    text.extend(
                        u32::from_str_radix(&number, 16)
                            .ok()
                            .and_then(char::from_u32),
                    );
                }
                Some(c) => text.push(c),
                None => break,
            },
            c => text.push(c),
        }
    }
    text
}

#[test]
fn an_utterance_is_the_texts_of_its_sequence() {
    // A row: a line of the log, and what it says.
    let rows: &[(&str, &[&str])] = &[
        (
            "IO - speech.speech.speak (10:15:02.113) - MainThread (5012):",
            &[],
        ),
        ("Input: kb(desktop):tab", &[]),
        (
            "Speaking [LangChangeCommand ('en_US'), 'Name', 'edit', 'blank']",
            &["Name edit blank"],
        ),
        (
            "Speaking [CharacterModeCommand(True), 'a', CharacterModeCommand(False), \
             EndUtteranceCommand()]",
            &["a"],
        ),
        (r#"Speaking ["Ada's", 'say "hi"']"#, &[r#"Ada's say "hi""#]),
        (
            r"Speaking ['it\'s', 'a\xa0b', '\u2022', 'one\ntwo']",
            &["it's a\u{a0}b \u{2022} one two"],
        ),
        ("Speaking ['cut", &["cut"]),
    ];
    for (line, expected) in rows {
        assert_eq!(utterances(&format!("{line}\r\n")), *expected, "{line}");
    }
}
