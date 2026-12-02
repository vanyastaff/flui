//! The pages, by catalog and family.
//!
//! Each catalog's module holds its `shows!` macro and its [`Section`]: the
//! one place that says which catalog root the names of its pages belong to.

use crate::page::Section;

mod cupertino;
mod material;
mod widgets;

/// Every catalog's section, in the order the home lists them.
pub const SECTIONS: &[Section] = &[widgets::SECTION, material::SECTION, cupertino::SECTION];

/// The swatch colors the stories paint their boxes with.
pub(crate) mod swatch {
    use flui::prelude::Color;

    /// The box a story is about.
    pub(crate) const SUBJECT: Color = Color::rgb(26, 102, 230);
    /// A second box beside the subject.
    pub(crate) const OTHER: Color = Color::rgb(230, 126, 34);
    /// The area a story lays its subject out in.
    pub(crate) const GROUND: Color = Color::rgb(224, 228, 235);
}

/// The boxes the stories lay out: a story about layout shows where a box of a
/// known size ends up inside an area of a known size.
pub(crate) mod stage {
    use flui::prelude::*;

    use super::swatch;

    /// An area `height` tall and as wide as the page, with `child` laid out in it.
    pub(crate) fn ground(height: f64, child: impl IntoView) -> BoxedView {
        SizedBox::height(height)
            .child(ColoredBox::new(swatch::GROUND).child(child))
            .boxed()
    }

    /// A box of `color`, `width` by `height`.
    pub(crate) fn tile(color: Color, width: f64, height: f64) -> SizedBox {
        SizedBox::new(width, height).child(ColoredBox::new(color))
    }

    /// `child` at its own size, at the left of the page.
    pub(crate) fn left(child: impl IntoView) -> BoxedView {
        Align::new(Alignment::CENTER_LEFT).child(child).boxed()
    }

    /// The box a story is about, 48 by 48.
    pub(crate) fn subject() -> SizedBox {
        tile(swatch::SUBJECT, 48.0, 48.0)
    }
}
