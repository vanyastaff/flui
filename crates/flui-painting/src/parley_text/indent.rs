//! The indent of a paragraph's lines, as Parley and our own sums take it.
//!
//! Parley breaks an indented line in what its indent leaves of the box: it compares the line with
//! `width - indent`. Whoever tells the box from the line adds the two, which rounds otherwise, so
//! every such sum is [`box_for`].

use parley::{IndentOptions, Layout};

use super::line_ends::ROUNDED;
use super::shape::{ParagraphSpec, Unpainted};
use crate::typography::TextIndent;

/// Which lines of a shaping are indented, and how far, in logical pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Indent {
    amount: f32,
    options: IndentOptions,
}

/// What a line comes after.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum After {
    /// Nothing: it is the first of the text.
    Nothing,
    HardBreak,
    /// A line the box ended.
    WrappedLine,
}

impl Indent {
    pub(super) const NONE: Self = Self {
        amount: 0.0,
        options: IndentOptions {
            each_line: false,
            hanging: false,
        },
    };

    /// The one `paragraph` asks for, of text `size` large where no span sets another.
    pub(super) fn of(paragraph: &ParagraphSpec<'_>, size: f32) -> Self {
        let (each_line, hanging) = match paragraph.indent {
            TextIndent::None => return Self::NONE,
            TextIndent::FirstLine(_) => (false, false),
            TextIndent::EachParagraph(_) => (true, false),
            TextIndent::Hanging(_) => (true, true),
        };
        let amount = paragraph.indent.em() * size;
        if amount == 0.0 {
            return Self::NONE;
        }
        Self {
            amount,
            options: IndentOptions { each_line, hanging },
        }
    }

    /// How far the lines it names stand in.
    pub(super) fn amount(self) -> f32 {
        self.amount
    }

    /// Whether it is one a line can stand in from its side by.
    pub(super) fn is_valid(self) -> bool {
        self.amount.is_finite() && self.amount >= 0.0
    }

    pub(super) fn is_none(self) -> bool {
        self == Self::NONE
    }

    /// Has the lines `layout` is broken into from now on stand in.
    pub(super) fn set(self, layout: &mut Layout<Unpainted>) {
        layout.set_text_indent(self.amount, self.options);
    }

    /// `widths`, the narrowest a text can be and the widest, with room for what a line and its
    /// indent round to when they are added up in another order than the breaker's.
    pub(super) fn with_room(self, (narrowest, widest): (f32, f32)) -> (f32, f32) {
        if self.is_none() {
            return (narrowest, widest);
        }
        let room = 1.0 + ROUNDED;
        (narrowest * room, widest * room)
    }

    /// How far a line that comes after `before` stands in.
    pub(super) fn of_line(self, before: After) -> f32 {
        let starts = match before {
            After::Nothing => true,
            After::HardBreak => self.options.each_line,
            After::WrappedLine => false,
        };
        if starts == self.options.hanging {
            0.0
        } else {
            self.amount
        }
    }
}

/// The narrowest box in which a line `advance` wide fits beside its `indent`.
pub(super) fn box_for(advance: f32, indent: f32) -> f32 {
    let mut width = advance + indent;
    // Letters set closer than they are wide have no line to keep.
    if indent == 0.0 || advance < 0.0 || !width.is_finite() {
        return width;
    }
    while width - indent < advance {
        width = width.next_up();
    }
    while width.next_down() - indent >= advance {
        width = width.next_down();
    }
    width
}

#[cfg(test)]
mod tests {
    use super::box_for;

    #[test]
    fn the_box_for_a_line_is_the_narrowest_the_breaker_keeps_it_in() {
        for step in 0_u16..2000 {
            let (advance, indent) = (f32::from(step) * 0.37, f32::from(step % 97) * 1.13);
            let width = box_for(advance, indent);
            assert!(width - indent >= advance, "{advance} beside {indent}");
            assert!(
                indent == 0.0 || width.next_down() - indent < advance,
                "{advance} beside {indent}"
            );
        }
    }

    #[test]
    fn the_box_for_letters_set_closer_than_they_are_wide_is_their_sum() {
        // The numbers next to zero are a billion: a search among them would not end.
        assert_eq!(box_for(-28.0, 28.0), 0.0);
        assert_eq!(box_for(-40.0, 28.0), -12.0);
    }
}
