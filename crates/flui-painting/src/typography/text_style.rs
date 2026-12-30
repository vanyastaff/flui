//! Text styling types.

use std::fmt;
use std::hash::{Hash, Hasher};
use std::num::NonZeroU16;
use std::sync::Arc;

use flui_foundation::TextSizingIntent;

use crate::styling::{Color, Gradient, Shadow};
use crate::typography::{
    BaselineShift, FontFamilyName, FontFeature, FontVariation, SharedSlice, TextDecoration,
    TextFill, TextLanguage,
};

mod packed;
#[cfg(feature = "serde")]
mod serialized;

use packed::{Rare, RareFields, StyleNumber};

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
#[non_exhaustive]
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
#[non_exhaustive]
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

    /// Sets the font families to fall back to.
    #[must_use]
    pub fn with_font_family_fallback(
        mut self,
        families: impl Into<SharedSlice<FontFamilyName>>,
    ) -> Self {
        self.font_family_fallback = families.into();
        self
    }

    /// Sets the leading.
    #[must_use]
    pub fn with_leading(mut self, leading: f64) -> Self {
        self.leading = Some(leading);
        self
    }

    /// Sets the font weight.
    #[must_use]
    pub fn with_font_weight(mut self, font_weight: FontWeight) -> Self {
        self.font_weight = Some(font_weight);
        self
    }

    /// Sets the font style.
    #[must_use]
    pub fn with_font_style(mut self, font_style: FontStyle) -> Self {
        self.font_style = Some(font_style);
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

/// Visual and layout styling to apply to a span of text.
///
/// Every property is set or inherited: an accessor answers `None`, or an empty list, for one that
/// is inherited, and [`merge`](Self::merge) lays one style over another. A `with_*` method that
/// takes an `Option` inherits the property again with `None`. Use
/// [`layout_affecting_eq`](Self::layout_affecting_eq) to compare only what moves a glyph.
///
/// A copy allocates nothing: a style is copied wherever it is inherited or resolved, and a
/// page holds tens of thousands of them. A merge allocates once where the properties
/// few styles set (a background, a language, a baseline shift, word spacing, fallback families, font features or variations,
/// shadows, a decoration) come out as neither of its two styles has them.
///
/// ```
/// use flui_painting::styling::Color;
/// use flui_painting::typography::{FontWeight, TextStyle};
///
/// let title = TextStyle::new()
///     .with_font_size(22.0)
///     .with_font_weight(FontWeight::W600);
/// let warning = title.merge(&TextStyle::new().with_color(Color::rgb(200, 30, 30)));
/// assert_eq!(warning.font_size(), Some(22.0));
/// assert_eq!(warning.with_font_size(None).font_size(), None);
/// ```
#[derive(Default, Clone, PartialEq)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(
        from = "serialized::TextStyleFields",
        into = "serialized::TextStyleFields"
    )
)]
pub struct TextStyle {
    fill: Option<TextFill>,
    font_family: Option<FontFamilyName>,
    font_size: StyleNumber,
    letter_spacing: StyleNumber,
    height: StyleNumber,
    sizing: Option<TextSizingIntent>,
    font_weight: Option<FontWeight>,
    font_style: Option<FontStyle>,
    rare: Rare,
}

// Every text holds two styles, its view's and its span's. What few styles set goes into
// `RareFields`.
const _: () = assert!(size_of::<TextStyle>() <= 80);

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
            height,
            font_family,
            rare,
            // Paint only: `GlyphFills` holds it beside the kept layout.
            fill: _,
        } = self;
        let rare_eq = || {
            let RareFields {
                word_spacing,
                language,
                baseline_shift,
                font_family_fallback,
                font_features,
                font_variations,
                // Paint only: `SpanPaint::of` reads them over the kept layout.
                background_color: _,
                shadows: _,
                decoration: _,
            } = rare.get();
            let other = other.rare.get();
            *language == other.language
                && *baseline_shift == other.baseline_shift
                && *word_spacing == other.word_spacing
                && *font_family_fallback == other.font_family_fallback
                && *font_features == other.font_features
                && *font_variations == other.font_variations
        };
        *font_size == other.font_size
            && *sizing == other.sizing
            && *font_weight == other.font_weight
            && *font_style == other.font_style
            && *letter_spacing == other.letter_spacing
            && *height == other.height
            && *font_family == other.font_family
            && (rare.are_unset(&other.rare) || rare_eq())
    }

    /// Hashes what [`layout_affecting_eq`](Self::layout_affecting_eq) compares, without
    /// allocating.
    pub(crate) fn hash_layout_affecting(style: Option<&Self>, hasher: &mut impl Hasher) {
        /// Zeros of either sign are equal, so they hash alike.
        fn number(hasher: &mut impl Hasher, number: Option<f64>) {
            number
                .map(|number| if number == 0.0 { 0 } else { number.to_bits() })
                .hash(hasher);
        }
        let Some(style) = style else {
            hasher.write_u8(0);
            return;
        };
        hasher.write_u8(1);
        let Self {
            font_size,
            sizing,
            font_weight,
            font_style,
            letter_spacing,
            height,
            font_family,
            rare,
            fill: _,
        } = style;
        let RareFields {
            word_spacing,
            language,
            baseline_shift,
            font_family_fallback,
            font_features,
            font_variations,
            background_color: _,
            shadows: _,
            decoration: _,
        } = rare.get();
        font_family.as_deref().hash(hasher);
        hasher.write_usize(font_family_fallback.len());
        for fallback in font_family_fallback {
            fallback.as_str().hash(hasher);
        }
        number(hasher, font_size.get());
        sizing.hash(hasher);
        hasher.write_u16(font_weight.map_or(u16::MAX, FontWeight::value));
        hasher.write_u8(font_style.map_or(u8::MAX, |style| style as u8));
        number(hasher, letter_spacing.get());
        number(hasher, word_spacing.get());
        language.hash(hasher);
        hasher.write_u8(match baseline_shift {
            None => 0,
            Some(BaselineShift::Superscript) => 1,
            Some(BaselineShift::Subscript) => 2,
            Some(BaselineShift::Em(_)) => 3,
        });
        if let Some(BaselineShift::Em(up)) = baseline_shift {
            number(hasher, Some(*up));
        }
        number(hasher, height.get());
        hasher.write_usize(font_features.len());
        for feature in font_features {
            hasher.write(&feature.tag.to_bytes());
            hasher.write_u16(feature.value);
        }
        hasher.write_usize(font_variations.len());
        for variation in font_variations {
            hasher.write(&variation.axis.to_bytes());
            number(hasher, Some(variation.value));
        }
    }

    /// What the style holds beside itself, in bytes, its gradient left out.
    pub(crate) fn heap_bytes(&self) -> usize {
        let family = self.font_family.as_deref().map_or(0, str::len);
        family + self.rare.heap_bytes()
    }

    /// What the glyphs are painted with, and a decoration that names no colour. A gradient is
    /// laid over the box of the text the style is set for, its descendants included
    /// (ADR-0509 §2). A fill replaces an inherited one whole.
    #[inline]
    #[must_use]
    pub fn fill(&self) -> Option<&TextFill> {
        self.fill.as_ref()
    }

    /// The colour filled behind the span: one rectangle per line box of its
    /// text, painted under its shadows and glyphs (ADR-0309).
    #[inline]
    #[must_use]
    pub fn background_color(&self) -> Option<Color> {
        self.rare.get().background_color
    }

    /// The font size, in logical pixels.
    #[inline]
    #[must_use]
    pub fn font_size(&self) -> Option<f64> {
        self.font_size.get()
    }

    /// The numeric growth intent; inherited independently of the size.
    #[inline]
    #[must_use]
    pub fn sizing(&self) -> Option<TextSizingIntent> {
        self.sizing
    }

    /// The font weight.
    #[inline]
    #[must_use]
    pub fn font_weight(&self) -> Option<FontWeight> {
        self.font_weight
    }

    /// The font style.
    #[inline]
    #[must_use]
    pub fn font_style(&self) -> Option<FontStyle> {
        self.font_style
    }

    /// The space added between letters, in logical pixels.
    #[inline]
    #[must_use]
    pub fn letter_spacing(&self) -> Option<f64> {
        self.letter_spacing.get()
    }

    /// The space added between words, in logical pixels.
    #[inline]
    #[must_use]
    pub fn word_spacing(&self) -> Option<f64> {
        self.rare.get().word_spacing.get()
    }

    /// The line height, as a multiple of the font size.
    #[inline]
    #[must_use]
    pub fn height(&self) -> Option<f64> {
        self.height.get()
    }

    /// The font family.
    #[inline]
    #[must_use]
    pub fn font_family(&self) -> Option<&FontFamilyName> {
        self.font_family.as_ref()
    }

    /// The families a character [`font_family`](Self::font_family) lacks is looked for in, in
    /// order. Each is a family the collection holds, spelled as its font names it, or a generic
    /// such as `sans-serif`; one it does not hold is passed over. What none of them has comes from
    /// the platform's own fallback faces, then those the application registered. A style that names no `font_family` is set in sans-serif
    /// first.
    #[inline]
    #[must_use]
    pub fn font_family_fallback(&self) -> &SharedSlice<FontFamilyName> {
        &self.rare.get().font_family_fallback
    }

    /// The OpenType features.
    #[inline]
    #[must_use]
    pub fn font_features(&self) -> &SharedSlice<FontFeature> {
        &self.rare.get().font_features
    }

    /// The variable font axes.
    #[inline]
    #[must_use]
    pub fn font_variations(&self) -> &SharedSlice<FontVariation> {
        &self.rare.get().font_variations
    }

    /// The shadows the span's glyphs cast, painted in list order under the
    /// glyphs: each is the glyphs' silhouette in the shadow's colour, moved
    /// by its offset and blurred by its blur radius (ADR-0309). An empty list
    /// casts none, whatever the enclosing style's does.
    #[inline]
    #[must_use]
    pub fn shadows(&self) -> Option<&Arc<[Shadow]>> {
        self.rare.get().shadows.as_ref()
    }

    /// The lines drawn along the span's text, where its font puts them
    /// (ADR-0310). [`TextDecoration::NONE`] draws none, whatever the enclosing
    /// style's does.
    #[inline]
    #[must_use]
    pub fn decoration(&self) -> Option<TextDecoration> {
        self.rare.get().decoration
    }

    /// The language the span is written in; unset, the enclosing span's, then the paragraph's.
    #[inline]
    #[must_use]
    pub fn language(&self) -> Option<TextLanguage> {
        self.rare.get().language
    }

    /// Where the span stands beside the baseline of its line.
    #[inline]
    #[must_use]
    pub fn baseline_shift(&self) -> Option<BaselineShift> {
        self.rare.get().baseline_shift
    }

    /// Fills the text with one colour.
    #[inline]
    #[must_use]
    pub fn with_color(self, color: Color) -> Self {
        self.with_fill(TextFill::Color(color))
    }

    /// Fills the text with a gradient, laid over the box of the text this style is set for.
    #[must_use]
    pub fn with_gradient(self, gradient: impl Into<Gradient>) -> Self {
        self.with_fill(TextFill::Gradient(Arc::new(gradient.into())))
    }

    /// Sets what the glyphs are painted with.
    #[inline]
    #[must_use]
    pub fn with_fill(mut self, fill: impl Into<Option<TextFill>>) -> Self {
        self.fill = fill.into();
        self
    }

    /// Sets the colour filled behind the text.
    #[inline]
    #[must_use]
    pub fn with_background_color(mut self, color: impl Into<Option<Color>>) -> Self {
        let color = color.into();
        self.rare.change(|rare| rare.background_color = color);
        self
    }

    /// Sets the font size, in logical pixels.
    #[inline]
    #[must_use]
    pub fn with_font_size(mut self, font_size: impl Into<Option<f64>>) -> Self {
        self.font_size = StyleNumber::from(font_size.into());
        self
    }

    /// Sets numeric growth intent without selecting a font or authored size.
    #[inline]
    #[must_use]
    pub fn with_sizing(mut self, sizing: impl Into<Option<TextSizingIntent>>) -> Self {
        self.sizing = sizing.into();
        self
    }

    /// Sets the font weight.
    #[inline]
    #[must_use]
    pub fn with_font_weight(mut self, font_weight: impl Into<Option<FontWeight>>) -> Self {
        self.font_weight = font_weight.into();
        self
    }

    /// Sets the font style.
    #[inline]
    #[must_use]
    pub fn with_font_style(mut self, font_style: impl Into<Option<FontStyle>>) -> Self {
        self.font_style = font_style.into();
        self
    }

    /// Sets the font family.
    #[inline]
    #[must_use]
    pub fn with_font_family(mut self, font_family: impl Into<FontFamilyName>) -> Self {
        self.font_family = Some(font_family.into());
        self
    }

    /// Sets the font family, or inherits it again with `None`.
    #[inline]
    #[must_use]
    pub fn with_font_family_or_inherit(mut self, font_family: Option<FontFamilyName>) -> Self {
        self.font_family = font_family;
        self
    }

    /// Replaces the families looked in after [`font_family`](Self::font_family).
    #[inline]
    #[must_use]
    pub fn with_font_family_fallback(
        mut self,
        families: impl Into<SharedSlice<FontFamilyName>>,
    ) -> Self {
        let families = families.into();
        self.rare
            .change(|rare| rare.font_family_fallback = families);
        self
    }

    /// Sets the space added between letters, in logical pixels.
    #[inline]
    #[must_use]
    pub fn with_letter_spacing(mut self, letter_spacing: impl Into<Option<f64>>) -> Self {
        self.letter_spacing = StyleNumber::from(letter_spacing.into());
        self
    }

    /// Sets the space added between words, in logical pixels.
    #[inline]
    #[must_use]
    pub fn with_word_spacing(mut self, word_spacing: impl Into<Option<f64>>) -> Self {
        let word_spacing = word_spacing.into();
        self.rare.change(|rare| {
            rare.word_spacing = StyleNumber::from(word_spacing);
        });
        self
    }

    /// Sets the line height, as a multiple of the font size.
    #[inline]
    #[must_use]
    pub fn with_height(mut self, height: impl Into<Option<f64>>) -> Self {
        self.height = StyleNumber::from(height.into());
        self
    }

    /// Adds a font feature.
    #[inline]
    #[must_use]
    pub fn with_font_feature(self, feature: FontFeature) -> Self {
        let font_features = self.font_features().with(feature);
        self.with_font_features(font_features)
    }

    /// Replaces the font features.
    #[inline]
    #[must_use]
    pub fn with_font_features(mut self, features: impl Into<SharedSlice<FontFeature>>) -> Self {
        let features = features.into();
        self.rare.change(|rare| rare.font_features = features);
        self
    }

    /// Adds a font variation.
    #[inline]
    #[must_use]
    pub fn with_font_variation(self, variation: FontVariation) -> Self {
        let font_variations = self.font_variations().with(variation);
        self.with_font_variations(font_variations)
    }

    /// Replaces the font variations.
    #[inline]
    #[must_use]
    pub fn with_font_variations(
        mut self,
        variations: impl Into<SharedSlice<FontVariation>>,
    ) -> Self {
        let variations = variations.into();
        self.rare.change(|rare| rare.font_variations = variations);
        self
    }

    /// Adds a shadow after the ones the style already casts.
    #[inline]
    #[must_use]
    pub fn with_shadow(self, shadow: Shadow) -> Self {
        let cast = self.shadows().map_or(&[][..], |cast| &cast[..]);
        let cast = cast.iter().copied().chain([shadow]).collect::<Arc<[_]>>();
        self.with_shadows(cast)
    }

    /// Replaces the shadows; an empty list casts none, whatever is inherited.
    #[inline]
    #[must_use]
    pub fn with_shadows(mut self, shadows: impl Into<Option<Arc<[Shadow]>>>) -> Self {
        let shadows = shadows.into();
        self.rare.change(|rare| rare.shadows = shadows);
        self
    }

    /// Sets the lines drawn along the text; [`TextDecoration::NONE`] clears
    /// an inherited decoration.
    #[inline]
    #[must_use]
    pub fn with_decoration(mut self, decoration: impl Into<Option<TextDecoration>>) -> Self {
        let decoration = decoration.into();
        self.rare.change(|rare| rare.decoration = decoration);
        self
    }

    /// Sets the language the text is written in, which picks the glyph forms of its font and the
    /// faces of its Han characters (ADR-0574).
    #[inline]
    #[must_use]
    pub fn with_language(mut self, language: impl Into<Option<TextLanguage>>) -> Self {
        let language = language.into();
        self.rare.change(|rare| rare.language = language);
        self
    }

    /// Raises the text above the baseline of its line or lowers it, as a superscript, a subscript or
    /// by hand (ADR-0580).
    ///
    /// ```
    /// use flui_painting::typography::{BaselineShift, TextSpan, TextStyle};
    ///
    /// let squared = TextStyle::new().with_baseline_shift(BaselineShift::Superscript);
    /// let area = TextSpan::new("12 m").with_child(TextSpan::styled("2", squared));
    /// # let _ = area;
    /// ```
    #[inline]
    #[must_use]
    pub fn with_baseline_shift(mut self, shift: impl Into<Option<BaselineShift>>) -> Self {
        let shift = shift.into();
        self.rare.change(|rare| rare.baseline_shift = shift);
        self
    }

    /// Merges this style with another, with the other taking precedence.
    #[inline]
    #[must_use]
    pub fn merge(&self, other: &TextStyle) -> Self {
        Self {
            fill: other.fill.as_ref().or(self.fill.as_ref()).cloned(),
            font_family: other
                .font_family
                .as_ref()
                .or(self.font_family.as_ref())
                .cloned(),
            font_size: other.font_size.or(self.font_size),
            letter_spacing: other.letter_spacing.or(self.letter_spacing),
            height: other.height.or(self.height),
            sizing: other.sizing.or(self.sizing),
            font_weight: other.font_weight.or(self.font_weight),
            font_style: other.font_style.or(self.font_style),
            rare: other.rare.or(&self.rare),
        }
    }
}

impl fmt::Debug for TextStyle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Self {
            fill,
            font_family,
            font_size,
            letter_spacing,
            height,
            sizing,
            font_weight,
            font_style,
            rare,
        } = self;
        let RareFields {
            background_color,
            word_spacing,
            language,
            baseline_shift,
            font_family_fallback,
            font_features,
            font_variations,
            shadows,
            decoration,
        } = rare.get();
        f.debug_struct("TextStyle")
            .field("fill", fill)
            .field("background_color", background_color)
            .field("font_size", &font_size.get())
            .field("sizing", sizing)
            .field("font_weight", font_weight)
            .field("font_style", font_style)
            .field("letter_spacing", &letter_spacing.get())
            .field("word_spacing", &word_spacing.get())
            .field("height", &height.get())
            .field("font_family", font_family)
            .field("font_family_fallback", font_family_fallback)
            .field("font_features", font_features)
            .field("font_variations", font_variations)
            .field("shadows", shadows)
            .field("decoration", decoration)
            .field("language", language)
            .field("baseline_shift", baseline_shift)
            .finish()
    }
}

/// What a style paints, as opposed to the geometry it shapes
/// (ADR-0309), read by [`SpanPaint::of`]: the twin of [`TextStyle::layout_affecting_eq`]. Both name
/// every field, so a field added to `TextStyle` does not compile until it
/// is classified there and, if it paints, painted here.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct SpanPaint<'a> {
    /// What the glyphs are painted with.
    pub(crate) fill: Option<&'a TextFill>,
    /// The colour filled behind the span's line boxes.
    pub(crate) background: Option<Color>,
    /// The shadows the span's glyphs cast; `None` inherits.
    pub(crate) shadows: Option<&'a [Shadow]>,
    /// The lines drawn along the span's text (ADR-0310); `None` inherits.
    pub(crate) decoration: Option<TextDecoration>,
}

impl<'a> SpanPaint<'a> {
    /// What `style` paints. Every field is named, as in [`TextStyle::layout_affecting_eq`].
    pub(crate) fn of(style: &'a TextStyle) -> Self {
        let TextStyle {
            fill,
            rare,
            // Shaped: `layout_affecting_eq` compares the rest.
            font_family: _,
            font_size: _,
            letter_spacing: _,
            height: _,
            sizing: _,
            font_weight: _,
            font_style: _,
        } = style;
        let RareFields {
            background_color,
            shadows,
            decoration,
            word_spacing: _,
            language: _,
            baseline_shift: _,
            font_family_fallback: _,
            font_features: _,
            font_variations: _,
        } = rare.get();
        Self {
            fill: fill.as_ref(),
            background: *background_color,
            shadows: shadows.as_deref(),
            decoration: *decoration,
        }
    }
}
