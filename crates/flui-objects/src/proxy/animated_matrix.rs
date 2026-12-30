//! [`RenderAnimatedMatrix`]: shows its child through the matrix an animation holds.

use std::convert::Infallible;
use std::rc::Rc;

use flui_animation::Animation;
use flui_foundation::geometry::{Matrix4, Offset};
use flui_foundation::inspect::{Fields, Inspect, Unit};
use flui_painting::Alignment;
use flui_rendering::RenderUpdateImpact;
use flui_rendering::layout::{
    Hooks, InMotion, Pose, Reading, Render, RenderConfig, Through, Tracked,
};
use flui_rendering::traits::PaintTransform;

use crate::layout::{about_pivot, transform_change};

/// Shows its child through the matrix an animation holds: a scene that a gesture pans and zooms.
///
/// The picture, the coordinates and the hits are those of a
/// [`RenderTransform`](crate::RenderTransform) of the same matrix: a translation at rest has no
/// layer, any other matrix and a translation in motion has one. What differs is who states it: the
/// node hears the animation itself, so a new matrix is a patch of the layer, with no build and no
/// layout. A matrix that is not finite leaves the last one shown.
///
/// The matrix is taken about the top left, or about the [alignment](Self::with_alignment) in the
/// size of the child.
#[derive(Debug, RenderConfig)]
pub struct RenderAnimatedMatrix {
    #[affects(by = change)]
    matrix: Tracked<InMotion<Matrix4>>,
    #[affects(by = pivot_change)]
    alignment: Option<Alignment>,
}

fn change(
    shown: Reading<'_, InMotion<Matrix4>, Infallible>,
    next: Reading<'_, InMotion<Matrix4>, Infallible>,
) -> RenderUpdateImpact {
    let pose = |reading: Reading<'_, InMotion<Matrix4>, Infallible>| {
        Pose::from(PaintTransform::new(
            reading.value.value,
            reading.value.motion,
        ))
    };
    transform_change(
        Some(&pose(shown)),
        Some(&pose(next)),
        shown.value.value != next.value.value,
    )
}

fn pivot_change<P: PartialEq>(shown: &P, next: &P) -> RenderUpdateImpact {
    if shown == next {
        RenderUpdateImpact::NONE
    } else {
        RenderUpdateImpact::PAINT | RenderUpdateImpact::SEMANTICS
    }
}

impl RenderAnimatedMatrix {
    /// Shows its child through the matrix of `animation`; where it lies until the node is mounted.
    #[must_use]
    pub fn new(animation: Rc<dyn Animation<Matrix4>>) -> Self {
        Self {
            matrix: Tracked::showing(animation, InMotion::at_rest(Matrix4::IDENTITY)),
            alignment: None,
        }
    }

    /// The same about the point `alignment` says in the size of the child.
    #[must_use]
    pub fn with_alignment(mut self, alignment: impl Into<Option<Alignment>>) -> Self {
        self.alignment = alignment.into();
        self
    }

    /// The last matrix read off the animation, without its pivot.
    #[must_use]
    pub const fn matrix(&self) -> &Matrix4 {
        &self.matrix.value().value
    }
}

impl Inspect for RenderAnimatedMatrix {
    fn kind(&self) -> &'static str {
        "RenderAnimatedMatrix"
    }

    fn inspect(&self, out: &mut Fields<'_>) {
        out.field("transform", self.matrix());
        if let Some(alignment) = &self.alignment {
            out.field("alignment", alignment).unit(Unit::Fraction);
        }
    }
}

impl Render for RenderAnimatedMatrix {
    type Children = Through;

    const HOOKS: Hooks<Self> = Hooks::<Self>::NONE
        .transform(|shown| {
            let InMotion { value, motion } = *shown.node.matrix.value();
            let pivot = shown
                .node
                .alignment
                .map_or(Offset::ZERO, |alignment| alignment.along_size(shown.size));
            Some(PaintTransform::new(about_pivot(value, pivot), motion).into())
        })
        // The child alone is hit, and it may be shown outside the box.
        .bounds_no_hits();
}
