//! CF_HTML, Windows' clipboard format of HTML (`"HTML Format"`): UTF-8 markup
//! behind a header of byte offsets that say where the document and the copied
//! fragment lie. The clipboard and a drag carry the same bytes.
//!
//! What another process wrote is untrusted: an offset is a claim, checked
//! against the bytes there are before anything is taken by it.

#![forbid(unsafe_code)]

/// The name the format is registered by.
#[cfg(windows)]
pub(crate) const NAME: &str = "HTML Format";

const PREFIX: &str = "<html><body>\r\n<!--StartFragment-->";
const SUFFIX: &str = "<!--EndFragment-->\r\n</body></html>";

/// How far into the bytes the header is looked for. It is ASCII and short; the
/// `SourceURL` line a browser adds comes after the offsets.
const HEADER_WITHIN: usize = 512;

/// `markup` as the fragment of a document, NUL-terminated as readers written in
/// C expect.
#[must_use]
pub(crate) fn encode(markup: &str) -> Vec<u8> {
    let start_html = header(0, 0, 0, 0).len();
    let start_fragment = start_html + PREFIX.len();
    let end_fragment = start_fragment + markup.len();
    let end_html = end_fragment + SUFFIX.len();
    let mut out = Vec::with_capacity(end_html + 1);
    out.extend_from_slice(header(start_html, end_html, start_fragment, end_fragment).as_bytes());
    out.extend_from_slice(PREFIX.as_bytes());
    out.extend_from_slice(markup.as_bytes());
    out.extend_from_slice(SUFFIX.as_bytes());
    out.push(0);
    out
}

/// The header, whose length does not depend on the offsets: each has ten
/// digits, more than the format's 32-bit readers take.
fn header(
    start_html: usize,
    end_html: usize,
    start_fragment: usize,
    end_fragment: usize,
) -> String {
    format!(
        "Version:0.9\r\nStartHTML:{start_html:010}\r\nEndHTML:{end_html:010}\r\n\
         StartFragment:{start_fragment:010}\r\nEndFragment:{end_fragment:010}\r\n"
    )
}

/// The markup `bytes` carry: the fragment, or the whole document where the
/// fragment's offsets are absent or out of range, or everything where the
/// writer put no header. `None` for a header that names no bytes there are, and
/// for markup that is not UTF-8.
#[must_use]
pub(crate) fn decode(bytes: &[u8]) -> Option<&str> {
    let bytes = bytes.split(|byte| *byte == 0).next().unwrap_or_default();
    let header = String::from_utf8_lossy(&bytes[..bytes.len().min(HEADER_WITHIN)]);
    let field = |key: &str| {
        header
            .lines()
            .find_map(|line| line.strip_prefix(key)?.strip_prefix(':'))
    };
    let span = |start: &str, end: &str| {
        let offset = |key: &str| field(key)?.trim().parse::<usize>().ok();
        bytes.get(offset(start)?..offset(end)?)
    };
    let markup = span("StartFragment", "EndFragment")
        .or_else(|| span("StartHTML", "EndHTML"))
        .or_else(|| field("Version").is_none().then_some(bytes))?;
    std::str::from_utf8(markup).ok()
}

#[cfg(test)]
mod tests {
    use super::{decode, encode};

    /// What is written reads back, and the offsets in the header are those of
    /// the document and of the fragment.
    #[test]
    fn markup_reads_back_from_where_the_header_says() {
        for markup in ["", "<b>hello</b>", "<i>\u{439}\u{1F980}</i>"] {
            let bytes = encode(markup);
            assert_eq!(decode(&bytes), Some(markup));
            let text = std::str::from_utf8(&bytes).expect("UTF-8");
            let offset = |key: &str| {
                let at = text.find(key).expect("the field") + key.len();
                text[at..at + 10].parse::<usize>().expect("ten digits")
            };
            let document = &text[offset("StartHTML:")..offset("EndHTML:")];
            assert!(document.starts_with("<html>") && document.ends_with("</html>"));
            assert_eq!(
                &text[offset("StartFragment:")..offset("EndFragment:")],
                markup
            );
            assert_eq!(bytes.last(), Some(&0));
        }
    }

    /// A header another process wrote is a claim: offsets that name no bytes
    /// there are fall back to the document's, and answer nothing without those.
    #[test]
    fn a_foreign_header_takes_nothing_past_the_bytes_there_are() {
        let document = "StartHTML:0000000090\r\nEndHTML:0000000098\r\n";
        // (case, bytes, markup)
        let cases: [(&str, Vec<u8>, Option<&str>); 6] = [
            (
                "no fragment",
                b"Version:0.9\r\nStartHTML:0000000055\r\nEndHTML:0000000063\r\n<i>y</i>".to_vec(),
                Some("<i>y</i>"),
            ),
            (
                "a fragment past the end",
                format!("Version:0.9\r\n{document}StartFragment:7\r\nEndFragment:9999\r\n<i>y</i>")
                    .into_bytes(),
                Some("<i>y</i>"),
            ),
            (
                "both past the end",
                b"Version:0.9\r\nStartFragment:0000009999\r\nEndFragment:0000099999\r\n".to_vec(),
                None,
            ),
            (
                "an end before its start",
                b"Version:0.9\r\nStartFragment:0000000020\r\nEndFragment:0000000010\r\n".to_vec(),
                None,
            ),
            ("no header", b"<i>y</i>\0rest".to_vec(), Some("<i>y</i>")),
            ("not UTF-8", b"<i>\xff</i>".to_vec(), None),
        ];
        for (case, bytes, markup) in &cases {
            assert_eq!(decode(bytes), *markup, "{case}");
        }
    }
}
