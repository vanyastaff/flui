//! [`SlideTransition`] — animates its child's position as a fraction of its
//! own size from an [`Animation<TranslationFraction>`].

use std::rc::Rc;

use flui_animation::Animation;
use flui_foundation::{CreationSite, TextDirection};
use flui_layer::MotionTrack;
use flui_objects::{RenderAnimatedTransform, Sliding, TranslationFraction};
use flui_rendering::protocol::BoxProtocol;
use flui_view::{Child, ConfiguredView, IntoView, RenderObjectContext, impl_render_view};

/// Animates its child's position by a fraction of the child's own size, as a
/// [`TranslationFraction`] read off an [`Animation`].
///
/// Backed by `RenderAnimatedTransform`, which listens to `position` itself: while a run holds it, a
/// tick patches the node's transform layer without rebuilding the element
/// tree or repainting the child.
///
/// The animated value is a dedicated [`TranslationFraction`], not an `Offset`:
/// an `Offset` is in pixels, so carrying a size-relative fraction in one would
/// be a unit mismatch (see `flui_objects::TranslationFraction`'s module doc).
///
/// `position.value() == TranslationFraction { dx: 0.0, dy: 0.0 }` paints the
/// child at its normal location; `{ dx: 1.0, dy: 0.0 }` shifts it fully off
/// to the right, one child-width away.
///
/// # `text_direction`
///
/// `SlideTransition` does **not** read the ambient `Directionality`;
/// `text_direction` is a plain, caller-supplied setting. Unset, `dx` is in
/// canvas coordinates (positive moves the child right), and
/// `TextDirection::Rtl` flips `dx`'s sign so positive values move the child
/// toward the reading-direction start instead.
///
/// ```no_run
/// # use std::{rc::Rc, time::Duration};
/// # use flui_animation::{Animatable, AnimationController, Tween};
/// # use flui_objects::TranslationFraction;
/// # use flui_widgets::{SlideTransition, Text};
/// let controller = AnimationController::builder(Duration::from_millis(300)).build();
/// let tween = Tween::new(TranslationFraction::new(-1.0, 0.0), TranslationFraction::ZERO);
/// let position = Rc::new(tween.animate(Rc::new(controller.clone())));
/// let slide = SlideTransition::new(position).child(Text::new("hi"));
/// controller.forward(); // each frame moves the child's transform layer
/// ```
#[derive(Clone)]
pub struct SlideTransition {
    position: Rc<dyn Animation<TranslationFraction>>,
    transform_hit_tests: bool,
    text_direction: Option<TextDirection>,
    /// The whole motion the raster side draws in place of `position` (ADR-0439 §2), in
    /// fractions of the child's size; set by a widget that lowers its run to a track.
    track: Option<(MotionTrack, MotionTrack)>,
    child: Child,
    site: CreationSite,
}

impl SlideTransition {
    /// A slide driven by `position`, with no child yet.
    #[track_caller]
    pub fn new(position: Rc<dyn Animation<TranslationFraction>>) -> Self {
        Self {
            position,
            transform_hit_tests: true,
            text_direction: None,
            track: None,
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

    /// Hands over an optional child as it is, for a widget that wraps this
    /// transition and keeps its own child slot.
    pub(crate) fn child_slot(mut self, child: Child) -> Self {
        self.child = child;
        self
    }

    /// States the whole motion as a track the raster side draws, for a
    /// widget that holds `position` at its run's target (`RenderAnimatedTransform::with_track`).
    pub(crate) fn track(mut self, track: Option<(MotionTrack, MotionTrack)>) -> Self {
        self.track = track;
        self
    }

    /// Sets whether hit-testing follows the painted translation (default
    /// `true`).
    #[must_use]
    pub fn transform_hit_tests(mut self, transform_hit_tests: bool) -> Self {
        self.transform_hit_tests = transform_hit_tests;
        self
    }

    /// Sets the reading direction `dx` is interpreted against — see the type
    /// doc's `text_direction` section.
    #[must_use]
    pub fn text_direction(mut self, text_direction: TextDirection) -> Self {
        self.text_direction = Some(text_direction);
        self
    }
}

impl std::fmt::Debug for SlideTransition {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SlideTransition")
            .field("position", &self.position.value())
            .field("transform_hit_tests", &self.transform_hit_tests)
            .field("text_direction", &self.text_direction)
            .finish_non_exhaustive()
    }
}

impl ConfiguredView for SlideTransition {
    type Protocol = BoxProtocol;
    type Render = RenderAnimatedTransform<Sliding>;

    fn configure(
        &self,
        _ctx: &RenderObjectContext<'_>,
        _shown: Option<&Self::Render>,
    ) -> Self::Render {
        RenderAnimatedTransform::new(Rc::clone(&self.position))
            .with_track(self.track)
            .with_transform_hit_tests(self.transform_hit_tests)
            .with_text_direction(self.text_direction.unwrap_or(TextDirection::Ltr))
    }

    flui_view::single_child_view_children!();
}

impl_render_view!(SlideTransition, site = site);
