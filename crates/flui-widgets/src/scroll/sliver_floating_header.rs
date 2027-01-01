//! [`SliverFloatingHeader`]: a sliver header that leaves with the content and
//! returns as soon as the content scrolls back, at its child's extent.

use std::time::Duration;

use flui_animation::{AnimationController, DrivenController};
use flui_foundation::CreationSite;
pub use flui_objects::{FloatingHeaderSnapConfiguration, FloatingHeaderSnapMode};
use flui_objects::{HeaderFrameRecord, RenderSliverFloatingHeader, SnapCommand};
use flui_rendering::RenderUpdateImpact;
use flui_rendering::protocol::SliverProtocol;
use flui_view::element::ElementKind;
use flui_view::environment::AnimationRegistryScope;
use flui_view::prelude::*;
use flui_view::{RenderObjectContext, impl_render_view};

use super::header_frame::HeaderFrameState;
use super::snap_trigger::SnapTrigger;

/// A header that scrolls away with the content and returns, by the distance
/// scrolled, as soon as the content scrolls back toward the start, wherever
/// the content is.
///
/// The child is laid out with an unbounded main axis, and its extent is the
/// header's. Behind a pinned sliver the header returns below it. When a user
/// scroll ends with the header returned part way, the header snaps open if
/// more than half of it shows and hides otherwise, with the curve and duration
/// of its [`snap_configuration`](Self::snap_configuration): 300 ms on an ease
/// curve by default. A header partly shown at its own place, scrolled less
/// than its extent from the start, moves only with the content and does not
/// snap. A new scroll stops a snap in flight. The snap follows the enclosing
/// [`Scrollable`](crate::Scrollable): outside one the header floats and
/// never snaps.
///
/// While it returns the header paints over the content after it, which
/// keeps its place, or pushes that content with
/// [`FloatingHeaderSnapMode::Scroll`].
///
/// A scroll of a scrollable nested in the content moves the header when it
/// reaches this scroll view: what the nested scrollable leaves at its edge.
///
/// The child reads [`HeaderFrame::of`](crate::HeaderFrame::of): a minimum
/// of zero, the child's extent as the maximum, and whether content is
/// scrolled under the header, one frame after the layout that changed them.
#[derive(Clone)]
pub struct SliverFloatingHeader {
    child: BoxedView,
    snap_mode: FloatingHeaderSnapMode,
    snap: FloatingHeaderSnapConfiguration,
    site: CreationSite,
}

impl SliverFloatingHeader {
    /// A floating header over the box `child`, painting over the content
    /// after it while it returns.
    #[must_use]
    #[track_caller]
    pub fn new(child: impl IntoView) -> Self {
        Self {
            child: child.into_view().boxed(),
            snap_mode: FloatingHeaderSnapMode::default(),
            snap: FloatingHeaderSnapConfiguration::default(),
            site: CreationSite::here(),
        }
    }

    /// The curve and duration of a snap (default: 300 ms on an ease curve).
    /// A snap in flight keeps the ones it started with.
    #[must_use]
    pub fn snap_configuration(mut self, snap: FloatingHeaderSnapConfiguration) -> Self {
        self.snap = snap;
        self
    }

    /// Whether the header paints over the content after it while it returns
    /// ([`FloatingHeaderSnapMode::Overlay`], the default) or pushes it
    /// ([`FloatingHeaderSnapMode::Scroll`]).
    #[must_use]
    pub fn snap_mode(mut self, snap_mode: FloatingHeaderSnapMode) -> Self {
        self.snap_mode = snap_mode;
        self
    }
}

impl std::fmt::Debug for SliverFloatingHeader {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SliverFloatingHeader")
            .field("snap_mode", &self.snap_mode)
            .field("snap", &self.snap)
            .finish_non_exhaustive()
    }
}

impl View for SliverFloatingHeader {
    fn create_element(self: std::rc::Rc<Self>) -> ElementKind {
        ElementKind::stateful(self)
    }

    fn creation_site(&self) -> CreationSite {
        self.site
    }
}

/// The state behind a [`SliverFloatingHeader`]: the record its render object
/// writes, the controller its snap runs on and the trigger that follows the
/// enclosing scrollable. `pub` because `StatefulView::State` requires it.
///
/// The controller is built on the subtree's frame registry when the state is
/// created and follows that registry; the render object holds a handle on it
/// for its whole life and subscribes to it while attached.
pub struct SliverFloatingHeaderState {
    frame: HeaderFrameState,
    snap: DrivenController,
    trigger: SnapTrigger,
}

impl std::fmt::Debug for SliverFloatingHeaderState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SliverFloatingHeaderState")
            .field("frame", &self.frame)
            .field("snap_bound", &self.snap.is_bound())
            .field("pending", &self.trigger.pending())
            .finish_non_exhaustive()
    }
}

impl StatefulView for SliverFloatingHeader {
    type State = SliverFloatingHeaderState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        // The snap configuration sets the duration of each snap; this one is
        // never run.
        let snap = AnimationController::builder(Duration::from_millis(300))
            .debug_label("SliverFloatingHeader.snap")
            .build_on(AnimationRegistryScope::maybe_of(ctx).as_ref());
        let mut trigger = SnapTrigger::new();
        trigger.follow(ctx);
        SliverFloatingHeaderState {
            frame: HeaderFrameState::new(ctx),
            snap,
            trigger,
        }
    }
}

impl ViewState<SliverFloatingHeader> for SliverFloatingHeaderState {
    fn did_change_dependencies(&mut self, ctx: &dyn LifecycleContext) {
        // A rebind to the registry the controller is on is a no-op.
        if let Err(error) = self
            .snap
            .rebind(AnimationRegistryScope::maybe_of(ctx).as_ref())
        {
            tracing::error!(%error, "SliverFloatingHeader lost its frame registry");
        }
        self.trigger.follow(ctx);
    }

    fn build(&self, view: &SliverFloatingHeader, _ctx: &dyn BuildContext) -> impl IntoView {
        FloatingHeaderRenderView {
            record: self.frame.record().clone(),
            controller: self.snap.controller().clone(),
            command: self.trigger.pending(),
            snap_mode: view.snap_mode,
            snap: view.snap.clone(),
            child: self.frame.scope(&view.child),
        }
    }

    fn dispose(&mut self) {
        self.trigger.dispose();
        self.snap.dispose();
    }
}

/// The render view of a [`SliverFloatingHeader`]: its record, its snap
/// controller and the latest snap command, and its child inside the
/// [`HeaderFrame`](crate::HeaderFrame).
#[derive(Clone)]
struct FloatingHeaderRenderView {
    record: HeaderFrameRecord,
    controller: AnimationController,
    command: Option<SnapCommand>,
    snap_mode: FloatingHeaderSnapMode,
    snap: FloatingHeaderSnapConfiguration,
    child: BoxedView,
}

impl FloatingHeaderRenderView {
    /// The snap mode, the snap configuration and the latest command, which the
    /// render object applies once per epoch.
    fn configure(&self, render_object: &mut RenderSliverFloatingHeader) -> RenderUpdateImpact {
        let impact = render_object.set_snap_mode(self.snap_mode);
        render_object.set_snap_configuration(self.snap.clone());
        if let Some(command) = self.command {
            return impact | render_object.apply_snap_command(command);
        }
        impact
    }
}

impl RenderView for FloatingHeaderRenderView {
    type Protocol = SliverProtocol;
    type RenderObject = RenderSliverFloatingHeader;

    fn create_render_object(&self, _ctx: &RenderObjectContext<'_>) -> Self::RenderObject {
        let mut render_object =
            RenderSliverFloatingHeader::new(self.record.clone(), Some(self.controller.clone()));
        // A new render object is laid out and painted whatever these mark.
        let _born_dirty = self.configure(&mut render_object);
        render_object
    }

    /// The record and the controller are the state's for its whole life, so
    /// only what [`configure`](Self::configure) hands over can change.
    fn update_render_object(
        &self,
        _ctx: &RenderObjectContext<'_>,
        render_object: &mut Self::RenderObject,
    ) -> RenderUpdateImpact {
        self.configure(render_object)
    }

    fn has_children(&self) -> bool {
        true
    }

    fn visit_child_views(&self, visitor: &mut dyn FnMut(&BoxedView)) {
        visitor(&self.child);
    }
}

impl_render_view!(FloatingHeaderRenderView);
