//! Decorations, and their gradients and images, that follow the text direction (ADR-0579).
//!
//! A gradient and an image take the type of their anchors as a parameter. One of [`AlignmentDirectional`] or of
//! [`AlignmentGeometry`], which holds an anchor of either kind, reaches a painter only through its
//! `resolve`, which gives every anchor a side.

use flui_foundation::TextDirection;
use flui_foundation::geometry::CoordinateSpace;

use super::{
    BorderGeometry, BorderRadiusGeometry, BoxDecoration, DecorationImage, Gradient, LinearGradient,
    Logical, RadialGradient, SweepGradient,
};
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

impl<T: CoordinateSpace> BoxDecoration<T, Logical> {
    /// Creates an empty decoration whose sides may follow the text direction.
    ///
    /// The parts that have a side are set by [`border`](Self::border),
    /// [`border_gradient`](Self::border_gradient), [`border_radius`](Self::border_radius), [`gradient`](Self::gradient) and
    /// [`image`](Self::image). The rest is set as on a physical decoration, such as by
    /// [`set_color`](Self::set_color).
    ///
    /// A widget that takes a [`DecorationGeometry`] resolves it by the direction around it.
    /// A painter takes a physical decoration alone, which [`resolve`](Self::resolve) makes:
    ///
    /// ```
    /// use flui_foundation::TextDirection;
    /// use flui_painting::styling::{
    ///     Border, BorderDirectional, BorderSide, BorderStyle, BoxDecoration, Color,
    /// };
    ///
    /// let rule = BorderSide::new(Color::BLUE, 4.0, BorderStyle::Solid);
    /// let quote = BoxDecoration::<f64, _>::directional()
    ///     .border(BorderDirectional::new(Some(rule), None, None, None));
    /// let drawn = quote.resolve(TextDirection::Rtl);
    /// assert_eq!(drawn.border, Some(Border::new(None, Some(rule), None, None)));
    /// ```
    #[inline]
    #[must_use]
    pub const fn directional() -> Self {
        Self::EMPTY
    }

    /// Sets the border, a [`Border`](super::Border) or a
    /// [`BorderDirectional`](super::BorderDirectional).
    #[inline]
    #[must_use]
    pub fn border(mut self, border: impl Into<BorderGeometry<T>>) -> Self {
        self.border = Some(border.into());
        self
    }

    /// Sets the gradient the border is drawn in, with anchors of any kind.
    #[inline]
    #[must_use]
    pub fn border_gradient(mut self, gradient: impl Into<Gradient<AlignmentGeometry>>) -> Self {
        self.border_gradient = Some(Box::new(gradient.into()));
        self
    }

    /// Sets the radii of the corners, a [`BorderRadius`](super::BorderRadius) or a
    /// [`BorderRadiusDirectional`](super::BorderRadiusDirectional).
    #[inline]
    #[must_use]
    pub fn border_radius(mut self, radius: impl Into<BorderRadiusGeometry>) -> Self {
        self.border_radius = Some(radius.into());
        self
    }

    /// Sets the gradient that fills the box, with anchors of any kind.
    #[inline]
    #[must_use]
    pub fn gradient(mut self, gradient: impl Into<Gradient<AlignmentGeometry>>) -> Self {
        self.gradient = Some(Box::new(gradient.into()));
        self
    }

    /// Sets the image over the fill, with an alignment of any kind.
    #[inline]
    #[must_use]
    pub fn image(mut self, image: impl Into<DecorationImage<AlignmentGeometry>>) -> Self {
        self.image = Some(Box::new(image.into()));
        self
    }

    /// The decoration in text that runs in `direction`, with every side at the left or the right.
    #[must_use]
    pub fn resolve(&self, direction: TextDirection) -> BoxDecoration<T> {
        let Self {
            color,
            image,
            border,
            border_gradient,
            border_radius,
            box_shadow,
            gradient,
            // Written by a blend, and there is none of logical decorations.
            lerp_retained: _,
            shape,
        } = self;
        BoxDecoration {
            color: *color,
            image: image
                .as_deref()
                .map(|image| Box::new(image.clone().resolve(direction))),
            border: border.map(|border| border.resolve(direction)),
            border_gradient: border_gradient
                .as_deref()
                .map(|gradient| Box::new(gradient.clone().resolve(direction))),
            border_radius: border_radius.map(|radius| radius.resolve(direction)),
            box_shadow: box_shadow.clone(),
            gradient: gradient
                .as_deref()
                .map(|gradient| Box::new(gradient.clone().resolve(direction))),
            lerp_retained: None,
            shape: *shape,
        }
    }
}

/// A decoration in either frame, as a widget takes it.
///
/// Made by `into` from a [`BoxDecoration`] of physical sides or from one of
/// [`BoxDecoration::directional`].
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[expect(
    clippy::exhaustive_enums,
    reason = "a decoration's sides are physical or follow the text direction"
)]
pub enum DecorationGeometry {
    /// A decoration that is drawn alike in text of either direction.
    Physical(BoxDecoration),
    /// A decoration that follows the text direction.
    Logical(BoxDecoration<f64, Logical>),
}

impl DecorationGeometry {
    /// The decoration in the text direction `direction` answers, which is asked only of one that
    /// follows it.
    #[inline]
    #[must_use]
    pub fn resolve_with(&self, direction: impl FnOnce() -> TextDirection) -> BoxDecoration {
        match self {
            Self::Physical(decoration) => decoration.clone(),
            Self::Logical(decoration) => decoration.resolve(direction()),
        }
    }
}

impl From<BoxDecoration> for DecorationGeometry {
    #[inline]
    fn from(decoration: BoxDecoration) -> Self {
        Self::Physical(decoration)
    }
}

impl From<BoxDecoration<f64, Logical>> for DecorationGeometry {
    #[inline]
    fn from(decoration: BoxDecoration<f64, Logical>) -> Self {
        Self::Logical(decoration)
    }
}

impl Default for DecorationGeometry {
    /// A decoration of nothing.
    #[inline]
    fn default() -> Self {
        Self::Physical(BoxDecoration::new())
    }
}
