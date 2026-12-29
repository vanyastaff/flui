//! [`SizeTransition`] — grows or shrinks its child's extent along one axis
//! from an [`Animation<f64>`], clipping what falls outside.

use std::rc::Rc;

use flui_animation::Animation;
use flui_foundation::CreationSite;
use flui_foundation::geometry::Axis;
use flui_objects::RenderAnimatedSizeFactor;
use flui_painting::AlignmentDirectional;
use flui_rendering::protocol::BoxProtocol;
use flui_view::prelude::{BuildContext, StatelessView};
use flui_view::{
    BoxedView, Child, ConfiguredView, IntoView, RenderObjectContext, impl_render_view,
};

use crate::{ClipRect, Directionality};

/// Sizes its child's extent along [`axis`](Self::axis) to the child's own
/// extent times an [`Animation<f64>`] (the size factor), clipping the rest.
///
/// Backed by `RenderAnimatedSizeFactor` under a `ClipRect`; the render object
/// listens to `size_factor` itself, so a tick relays out this node without
/// rebuilding the element tree. `1.0` is the child's full extent, `0.0`
/// collapses the axis; an overshoot below zero collapses it too.
///
/// [`axis_alignment`](Self::axis_alignment) places the child along the axis
/// while it is clipped: `-1.0` keeps its start edge, `0.0` (the default) its
/// centre, `1.0` its end edge. On the cross axis the box fills its
/// constraints, as an align does, with the child at the start edge
/// (mirrored under the ambient right-to-left [`Directionality`]);
/// [`fixed_cross_axis_size_factor`](Self::fixed_cross_axis_size_factor)
/// sizes the cross axis to the child's extent times that factor instead.
///
/// ```no_run
/// # use std::{rc::Rc, time::Duration};
/// # use flui_animation::{Animatable, AnimationController, Tween};
/// # use flui_widgets::{SizeTransition, Text};
/// # fn details() -> Text { Text::new("details") }
/// let controller = AnimationController::builder(Duration::from_millis(200)).build();
/// let reveal = SizeTransition::new(Rc::new(controller.clone())).child(details());
/// controller.forward(); // the details unroll downward each frame
/// ```
#[derive(Clone, StatelessView)]
pub struct SizeTransition {
    size_factor: Rc<dyn Animation<f64>>,
    axis: Axis,
    axis_alignment: f64,
    fixed_cross_axis_size_factor: Option<f64>,
    child: Child,
    #[view(site)]
    site: CreationSite,
}

impl SizeTransition {
    /// A vertical size transition driven by `size_factor`, with no child yet.
    #[track_caller]
    pub fn new(size_factor: Rc<dyn Animation<f64>>) -> Self {
        Self {
            size_factor,
            axis: Axis::Vertical,
            axis_alignment: 0.0,
            fixed_cross_axis_size_factor: None,
            child: Child::empty(),
            site: CreationSite::here(),
        }
    }

    /// Sets the child the transition animates.
    #[must_use]
    pub fn child(mut self, child: impl IntoView) -> Self {
        self.child = Child::some(child.into_view());
        self
    }

    /// Sets the axis the factor sizes (default [`Axis::Vertical`]).
    #[must_use]
    pub fn axis(mut self, axis: Axis) -> Self {
        self.axis = axis;
        self
    }

    /// Sets where the child sits along the axis while clipped, `-1.0`
    /// (start) to `1.0` (end); default `0.0`.
    #[must_use]
    pub fn axis_alignment(mut self, axis_alignment: f64) -> Self {
        self.axis_alignment = axis_alignment;
        self
    }

    /// Sizes the cross axis to the child's extent times `factor` instead of
    /// filling the constraints.
    #[must_use]
    pub fn fixed_cross_axis_size_factor(mut self, factor: f64) -> Self {
        self.fixed_cross_axis_size_factor = Some(factor);
        self
    }
}

impl std::fmt::Debug for SizeTransition {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SizeTransition")
            .field("size_factor", &self.size_factor.value())
            .field("axis", &self.axis)
            .field("axis_alignment", &self.axis_alignment)
            .field(
                "fixed_cross_axis_size_factor",
                &self.fixed_cross_axis_size_factor,
            )
            .finish_non_exhaustive()
    }
}

impl StatelessView for SizeTransition {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        ClipRect::new().child(SizeFactorView(self.clone()))
    }
}

/// The unrolled child of a [`SizeTransition`], which its clip stands around.
#[derive(Clone, Debug)]
struct SizeFactorView(SizeTransition);

impl ConfiguredView for SizeFactorView {
    type Protocol = BoxProtocol;
    type Render = RenderAnimatedSizeFactor;

    fn configure(
        &self,
        ctx: &RenderObjectContext<'_>,
        _shown: Option<&RenderAnimatedSizeFactor>,
    ) -> RenderAnimatedSizeFactor {
        let view = &self.0;
        let alignment = match view.axis {
            Axis::Vertical => AlignmentDirectional::new(-1.0, view.axis_alignment),
            Axis::Horizontal => AlignmentDirectional::new(view.axis_alignment, -1.0),
        };
        let factor = Rc::clone(&view.size_factor);
        let alignment = Directionality::resolve_alignment(ctx, alignment.into());
        let unrolled = RenderAnimatedSizeFactor::new(view.axis, factor, alignment);
        match view.fixed_cross_axis_size_factor {
            Some(factor) => unrolled.with_cross_factor(factor),
            None => unrolled,
        }
    }

    fn has_children(&self) -> bool {
        self.0.child.is_some()
    }

    fn visit_child_views(&self, visitor: &mut dyn FnMut(&BoxedView)) {
        if let Some(child) = self.0.child.as_ref() {
            visitor(child);
        }
    }
}

impl_render_view!(SizeFactorView);
