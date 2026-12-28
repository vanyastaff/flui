//! The numbers a filter holds, each a type that no NaN and no infinity gets into (ADR-0447 §8).

/// An effect parameter was NaN or infinite.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("an effect parameter is NaN or infinite")]
#[expect(clippy::exhaustive_structs, reason = "the error states one fact")]
pub struct NonFiniteParameter;

/// A filter's sigma or radius: finite and not negative. Zero filters nothing.
///
/// ```
/// use flui_painting::paint::{FilterLength, ImageFilter, NonFiniteParameter};
///
/// const FROSTED: FilterLength = FilterLength::new(12.0);
/// let blur = ImageFilter::blur(FROSTED);
///
/// // A sample of a curve is computed, and an overshoot below the start is the start.
/// assert_eq!(FilterLength::try_new(-0.5), Ok(FilterLength::ZERO));
/// assert_eq!(FilterLength::try_new(f64::NAN), Err(NonFiniteParameter));
/// # assert!(!blur.modifies_transparent_black());
/// ```
#[derive(Debug, Clone, Copy, Default, PartialEq, PartialOrd)]
#[cfg_attr(feature = "serde", derive(serde::Serialize), serde(transparent))]
pub struct FilterLength(f64);

impl FilterLength {
    /// The length that filters nothing.
    pub const ZERO: Self = Self(0.0);

    /// `length`, with a negative one and `-0.0` as zero. For literals; use [`Self::try_new`] for
    /// computed values.
    ///
    /// # Panics
    ///
    /// If `length` is NaN or infinite. In a const context the panic is a compile error.
    #[must_use]
    #[track_caller]
    #[expect(
        clippy::panic,
        reason = "documented precondition: `try_new` takes a computed value"
    )]
    pub const fn new(length: f64) -> Self {
        match Self::try_new(length) {
            Ok(length) => length,
            Err(_) => panic!(
                "FilterLength::new takes a finite literal: build a computed length with \
                 FilterLength::try_new"
            ),
        }
    }

    /// `length`, with a negative one and `-0.0` as zero.
    ///
    /// # Errors
    ///
    /// [`NonFiniteParameter`] for a length that is NaN or infinite.
    pub const fn try_new(length: f64) -> Result<Self, NonFiniteParameter> {
        if !length.is_finite() {
            return Err(NonFiniteParameter);
        }
        Ok(Self(if length > 0.0 { length } else { 0.0 }))
    }

    /// The length.
    #[must_use]
    pub const fn get(self) -> f64 {
        self.0
    }
}

/// A colour adjustment's amount on an open range: finite.
#[derive(Debug, Clone, Copy, Default, PartialEq, PartialOrd)]
#[cfg_attr(feature = "serde", derive(serde::Serialize), serde(transparent))]
pub struct FilterAmount(f32);

impl FilterAmount {
    /// `amount`. For literals; use [`Self::try_new`] for computed values.
    ///
    /// # Panics
    ///
    /// If `amount` is NaN or infinite. In a const context the panic is a compile error.
    #[must_use]
    #[track_caller]
    #[expect(
        clippy::panic,
        reason = "documented precondition: `try_new` takes a computed value"
    )]
    pub const fn new(amount: f32) -> Self {
        match Self::try_new(amount) {
            Ok(amount) => amount,
            Err(_) => panic!(
                "FilterAmount::new takes a finite literal: build a computed amount with \
                 FilterAmount::try_new"
            ),
        }
    }

    /// `amount`.
    ///
    /// # Errors
    ///
    /// [`NonFiniteParameter`] for an amount that is NaN or infinite.
    pub const fn try_new(amount: f32) -> Result<Self, NonFiniteParameter> {
        if !amount.is_finite() {
            return Err(NonFiniteParameter);
        }
        Ok(Self(amount))
    }

    /// The amount.
    #[must_use]
    pub const fn get(self) -> f32 {
        self.0
    }
}

/// A colour adjustment's amount on `0.0..=1.0`: finite, and a value past an end is that end.
#[derive(Debug, Clone, Copy, Default, PartialEq, PartialOrd)]
#[cfg_attr(feature = "serde", derive(serde::Serialize), serde(transparent))]
pub struct UnitAmount(f32);

impl UnitAmount {
    /// None of the adjustment, or nothing left of an opacity.
    pub const ZERO: Self = Self(0.0);

    /// All of it.
    pub const ONE: Self = Self(1.0);

    /// `amount`, held to `0.0..=1.0`. For literals; use [`Self::try_new`] for computed values.
    ///
    /// # Panics
    ///
    /// If `amount` is NaN or infinite. In a const context the panic is a compile error.
    #[must_use]
    #[track_caller]
    #[expect(
        clippy::panic,
        reason = "documented precondition: `try_new` takes a computed value"
    )]
    pub const fn new(amount: f32) -> Self {
        match Self::try_new(amount) {
            Ok(amount) => amount,
            Err(_) => panic!(
                "UnitAmount::new takes a finite literal: build a computed amount with \
                 UnitAmount::try_new"
            ),
        }
    }

    /// `amount`, held to `0.0..=1.0`, with `-0.0` as zero.
    ///
    /// # Errors
    ///
    /// [`NonFiniteParameter`] for an amount that is NaN or infinite.
    pub const fn try_new(amount: f32) -> Result<Self, NonFiniteParameter> {
        if !amount.is_finite() {
            return Err(NonFiniteParameter);
        }
        Ok(if amount >= 1.0 {
            Self::ONE
        } else if amount > 0.0 {
            Self(amount)
        } else {
            Self::ZERO
        })
    }

    /// The amount.
    #[must_use]
    pub const fn get(self) -> f32 {
        self.0
    }
}

/// Reads each parameter as its number, and refuses one that is not finite as `try_new` does.
#[cfg(feature = "serde")]
macro_rules! read_through_try_new {
    ($($parameter:ident: $number:ty),+) => {$(
        impl<'de> serde::Deserialize<'de> for $parameter {
            fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                let number = <$number as serde::Deserialize>::deserialize(deserializer)?;
                Self::try_new(number).map_err(serde::de::Error::custom)
            }
        }
    )+};
}

#[cfg(feature = "serde")]
read_through_try_new!(FilterLength: f64, FilterAmount: f32, UnitAmount: f32);
