//! [`AnimatedSize`] — animates its own size toward its child's natural size
//! whenever that size changes.
//!
//! Its siblings (`AnimatedOpacity`, `AnimatedAlign`, `AnimatedPadding`) know where they go when they
//! are built. This one learns it from the layout of its child, so the box itself follows the child
//! and asks for each resize ([`RenderAnimatedSize`]). The state owns the motion that carries them out
//! ([`SizeMotion`]): it binds it to the frame registry and disposes it.

use flui_animation::{MotionSpec, SpringDescription};
use flui_foundation::CreationSite;
use flui_objects::{RenderAnimatedSize, SizeMotion, SizeMotionHandle};
use flui_painting::Alignment;
use flui_painting::paint::Clip;
use flui_rendering::protocol::BoxProtocol;
use flui_view::prelude::{BuildContext, LifecycleContext, StatefulView};
use flui_view::{
    Child, ConfiguredView, EventContext, EventOutcome, IntoView, ViewState, impl_render_view,
};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

type EndCallback = Rc<dyn Fn(&mut EventContext<'_>)>;

use crate::animated::implicitly_animated::MotionBuilder;
use flui_view::environment::AnimationRegistryScope;
use flui_view::handler::event_callback;

/// Animates its size toward its child's natural size whenever that size
/// changes, clipping overflow while the resize animation is in flight.
///
/// The first build sits at the child's size with no motion; each later
/// layout whose child reports a different size animates toward it from the
/// size shown, by a critically damped spring unless [`MotionBuilder`] says
/// otherwise.
#[derive(Clone, StatefulView)]
pub struct AnimatedSize {
    alignment: Alignment,
    motion: MotionSpec,
    clip_behavior: Clip,
    on_end: Option<EndCallback>,
    child: Child,
    #[view(site)]
    site: CreationSite,
}

impl AnimatedSize {
    /// Animates size changes by a critically damped spring of stiffness 400
    /// (a size settles without overshoot, as a content resize should), with
    /// `Alignment::CENTER` and `Clip::HardEdge`. The child is optional: a
    /// childless `AnimatedSize` exercises the tight/no-child fast path, a
    /// real configuration.
    #[track_caller]
    pub fn new() -> Self {
        Self {
            alignment: Alignment::CENTER,
            motion: MotionSpec::Spring(
                SpringDescription::with_damping_ratio(1.0, 400.0, 1.0)
                    .expect("BUG: a unit-mass critically damped spring is valid"),
            ),
            clip_behavior: Clip::HardEdge,
            on_end: None,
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

    /// Overrides the alignment used while the child is smaller than the
    /// animated box.
    #[must_use]
    pub fn alignment(mut self, alignment: Alignment) -> Self {
        self.alignment = alignment;
        self
    }

    /// Overrides the clip behavior applied while the aligned child lies
    /// outside the animated size (`Clip::HardEdge` by default). Semantics and
    /// the input regions are cut where paint is.
    #[must_use]
    pub fn clip_behavior(mut self, clip_behavior: Clip) -> Self {
        self.clip_behavior = clip_behavior;
        self
    }

    /// Sets a callback fired each time a resize run completes.
    #[must_use]
    #[track_caller]
    pub fn on_end<R: EventOutcome>(
        mut self,
        on_end: impl Fn(&mut EventContext<'_>) -> R + 'static,
    ) -> Self {
        self.on_end = Some(event_callback(on_end));
        self
    }
}

impl Default for AnimatedSize {
    #[track_caller]
    fn default() -> Self {
        Self::new()
    }
}

impl MotionBuilder for AnimatedSize {
    fn motion_mut(&mut self) -> &mut MotionSpec {
        &mut self.motion
    }
}

impl std::fmt::Debug for AnimatedSize {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AnimatedSize")
            .field("alignment", &self.alignment)
            .field("motion", &self.motion)
            .field("clip_behavior", &self.clip_behavior)
            .finish_non_exhaustive()
    }
}

/// State for [`AnimatedSize`]: owns the [`SizeMotion`] that moves the shown size, of which the box is
/// given a handle.
pub struct AnimatedSizeState {
    size: SizeMotion,
    mounted: Rc<Cell<bool>>,
    on_end: Rc<RefCell<Option<EndCallback>>>,
    child: Child,
}

impl std::fmt::Debug for AnimatedSizeState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AnimatedSizeState")
            .field("size", &self.size)
            .finish_non_exhaustive()
    }
}

impl StatefulView for AnimatedSize {
    type State = AnimatedSizeState;

    fn create_state(&self, _ctx: &dyn LifecycleContext) -> Self::State {
        AnimatedSizeState {
            size: SizeMotion::new(None),
            mounted: Rc::new(Cell::new(true)),
            on_end: Rc::new(RefCell::new(self.on_end.clone())),
            child: self.child.clone(),
        }
    }
}

impl ViewState<AnimatedSize> for AnimatedSizeState {
    fn init_state(&mut self, ctx: &dyn LifecycleContext) {
        let writer = ctx.writer_source();
        let post_frame = ctx.post_frame_handle();
        let mounted = Rc::clone(&self.mounted);
        let callback = Rc::clone(&self.on_end);
        self.size.set_on_complete(Some(Rc::new(move || {
                if !mounted.get() {
                    return;
                }
                if let Some(post_frame) = &post_frame {
                    let writer = writer.clone();
                    let mounted = Rc::clone(&mounted);
                    let callback = Rc::clone(&callback);
                    if let Err(error) = post_frame.schedule(move |_| {
                        if mounted.get() {
                            let on_end = callback.borrow().clone();
                            if let Some(on_end) = on_end {
                                writer.write(|ctx| on_end(ctx));
                            }
                        }
                    }) {
                        tracing::warn!(
                            ?error,
                            "AnimatedSize: completion dropped because the owner post-frame lane is closed"
                        );
                    }
                } else if callback.borrow().is_some() {
                    tracing::warn!(
                        "AnimatedSize: completion dropped because there is no owner post-frame lane"
                    );
                }
        })));

        self.did_change_dependencies(ctx);
    }

    fn did_change_dependencies(&mut self, ctx: &dyn LifecycleContext) {
        if let Err(error) = self
            .size
            .rebind(AnimationRegistryScope::maybe_of(ctx).as_ref())
        {
            tracing::error!(%error, "AnimatedSize lost its frame registry");
        }
    }

    fn build(&self, view: &AnimatedSize, _ctx: &dyn BuildContext) -> impl IntoView {
        AnimatedSizeRenderView {
            size: self.size.handle(),
            motion: view.motion.clone(),
            alignment: view.alignment,
            clip_behavior: view.clip_behavior,
            child: self.child.clone(),
        }
    }

    fn did_update_view(&mut self, _old_view: &AnimatedSize, new_view: &AnimatedSize) {
        let previous = self.on_end.replace(new_view.on_end.clone());
        drop(previous);
        self.child = new_view.child.clone();
    }

    fn dispose(&mut self) {
        self.mounted.set(false);
        self.size.set_on_complete(None);
        self.size.dispose();
    }
}

/// The box itself, which keeps what it follows across rebuilds.
#[derive(Debug, Clone)]
struct AnimatedSizeRenderView {
    size: SizeMotionHandle,
    motion: MotionSpec,
    alignment: Alignment,
    clip_behavior: Clip,
    child: Child,
}

impl ConfiguredView for AnimatedSizeRenderView {
    type Protocol = BoxProtocol;
    type Render = RenderAnimatedSize;

    fn configure(
        &self,
        _ctx: &flui_view::RenderObjectContext<'_>,
        _shown: Option<&RenderAnimatedSize>,
    ) -> RenderAnimatedSize {
        RenderAnimatedSize::new(self.size.clone(), self.motion.clone())
            .with_alignment(self.alignment)
            .with_clip_behavior(self.clip_behavior)
    }

    flui_view::single_child_view_children!();
}

impl_render_view!(AnimatedSizeRenderView);
