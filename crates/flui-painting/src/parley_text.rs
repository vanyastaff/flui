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
//! - `glyph_fills`: what the spans' glyphs are painted with, which no shaping holds.
//! - `inline_box`: the boxes that stand in a text, each an [`InlineBoxSpec`] of its spec.
//! - `shape_cache`: the laid-out paragraphs a [`TextContext`](crate::TextContext)
//!   keeps by the text they are shaped from, for the next layout of it in any box.
//! - `caret` — the caret, selection, hit-test, line and word queries on a
//!   [`ParagraphLayout`], in the painted box's coordinates.
//! - `cut`: which text of a line an ellipsis stands for (ADR-0503).
//! - `line_ends`: the lines of shaped text at a width, found by addition
//!   (ADR-0491).
//! - `once_bool`: a yes or no of a shaped text, found when it is first asked.
//! - `once_width`: a width of it, found likewise.
//! - `stable_widths`: breaking shaped text into lines again, with the range of
//!   widths that breaks the same ones.

mod breaks;
mod caret;
mod cut;
mod glyph_fills;
mod indent;
mod inline_box;
mod line_ends;
mod once_bool;
mod once_width;
mod shape;
mod shape_cache;
mod stable_widths;

pub(crate) use caret::{Beside, RunBeside};
pub(crate) use glyph_fills::GlyphFills;
pub use inline_box::InlineBoxSpec;
#[cfg(test)]
pub(crate) use shape::holds_exactly;
pub(crate) use shape::{
    ClusterSite, DecoratedStretch, DecorationMetrics, LineBand, LinePlacement, NoBrush,
    PreparedStyles, Purpose, ReusableShaping, RewidthOutcome, ShapingBuffers,
};
pub use shape::{ParagraphLayout, ParagraphSpec};
pub(crate) use shape_cache::ShapeCache;
#[cfg(any(test, feature = "testing"))]
pub(crate) use shape_cache::ShapeCacheBounds;
