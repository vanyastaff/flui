//! [`AnimatedSlide`] — translates its child by a fraction of its own size,
//! animating to each new offset while keeping the velocity it had.

use std::rc::Rc;

use flui_animation::{MotionSpec, ProxyAnimation};
use flui_foundation::CreationSite;
use flui_view::prelude::{BuildContext, LifecycleContext, StatefulView};
use flui_view::{Child, IntoView, ViewState};

use flui_objects::{TranslationFraction, ValueTrack};

use crate::SlideTransition;
use crate::animated::implicitly_animated::MotionBuilder;
use crate::animated::tracked_motion::TrackedMotion;

/// Translates its child by `offset`, a fraction of the child's own size,
/// animating to each new offset it is given.
///
/// The first build shows the child at `offset` with no motion; a later build
/// with a different offset moves from the offset currently shown. The slide
/// is paint-only and hit-testing follows it. A non-finite first offset is
/// shown as zero; a later non-finite offset is refused and the current
/// motion continues.
///
/// Under a [`spring`](MotionBuilder::spring), a cubic curve (the default) or a linear one the
/// move is stated once as a motion track (ADR-0439 §2): the raster side draws it at each of
/// its ticks with no frame from this tree, a pointer event hits the child where the track
/// places it at the event's time, and coordinate queries and semantics read the new offset.
/// Any other curve, reduced motion and a motion clock at another rate run it frame by frame
/// on the UI thread.
///
/// ```
/// use flui_objects::TranslationFraction;
/// use flui_widgets::{AnimatedSlide, MotionBuilder, SizedBox};
/// use std::time::Duration;
///
/// let hidden = AnimatedSlide::new(TranslationFraction::new(0.0, 1.0)).child(SizedBox::new(40.0, 40.0))
///     .duration(Duration::from_millis(250));
/// # let _ = hidden;
/// ```
#[derive(Clone, StatefulView)]
pub struct AnimatedSlide {
    offset: TranslationFraction,
    motion: MotionSpec,
    child: Child,
    #[view(site)]
    site: CreationSite,
}

impl AnimatedSlide {
    /// Translate by `offset` with the default motion, with no child yet.
    #[track_caller]
    pub fn new(offset: TranslationFraction) -> Self {
        Self {
            offset,
            motion: MotionSpec::default(),
            child: Child::empty(),
            site: CreationSite::here(),
        }
    }

    /// Sets the child.
    #[must_use]
    pub fn child(mut self, child: impl IntoView) -> Self {
        self.child = Child::some(child.into_view());
        self
    }
}

impl MotionBuilder for AnimatedSlide {
    fn motion_mut(&mut self) -> &mut MotionSpec {
        &mut self.motion
    }
}

impl std::fmt::Debug for AnimatedSlide {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AnimatedSlide")
            .field("offset", &self.offset)
            .field("motion", &self.motion)
            .finish_non_exhaustive()
    }
}

/// Owns the slide motion and the stable stream the transition observes.
#[derive(Debug)]
pub struct AnimatedSlideState {
    motion: TrackedMotion<TranslationFraction>,
    proxy: ProxyAnimation<TranslationFraction>,
    child: Child,
}

impl StatefulView for AnimatedSlide {
    type State = AnimatedSlideState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        let motion = TrackedMotion::new(
            "AnimatedSlide",
            self.offset,
            TranslationFraction::ZERO,
            &self.motion,
            ctx,
        );
        let proxy = ProxyAnimation::new(Rc::new(motion.stream()));
        AnimatedSlideState {
            motion,
            proxy,
            child: self.child.clone(),
        }
    }
}

impl ViewState<AnimatedSlide> for AnimatedSlideState {
    fn init_state(&mut self, ctx: &dyn LifecycleContext) {
        self.motion.bind(ctx);
    }

    fn did_change_dependencies(&mut self, ctx: &dyn LifecycleContext) {
        self.motion.bind(ctx);
    }

    fn build(&self, _view: &AnimatedSlide, _ctx: &dyn BuildContext) -> impl IntoView {
        SlideTransition::new(Rc::new(self.proxy.clone()))
            .track(self.motion.track().map(|(x, y)| ValueTrack::Pair(x, y)))
            .child_slot(self.child.clone())
    }

    fn did_update_view(&mut self, _old_view: &AnimatedSlide, new_view: &AnimatedSlide) {
        self.child = new_view.child.clone();
        self.motion.retarget(new_view.offset, &new_view.motion);
    }

    fn dispose(&mut self) {
        self.motion.dispose();
    }
}
