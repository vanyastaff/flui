//! The settings of a span as Parley takes them, and which of them size its line box.

use std::borrow::Cow;

use parley::fontique::Collection;
use parley::setting::{FontFeature, FontVariation, Tag};
use parley::style::{
    FontFeatures, FontStyle as ParleyFontStyle, FontVariations, FontWeight, LineHeight,
    StyleProperty,
};

use super::Unpainted;
use super::family::family;
use crate::text_layout::fallback_chain::{Han, shaping_language};
use crate::typography::{FontStyle, OpenTypeTag, TextLanguage, TextStyle};

/// Which box-shaping properties a paragraph's root takes from its first text, so that its line
/// boxes are Flutter's (see where the root is pushed in `shape`).
///
/// A set of property kinds: `first` holds the kinds the first text sets, `root` the kinds the
/// root's own properties supplied for them. Nothing is allocated.
#[derive(Default)]
pub(super) struct Strut {
    first: u8,
    root: u8,
}

impl Strut {
    const FAMILY: u8 = 1;
    const SIZE: u8 = 1 << 1;
    const WEIGHT: u8 = 1 << 2;
    const STYLE: u8 = 1 << 3;
    const WIDTH: u8 = 1 << 4;
    const VARIATIONS: u8 = 1 << 5;
    const LINE_HEIGHT: u8 = 1 << 6;

    /// The kind of a property that sizes a run's box, or `None`.
    pub(super) fn kind(property: &StyleProperty<'_, Unpainted>) -> Option<u8> {
        Some(match property {
            StyleProperty::FontFamily(_) => Self::FAMILY,
            StyleProperty::FontSize(_) => Self::SIZE,
            StyleProperty::FontWeight(_) => Self::WEIGHT,
            StyleProperty::FontStyle(_) => Self::STYLE,
            StyleProperty::FontWidth(_) => Self::WIDTH,
            StyleProperty::FontVariations(_) => Self::VARIATIONS,
            StyleProperty::LineHeight(_) => Self::LINE_HEIGHT,
            _ => return None,
        })
    }

    pub(super) fn shapes_the_box(property: &StyleProperty<'_, Unpainted>) -> bool {
        Self::kind(property).is_some()
    }

    pub(super) fn of(first_text: &[StyleProperty<'_, Unpainted>]) -> Self {
        Self {
            first: first_text
                .iter()
                .filter_map(Self::kind)
                .fold(0, |kinds, kind| kinds | kind),
            root: 0,
        }
    }

    /// Whether the first text's value replaces this root property at the root, in which case
    /// the root's value goes over the text after the first.
    pub(super) fn takes(&mut self, property: &StyleProperty<'_, Unpainted>) -> bool {
        match Self::kind(property) {
            Some(kind) if self.first & kind != 0 => {
                self.root |= kind;
                true
            }
            _ => false,
        }
    }

    /// Parley's defaults for the kinds the first text sets and the root does not, which the
    /// text after the first gets back. The root always holds a family, a size and a line height.
    pub(super) fn unset_by_root(&self) -> impl Iterator<Item = StyleProperty<'static, Unpainted>> {
        let unset = self.first & !self.root;
        [
            (Self::WEIGHT, StyleProperty::FontWeight(FontWeight::NORMAL)),
            (
                Self::STYLE,
                StyleProperty::FontStyle(ParleyFontStyle::Normal),
            ),
            (
                Self::WIDTH,
                StyleProperty::FontWidth(parley::FontWidth::NORMAL),
            ),
            (
                Self::VARIATIONS,
                StyleProperty::FontVariations(FontVariations::List(Cow::Borrowed(&[]))),
            ),
        ]
        .into_iter()
        .filter_map(move |(kind, property)| (unset & kind != 0).then_some(property))
    }
}

/// Pushes the Parley properties `style` sets onto `properties`, with a resolved
/// weight adjustment.
#[expect(
    clippy::cast_possible_truncation,
    reason = "f64 style values narrow to Parley's f32 layout space"
)]
pub(super) fn properties<'a>(
    collection: &mut Collection,
    style: &'a TextStyle,
    default: Option<&TextStyle>,
    adjustment: i32,
    host_han: Option<Han>,
    properties: &mut Vec<StyleProperty<'a, Unpainted>>,
) {
    let adjusted = adjusted_weight(Some(style), default, adjustment);
    if style.font_family().is_some() || !style.font_family_fallback().is_empty() {
        properties.push(family(collection, Some(style)));
    }
    if let Some(weight) = adjusted {
        properties.push(StyleProperty::FontWeight(FontWeight::new(weight)));
    } else if let Some(weight) = style.font_weight() {
        properties.push(StyleProperty::FontWeight(FontWeight::new(f32::from(
            weight.value(),
        ))));
    }
    if let Some(font_style) = style.font_style() {
        properties.push(StyleProperty::FontStyle(match font_style {
            FontStyle::Normal => ParleyFontStyle::Normal,
            FontStyle::Italic => ParleyFontStyle::Italic,
        }));
    }
    if let Some(size) = style.font_size() {
        properties.push(StyleProperty::FontSize(size as f32));
    }
    if let Some(spacing) = style.letter_spacing() {
        properties.push(StyleProperty::LetterSpacing(spacing as f32));
    }
    if let Some(spacing) = style.word_spacing() {
        properties.push(StyleProperty::WordSpacing(spacing as f32));
    }
    if let Some(language) = style.language() {
        properties.push(locale(language, host_han));
    }
    let features = font_features(style);
    if !features.is_empty() {
        properties.push(StyleProperty::FontFeatures(FontFeatures::List(Cow::Owned(
            features,
        ))));
    }
    let variations: Vec<_> = style
        .font_variations()
        .iter()
        .filter_map(|variation| {
            let value = variation.value as f32;
            let value = if variation.axis == OpenTypeTag::WEIGHT && value.is_finite() {
                adjusted.unwrap_or(value)
            } else {
                value
            };
            value.is_finite().then_some(FontVariation::new(
                Tag::from_bytes(variation.axis.to_bytes()),
                value,
            ))
        })
        .collect();
    if !variations.is_empty() {
        properties.push(StyleProperty::FontVariations(FontVariations::List(
            Cow::Owned(variations),
        )));
    }
    if let Some(height) = style.height() {
        properties.push(StyleProperty::LineHeight(LineHeight::FontSizeRelative(
            height as f32,
        )));
    }
}

/// `language` as Parley takes it: under the key of its own Han faces, where it has such.
pub(super) fn locale<'a>(
    language: TextLanguage,
    host: Option<Han>,
) -> StyleProperty<'a, Unpainted> {
    StyleProperty::Locale(Some(shaping_language(language, host)))
}

/// The OpenType features `style` sets, as Parley takes them.
pub(super) fn font_features(style: &TextStyle) -> Vec<FontFeature> {
    style
        .font_features()
        .iter()
        .map(|feature| FontFeature::new(Tag::from_bytes(feature.tag.to_bytes()), feature.value))
        .collect()
}

/// One resolved request for both family matching and the variable weight axis.
/// Zero deliberately keeps the existing authored matching/axis behavior.
#[expect(
    clippy::cast_possible_truncation,
    reason = "valid axes use shaping f32; the adjusted result is bounded to 1..1000"
)]
pub(super) fn adjusted_weight(
    style: Option<&TextStyle>,
    default: Option<&TextStyle>,
    adjustment: i32,
) -> Option<f32> {
    if adjustment == 0 {
        return None;
    }
    let variations = style
        .filter(|style| {
            style
                .font_variations()
                .iter()
                .any(|variation| (variation.value as f32).is_finite())
        })
        .or(default);
    let axis = variations.and_then(|style| {
        style.font_variations().iter().rev().find_map(|variation| {
            let value = variation.value as f32;
            (variation.axis == OpenTypeTag::WEIGHT && value.is_finite()).then_some(f64::from(value))
        })
    });
    let authored = axis.unwrap_or_else(|| {
        style
            .and_then(TextStyle::font_weight)
            .or_else(|| default.and_then(TextStyle::font_weight))
            .map_or(400.0, |weight| f64::from(weight.value()))
    });
    Some((authored + f64::from(adjustment)).clamp(1.0, 1000.0) as f32)
}
