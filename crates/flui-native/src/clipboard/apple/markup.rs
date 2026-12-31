//! HTML as the Apple pasteboards carry it: UTF-8 behind a mark that says so.
//!
//! A reader of `public.html` takes markup that names no encoding in the
//! system's own 8-bit one, and shows every character past ASCII wrong; Chromium
//! (`ClipboardMac::WriteHTML`) and Firefox
//! (`nsClipboard::WrapHtmlForSystemPasteboard`) mark theirs for it.

#![forbid(unsafe_code)]

/// The type markup goes under.
#[cfg(apple_host)]
pub(crate) const HTML: &str = "public.html";

/// The mark, spelled as Chromium spells it.
const UTF8: &str = "<meta charset='utf-8'>";

/// `markup` behind the mark.
#[must_use]
pub(crate) fn marked(markup: &[u8]) -> Vec<u8> {
    [UTF8.as_bytes(), markup].concat()
}

/// `markup` without the mark, where it begins with one: a page's own encoding
/// says nothing of text already decoded.
#[must_use]
pub(crate) fn unmarked(markup: &[u8]) -> &[u8] {
    markup.trim_prefix(UTF8.as_bytes())
}

/// [`unmarked`] of text.
#[must_use]
pub(crate) fn unmarked_text(mut markup: String) -> String {
    if markup.starts_with(UTF8) {
        markup.drain(..UTF8.len());
    }
    markup
}

#[cfg(test)]
mod tests {
    use super::{marked, unmarked, unmarked_text};

    /// A native application learns the encoding from the mark, and a read gives
    /// back what was written, another application's markup as it is.
    #[test]
    fn markup_says_it_is_utf8_and_reads_back_without_the_mark() {
        let markup = "<b>\u{43f}\u{440}\u{438}\u{432}\u{435}\u{442}</b>";
        let written = marked(markup.as_bytes());
        assert!(written.starts_with(b"<meta charset='utf-8'><b>"));
        assert_eq!(unmarked(&written), markup.as_bytes());
        let written = String::from_utf8(written).expect("UTF-8");
        assert_eq!(unmarked_text(written), markup);
        for foreign in ["", "<meta", "<html><meta charset='utf-8'></html>"] {
            assert_eq!(unmarked(foreign.as_bytes()), foreign.as_bytes());
            assert_eq!(unmarked_text(foreign.to_owned()), foreign);
        }
    }
}
