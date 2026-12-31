//! Where the lines of a text end.

/// Where the lines of a text end, beside its hard breaks (ADR-0581).
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[non_exhaustive]
#[derive(flui_foundation::inspect::Inspect)]
pub enum TextWrap {
    /// Each line takes the words the box has room for, and the last one what is left.
    #[default]
    Wrap,
    /// Only a hard break ends a line, which runs past a box too narrow for it or is cut as the
    /// overflow of the text says.
    NoWrap,
    /// As many lines as [`Wrap`](Self::Wrap) breaks, about as long as each other: for a heading,
    /// whose last word would often stand alone on its line.
    ///
    /// The lines are broken as in the narrowest box that has no more of them, and are aligned in
    /// the box they have. A text of more than ten lines, one that does not fit, one with a
    /// word wider than the box, and one whose lines would be higher stay as `Wrap` breaks them.
    Balance,
}

impl TextWrap {
    /// Whether the width of the box ends lines.
    #[must_use]
    pub const fn wraps(self) -> bool {
        !matches!(self, Self::NoWrap)
    }
}

/// Inside which words of East Asian scripts a line may end (ADR-0631).
///
/// A word too wide for its line is cut whatever this says.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[non_exhaustive]
#[derive(flui_foundation::inspect::Inspect)]
pub enum WordBreak {
    /// Between any two characters of Chinese, Japanese and Korean, as UAX #14 says.
    #[default]
    Normal,
    /// Not inside a word of Korean, which its spaces part, as in most Korean headings and interfaces.
    /// Chinese and Japanese, which have no spaces, break as under [`Normal`](Self::Normal), so an
    /// application in all three languages can ask for it everywhere.
    KeepHangul,
    /// Between no two letters, those of Chinese and Japanese among them: `word-break: keep-all` of CSS.
    /// It is for a text whose author marked the places with spaces or U+200B. In any other text of
    /// Chinese or Japanese a phrase is then one word.
    KeepAll,
}
