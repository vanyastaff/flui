//! [`AlignTransition`] — moves its child's alignment from an
//! [`Animation<Alignment>`].

use flui_foundation::CreationSite;
use std::rc::Rc;

use flui_animation::Animation;
use flui_objects::RenderAnimatedAlign;
use flui_painting::Alignment;
use flui_rendering::protocol::BoxProtocol;
use flui_view::{Child, ConfiguredView, IntoView, RenderObjectContext, impl_render_view};

/// Aligns its child within itself at an [`Alignment`] read off an
/// [`Animation`], sizing itself as an `Align` does.
///
/// Backed by `RenderAnimatedAlign`, which listens to `alignment` itself: a
/// tick relays out this node without rebuilding the element tree. A
/// non-finite alignment is ignored and the last finite one stays.
///
/// ```no_run
/// # use std::{rc::Rc, time::Duration};
/// # use flui_animation::{Animatable, AnimationController, Tween};
/// # use flui_painting::Alignment;
/// # use flui_widgets::{AlignTransition, Text};
/// let controller = AnimationController::builder(Duration::from_millis(300)).build();
/// let tween = Tween::new(Alignment::TOP_LEFT, Alignment::BOTTOM_RIGHT);
/// let alignment = Rc::new(tween.animate(Rc::new(controller.clone())));
/// let moving = AlignTransition::new(alignment, Text::new("hi"));
/// controller.forward(); // the child crosses the box diagonally
/// ```
#[derive(Clone)]
pub struct AlignTransition {
    alignment: Rc<dyn Animation<Alignment>>,
    width_factor: Option<f64>,
    height_factor: Option<f64>,
    child: Child,
    site: CreationSite,
}

impl AlignTransition {
    /// An alignment transition driven by `alignment`, placing `child`.
    #[track_caller]
    pub fn new(alignment: Rc<dyn Animation<Alignment>>, child: impl IntoView) -> Self {
        Self {
            alignment,
            width_factor: None,
            height_factor: None,
            child: Child::some(child.into_view()),
            site: CreationSite::here(),
        }
    }

    /// Sizes the box to the child's width times `factor` instead of filling
    /// the width constraint.
    #[must_use]
    pub fn width_factor(mut self, factor: f64) -> Self {
        self.width_factor = Some(factor);
        self
    }

    /// Sizes the box to the child's height times `factor` instead of filling
    /// the height constraint.
    #[must_use]
    pub fn height_factor(mut self, factor: f64) -> Self {
        self.height_factor = Some(factor);
        self
    }
}

impl std::fmt::Debug for AlignTransition {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AlignTransition")
            .field("alignment", &self.alignment.value())
            .field("width_factor", &self.width_factor)
            .field("height_factor", &self.height_factor)
            .finish_non_exhaustive()
    }
}

impl ConfiguredView for AlignTransition {
    type Protocol = BoxProtocol;
    type Render = RenderAnimatedAlign;

    fn configure(
        &self,
        _ctx: &RenderObjectContext<'_>,
        _shown: Option<&RenderAnimatedAlign>,
    ) -> RenderAnimatedAlign {
        let mut aligned = RenderAnimatedAlign::new(Rc::clone(&self.alignment));
        if let Some(factor) = self.width_factor {
            aligned = aligned.with_width_factor(factor);
        }
        if let Some(factor) = self.height_factor {
            aligned = aligned.with_height_factor(factor);
        }
        aligned
    }

    flui_view::single_child_view_children!();
}

impl_render_view!(AlignTransition, site = site);
