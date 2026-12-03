//! [`SliverPersistentHeader`] — a sliver whose child is rebuilt as the header
//! collapses, pinnable and floatable.

use std::rc::Rc;

use flui_animation::{AnimationController, DrivenController};
use flui_view::element::{
    FloatingPersistentHeaderView, FloatingPinnedPersistentHeaderView, PinnedPersistentHeaderView,
    ScrollingPersistentHeaderView, SharedHeaderDelegate, SliverPersistentHeaderDelegate,
};
use flui_view::prelude::{StatefulView, StatelessView, ViewState};
use flui_view::{BuildContext, IntoView, LifecycleContext, ViewExt};

use super::snap_trigger::SnapTrigger;
use flui_view::environment::VsyncScope;

/// A sliver that keeps a header of delegate-controlled extent at the leading
/// edge, rebuilding its content as the header collapses from
/// [`max_extent`](SliverPersistentHeaderDelegate::max_extent) toward
/// [`min_extent`](SliverPersistentHeaderDelegate::min_extent).
///
/// The [`SliverPersistentHeaderDelegate`]'s `build` receives the header's real
/// published collapse state — `shrink_offset` and `overlaps_content` — every
/// time it changes, in the same frame it changed (the build-during-layout
/// fixpoint `LayoutBuilder` also rides). This is the foundation collapsing app
/// bars sit on.
///
/// `pinned` keeps the collapsed header on screen; `floating` re-reveals it on
/// any scroll toward the start. The four combinations map to four distinct
/// render objects, so flipping a flag replaces the element rather than
/// mutating it.
///
/// # Stretch and snap are configured by the delegate
///
/// Over-scroll stretch is configured per delegate —
/// [`SliverPersistentHeaderDelegate::stretch_configuration`] — so this widget
/// carries no stretch knob of its own.
/// Floating headers use the enclosing [`Scrollable`](super::Scrollable)'s
/// activity transitions to start and interrupt the delegate's snap animation.
/// Outside that scope the header still floats, without gesture-driven snap.
#[derive(Clone, StatelessView)]
pub struct SliverPersistentHeader {
    delegate: Rc<dyn SliverPersistentHeaderDelegate>, // carries flui-view's SharedHeaderDelegate erasure (justified at its declaration) through the facade
    pinned: bool,
    floating: bool,
}

impl SliverPersistentHeader {
    /// A scrolling (neither pinned nor floating) header over `delegate`.
    pub fn new(delegate: impl SliverPersistentHeaderDelegate + 'static) -> Self {
        Self {
            delegate: Rc::new(delegate),
            pinned: false,
            floating: false,
        }
    }

    /// Keep the collapsed header visible at the leading edge instead of
    /// letting it scroll away.
    #[must_use]
    pub fn pinned(mut self, pinned: bool) -> Self {
        self.pinned = pinned;
        self
    }

    /// Re-reveal the header as soon as the user scrolls toward the start,
    /// regardless of how far away it was.
    #[must_use]
    pub fn floating(mut self, floating: bool) -> Self {
        self.floating = floating;
        self
    }
}

impl std::fmt::Debug for SliverPersistentHeader {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SliverPersistentHeader")
            .field("pinned", &self.pinned)
            .field("floating", &self.floating)
            .field("min_extent", &self.delegate.min_extent())
            .field("max_extent", &self.delegate.max_extent())
            .finish_non_exhaustive()
    }
}

impl StatelessView for SliverPersistentHeader {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        let delegate = Rc::clone(&self.delegate);
        // Four distinct view TYPES, not one view with flags: the reconciler
        // answers a flag flip by replacing the element, which is the only
        // correct answer when each variant owns a different render object.
        match (self.pinned, self.floating) {
            (false, false) => ScrollingPersistentHeaderView::new(delegate).boxed(),
            (true, false) => PinnedPersistentHeaderView::new(delegate).boxed(),
            // Floating variants route through the host, which owns the
            // snap machinery (controller + scroll-activity trigger). With a
            // snap-less delegate the host is a transparent pass-through.
            (false, true) => FloatingHeaderHost {
                delegate,
                pinned: false,
            }
            .boxed(),
            (true, true) => FloatingHeaderHost {
                delegate,
                pinned: true,
            }
            .boxed(),
        }
    }
}

// ---------------------------------------------------------------------------
// Floating host: the snap trigger
// ---------------------------------------------------------------------------

/// Hosts a floating header's snap machinery: the animation controller (built
/// here, where the ambient [`VsyncScope`] lives) and the [`SnapTrigger`] that
/// follows the enclosing scrollable's activity and stamps the command each
/// rebuild carries to `update_render_object`, which the floating render
/// object applies once per epoch.
#[derive(Clone, StatefulView)]
struct FloatingHeaderHost {
    delegate: SharedHeaderDelegate,
    pinned: bool,
}

impl std::fmt::Debug for FloatingHeaderHost {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FloatingHeaderHost")
            .field("pinned", &self.pinned)
            .finish_non_exhaustive()
    }
}

struct FloatingHeaderHostState {
    snap_controller: Option<DrivenController>,
    trigger: SnapTrigger,
}

impl std::fmt::Debug for FloatingHeaderHostState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FloatingHeaderHostState")
            .field("has_controller", &self.snap_controller.is_some())
            .finish_non_exhaustive()
    }
}

impl StatefulView for FloatingHeaderHost {
    type State = FloatingHeaderHostState;

    fn create_state(&self, _ctx: &dyn LifecycleContext) -> Self::State {
        FloatingHeaderHostState {
            snap_controller: None,
            trigger: SnapTrigger::new(),
        }
    }
}

impl ViewState<FloatingHeaderHost> for FloatingHeaderHostState {
    fn init_state(&mut self, ctx: &dyn LifecycleContext) {
        // The controller is built where the vsync lives. Its duration is a
        // placeholder: `maybe_start_snap_animation` applies the snap
        // configuration's own duration on every start.
        let controller = AnimationController::builder(std::time::Duration::from_millis(200))
            .debug_label("SliverPersistentHeader.snap")
            .build_on(VsyncScope::maybe_of(ctx).as_ref());
        self.snap_controller = Some(controller);
        self.trigger.follow(ctx);
    }

    fn did_change_dependencies(&mut self, ctx: &dyn LifecycleContext) {
        if let Some(controller) = self.snap_controller.as_mut()
            && let Err(error) = controller.rebind(VsyncScope::maybe_of(ctx).as_ref())
        {
            tracing::error!(%error, "FloatingHeader lost its frame registry");
        }
        self.trigger.follow(ctx);
    }

    fn build(&self, view: &FloatingHeaderHost, _ctx: &dyn BuildContext) -> impl IntoView {
        let command = self.trigger.pending();
        let controller = self
            .snap_controller
            .as_ref()
            .map(|owner| owner.controller().clone());
        if view.pinned {
            FloatingPinnedPersistentHeaderView::new(Rc::clone(&view.delegate))
                .snap_controller(controller)
                .snap_command(command)
                .boxed()
        } else {
            FloatingPersistentHeaderView::new(Rc::clone(&view.delegate))
                .snap_controller(controller)
                .snap_command(command)
                .boxed()
        }
    }

    fn dispose(&mut self) {
        self.trigger.dispose();
        self.snap_controller.take();
    }
}

#[cfg(test)]
mod tests {
    use super::SnapTrigger;

    // The renderer discards the snap future. This private lifecycle seam
    // complements the mounted gesture/unmount case without exposing it publicly.
    #[test]
    fn unmounting_a_floating_header_mid_snap_cancels_the_snap() {
        use std::cell::Cell;
        use std::future::Future;
        use std::pin::Pin;
        use std::rc::Rc;
        use std::task::{Context, Poll, Waker};
        use std::time::Duration;

        use flui_animation::__runtime::VsyncDriver;
        use flui_animation::{Animation, AnimationController, MotionClock};
        use flui_view::prelude::ViewState;

        let driver = VsyncDriver::new();
        let registry = driver.vsync().clone();
        let owner =
            AnimationController::builder(Duration::from_millis(200)).build_on(Some(&registry));
        let observer = owner.controller().clone();
        let mut run = observer.forward_from(0.0).expect("snap starts");
        let mut state = super::FloatingHeaderHostState {
            snap_controller: Some(owner),
            trigger: SnapTrigger::new(),
        };
        let mut clock = MotionClock::new();
        driver.tick_all(&clock.frame(Duration::ZERO));
        driver.tick_all(&clock.frame(Duration::from_millis(16)));
        assert!(observer.value() > 0.0 && observer.value() < 1.0);
        let mut context = Context::from_waker(Waker::noop());
        assert_eq!(Pin::new(&mut run).poll(&mut context), Poll::Pending);

        let calls = Rc::new(Cell::new(0));
        let delivered = Rc::clone(&calls);
        let callback_registry = registry.clone();
        let callback_observer = observer.clone();
        run.when_complete_or_cancel(move |outcome| {
            assert!(outcome.is_err(), "the original snap is canceled");
            assert!(callback_registry.is_empty());
            assert!(!callback_observer.is_animating());
            delivered.set(delivered.get() + 1);
            // Cancellation runs outside the registry and controller borrows.
            let replacement = AnimationController::builder(Duration::from_millis(200))
                .build_on(Some(&callback_registry));
            drop(replacement);
        });

        state.dispose();
        assert!(
            matches!(Pin::new(&mut run).poll(&mut context), Poll::Ready(Err(_))),
            "the original future resolves before lifecycle disposal returns"
        );
        assert_eq!(calls.get(), 1);
        assert!(registry.is_empty());
        state.dispose();
        drop(state);
        driver.tick_all(&clock.frame(Duration::from_secs(1)));
        assert_eq!(calls.get(), 1, "retirement delivers cancellation once");
        assert!(!observer.is_animating());
    }
}
