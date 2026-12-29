//! The advance synthetic bold adds to the clusters it widens.

use parley::Layout;
use parley::layout::PositionedLayoutItem;
use parley::setting::{FontFeature, Tag};

use super::style_properties::{adjusted_weight, font_features};
use super::{Unpainted, display};
use crate::typography::{SharedText, TextStyle};

/// The advance a run painted with synthetic bold adds to each of its
/// clusters over one span's share of it, set as that span's letter spacing.
pub(super) struct BoldAdvance {
    /// The span's bytes inside the run.
    pub(super) range: std::ops::Range<usize>,
    /// The span's own letter spacing (or the paragraph's default style's)
    /// plus the width the bold grows an outline by at the run's size, in
    /// logical pixels.
    pub(super) letter_spacing: f32,
    /// The span's font features with the optional ligatures switched back
    /// on, when the span sets no letter spacing of its own. Parley switches
    /// `liga`, `clig`, `dlig` and `hlig` off under any letter spacing, as
    /// CSS asks for authored spacing; the bold's advance is not authored, so
    /// `liga` and `clig` keep their default and the span's own features
    /// still win. `None` keeps Parley's choice for authored spacing.
    pub(super) features: Option<Vec<FontFeature>>,
}

/// The advance synthetic bold adds to each span's share of each run of
/// `layout`. Empty, with no allocation, when no span asks for SemiBold or
/// heavier on a face that lacks it.
///
/// The weight is each span's own, not the run's: fontique gives SemiBold and
/// Regular on a Regular face one font instance, so Parley shapes them as one
/// run whose attributes are its first span's. The spans' different letter
/// spacing splits that run on the second pass, so paint reads each span's
/// weight from a run of its own.
pub(super) fn bold_advances(
    layout: &Layout<Unpainted>,
    spans: &[(SharedText, Option<TextStyle>)],
    default: Option<&TextStyle>,
    adjustment: i32,
) -> Vec<BoldAdvance> {
    const LIGATURES_ON: [FontFeature; 2] = [
        FontFeature::new(Tag::new(b"liga"), 1),
        FontFeature::new(Tag::new(b"clig"), 1),
    ];
    let mut advances = Vec::new();
    for line in layout.lines() {
        for item in line.items() {
            let PositionedLayoutItem::GlyphRun(glyph_run) = item else {
                continue;
            };
            let run = glyph_run.run();
            let run_range = run.text_range();
            let mut traits = None;
            let mut start = 0;
            for (text, style) in spans {
                let span = start..start + text.len();
                start = span.end;
                let range = span.start.max(run_range.start)..span.end.min(run_range.end);
                if range.is_empty() {
                    continue;
                }
                let style = style.as_ref();
                let requested = span_weight(style, default, adjustment);
                if requested.is_nan() || requested < crate::glyphs::Synthesis::BOLD_THRESHOLD {
                    continue;
                }
                let traits = *traits.get_or_insert_with(|| display::FaceTraits::of(run.font()));
                let synthesis = display::synthesis_of(&run.synthesis(), requested, &traits);
                let grown = synthesis.embolden_width(run.font_size());
                if grown.is_nan() || grown <= 0.0 {
                    continue;
                }
                let authored = style
                    .and_then(TextStyle::letter_spacing)
                    .or_else(|| default.and_then(TextStyle::letter_spacing));
                #[expect(
                    clippy::cast_possible_truncation,
                    reason = "Parley's letter spacing is f32, as the span's own is pushed"
                )]
                let own = authored.unwrap_or(0.0) as f32;
                // Parley's own test for spacing that switches the ligatures off.
                let features = (own.abs() < f32::EPSILON).then(|| {
                    let own_features = style
                        .filter(|style| !style.font_features().is_empty())
                        .or(default)
                        .map_or_default(font_features);
                    LIGATURES_ON.into_iter().chain(own_features).collect()
                });
                advances.push(BoldAdvance {
                    range,
                    letter_spacing: own + grown,
                    features,
                });
            }
        }
    }
    advances
}

/// The weight a span is shaped at: its own or the paragraph default's,
/// moved by the bold-text adjustment, as the span's properties push it;
/// Regular (400) when neither sets one.
pub(super) fn span_weight(
    style: Option<&TextStyle>,
    default: Option<&TextStyle>,
    adjustment: i32,
) -> f32 {
    adjusted_weight(style, default, adjustment).unwrap_or_else(|| {
        style
            .and_then(TextStyle::font_weight)
            .or_else(|| default.and_then(TextStyle::font_weight))
            .map_or(400.0, |weight| f32::from(weight.value()))
    })
}
