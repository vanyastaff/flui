//! How far in from the side a paragraph starts at its lines stand.

use flui_foundation::inspect::{ToValue, Value};

/// Which lines of a text stand in from the side they start at, and by how many of the text's font
/// size: `EachParagraph(1.5)` is an em and a half.
///
/// A hard break starts a paragraph. The lines stand in from the left where the text reads to the
/// right, and from the right where it reads to the left; the indent takes room from the line, so a
/// centred one is in the middle of what is left.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[non_exhaustive]
pub enum TextIndent {
    /// None does.
    #[default]
    None,
    /// The first line of the text does, and no paragraph after it.
    FirstLine(f32),
    /// The first line of every paragraph does, as in a book.
    EachParagraph(f32),
    /// Every line but the first of each paragraph does, as in a list of sources.
    Hanging(f32),
}

impl TextIndent {
    /// How far the lines that do stand in, in font sizes.
    #[must_use]
    pub const fn em(self) -> f32 {
        match self {
            Self::None => 0.0,
            Self::FirstLine(em) | Self::EachParagraph(em) | Self::Hanging(em) => em,
        }
    }
}

/// An indent reports as the name of its variant; [`em`](TextIndent::em) says how far it is.
impl ToValue for TextIndent {
    fn to_value(&self) -> Value<'_> {
        Value::Variant {
            ty: "TextIndent",
            name: match self {
                Self::None => "None",
                Self::FirstLine(_) => "FirstLine",
                Self::EachParagraph(_) => "EachParagraph",
                Self::Hanging(_) => "Hanging",
            },
        }
    }
}

/// A [`TextIndent`] parted from its number, so that the painter every text on a page has keeps
/// both in room its other fields leave.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) enum IndentedLines {
    #[default]
    None,
    First,
    FirstOfEachParagraph,
    AllButTheFirst,
}

impl IndentedLines {
    pub(crate) const fn of(indent: TextIndent) -> (Self, f32) {
        let lines = match indent {
            TextIndent::None => Self::None,
            TextIndent::FirstLine(_) => Self::First,
            TextIndent::EachParagraph(_) => Self::FirstOfEachParagraph,
            TextIndent::Hanging(_) => Self::AllButTheFirst,
        };
        (lines, indent.em())
    }

    pub(crate) const fn by(self, em: f32) -> TextIndent {
        match self {
            Self::None => TextIndent::None,
            Self::First => TextIndent::FirstLine(em),
            Self::FirstOfEachParagraph => TextIndent::EachParagraph(em),
            Self::AllButTheFirst => TextIndent::Hanging(em),
        }
    }
}
