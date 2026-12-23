//! The JSON of a browser's messages.
//!
//! What a page puts in a string reaches the link as the browser writes it, whichever site the tab
//! shows, so no string of a page's may end it: a message that holds no JSON is passed over, and
//! half a surrogate pair, which JavaScript allows in a string and the browser escapes as it stands
//! (`"\ud83d"`), is read as U+FFFD, as `String.prototype.toWellFormed` makes it.

use serde_json::Value;

/// The bytes of a `\uXXXX` escape.
const ESCAPE: usize = 6;

/// `message` as JSON; `None` for one that is not.
pub(super) fn parse(message: &[u8]) -> Option<Value> {
    if let Ok(value) = serde_json::from_slice(message) {
        return Some(value);
    }
    let mut mended = message.to_vec();
    mend_surrogates(&mut mended);
    serde_json::from_slice(&mended).ok()
}

/// Writes `\ufffd` over each escape in `json` that names half of a surrogate pair without the other
/// half beside it.
fn mend_surrogates(json: &mut [u8]) {
    let mut at = 0;
    while at < json.len() {
        if json[at] != b'\\' {
            at += 1;
            continue;
        }
        at += match escaped(json, at) {
            // Any other escape is its backslash and one more byte.
            None => 2,
            Some(0xD800..=0xDBFF)
                if matches!(escaped(json, at + ESCAPE), Some(0xDC00..=0xDFFF)) =>
            {
                2 * ESCAPE
            }
            Some(0xD800..=0xDFFF) => {
                json[at..at + ESCAPE].copy_from_slice(b"\\ufffd");
                ESCAPE
            }
            Some(_) => ESCAPE,
        };
    }
}

/// The code unit the `\uXXXX` escape at `at` names; `None` where none is.
fn escaped(json: &[u8], at: usize) -> Option<u16> {
    let digits = json.get(at..at + ESCAPE)?.strip_prefix(b"\\u")?;
    digits.iter().try_fold(0, |unit: u16, &digit| {
        let digit = char::from(digit).to_digit(16)?;
        Some((unit << 4) | u16::try_from(digit).ok()?)
    })
}

#[cfg(test)]
mod tests {
    use super::parse;

    #[test]
    fn half_a_surrogate_pair_is_read_as_the_replacement_character() {
        for (json, read) in [
            (r#""\ud83d""#, Some("\u{fffd}")),
            (r#""\udE00""#, Some("\u{fffd}")),
            (r#""a\ud83d\ud83d\ude00b""#, Some("a\u{fffd}\u{1f600}b")),
            (r#""\ud83d\n\ude00""#, Some("\u{fffd}\n\u{fffd}")),
            (r#""\\ud83d \ud83d""#, Some("\\ud83d \u{fffd}")),
            (r#""\ud83d\u0041""#, Some("\u{fffd}A")),
            // Whole pairs and what has none are read as they are.
            (r#""\ud83d\ude00""#, Some("\u{1f600}")),
            (r#""plain""#, Some("plain")),
            // No string of a page's makes these.
            (r#""\ud8"#, None),
            (r#""\ud83"#, None),
            ("\"\\", None),
            ("not JSON", None),
            ("", None),
        ] {
            let value = parse(json.as_bytes());
            assert_eq!(
                value.as_ref().and_then(|value| value.as_str()),
                read,
                "{json}"
            );
        }
    }
}
