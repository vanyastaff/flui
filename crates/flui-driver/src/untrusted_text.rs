//! Text that somebody else wrote, as a terminal or a page may show it.

/// Whether a terminal or a page does something at `c` where a reader takes it for text: a control
/// character, or one that turns the direction of the text after it, which shows a line as another.
#[must_use]
pub fn acts_on_text(c: char) -> bool {
    c.is_control()
        || matches!(c, '\u{61c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}

/// Adds `text` as far as `most` characters, and how many more there are.
#[cfg(feature = "references")]
pub(crate) fn push_cut(to: &mut String, text: &str, most: usize) {
    use std::fmt::Write as _;

    match text.char_indices().nth(most) {
        Some((end, _)) => {
            to.push_str(&text[..end]);
            let _ = write!(to, "… {} more characters", text[end..].chars().count());
        }
        None => to.push_str(text),
    }
}

/// The room that what says how much is cut takes.
#[cfg(feature = "references")]
const CUT: usize = 40;

/// The bytes `c` takes in a string of JSON.
#[cfg(feature = "references")]
const fn bytes_in_json(c: char) -> usize {
    match c {
        '"' | '\\' | '\n' | '\r' | '\t' | '\u{8}' | '\u{c}' => 2,
        '\0'..='\u{1f}' => 6,
        c => c.len_utf8(),
    }
}

/// How many of `text` take no more than `most` bytes in a string of JSON; `None` where all do.
#[cfg(feature = "references")]
fn fitting(text: impl Iterator<Item = char> + Clone, most: usize) -> Option<usize> {
    let as_many_as = |most: usize| {
        let mut bytes = 0_usize;
        text.clone().position(|c| {
            bytes = bytes.saturating_add(bytes_in_json(c));
            bytes > most
        })
    };
    as_many_as(most)?;
    Some(as_many_as(most.saturating_sub(CUT)).unwrap_or(0))
}

/// `text` in at most `most` bytes of a string of JSON, or in the few that say how much of it is cut: its
/// first part, and how many characters more there are.
#[cfg(feature = "references")]
pub(crate) fn first_of(text: &str, most: usize) -> String {
    let mut first = String::new();
    push_cut(
        &mut first,
        text,
        fitting(text.chars(), most).unwrap_or(usize::MAX),
    );
    first
}

/// [`first_of`] a path, whose end says which file it is: its last part, after how many are left out.
#[cfg(feature = "references")]
pub(crate) fn last_of(path: &str, most: usize) -> String {
    let Some(shown) = fitting(path.chars().rev(), most) else {
        return path.to_owned();
    };
    let left_out = path.chars().count() - shown;
    let last: String = path.chars().skip(left_out).collect();
    format!("… {left_out} characters before …{last}")
}

#[cfg(all(test, feature = "references"))]
mod tests {
    use super::*;

    /// Whatever its characters take in JSON, a text is in its bytes, whole where it fits.
    #[test]
    fn a_text_is_cut_by_the_bytes_json_writes_it_in() {
        for (of, bytes) in [
            ("a", 1),
            ("\u{1b}", 6),
            ("\"", 2),
            ("語", 3),
            ("\u{7f}", 1),
            ("\u{8}", 2),
        ] {
            for cut in [first_of, last_of] {
                let whole = of.repeat(600 / bytes);
                assert_eq!(cut(&whole, 600), whole, "{of:?}");
                let shown = cut(&whole, 599);
                let written = serde_json::Value::from(&*shown).to_string().len() - 2;
                assert!((550..600).contains(&written), "{of:?} takes {written}");
                assert!(shown.starts_with('…') || shown.starts_with(of));
            }
        }
        assert_eq!(first_of(&"a".repeat(100), 1), "… 100 more characters");
        assert_eq!(last_of("a/b/c.png", 9), "a/b/c.png");
    }
}
