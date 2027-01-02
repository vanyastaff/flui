//! [`AnimatedBackdropBlur`]: blurs what is behind its child, and moves to a new blur.

use std::rc::Rc;

use flui_animation::{Animation, MotionSpec};
use flui_foundation::CreationSite;
use flui_layer::{BackdropGroupKey, LensMix, LensTrack, MotionTrack};
use flui_objects::RenderAnimatedBackdropBlur;
use flui_painting::paint::GlassLens;
use flui_rendering::protocol::BoxProtocol;
use flui_view::prelude::{BuildContext, LifecycleContext, StatefulView};
use flui_view::{
    Child, ConfiguredView, IntoView, RenderObjectContext, ViewState, impl_render_view,
};

use crate::BackdropGroup;
use crate::animated::implicitly_animated::MotionBuilder;
use crate::animated::sent_motion::SentMotion;
use crate::animated::tracked_motion::TrackedMotion;

/// Blurs what is already painted behind its child, inside the child's box, and moves to a new blur
/// through a transition: a bar that frosts as content scrolls under it, a scrim behind a dialog.
///
/// The blur is a Gaussian, as strong along both axes, its standard deviation in this widget's
/// units; at the edge of the window it reads what is behind mirrored, so a bar there frosts whole. At
/// zero nothing behind the child is read, unless it is grouped. A new deviation starts from the one shown now,
/// at its speed. An ambient `AnimationRegistryScope` drives the motion; an unbound presentation
/// settles at its target synchronously. With [`grouped`](Self::grouped), it samples the backdrop
/// shared by its nearest [`BackdropGroup`] instead of the live one.
///
/// With a [`lens`](Self::lens) it is a pane of glass whose corners, bevel, depth and light move by the
/// same transition. Turned back midway the glass takes the whole time of the transition again, where
/// the blur takes what its way back is worth.
///
/// Under a [`spring`](MotionBuilder::spring), a cubic curve (the default) or a linear one the
/// motion is stated once as a motion track that the raster side draws with no frame from this
/// tree, as [`AnimatedSlide`](crate::AnimatedSlide) says.
///
/// Layout and hit testing are the child's. A filter of another kind, or one that does not move, is
/// [`BackdropFilter`](crate::BackdropFilter)'s; for a blur of the child itself, use
/// [`AnimatedBlur`](crate::AnimatedBlur).
///
/// ```
/// use flui_widgets::{AnimatedBackdropBlur, Text};
///
/// let scrolled = true;
/// let bar = AnimatedBackdropBlur::new(if scrolled { 12.0 } else { 0.0 }).child(Text::new("Inbox"));
/// ```
#[derive(Clone, StatefulView)]
pub struct AnimatedBackdropBlur {
    sigma: f64,
    motion: MotionSpec,
    grouped: bool,
    lens: Option<GlassLens>,
    child: Child,
    #[view(site)]
    site: CreationSite,
}

impl AnimatedBackdropBlur {
    /// Move toward a blur of standard deviation `sigma` with a 200 ms ease-in-out transition. A
    /// negative one blurs nothing, and one that is not finite is not taken.
    #[track_caller]
    pub fn new(sigma: f64) -> Self {
        Self {
            sigma,
            motion: MotionSpec::default(),
            grouped: false,
            lens: None,
            child: Child::empty(),
            site: CreationSite::here(),
        }
    }

    /// Samples the backdrop shared by the nearest [`BackdropGroup`]; without one, it reads the live
    /// backdrop as usual.
    #[must_use]
    pub fn grouped(mut self) -> Self {
        self.grouped = true;
        self
    }

    /// Shows the blurred backdrop through a pane of glass, as [`BackdropFilter::lens`] does, and moves
    /// each number of it to a new lens; one a lens leaves to the size of the pane blends with a stated
    /// one, and the light turns the short way round. The curve of the corners is the new one at once,
    /// and so is a lens where there was none, or none where there was one: a pane that turns to glass
    /// starts from a lens with no depth and no light. Ends of a half circle are a radius of
    /// [`f64::INFINITY`]: from one that is only very long, most of the motion is cut to the pane.
    ///
    /// [`BackdropFilter::lens`]: crate::BackdropFilter::lens
    ///
    /// ```
    /// use flui_painting::paint::GlassLens;
    /// use flui_widgets::AnimatedBackdropBlur;
    ///
    /// let pressed = true;
    /// let lens = GlassLens::new(if pressed { 16.0 } else { 28.0 });
    /// let button = AnimatedBackdropBlur::new(4.0).lens(lens);
    /// ```
    #[must_use]
    pub fn lens(mut self, lens: impl Into<Option<GlassLens>>) -> Self {
        self.lens = lens.into();
        self
    }

    /// Sets the child.
    #[must_use]
    pub fn child(mut self, child: impl IntoView) -> Self {
        self.child = Child::some(child.into_view());
        self
    }
}

impl MotionBuilder for AnimatedBackdropBlur {
    fn motion_mut(&mut self) -> &mut MotionSpec {
        &mut self.motion
    }
}

impl std::fmt::Debug for AnimatedBackdropBlur {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AnimatedBackdropBlur")
            .field("sigma", &self.sigma)
            .field("motion", &self.motion)
            .field("grouped", &self.grouped)
            .field("lens", &self.lens)
            .finish_non_exhaustive()
    }
}

/// Owns the runs and the stable stream observed by the render object.
#[derive(Debug)]
pub struct AnimatedBackdropBlurState {
    motion: TrackedMotion<f64>,
    source: Rc<dyn Animation<f64>>,
    lens: SentMotion<LensTrack>,
    child: Child,
}

impl StatefulView for AnimatedBackdropBlur {
    type State = AnimatedBackdropBlurState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        let motion = TrackedMotion::new("AnimatedBackdropBlur", self.sigma, 0.0, &self.motion, ctx);
        let source = Rc::new(motion.stream());
        let lens = self.lens.map(LensMix::from);
        AnimatedBackdropBlurState {
            motion,
            source,
            lens: SentMotion::new("AnimatedBackdropBlur::lens", lens, &self.motion, ctx),
            child: self.child.clone(),
        }
    }
}

impl ViewState<AnimatedBackdropBlur> for AnimatedBackdropBlurState {
    fn init_state(&mut self, ctx: &dyn LifecycleContext) {
        self.motion.bind(ctx);
        self.lens.bind(ctx);
    }

    fn did_change_dependencies(&mut self, ctx: &dyn LifecycleContext) {
        self.motion.bind(ctx);
        self.lens.bind(ctx);
    }

    fn build(&self, view: &AnimatedBackdropBlur, ctx: &dyn BuildContext) -> impl IntoView {
        AnimatedBackdropBlurRenderView {
            source: Rc::clone(&self.source),
            track: self.motion.track(),
            lens: self.lens.source(),
            shown_lens: *self.lens.begin(),
            lens_track: self.lens.track(),
            group: view.grouped.then(|| BackdropGroup::maybe_of(ctx)).flatten(),
            child: self.child.clone(),
        }
    }

    fn did_update_view(
        &mut self,
        _old_view: &AnimatedBackdropBlur,
        new_view: &AnimatedBackdropBlur,
    ) {
        self.child = new_view.child.clone();
        self.motion.retarget(new_view.sigma, &new_view.motion);
        (self.lens).retarget(new_view.lens.map(LensMix::from), &new_view.motion);
    }

    fn dispose(&mut self) {
        self.motion.dispose();
        self.lens.dispose();
    }
}

/// The persistent render object over the state's value stream.
#[derive(Clone)]
struct AnimatedBackdropBlurRenderView {
    source: Rc<dyn Animation<f64>>,
    track: Option<MotionTrack>,
    lens: Rc<dyn Animation<Option<LensMix>>>,
    shown_lens: Option<LensMix>,
    lens_track: Option<LensTrack>,
    group: Option<BackdropGroupKey>,
    child: Child,
}

impl std::fmt::Debug for AnimatedBackdropBlurRenderView {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AnimatedBackdropBlurRenderView")
            .finish_non_exhaustive()
    }
}

impl ConfiguredView for AnimatedBackdropBlurRenderView {
    type Protocol = BoxProtocol;
    type Render = RenderAnimatedBackdropBlur;

    fn configure(
        &self,
        _ctx: &RenderObjectContext<'_>,
        _shown: Option<&RenderAnimatedBackdropBlur>,
    ) -> RenderAnimatedBackdropBlur {
        RenderAnimatedBackdropBlur::new(Rc::clone(&self.source))
            .with_track(self.track)
            .with_group(self.group.clone())
            .with_lens(Rc::clone(&self.lens), self.shown_lens)
            .with_lens_track(self.lens_track.clone())
    }

    flui_view::single_child_view_children!();
}

impl_render_view!(AnimatedBackdropBlurRenderView);
