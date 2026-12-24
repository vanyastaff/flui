//! Text styling types.

use std::num::NonZeroU16;
use std::sync::Arc;

use crate::styling::{Color, Gradient, Shadow};
use crate::typography::{
    FontFamilyName, FontFeature, FontVariation, SharedSlice, TextDecoration, TextFill,
};

/// The thickness of glyphs, on the CSS Fonts 4 scale of 1 to 1000.
///
/// A static font answers with its nearest face, as CSS font matching picks
/// it; a variable font draws the weight itself, so 350 or 550 reach its
/// `wght` axis. [`FontWeight::W100`] through [`FontWeight::W900`] name the
/// standard steps.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(try_from = "u16", into = "u16")
)]
pub struct FontWeight(NonZeroU16);

// The zero niche keeps `Option<FontWeight>`, which every `TextStyle` holds, at
// two bytes: a plain `u16` would grow each style and its clones.
const _: () = assert!(size_of::<Option<FontWeight>>() == size_of::<u16>());

/// A font weight outside the CSS range of 1 to 1000.
#[derive(Copy, Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("font weight {0} is outside 1..=1000")]
pub struct FontWeightError(pub u16);

impl FontWeight {
    /// Thin (100).
    pub const W100: Self = Self::in_range(100);
    /// Extra-light (200).
    pub const W200: Self = Self::in_range(200);
    /// Light (300).
    pub const W300: Self = Self::in_range(300);
    /// Normal (400).
    pub const W400: Self = Self::in_range(400);
    /// Medium (500).
    pub const W500: Self = Self::in_range(500);
    /// Semi-bold (600).
    pub const W600: Self = Self::in_range(600);
    /// Bold (700).
    pub const W700: Self = Self::in_range(700);
    /// Extra-bold (800).
    pub const W800: Self = Self::in_range(800);
    /// Black (900).
    pub const W900: Self = Self::in_range(900);

    /// Normal font weight (400).
    pub const NORMAL: Self = Self::W400;

    /// Bold font weight (700).
    pub const BOLD: Self = Self::W700;

    /// The lightest weight CSS admits.
    pub const MIN: Self = Self::in_range(1);

    /// The heaviest weight CSS admits.
    pub const MAX: Self = Self::in_range(1000);

    /// The weight `value`, which CSS admits from 1 to 1000.
    ///
    /// # Errors
    ///
    /// [`FontWeightError`] when `value` is 0 or above 1000.
    pub const fn try_new(value: u16) -> Result<Self, FontWeightError> {
        if value >= Self::MIN.value() && value <= Self::MAX.value() {
            Ok(Self::in_range(value))
        } else {
            Err(FontWeightError(value))
        }
    }

    /// `value`, which the caller has checked lies in 1..=1000. A zero in a
    /// `const` fails to compile.
    const fn in_range(value: u16) -> Self {
        Self(NonZeroU16::MIN.saturating_add(value - 1))
    }

    /// The numeric weight, 1 to 1000.
    #[must_use]
    #[inline]
    pub const fn value(self) -> u16 {
        self.0.get()
    }

    /// The weight nearest `value`, held inside 1..=1000: what an
    /// interpolation that overshoots its ends draws. `None` for NaN, which
    /// names no weight; the caller keeps the nearer end.
    #[must_use]
    pub(crate) fn saturating(value: f64) -> Option<Self> {
        if value.is_nan() {
            return None;
        }
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "clamped into 1..=1000 first, so the cast is exact"
        )]
        let weight = value.round().clamp(1.0, 1000.0) as u16;
        Some(Self::in_range(weight))
    }
}

impl Default for FontWeight {
    #[inline]
    fn default() -> Self {
        Self::NORMAL
    }
}

impl TryFrom<u16> for FontWeight {
    type Error = FontWeightError;

    fn try_from(value: u16) -> Result<Self, Self::Error> {
        Self::try_new(value)
    }
}

impl From<FontWeight> for u16 {
    fn from(weight: FontWeight) -> Self {
        weight.value()
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
/// Whether glyphs are drawn upright or slanted.
#[non_exhaustive]
pub enum FontStyle {
    /// Upright (non-italic) font style.
    #[default]
    Normal,
    /// Italic font style.
    Italic,
}

/// Defines a strut: a minimum line-height scaffold that vertical text
/// metrics are laid out against, independent of the actual glyphs.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct StrutStyle {
    /// Font family name.
    pub font_family: Option<FontFamilyName>,
    /// Font families to fall back to.
    pub font_family_fallback: SharedSlice<FontFamilyName>,
    /// Font size.
    pub font_size: Option<f64>,
    /// Line height multiplier.
    pub height: Option<f64>,
    /// Leading distribution.
    pub leading: Option<f64>,
    /// Font weight.
    pub font_weight: Option<FontWeight>,
    /// Font style.
    pub font_style: Option<FontStyle>,
    /// Whether to force strut height.
    pub force_strut_height: bool,
}

impl StrutStyle {
    /// Creates a new strut style.
    #[inline]
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets the font family.
    #[inline]
    #[must_use]
    pub fn with_font_family(mut self, font_family: impl Into<FontFamilyName>) -> Self {
        self.font_family = Some(font_family.into());
        self
    }

    /// Sets the font size.
    #[inline]
    #[must_use]
    pub fn with_font_size(mut self, font_size: f64) -> Self {
        self.font_size = Some(font_size);
        self
    }

    /// Sets the line height.
    #[inline]
    #[must_use]
    pub fn with_height(mut self, height: f64) -> Self {
        self.height = Some(height);
        self
    }

    /// Sets whether to force strut height.
    #[inline]
    #[must_use]
    pub fn with_force_strut_height(mut self, force: bool) -> Self {
        self.force_strut_height = force;
        self
    }
}

#[derive(Default, Clone, Debug, PartialEq)]
/// Visual and layout styling to apply to a span of text.
///
/// All fields are optional; unset fields inherit from an enclosing style
/// via `merge`. Use `layout_affecting_eq` to compare only the fields that
/// influence glyph shaping and layout.
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct TextStyle {
    /// What the glyphs are painted with, and a decoration that names no colour. A gradient is
    /// laid over the box of the text the style is set for, its descendants included
    /// (ADR-0509 §2). `None` inherits; a fill replaces an inherited one whole.
    pub fill: Option<TextFill>,
    /// The colour filled behind the span: one rectangle per line box of its
    /// text, painted under its shadows and glyphs (ADR-0309).
    pub background_color: Option<Color>,
    /// Font size.
    pub font_size: Option<f64>,
    /// Numeric growth intent; absent values inherit independently of size.
    #[cfg_attr(feature = "serde", serde(default))]
    pub sizing: Option<flui_foundation::TextSizingIntent>,
    /// Font weight.
    pub font_weight: Option<FontWeight>,
    /// Font style.
    pub font_style: Option<FontStyle>,
    /// Letter spacing.
    pub letter_spacing: Option<f64>,
    /// Word spacing.
    pub word_spacing: Option<f64>,
    /// Line height multiplier.
    pub height: Option<f64>,
    /// Font family name.
    pub font_family: Option<FontFamilyName>,
    /// The families a character `font_family` lacks is looked for in, in order. Each is a
    /// family the collection holds, spelled as its font names it, or a generic such as
    /// `sans-serif`; one it does not hold is passed over. What none of them has comes from the
    /// platform's own fallback faces. A style that names no `font_family` is set in sans-serif
    /// first.
    pub font_family_fallback: SharedSlice<FontFamilyName>,
    /// Font features.
    pub font_features: SharedSlice<FontFeature>,
    /// Font variations.
    pub font_variations: SharedSlice<FontVariation>,
    /// The shadows the span's glyphs cast, painted in list order under the
    /// glyphs: each is the glyphs' silhouette in the shadow's colour, moved
    /// by its offset and blurred by its blur radius (ADR-0309). `None`
    /// inherits the enclosing style's; an empty list casts none.
    /// A bare `Arc` and not a [`SharedSlice`], which an `Option` makes a word longer.
    pub shadows: Option<Arc<[Shadow]>>,
    /// The lines drawn along the span's text, where its font puts them
    /// (ADR-0310). `None` inherits the enclosing style's;
    /// [`TextDecoration::NONE`] draws none.
    #[cfg_attr(feature = "serde", serde(default))]
    pub decoration: Option<TextDecoration>,
}

// A style is copied wherever it is inherited, merged or resolved, and a page holds tens of
// thousands of them: a field that grows it costs memory in every text that has no use for it.
const _: () = assert!(size_of::<TextStyle>() <= 224);

impl TextStyle {
    /// Creates a new text style.
    #[inline]
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Whether the two styles shape the same glyph geometry: the same font
    /// selection (family, fallback, weight, style, features, variations),
    /// font size and sizing, spacing and line height.
    ///
    /// A colour is not compared: it moves no glyph and is no part of a shaped
    /// layout. Every field is named below, so a field added to `TextStyle`
    /// does not compile until it is classified here.
    #[must_use]
    pub fn layout_affecting_eq(&self, other: &Self) -> bool {
        let Self {
            font_size,
            sizing,
            font_weight,
            font_style,
            letter_spacing,
            word_spacing,
            height,
            font_family,
            font_family_fallback,
            font_features,
            font_variations,
            // Paint only: `GlyphFills` holds it beside the kept layout.
            fill: _,
            // Paint only: `SpanPaint::of` reads them over the kept layout.
            background_color: _,
            shadows: _,
            decoration: _,
        } = self;
        *font_size == other.font_size
            && *sizing == other.sizing
            && *font_weight == other.font_weight
            && *font_style == other.font_style
            && *letter_spacing == other.letter_spacing
            && *word_spacing == other.word_spacing
            && *height == other.height
            && *font_family == other.font_family
            && *font_family_fallback == other.font_family_fallback
            && *font_features == other.font_features
            && *font_variations == other.font_variations
    }

    /// Fills the text with one colour.
    #[inline]
    #[must_use]
    pub fn with_color(mut self, color: Color) -> Self {
        self.fill = Some(TextFill::Color(color));
        self
    }

    /// Fills the text with a gradient, laid over the box of the text this style is set for.
    #[must_use]
    pub fn with_gradient(mut self, gradient: impl Into<Gradient>) -> Self {
        self.fill = Some(TextFill::Gradient(Arc::new(gradient.into())));
        self
    }

    /// Sets the font size.
    #[inline]
    #[must_use]
    pub fn with_font_size(mut self, font_size: f64) -> Self {
        self.font_size = Some(font_size);
        self
    }

    /// Sets numeric growth intent without selecting a font or authored size.
    #[must_use]
    pub fn with_sizing(mut self, sizing: flui_foundation::TextSizingIntent) -> Self {
        self.sizing = Some(sizing);
        self
    }

    /// Sets the font weight.
    #[inline]
    #[must_use]
    pub fn with_font_weight(mut self, font_weight: FontWeight) -> Self {
        self.font_weight = Some(font_weight);
        self
    }

    /// Sets the font style.
    #[inline]
    #[must_use]
    pub fn with_font_style(mut self, font_style: FontStyle) -> Self {
        self.font_style = Some(font_style);
        self
    }

    /// Sets the font family.
    #[inline]
    #[must_use]
    pub fn with_font_family(mut self, font_family: impl Into<FontFamilyName>) -> Self {
        self.font_family = Some(font_family.into());
        self
    }

    /// Sets the letter spacing.
    #[inline]
    #[must_use]
    pub fn with_letter_spacing(mut self, letter_spacing: f64) -> Self {
        self.letter_spacing = Some(letter_spacing);
        self
    }

    /// Sets the word spacing.
    #[inline]
    #[must_use]
    pub fn with_word_spacing(mut self, word_spacing: f64) -> Self {
        self.word_spacing = Some(word_spacing);
        self
    }

    /// Sets the line height.
    #[inline]
    #[must_use]
    pub fn with_height(mut self, height: f64) -> Self {
        self.height = Some(height);
        self
    }

    /// Adds a font feature.
    #[inline]
    #[must_use]
    pub fn with_font_feature(mut self, feature: FontFeature) -> Self {
        self.font_features = self.font_features.with(feature);
        self
    }

    /// Adds a font variation.
    #[inline]
    #[must_use]
    pub fn with_font_variation(mut self, variation: FontVariation) -> Self {
        self.font_variations = self.font_variations.with(variation);
        self
    }

    /// Adds a shadow after the ones the style already casts.
    #[inline]
    #[must_use]
    pub fn with_shadow(mut self, shadow: Shadow) -> Self {
        let cast = self.shadows.take().unwrap_or_default();
        self.shadows = Some(cast.iter().copied().chain([shadow]).collect());
        self
    }

    /// Sets the lines drawn along the text; [`TextDecoration::NONE`] clears
    /// an inherited decoration.
    #[inline]
    #[must_use]
    pub fn with_decoration(mut self, decoration: TextDecoration) -> Self {
        self.decoration = Some(decoration);
        self
    }

    /// Merges this style with another, with the other taking precedence.
    #[inline]
    #[must_use]
    pub fn merge(&self, other: &TextStyle) -> Self {
        Self {
            fill: other.fill.clone().or_else(|| self.fill.clone()),
            background_color: other.background_color.or(self.background_color),
            font_size: other.font_size.or(self.font_size),
            sizing: other.sizing.or(self.sizing),
            font_weight: other.font_weight.or(self.font_weight),
            font_style: other.font_style.or(self.font_style),
            letter_spacing: other.letter_spacing.or(self.letter_spacing),
            word_spacing: other.word_spacing.or(self.word_spacing),
            height: other.height.or(self.height),
            font_family: other
                .font_family
                .clone()
                .or_else(|| self.font_family.clone()),
            font_family_fallback: if other.font_family_fallback.is_empty() {
                self.font_family_fallback.clone()
            } else {
                other.font_family_fallback.clone()
            },
            font_features: if other.font_features.is_empty() {
                self.font_features.clone()
            } else {
                other.font_features.clone()
            },
            font_variations: if other.font_variations.is_empty() {
                self.font_variations.clone()
            } else {
                other.font_variations.clone()
            },
            shadows: other.shadows.clone().or_else(|| self.shadows.clone()),
            decoration: other.decoration.or(self.decoration),
        }
    }
}
