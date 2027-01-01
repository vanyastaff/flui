//! The app's fonts and the per-UI runtime text context Parley shapes through.
//!
//! - `context` — [`FontCollection`], the app's add-only font collection,
//!   [`HostFontFeed`], which adds the host's faces to it off the owner
//!   thread, and [`TextContext`], the per-UI runtime service built from it
//!   (ADR-0416 §2–§3, §7).
//! - `host` — [`HostFonts`], the one scan of the host's installed fonts a
//!   collection is fed from, with its generic families and fallback lists.
//! - `fallback_chain` — the fallback order a host-fed collection walks past
//!   a style's family; `fallback_tables` holds each platform's lists.
//! - `font_resolve` — picking a family the collection actually holds.

use flui_foundation::geometry::{Rect, Size};

use crate::display_list::GlyphFill;
use crate::styling::Color;
use crate::typography::{SpanPaint, TextFill, TextStyle};

mod collection;
mod context;
mod drawn_faces;
pub(crate) mod error;
pub(crate) mod fallback_chain;
#[cfg(test)]
mod fallback_recorded;
mod fallback_tables;
pub(crate) mod font_resolve;
mod host;
pub(crate) mod registered_faces;
mod system_fallback;

pub(crate) use collection::FontsKey;
pub use collection::{FallbackOrder, FontCollection, HostFaceCache, HostFontFeed};
pub(crate) use context::AuthoredSpans;
pub(crate) use context::SPARE_SPAN_TEXT;
#[cfg(test)]
pub(crate) use context::SPARE_SPANS;
pub use context::TextContext;
pub use error::TextLayoutError;
pub use host::HostFonts;
pub use system_fallback::{FaceRef, ScriptCode, SystemFallback};

/// What a style fills its text with.
pub(crate) fn span_fill(style: &TextStyle) -> Option<&TextFill> {
    SpanPaint::of(style).fill
}

/// What a paragraph is drawn with whose root is styled `root` and whose text has the box
/// `bounds`: the colour `unfilled` where the style names no fill.
pub(crate) fn drawn_fill(
    root: Option<&TextStyle>,
    unfilled: Color,
    bounds: impl FnOnce() -> Option<Rect<f64>>,
) -> GlyphFill {
    root.and_then(span_fill)
        .map_or(GlyphFill::Color(unfilled), |fill| {
            GlyphFill::placed(fill, bounds)
        })
}

/// Text layout result containing computed metrics.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct TextLayoutResult {
    /// Total width of the laid out text.
    pub width: f64,
    /// Total height of the laid out text.
    pub height: f64,
    /// Number of lines after layout.
    pub line_count: usize,
    /// Width of the longest line.
    pub max_line_width: f64,
    /// Distance to alphabetic baseline from top.
    pub alphabetic_baseline: f64,
    /// Distance to the ideographic baseline from top.
    ///
    /// The bottom edge of the first line, or of its text where a box in the text hangs
    /// below that: Parley reports no per-font ideographic baseline.
    pub ideographic_baseline: f64,
    /// Whether the layout was truncated to a maximum line count.
    pub truncated: bool,
}

impl TextLayoutResult {
    /// Returns the size as a `Size` struct.
    #[inline]
    #[must_use]
    pub fn size(&self) -> Size<f64> {
        Size::new(self.width, self.height)
    }
}
