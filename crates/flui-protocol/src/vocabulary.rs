//! One list per vocabulary.
//!
//! The `vocabulary!` macro expands a single list of `Variant => "name"` entries into
//! the enum, its `ALL` slice and its `name()` match. A variant cannot be
//! declared without also being listed and named, which is what ADR-0089 §3
//! asks of an enumerable vocabulary: every consumer that walks `ALL` sees every
//! variant, with no hand-maintained second list to fall behind.

/// Declares a `#[non_exhaustive]` vocabulary enum with `ALL` and `name()`.
///
/// Each entry is `Variant => "name"`, or `Variant = discriminant => "name"`
/// for an enum with an explicit `repr`. Attributes on an entry (docs,
/// `#[default]`) are kept on the variant.
macro_rules! vocabulary {
    (
        $(#[$meta:meta])*
        $vis:vis enum $name:ident {
            $(
                $(#[$variant_meta:meta])*
                $variant:ident $(= $value:expr)? => $wire:literal
            ),+ $(,)?
        }
    ) => {
        $(#[$meta])*
        #[non_exhaustive]
        $vis enum $name {
            $(
                $(#[$variant_meta])*
                $variant $(= $value)?,
            )+
        }

        impl $name {
            /// Every variant, once, in declaration order.
            ///
            /// Generated from the same list as the enum, so it cannot miss a
            /// variant or list one twice.
            pub const ALL: &'static [Self] = &[$(Self::$variant),+];

            /// The variant's name in this vocabulary.
            #[must_use]
            pub const fn name(self) -> &'static str {
                match self {
                    $(Self::$variant => $wire,)+
                }
            }
        }
    };
}

/// The number a hold is given as it starts, by which a later call stops it. A type for each kind,
/// so that a schema says of a number which kind of hold it names, as it says of a string which
/// kind of handle it is (ADR-0421 §5).
macro_rules! hold_number {
    ($(#[$meta:meta])* pub struct $name:ident;) => {
        $(#[$meta])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
        #[cfg_attr(
            feature = "serde",
            derive(serde::Serialize, serde::Deserialize),
            serde(transparent)
        )]
        #[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
        pub struct $name(std::num::NonZeroU32);

        impl $name {
            /// The hold numbered `number`.
            #[must_use]
            pub const fn new(number: std::num::NonZeroU32) -> Self {
                Self(number)
            }

            /// The number.
            #[must_use]
            pub const fn get(self) -> u32 {
                self.0.get()
            }
        }

        impl std::fmt::Display for $name {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                std::fmt::Display::fmt(&self.0, f)
            }
        }
    };
}
