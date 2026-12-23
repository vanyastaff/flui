//! Paragraph shaping on a UI runtime's [`TextContext`](crate::TextContext)
//! (ADR-0416 §1).
//!
//! `TextPainter` measures every paragraph here and paints the same layout:
//! size, baselines and intrinsics come from [`ParagraphLayout`], and
//! [`ParagraphLayout::to_shaped`] turns it into the
//! [`ShapedParagraph`](crate::display_list::ShapedParagraph) the display list
//! carries. Carets, selection boxes, hit-testing, line metrics and word
//! boundaries read the same layout. It holds no `static` and takes no lock;
//! every object is owned and used through `&mut`. The raster side is
//! [`crate::glyphs`].
//!
//! - `shape` — [`ParagraphSpec`] in, [`ParagraphLayout`] out, through
//!   `TextContext::shape`.
//! - `shape_cache` — the laid-out paragraphs a [`TextContext`](crate::TextContext)
//!   keeps by their whole spec, shared with the next layout of the same one.
//! - `caret` — the caret, selection, hit-test, line and word queries on a
//!   [`ParagraphLayout`], in the painted box's coordinates.
//! - `cut`: which text of a line an ellipsis stands for (ADR-0503).
//! - `line_ends`: the lines of shaped text at a width, found by addition
//!   (ADR-0491).
//! - `stable_widths`: breaking shaped text into lines again, with the range of
//!   widths that breaks the same ones.

mod caret;
mod cut;
mod line_ends;
mod shape;
mod shape_cache;
mod stable_widths;

#[cfg(test)]
pub(crate) use shape::holds_exactly;
pub(crate) use shape::{DecoratedStretch, LinePlacement, Moved, SpanBrush, span_paint_color};
pub use shape::{ParagraphLayout, ParagraphSpec};
pub(crate) use shape_cache::ShapeCache;
#[cfg(any(test, feature = "testing"))]
pub(crate) use shape_cache::ShapeCacheBounds;
