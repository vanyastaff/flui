//! [`AnimatedCrossFade`] — fades between two children and animates its size
//! between theirs.

use std::rc::Rc;

use flui_animation::{Animation, MotionSpec, ReverseAnimation};
use flui_foundation::CreationSite;
use flui_painting::Alignment;
use flui_view::prelude::{BuildContext, LifecycleContext, StatefulView};
use flui_view::{BoxedView, IntoView, ViewExt, ViewState};

use crate::animated::AnimatedSize;
use crate::animated::implicitly_animated::{ImplicitMotion, MotionBuilder};
use crate::{ExcludeFocus, ExcludeSemantics, FadeTransition, IgnorePointer, Positioned, Stack};

/// Which of an [`AnimatedCrossFade`]'s two children is shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[expect(clippy::exhaustive_enums, reason = "a cross-fade has two children")]
pub enum CrossFadeState {
    /// The first child.
    #[default]
    ShowFirst,
    /// The second child.
    ShowSecond,
}

/// Fades between two children and animates its size from one child's to the
/// other's.
///
/// The shown child sizes the box; the other is stretched over it while it
/// fades. Only the shown child receives pointer events, can take focus and
/// appears in the semantics tree, so a fading-out child cannot be tapped,
/// typed into or announced. Both
/// children keep their state across a switch. Interrupting a fade reverses
/// it from the opacity shown, keeping its velocity.
///
/// The fade and the size follow the same configured motion.
///
/// ```
/// use flui_widgets::{AnimatedCrossFade, CrossFadeState, MotionBuilder, SizedBox};
/// use std::time::Duration;
///
/// let details = AnimatedCrossFade::new(
///     SizedBox::new(100.0, 20.0),
///     SizedBox::new(100.0, 80.0),
///     CrossFadeState::ShowSecond,
/// )
/// .duration(Duration::from_millis(300));
/// # let _ = details;
/// ```
#[derive(Clone, StatefulView)]
pub struct AnimatedCrossFade {
    first: BoxedView,
    second: BoxedView,
    shown: CrossFadeState,
    alignment: Alignment,
    motion: MotionSpec,
    #[view(site)]
    site: CreationSite,
}

impl AnimatedCrossFade {
    /// Show `shown` of `first` and `second`, with the default motion.
    #[track_caller]
    pub fn new(first: impl IntoView, second: impl IntoView, shown: CrossFadeState) -> Self {
        Self {
            first: first.into_view().boxed(),
            second: second.into_view().boxed(),
            shown,
            alignment: Alignment::TOP_CENTER,
            motion: MotionSpec::default(),
            site: CreationSite::here(),
        }
    }

    /// Where the children sit while the box is larger than the one shown.
    /// Defaults to the top center.
    #[must_use]
    pub fn alignment(mut self, alignment: Alignment) -> Self {
        self.alignment = alignment;
        self
    }

    fn progress(shown: CrossFadeState) -> f64 {
        match shown {
            CrossFadeState::ShowFirst => 0.0,
            CrossFadeState::ShowSecond => 1.0,
        }
    }
}

impl MotionBuilder for AnimatedCrossFade {
    fn motion_mut(&mut self) -> &mut MotionSpec {
        &mut self.motion
    }
}

impl std::fmt::Debug for AnimatedCrossFade {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AnimatedCrossFade")
            .field("shown", &self.shown)
            .field("motion", &self.motion)
            .finish_non_exhaustive()
    }
}

/// Owns the fade progress, `0` showing the first child and `1` the second,
/// and the selection the motion admitted, which layout, hit testing and
/// semantics follow.
#[derive(Debug)]
pub struct AnimatedCrossFadeState {
    shown: CrossFadeState,
    /// The motion the fade admitted; the size follows the same one, so a
    /// motion the fade refused reaches neither.
    motion: MotionSpec,
    progress: ImplicitMotion<f64>,
    first_opacity: Rc<dyn Animation<f64>>,
    second_opacity: Rc<dyn Animation<f64>>,
}

impl StatefulView for AnimatedCrossFade {
    type State = AnimatedCrossFadeState;

    fn create_state(&self, _ctx: &dyn LifecycleContext) -> Self::State {
        let progress = ImplicitMotion::new(
            "AnimatedCrossFade",
            Self::progress(self.shown),
            0.0,
            &self.motion,
        );
        let second_opacity: Rc<dyn Animation<f64>> = Rc::new(progress.stream());
        let first_opacity: Rc<dyn Animation<f64>> =
            Rc::new(ReverseAnimation::new(Rc::clone(&second_opacity)));
        AnimatedCrossFadeState {
            shown: self.shown,
            motion: self.motion.clone(),
            progress,
            first_opacity,
            second_opacity,
        }
    }
}

impl ViewState<AnimatedCrossFade> for AnimatedCrossFadeState {
    fn init_state(&mut self, ctx: &dyn LifecycleContext) {
        self.progress.bind(ctx);
    }

    fn did_change_dependencies(&mut self, ctx: &dyn LifecycleContext) {
        self.progress.bind(ctx);
    }

    fn build(&self, view: &AnimatedCrossFade, _ctx: &dyn BuildContext) -> impl IntoView {
        let second_shown = self.shown == CrossFadeState::ShowSecond;
        let fading = Stack::new(vec![
            layer(
                view.first.clone(),
                Rc::clone(&self.first_opacity),
                !second_shown,
            ),
            layer(
                view.second.clone(),
                Rc::clone(&self.second_opacity),
                second_shown,
            ),
        ]);
        AnimatedSize::new()
            .motion(self.motion.clone())
            .alignment(view.alignment)
            .child(fading)
    }

    fn did_update_view(&mut self, _old_view: &AnimatedCrossFade, new_view: &AnimatedCrossFade) {
        // The selection commits with the admitted run, before any listener
        // runs; a refused retarget keeps the run shown, and the selection
        // stays with it.
        let (shown, motion) = (&mut self.shown, &mut self.motion);
        self.progress.retarget_then(
            AnimatedCrossFade::progress(new_view.shown),
            &new_view.motion,
            || {
                *shown = new_view.shown;
                motion.clone_from(&new_view.motion);
            },
        );
    }

    fn dispose(&mut self) {
        self.progress.dispose();
    }
}

/// One child at `opacity`. The shown child sizes the stack; the other is
/// stretched over it and kept out of hit testing, semantics and focus. The wrapper
/// types never change, so each child keeps its element across a switch, and
/// [`FadeTransition`] updates the compositor layer without rebuilding widgets.
fn layer(child: BoxedView, opacity: Rc<dyn Animation<f64>>, shown: bool) -> BoxedView {
    let focusable = ExcludeFocus::new(child).excluding(!shown);
    let faded = ExcludeSemantics::new()
        .excluding(!shown)
        .child(FadeTransition::new(opacity).child(focusable));
    let routed = IgnorePointer::new().ignoring(!shown).child(faded);
    if shown {
        Positioned::new(routed).into_view().boxed()
    } else {
        Positioned::fill(routed).into_view().boxed()
    }
}
