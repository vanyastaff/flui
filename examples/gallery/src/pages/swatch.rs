//! The swatch colors the stories paint their boxes with.

use flui::prelude::Color;

/// The box a story is about.
pub(crate) const SUBJECT: Color = Color::rgb(26, 102, 230);
/// A second box beside the subject.
pub(crate) const OTHER: Color = Color::rgb(230, 126, 34);
/// The area a story lays its subject out in.
pub(crate) const GROUND: Color = Color::rgb(224, 228, 235);

/// A line a story draws: a border, an outline, a stroke.
pub(crate) const LINE: Color = Color::rgb(60, 64, 72);
