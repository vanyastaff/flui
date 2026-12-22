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

/// The scripts of keys among `lines` that an error ended, each with the lines that say where. The
/// key did its work in the application, and what NVDA had left to say of it is unsaid.
pub fn failed_scripts(lines: &str) -> Vec<String> {
    let lines: Vec<&str> = lines.lines().collect();
    lines
        .iter()
        .enumerate()
        .filter(|(_, line)| line.starts_with("error executing script"))
        .map(|(at, _)| {
            let trace = lines[at + 1..]
                .iter()
                .take_while(|line| line.starts_with("Traceback") || line.starts_with("  "))
                .count();
            // The error itself follows its trace.
            let end = (at + trace + 2).min(lines.len());
            lines[at..end].join("\n")
        })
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

#[test]
fn a_script_an_error_ended_is_told_with_its_trace() {
    let log = "\
Input: kb(desktop):enter
DEBUGWARNING - scriptHandler.executeScript (22:51:18.371) - MainThread (10236):
error executing script: <bound method EditableText.script_caret_newLine> with gesture 'enter'
Traceback (most recent call last):
  File \"scriptHandler.pyc\", line 293, in executeScript
  File \"editableText.pyc\", line 216, in script_caret_newLine
_ctypes.COMError: (-2147220991, 'An event was unable to invoke any of the subscribers')
DEBUGWARNING - editableText.EditableText.detectPossibleSelectionChange (22:51:18.398):
Error in _updateSelectionAnchor
Traceback (most recent call last):
  File \"editableText.pyc\", line 445, in detectPossibleSelectionChange
_ctypes.COMError: (-2147220991, 'An event was unable to invoke any of the subscribers')
";
    let failed = failed_scripts(log);
    assert_eq!(failed.len(), 1, "{failed:?}");
    assert!(failed[0].starts_with("error executing script: <bound method EditableText"));
    assert!(failed[0].ends_with("any of the subscribers')"));
    assert_eq!(failed[0].lines().count(), 5);
    assert_eq!(
        failed_scripts("Speaking ['error executing script']\n"),
        [""; 0],
        "what NVDA says is no record of its own"
    );
    assert_eq!(
        failed_scripts("error executing script: cut off").len(),
        1,
        "the log may end there"
    );
}
