//! The serialized form of a [`TextStyle`]: a record of every property.

use std::sync::Arc;

use flui_foundation::TextSizingIntent;

use super::{FontStyle, FontWeight, Rare, RareFields, TextStyle};
use crate::styling::{Color, Shadow};
use crate::typography::{
    BaselineShift, FontFamilyName, FontFeature, FontVariation, SharedSlice, TextDecoration,
    TextFill, TextLanguage,
};

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(rename = "TextStyle")]
pub(super) struct TextStyleFields {
    fill: Option<TextFill>,
    background_color: Option<Color>,
    font_size: Option<f64>,
    #[serde(default)]
    sizing: Option<TextSizingIntent>,
    font_weight: Option<FontWeight>,
    font_style: Option<FontStyle>,
    letter_spacing: Option<f64>,
    word_spacing: Option<f64>,
    height: Option<f64>,
    font_family: Option<FontFamilyName>,
    font_family_fallback: SharedSlice<FontFamilyName>,
    font_features: SharedSlice<FontFeature>,
    font_variations: SharedSlice<FontVariation>,
    shadows: Option<Arc<[Shadow]>>,
    #[serde(default)]
    decoration: Option<TextDecoration>,
    #[serde(default)]
    language: Option<TextLanguage>,
    #[serde(default)]
    baseline_shift: Option<BaselineShift>,
}

impl From<TextStyle> for TextStyleFields {
    fn from(style: TextStyle) -> Self {
        let TextStyle {
            fill,
            font_family,
            font_size,
            letter_spacing,
            height,
            sizing,
            font_weight,
            font_style,
            rare,
        } = style;
        let RareFields {
            background_color,
            word_spacing,
            font_family_fallback,
            font_features,
            font_variations,
            shadows,
            decoration,
            language,
            baseline_shift,
        } = rare.get().clone();
        Self {
            fill,
            background_color,
            font_size: font_size.get(),
            sizing,
            font_weight,
            font_style,
            letter_spacing: letter_spacing.get(),
            word_spacing: word_spacing.get(),
            height: height.get(),
            font_family,
            font_family_fallback,
            font_features,
            font_variations,
            shadows,
            decoration,
            language,
            baseline_shift,
        }
    }
}

impl From<TextStyleFields> for TextStyle {
    fn from(fields: TextStyleFields) -> Self {
        Self {
            fill: fields.fill,
            font_family: fields.font_family,
            font_size: fields.font_size.into(),
            letter_spacing: fields.letter_spacing.into(),
            height: fields.height.into(),
            sizing: fields.sizing,
            font_weight: fields.font_weight,
            font_style: fields.font_style,
            rare: Rare::from(RareFields {
                background_color: fields.background_color,
                word_spacing: fields.word_spacing.into(),
                font_family_fallback: fields.font_family_fallback,
                font_features: fields.font_features,
                font_variations: fields.font_variations,
                shadows: fields.shadows,
                decoration: fields.decoration,
                language: fields.language,
                baseline_shift: fields.baseline_shift,
            }),
        }
    }
}
