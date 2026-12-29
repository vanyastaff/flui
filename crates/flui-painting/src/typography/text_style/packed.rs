//! How a [`TextStyle`](super::TextStyle) keeps what it sets in 80 bytes: a number that is set or
//! inherited in eight, and the fields few styles set behind one pointer.

use std::sync::Arc;

use crate::styling::{Color, Shadow};
use crate::typography::{
    BaselineShift, FontFamilyName, FontFeature, FontVariation, SharedSlice, TextDecoration,
    TextLanguage,
};

/// A number a style sets or inherits, as the bits of the number.
#[derive(Clone, Copy)]
pub(super) struct StyleNumber(u64);

impl StyleNumber {
    /// The bits of an inherited number: a NaN no arithmetic makes, whose payload spells `inherit`.
    const INHERITED: u64 = 0xFFFE_696E_6865_7269;

    pub(super) const fn inherited() -> Self {
        Self(Self::INHERITED)
    }

    pub(super) fn get(self) -> Option<f64> {
        (self.0 != Self::INHERITED).then(|| f64::from_bits(self.0))
    }

    /// This number where it is set, `parent` where it is inherited.
    pub(super) fn or(self, parent: Self) -> Self {
        if self.get().is_some() { self } else { parent }
    }
}

impl From<Option<f64>> for StyleNumber {
    fn from(number: Option<f64>) -> Self {
        match number {
            // A set NaN stays set, for the shaper to refuse.
            Some(set) if set.to_bits() == Self::INHERITED => Self(f64::NAN.to_bits()),
            Some(set) => Self(set.to_bits()),
            None => Self::inherited(),
        }
    }
}

impl Default for StyleNumber {
    fn default() -> Self {
        Self::inherited()
    }
}

impl PartialEq for StyleNumber {
    fn eq(&self, other: &Self) -> bool {
        self.get() == other.get()
    }
}

/// The fields of a style that few styles set.
#[derive(Clone, PartialEq)]
pub(super) struct RareFields {
    pub(super) background_color: Option<Color>,
    pub(super) word_spacing: StyleNumber,
    pub(super) font_family_fallback: SharedSlice<FontFamilyName>,
    pub(super) font_features: SharedSlice<FontFeature>,
    pub(super) font_variations: SharedSlice<FontVariation>,
    pub(super) shadows: Option<Arc<[Shadow]>>,
    pub(super) decoration: Option<TextDecoration>,
    pub(super) language: Option<TextLanguage>,
    pub(super) baseline_shift: Option<BaselineShift>,
}

impl RareFields {
    const NONE_SET: Self = Self {
        background_color: None,
        word_spacing: StyleNumber::inherited(),
        font_family_fallback: SharedSlice::new(),
        font_features: SharedSlice::new(),
        font_variations: SharedSlice::new(),
        shadows: None,
        decoration: None,
        language: None,
        baseline_shift: None,
    };
}

/// The rare fields of a style, shared by its copies; a style that sets none allocates nothing.
#[derive(Clone, Default)]
pub(super) struct Rare(Option<Arc<RareFields>>);

impl Rare {
    pub(super) fn get(&self) -> &RareFields {
        static NONE_SET: RareFields = RareFields::NONE_SET;
        self.0.as_deref().unwrap_or(&NONE_SET)
    }

    /// Changes the fields in this style alone. A `change` that leaves them as they were keeps them
    /// shared, or unset, and allocates nothing; one that clears the last lets go of the block.
    pub(super) fn change(&mut self, change: impl FnOnce(&mut RareFields)) {
        if let Some(fields) = self.0.as_mut().and_then(Arc::get_mut) {
            change(fields);
            if *fields == RareFields::NONE_SET {
                self.0 = None;
            }
            return;
        }
        let mut fields = self.get().clone();
        change(&mut fields);
        *self = self.sharing(fields);
    }

    /// `fields`, in this block where it holds equal ones (zeros of either sign are).
    fn sharing(&self, fields: RareFields) -> Self {
        if fields == *self.get() {
            return self.clone();
        }
        Self::from(fields)
    }

    /// What the fields hold, in bytes; nothing where none is set.
    pub(super) fn heap_bytes(&self) -> usize {
        let Some(fields) = self.0.as_deref() else {
            return 0;
        };
        let families = fields.font_family_fallback.iter();
        size_of::<RareFields>()
            + families
                .map(|family| size_of::<FontFamilyName>() + family.len())
                .sum::<usize>()
            + size_of_val(fields.font_features.as_slice())
            + size_of_val(fields.font_variations.as_slice())
            + fields.shadows.as_deref().map_or(0, size_of_val)
    }

    /// Whether neither sets any field, which most styles do not. One block in both says nothing of
    /// their equality: it may hold a NaN, which equals nothing.
    pub(super) fn are_unset(&self, other: &Self) -> bool {
        self.0.is_none() && other.0.is_none()
    }

    /// These fields where they are set, `parent`'s where they are not. Allocates only where the
    /// result is neither of the two.
    pub(super) fn or(&self, parent: &Self) -> Self {
        let (Some(own), Some(inherited)) = (&self.0, &parent.0) else {
            return Self(self.0.clone().or_else(|| parent.0.clone()));
        };
        if Arc::ptr_eq(own, inherited) {
            return self.clone();
        }
        let merged = RareFields {
            background_color: own.background_color.or(inherited.background_color),
            word_spacing: own.word_spacing.or(inherited.word_spacing),
            font_family_fallback: own.font_family_fallback.or(&inherited.font_family_fallback),
            font_features: own.font_features.or(&inherited.font_features),
            font_variations: own.font_variations.or(&inherited.font_variations),
            shadows: own.shadows.as_ref().or(inherited.shadows.as_ref()).cloned(),
            decoration: own.decoration.or(inherited.decoration),
            language: own.language.or(inherited.language),
            baseline_shift: own.baseline_shift.or(inherited.baseline_shift),
        };
        if merged == **own {
            return self.clone();
        }
        parent.sharing(merged)
    }
}

impl PartialEq for Rare {
    fn eq(&self, other: &Self) -> bool {
        self.are_unset(other) || self.get() == other.get()
    }
}

impl From<RareFields> for Rare {
    fn from(fields: RareFields) -> Self {
        Self((fields != RareFields::NONE_SET).then(|| Arc::new(fields)))
    }
}
