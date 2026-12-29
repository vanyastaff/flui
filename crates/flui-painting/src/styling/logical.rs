//! Gradients and decoration images whose anchors follow the text direction (ADR-0579 §2).
//!
//! Each takes the type of its anchors as a parameter. One of [`AlignmentDirectional`] or of
//! [`AlignmentGeometry`], which holds an anchor of either kind, reaches a painter only through its
//! `resolve`, which gives every anchor a side.

use flui_foundation::TextDirection;

use super::{DecorationImage, Gradient, LinearGradient, RadialGradient, SweepGradient};
use crate::{Alignment, AlignmentDirectional, AlignmentGeometry};

impl<A: Copy> LinearGradient<A> {
    /// This gradient with each anchor given by `place`.
    fn anchored<B: Copy>(self, place: impl Fn(A) -> B) -> LinearGradient<B> {
        let Self {
            begin,
            end,
            ramp,
            tile_mode,
        } = self;
        LinearGradient {
            begin: place(begin),
            end: place(end),
            ramp,
            tile_mode,
        }
    }
}

impl<A: Copy> RadialGradient<A> {
    /// This gradient with each anchor given by `place`.
    fn anchored<B: Copy>(self, place: impl Fn(A) -> B) -> RadialGradient<B> {
        let Self {
            center,
            radius,
            ramp,
            tile_mode,
            focal,
            focal_radius,
        } = self;
        RadialGradient {
            center: place(center),
            radius,
            ramp,
            tile_mode,
            focal: focal.map(place),
            focal_radius,
        }
    }
}

impl<A: Copy> SweepGradient<A> {
    /// This gradient with its anchor given by `place`.
    fn anchored<B: Copy>(self, place: impl Fn(A) -> B) -> SweepGradient<B> {
        let Self {
            center,
            ramp,
            tile_mode,
            start_angle,
            end_angle,
        } = self;
        SweepGradient {
            center: place(center),
            ramp,
            tile_mode,
            start_angle,
            end_angle,
        }
    }
}

impl<A: Copy> Gradient<A> {
    /// This gradient with each anchor given by `place`.
    fn anchored<B: Copy>(self, place: impl Fn(A) -> B) -> Gradient<B> {
        match self {
            Self::Linear(gradient) => Gradient::Linear(gradient.anchored(place)),
            Self::Radial(gradient) => Gradient::Radial(gradient.anchored(place)),
            Self::Sweep(gradient) => Gradient::Sweep(gradient.anchored(place)),
        }
    }
}

impl<A: Copy> DecorationImage<A> {
    /// This image with its alignment given by `place`.
    fn anchored<B: Copy>(self, place: impl Fn(A) -> B) -> DecorationImage<B> {
        let alignment = place(self.alignment);
        self.with_alignment(alignment)
    }
}

/// `resolve`, and the ways into anchors of either kind.
macro_rules! follows_the_text {
    ($($anchored:ident),*) => {$(
        impl<A: Copy + Into<AlignmentGeometry>> $anchored<A> {
            /// This one in text that runs in `direction`, with every anchor at a side: an
            /// anchor that follows the text is turned over in right-to-left text, and a
            /// physical one stays.
            #[must_use]
            pub fn resolve(self, direction: TextDirection) -> $anchored {
                self.anchored(|anchor| anchor.into().resolve(direction))
            }
        }

        impl From<$anchored<Alignment>> for $anchored<AlignmentGeometry> {
            fn from(physical: $anchored<Alignment>) -> Self {
                physical.anchored(AlignmentGeometry::Absolute)
            }
        }

        impl From<$anchored<AlignmentDirectional>> for $anchored<AlignmentGeometry> {
            fn from(directional: $anchored<AlignmentDirectional>) -> Self {
                directional.anchored(AlignmentGeometry::Directional)
            }
        }
    )*};
}

follows_the_text!(
    Gradient,
    LinearGradient,
    RadialGradient,
    SweepGradient,
    DecorationImage
);

/// A gradient of one kind, as a [`Gradient`] whose anchors follow the text or may be of either.
macro_rules! into_a_gradient {
    ($($kind:ident($gradient:ident)),*) => {$(
        impl From<$gradient<AlignmentDirectional>> for Gradient<AlignmentDirectional> {
            fn from(gradient: $gradient<AlignmentDirectional>) -> Self {
                Self::$kind(gradient)
            }
        }

        impl<A: Copy + Into<AlignmentGeometry>> From<$gradient<A>> for Gradient<AlignmentGeometry> {
            fn from(gradient: $gradient<A>) -> Self {
                Self::$kind(gradient.anchored(Into::into))
            }
        }
    )*};
}

into_a_gradient!(
    Linear(LinearGradient),
    Radial(RadialGradient),
    Sweep(SweepGradient)
);
