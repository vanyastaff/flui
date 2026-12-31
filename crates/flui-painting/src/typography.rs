//! Typography values: text styles, alignment, baselines, decoration, metrics
//! and the inline span tree a `TextPainter` lays out.

mod baseline_shift;
mod font_family;
mod font_settings;
mod shared_slice;
mod shared_text;
mod text_alignment;
mod text_baseline;
mod text_decoration;
mod text_fill;
mod text_indent;
mod text_language;
mod text_metrics;
mod text_spans;
mod text_style;
mod text_wrap;

pub use baseline_shift::BaselineShift;
pub use font_family::*;
pub use font_settings::*;
pub use shared_slice::SharedSlice;
pub use shared_text::SharedText;
pub use text_alignment::*;
pub use text_baseline::*;
pub use text_decoration::*;
pub use text_fill::TextFill;
pub(crate) use text_indent::IndentedLines;
pub use text_indent::TextIndent;
pub use text_language::{InvalidTextLanguage, TextLanguage};
pub use text_metrics::*;
pub use text_spans::*;
pub use text_style::*;
pub use text_wrap::{TextWrap, WordBreak};
