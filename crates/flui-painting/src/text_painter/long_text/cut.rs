//! Where a long text may be cut, and how it is.

/// The most paragraphs a block of several holds.
pub(super) const MOST_PARAGRAPHS: usize = 16;

/// The most bytes a block of several paragraphs holds.
pub(super) const MOST_BYTES: usize = 512;

/// PARAGRAPH SEPARATOR as the text holds it.
const PARAGRAPH_SEPARATOR: &[u8] = "\u{2029}".as_bytes();

/// How much text a block holds.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Extent {
    /// In bytes.
    pub(super) len: usize,
    pub(super) paragraphs: usize,
}

impl Extent {
    /// Both, one after the other.
    pub(super) fn and(self, next: Self) -> Self {
        Self {
            len: self.len + next.len,
            paragraphs: self.paragraphs + next.paragraphs,
        }
    }

    /// Whether one block may hold it all. A block of one paragraph holds it
    /// whatever its length.
    pub(super) fn fits(self) -> bool {
        self.paragraphs <= MOST_PARAGRAPHS && self.len <= MOST_BYTES
    }
}

/// How long the first paragraph of `text` is, its break included: all of `text`
/// where no paragraph ends.
///
/// A paragraph ends at the breaks that both end a line in the shaper and separate
/// paragraphs in the bidirectional algorithm: LF, CR, CR LF and U+2029. Nothing
/// a line looks like depends on text past one of these but the script of common
/// characters. U+2028 ends a line and no paragraph: the levels go on over it.
fn paragraph_len(text: &str) -> usize {
    let bytes = text.as_bytes();
    let mut from = 0;
    while let Some(found) = bytes[from..]
        .iter()
        .position(|byte| matches!(byte, b'\n' | b'\r' | 0xE2))
    {
        let at = from + found;
        match bytes[at] {
            b'\n' => return at + 1,
            b'\r' => return at + 1 + usize::from(bytes.get(at + 1) == Some(&b'\n')),
            _ if bytes[at..].starts_with(PARAGRAPH_SEPARATOR) => {
                return at + PARAGRAPH_SEPARATOR.len();
            }
            _ => from = at + 1,
        }
    }
    bytes.len()
}

/// Whether a paragraph of `text` starts at byte `at`: at the start of the text,
/// and where the bytes before it end in a break that the bytes after it do not go
/// on with.
pub(super) fn starts_paragraph(text: &str, at: usize) -> bool {
    let (before, after) = text.as_bytes().split_at(at);
    match before.last() {
        None | Some(b'\n') => true,
        Some(b'\r') => after.first() != Some(&b'\n'),
        Some(_) => before.ends_with(PARAGRAPH_SEPARATOR),
    }
}

/// The blocks `text` is cut into, in order: each holds as many whole paragraphs
/// as fit, and one at least. Empty text has none.
pub(super) fn cut(text: &str) -> impl Iterator<Item = Extent> + '_ {
    let mut rest = text;
    std::iter::from_fn(move || {
        let mut block = Extent::default();
        while !rest.is_empty() {
            let paragraph = Extent {
                len: paragraph_len(rest),
                paragraphs: 1,
            };
            let longer = block.and(paragraph);
            if block.paragraphs > 0 && !longer.fits() {
                break;
            }
            block = longer;
            rest = &rest[paragraph.len..];
        }
        (block.paragraphs > 0).then_some(block)
    })
}

#[cfg(test)]
mod tests {
    use super::{Extent, MOST_BYTES, MOST_PARAGRAPHS, cut, starts_paragraph};

    /// Every break that ends a paragraph, and what looks like one and ends none.
    #[test]
    fn a_text_is_cut_only_where_a_paragraph_ends() {
        let text = "a\nb\rc\r\nd\u{2029}e\u{2028}f\u{000B}g\u{000C}h\u{0085}i\u{201C}\n\n";
        let ends: Vec<usize> = (1..=text.len())
            .filter(|&at| starts_paragraph(text, at))
            .collect();
        let after = |breaks: &str| text.find(breaks).expect("in the fixture") + breaks.len();
        assert_eq!(
            ends,
            [
                after("a\n"),
                after("b\r"),
                after("c\r\n"),
                after("d\u{2029}"),
                text.len() - 1,
                text.len(),
            ]
        );
        let blocks: Vec<Extent> = cut(text).collect();
        assert_eq!(
            blocks,
            [Extent {
                len: text.len(),
                paragraphs: ends.len()
            }]
        );
    }

    #[test]
    fn a_block_closes_before_the_paragraph_that_would_overfill_it() {
        let lines = "x\n".repeat(MOST_PARAGRAPHS * 2 + 3);
        let held: Vec<usize> = cut(&lines).map(|block| block.paragraphs).collect();
        assert_eq!(held, [MOST_PARAGRAPHS, MOST_PARAGRAPHS, 3]);

        let long = "y".repeat(MOST_BYTES * 3);
        let text = format!("a\n{long}\nb\nc");
        let held: Vec<usize> = cut(&text).map(|block| block.len).collect();
        assert_eq!(held, [2, long.len() + 1, 3]);

        let full = format!("{}\n", "z".repeat(MOST_BYTES / 2 - 1)).repeat(3);
        let held: Vec<usize> = cut(&full).map(|block| block.len).collect();
        assert_eq!(held, [MOST_BYTES, MOST_BYTES / 2]);

        let empty_first: Vec<usize> = cut("\n\nb").map(|block| block.paragraphs).collect();
        assert_eq!(empty_first, [3]);
        assert_eq!(cut("").count(), 0);
        assert_eq!(cut("no break").count(), 1);
    }
}
