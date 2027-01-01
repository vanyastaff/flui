//! The frame driver's side of a root registry.

use std::cell::Cell;
use std::fmt;
use std::rc::Rc;

use flui_foundation::BuildPhase;
use flui_foundation::geometry::DevicePixelRatio;
use flui_foundation::panic::RecoveryScope;

use super::{AnimationRegistry, AnimationRegistryRetirement, ScreenTime};
use crate::FrameTick;

/// The only owner that ticks, binds and closes a root [`AnimationRegistry`].
///
/// A presentation's frame driver creates one per presentation and hands
/// [`animation_registry`](Self::animation_registry) to its tree, where controllers and nested
/// registries register. A widget holds that handle and can register, attach a child
/// registry or mute it, but cannot advance, rebind or close a registry: those
/// operations live here, and nothing turns a handle back into its driver. A
/// registry made with [`AnimationRegistry::new`] advances only under a parent it is attached to.
///
/// A driver's registry may itself be attached under another registry with
/// [`AnimationRegistry::attach_child`]; ticking it directly then keeps the clock authority
/// of its live parent chain (see [`tick_all`](Self::tick_all)).
///
/// A handle has no way to tick:
///
/// `tests/compile_fail/a_registry_handle_has_no_tick.rs` pins the diagnostic (the facade's
/// `tests/thread_boundary_ui.rs`).
pub struct AnimationRegistryDriver {
    root: AnimationRegistry,
}

/// A driver's registry answers its own ratio from the start, so a driver root
/// attached under another registry never reads that registry's presentation.
impl Default for AnimationRegistryDriver {
    fn default() -> Self {
        let root = AnimationRegistry::new();
        root.set_device_pixel_ratio(DevicePixelRatio::ONE);
        Self { root }
    }
}

impl AnimationRegistryDriver {
    /// A driver of a new, empty registry.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// The registry this driver ticks, as the handle a tree receives.
    #[must_use]
    pub fn animation_registry(&self) -> &AnimationRegistry {
        &self.root
    }

    /// Bind the registry's frame demand to the presentation's frame driver.
    ///
    /// Running controllers request a sample from the new requester. The
    /// requester runs, and the outgoing one is destroyed, outside registry
    /// borrows. A closed registry keeps no requester.
    ///
    /// # Panics
    /// Propagates the first callback or capture-retirement failure after recovery.
    pub fn set_frame_requester(&self, request_frame: Option<Rc<dyn Fn()>>) {
        self.root.set_frame_requester(request_frame);
    }

    /// Bind the registry to the build phase of its presentation
    /// ([`BuildPhase`]). A controller registered here, or in a registry nested under it,
    /// refuses a mutation made while the phase builds with
    /// [`AnimationError::MutatedDuringBuild`](crate::AnimationError::MutatedDuringBuild).
    pub fn set_build_phase(&self, phase: Option<BuildPhase>) {
        self.root.set_build_phase(phase);
    }

    /// Set the device pixel ratio of the presentation this driver ticks for.
    ///
    /// The registry, and every registry attached under it that has no driver
    /// of its own, answers it from [`AnimationRegistry::device_pixel_ratio`]. A spring on
    /// a length resolves its rest distance against it at admission, and a run
    /// in flight re-plans its rest at its next tick (ADR-0415 §4). A driver
    /// whose ratio was never set answers [`DevicePixelRatio::ONE`].
    ///
    /// Writes the cell the driver holds: its own until
    /// [`share_device_pixel_ratio`](Self::share_device_pixel_ratio) hands it
    /// the presentation's, and that one afterwards.
    pub fn set_device_pixel_ratio(&self, ratio: DevicePixelRatio) {
        self.root.set_device_pixel_ratio(ratio);
    }

    /// Say whether runs of the presentation move with the frame clock
    /// ([`MotionClock::runs_in_real_time`](crate::MotionClock::runs_in_real_time)), which
    /// [`AnimationRegistry::runs_in_real_time`] answers from. Until then they do not.
    ///
    /// Runs no user code: those that [listen to the pace](AnimationRegistry::listen_pace) are told
    /// at the next tick, or by [`tell_pace_with_recovery`](Self::tell_pace_with_recovery) before
    /// it. Answers whether any waits for that, so that the caller asks for a frame.
    #[must_use = "a listener waits for a frame"]
    pub fn set_real_time(&self, real_time: bool) -> bool {
        self.root.set_real_time(real_time)
    }

    /// Read the times of the presentation's frames from `times`
    /// ([`AnimationRegistry::screen_time`]).
    pub fn set_screen_time(&self, times: Rc<dyn ScreenTime>) {
        self.root.set_screen_time(times);
    }

    /// Tells those that listen to the pace of a change [`set_real_time`](Self::set_real_time) made
    /// since they were told last, inside `retirement`.
    pub fn tell_pace_with_recovery(&self, retirement: &mut RecoveryScope<'_>) {
        self.root.tell_pace_due(retirement);
    }

    /// Read the ratio from `ratio`, the one cell the presentation stores it in
    /// (ADR-0415 §3), in place of the driver's own: every write to that cell,
    /// by whichever owner makes it, is the ratio the registry answers at its
    /// next read. The value the driver held before is dropped.
    pub fn share_device_pixel_ratio(&self, ratio: Rc<Cell<DevicePixelRatio>>) {
        self.root.share_device_pixel_ratio(ratio);
    }

    /// Advance the registry's live controllers, and its attached registries',
    /// to `tick`.
    ///
    /// A fresh run anchors on its first observed frame. Registration migration
    /// preserves its last sampled elapsed time. Moving a child subtree to another
    /// root also re-anchors on its first delivered frame, without replacing runs.
    /// Reattaching under the same root retains the existing absolute anchors.
    /// Older ticks from the same root hold at the registry's last accepted time;
    /// stopped and disposed kernels are skipped. A registry attached under
    /// another and ticked here keeps the clock authority of its live parent
    /// chain.
    ///
    /// State borrows end before sampling user curves or delivering callbacks.
    /// A listener may release or dispose its [owning controller](crate::DrivenController)
    /// during the walk. A later registration withdrawn by that listener is
    /// skipped, while other live controllers remain deliverable.
    ///
    /// Admissions made during this call first tick on the next call. Restarting
    /// an already visited controller also waits for the next call; starting a
    /// resident controller that has not yet been visited can sample this frame.
    /// Registration identities are never reused, so withdrawing and re-admitting
    /// a kernel cannot give the replacement an earlier turn in the current walk.
    ///
    /// Child registries admitted at entry tick before the registry's controllers.
    /// Muting is rechecked between controller samples, so muting during delivery
    /// stops the remaining samples. Ancestor mute gates apply to nested registries.
    ///
    /// # Panics
    /// A controller or child-registry failure leaves healthy frame peers
    /// deliverable. The walk resumes its first failure after those peers tick,
    /// preserving that failure through callback and capture retirement.
    pub fn tick_all(&self, tick: &FrameTick) {
        self.root.tick_all(tick);
    }

    /// [`tick_all`](Self::tick_all) under the presentation's own failure
    /// custody: a failure joins `recovery` instead of resuming here, so the
    /// runtime chooses its publication and report from the captured
    /// provenance. No live peer or admitted delivery is lost on failure.
    pub fn tick_all_with_recovery(&self, tick: &FrameTick, recovery: &mut RecoveryScope<'_>) {
        self.root.tick_all_with_recovery(tick, recovery);
    }

    /// Permanently close the registry and every attached descendant.
    ///
    /// Seats, parent links and frame hooks are withdrawn, and controller kernels
    /// refuse new runs before this returns. Saved handles cannot revive admission.
    /// Closing an attached registry also withdraws its seat from its parent.
    /// Cancellation callbacks and outgoing capture retirement are deferred to the
    /// returned receipt; a repeated close is an empty retirement.
    pub fn prepare_close(&self) -> AnimationRegistryRetirement {
        self.root.prepare_close()
    }
}

impl fmt::Debug for AnimationRegistryDriver {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AnimationRegistryDriver")
            .field("root", &self.root)
            .finish()
    }
}
