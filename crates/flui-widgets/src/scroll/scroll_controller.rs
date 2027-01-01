//! `ScrollController` — the user-facing handle for reading and driving scroll
//! position.
//!
//! A `ScrollController` is cheaply cloneable: every clone shares the same
//! owner-local state via an `Rc`. The attached `Scrollable`'s gesture
//! handling moves the position through the controller's writer;
//! `AnimatedView`'s listenable subscription on the same position observes
//! changes.
//!
//! # Handle and position
//!
//! The split is two types — `ScrollController` (this one) as the user-facing
//! handle, and [`flui_rendering::view::ScrollPosition`] as the shared,
//! `RenderViewport`-consumable state it wraps — and a controller is restricted
//! to exactly one position (multi-position attach/detach is deferred).
//!
//! The controller makes its position and keeps the position's one
//! [`ScrollOffsetWriter`]: no other handle can move the offset. Application
//! code asks for motion with [`ScrollController::jump_to`] and
//! [`ScrollController::animate_to`], which the attached
//! [`Scrollable`](super::Scrollable) runs through the nested scroll channel
//! (ADR-0209 §3); every other write is the scrollable's own, made for the
//! input it handles.
//!
//! # Deferred (v1)
//!
//! - Multiple attached positions (one controller → many scrollables).
//!
//! # Programmatic motion
//!
//! [`ScrollController::animate_to`] queues a `PendingScrollCommand` — a
//! private, owner-local cell — rather than driving a ticker itself: the
//! controller has no `AnimationController` of its own to animate with.
//! `Scrollable`'s `ScrollableState` (`scrollable.rs`) already owns one (the
//! vsync-registered fling controller its module docs describe) and services
//! the queued command from a listener on this controller's notify. A user
//! grab (the drag's `on_start`) cancels the run for free, since it `stop()`s that
//! same controller; [`jump_to`](ScrollController::jump_to) cancels through a
//! SECOND path as well — a `stop` hook installed the same way — which fires
//! even when `jump_to` writes a pixel value equal to the current one and so
//! notifies nothing at all (a jump cancels whatever activity owns the position
//! unconditionally and synchronously, even when the value doesn't change).
//!
//! **Requests during a pass.** A `jump_to` made while a pass of the nested
//! scroll channel runs through the attached scrollable (from a participant,
//! a position listener or a motion hook) takes neither path at once: it is
//! recorded in the same slot as `PendingScrollCommand::JumpTo`, so it and an
//! `animate_to` supersede each other in call order, and the scrollable
//! applies the latest when the outermost pass returns (ADR-0209 §3). A jump
//! still waiting when the scrollable lets go of the controller is written.
//!
//! **No completion future.** There is no widget-level async gate to await
//! from `build`/event-handler code, so `animate_to` returns
//! nothing — a caller cannot observe when the run finishes short of polling
//! [`ScrollController::pixels`] or watching [`ScrollController::listenable`].
//! Replacement commits the incoming command before retiring the outgoing
//! curve outside the cell's borrow. Delivery and retirement share first-failure
//! custody. A jump publishes its pixels before displaced pending curve destruction;
//! a command admitted by that destruction remains newer than the jump.
//!
//! # Content-dimension feedback
//!
//! `update_dimensions` is the explicit, out-of-frame extent write a caller
//! (typically a test, or code running outside the render pipeline) uses to
//! seed extents before anything has laid out. When a `Scrollable`/`Viewport`
//! is wired with [`ScrollController::position`] instead, `RenderViewport`'s
//! own layout writes extents into the *same* shared [`ScrollPosition`]
//! directly — see that type's docs for the coalesced post-frame flush that
//! replaces a synchronous notify from inside layout.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use flui_animation::{Animation, AnimationController, AnimationRunFuture, MotionSpec, SharedCurve};
use flui_foundation::panic::FirstPanic;
use flui_foundation::{Listenable, MutatedDuringBuild};
use flui_interaction::pointer::EventPropagation;
use flui_platform::input::pointer::ScrollEvent;
use flui_rendering::view::{OffsetWriteCause, ScrollOffsetWriter, ScrollPosition, ViewportOffset};

/// A scrollable's handler for a wheel or trackpad tick.
pub(crate) type WheelHandler = Rc<dyn Fn(&ScrollEvent) -> EventPropagation>;

/// A scroll view's wheel handling, reachable from a bar over it. The scroll
/// view keeps one port for its life and puts its current handler in it on
/// each build.
#[derive(Default)]
pub(crate) struct WheelPort {
    handler: RefCell<Option<WheelHandler>>,
}

impl std::fmt::Debug for WheelPort {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WheelPort")
            .field("open", &self.handler.borrow().is_some())
            .finish()
    }
}

impl WheelPort {
    /// Put `handler` in the port, or close it with `None`.
    pub(crate) fn set(&self, handler: Option<WheelHandler>) {
        let replaced = self.handler.replace(handler);
        // The replaced handler's captures drop with nothing borrowed.
        drop(replaced);
    }

    /// Hand `event` to the scroll view; a closed port lets it go on.
    pub(crate) fn claim(&self, event: &ScrollEvent) -> EventPropagation {
        let handler = self.handler.borrow().clone();
        handler.map_or(EventPropagation::Continue, |handler| handler(event))
    }
}
/// What the mounted `Scrollable` a controller serves lends it, installed and
/// removed together; the installer is recognised by the `Rc` it installed.
pub(crate) struct ScrollableHooks {
    /// Stops the run the scrollable drives, synchronously — see
    /// [`ScrollController`]'s `hooks` field docs.
    pub(crate) stop: Box<dyn Fn()>,
    /// Routes a jump through the scrollable's chain as a programmatic step
    /// (ADR-0209 §3). Returns `false` when it could not, and the controller
    /// writes the position itself.
    pub(crate) jump: Box<dyn Fn(f64) -> bool>,
    /// Whether a pass of the nested scroll channel runs through the
    /// scrollable now: a programmatic request then waits in the command slot
    /// until the pass returns (ADR-0209 §3).
    pub(crate) in_pass: Box<dyn Fn() -> bool>,
    /// The offset the run the scrollable drives takes the position to, if it knows one.
    pub(crate) heading: Box<dyn Fn() -> Option<f64>>,
    /// Where the window shows the content, which a late frame leaves behind it (ADR-0639 §6).
    pub(crate) on_screen: Box<dyn Fn() -> Option<f64>>,
    /// The build phase of the UI runtime the scrollable builds in: while it
    /// builds, `jump_to` and `animate_to` refuse (ADR-0074 §5.2).
    pub(crate) build_phase: flui_foundation::BuildPhase,
    /// The scrollable's wheel handling, for a scrollbar the wheel reaches
    /// instead of the content.
    pub(crate) wheel: Rc<WheelPort>,
}

// ---------------------------------------------------------------------------
// Pending command — the animate_to/jump_to <-> ScrollableState handoff
// ---------------------------------------------------------------------------

/// A command queued by [`ScrollController::animate_to`]/[`jump_to`](ScrollController::jump_to)
/// for `ScrollOwner::service_pending_command` to act on, called from
/// `ScrollableState`'s notify-triggered command listener
/// (`scrollable.rs`).
///
/// One slot, not a queue: a later command always supersedes an earlier,
/// not-yet-serviced one: a jump cancels whatever activity (ballistic or driven)
/// is currently running, and a second `animate_to` replaces the first.
pub(super) enum PendingScrollCommand {
    /// Drive the fling controller through a curve/duration tween to
    /// `target_pixels` (already clamped to `[min_scroll_extent,
    /// max_scroll_extent]` by [`ScrollController::animate_toward`]).
    AnimateTo {
        target_pixels: f64,
        /// The offset the run goes to once the content reaches so far: `target_pixels`, or an offset
        /// past the end it is clamped to.
        asked_pixels: f64,
        duration: Duration,
        curve: SharedCurve,
    },
    /// A jump asked while a pass of the attached scrollable's chain ran:
    /// clamped to the extents when it lands.
    JumpTo { target_pixels: f64 },
    /// Stop whatever is currently driving the fling controller — `jump_to`
    /// supersedes any pending or in-flight `animate_to`.
    Cancel,
}

/// Extents [`ScrollController::update_dimensions`] refuses: a value that is
/// not finite, a negative viewport length, or a minimum past the maximum.
#[derive(Debug, Clone, Copy, PartialEq, thiserror::Error)]
#[error(
    "scroll extents must be finite, ordered and over a viewport length of at least zero: \
     viewport {viewport_dimension}, min {min_scroll_extent}, max {max_scroll_extent}"
)]
#[non_exhaustive]
pub struct InvalidExtents {
    /// The refused viewport length.
    pub viewport_dimension: f64,
    /// The refused smallest extent.
    pub min_scroll_extent: f64,
    /// The refused largest extent.
    pub max_scroll_extent: f64,
}

#[derive(Default)]
struct CommandSlot {
    pending: Option<PendingScrollCommand>,
    // A live admission keeps its identity even after the widget takes its
    // command. Pointer identity cannot wrap or alias another live admission.
    authority: Option<Rc<()>>,
}

// ---------------------------------------------------------------------------
// Public handle
// ---------------------------------------------------------------------------

/// A shared, cheaply-cloneable handle to a scroll position.
///
/// All clones point to the same underlying position and its one writer.
/// The [`Scrollable`](super::Scrollable) a controller is attached to moves
/// the position for the input it handles; application code requests motion
/// with [`jump_to`](Self::jump_to) and [`animate_to`](Self::animate_to). A
/// subscription to [`listenable`](Self::listenable) hears every change.
///
/// # Creating a controller
///
/// ```rust
/// use flui_widgets::{ScrollController, ScrollView, SingleChildScrollView, SizedBox};
///
/// let controller = ScrollController::new();
/// let view = SingleChildScrollView::new()
///     .controller(controller.clone())
///     .child(SizedBox::new(300.0, 1400.0));
/// ```
///
/// # Reading the position
///
/// ```rust
/// # use flui_widgets::ScrollController;
/// # let controller = ScrollController::new();
/// let offset_pixels = controller.pixels();
/// let scrollable_range = controller.max_scroll_extent() - controller.min_scroll_extent();
/// ```
#[derive(Clone)]
pub struct ScrollController {
    position: ScrollPosition,
    /// The position's one writer, shared by this controller's clones and
    /// reached only from the scroll module: the attached scrollable's owner
    /// writes through it, and the controller itself when no owner can.
    writer: Rc<ScrollOffsetWriter>,
    /// The latest unserviced command, shared only within the owning UI lane.
    /// Replacement moves outgoing ownership beyond the cell borrow.
    pending_command: Rc<RefCell<CommandSlot>>,
    /// The hooks `ScrollableState::init_state` installs (mirroring
    /// `ScrollPosition::set_flush_handle`'s install lifecycle). Their `stop`
    /// closes over the fling `AnimationController` to call `stop()` on it
    /// immediately: an equal-pixel jump does not notify position listeners,
    /// so its pending cancellation would otherwise wait for another position
    /// change, and the hook stops the live driver synchronously even for that
    /// equal-pixel jump.
    hooks: Rc<RefCell<Option<Rc<ScrollableHooks>>>>,
}

impl std::fmt::Debug for ScrollController {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let has_pending_command = self.pending_command.borrow().pending.is_some();
        let attached = self.hooks.borrow().is_some();
        f.debug_struct("ScrollController")
            .field("position", &self.position)
            .field("has_pending_command", &has_pending_command)
            .field("attached", &attached)
            .finish_non_exhaustive()
    }
}

impl Default for ScrollController {
    fn default() -> Self {
        Self::new()
    }
}

impl ScrollController {
    /// Create a new controller at pixel offset 0.0 with no known extents.
    ///
    /// Call [`update_dimensions`](Self::update_dimensions) once the viewport's
    /// layout is known (typically done by the enclosing `Scrollable`), or
    /// wire [`position`](Self::position) into a `Scrollable`/`Viewport` so
    /// `RenderViewport`'s own layout feeds extents back automatically.
    #[must_use]
    pub fn new() -> Self {
        Self::with_initial_scroll_offset(0.0)
    }

    /// The position's one writer. Only the scroll module reaches it: the
    /// owner of an attached scrollable writes through it for the input it
    /// handles, and every other module asks through
    /// [`jump_to`](Self::jump_to) or [`animate_to`](Self::animate_to).
    pub(super) fn writer(&self) -> &ScrollOffsetWriter {
        &self.writer
    }

    /// The installed hooks, cloned out of their cell: calling one may
    /// re-enter the controller and replace them.
    fn hooks(&self) -> Option<Rc<ScrollableHooks>> {
        self.hooks.borrow().clone()
    }

    /// The offset the position is on its way to: what a command that waits asks for, the target of
    /// the run under way, or the offset it is at. A fling, whose end its physics finds, counts as
    /// being where it is.
    pub(super) fn heading(&self) -> f64 {
        self.bound_for().map_or(self.pixels(), |target| {
            target.clamp(self.min_scroll_extent(), self.max_scroll_extent())
        })
    }

    /// The offset a command that waits asks for, or the target of the run under way; `None`
    /// where nothing takes the position anywhere it can name.
    pub(super) fn bound_for(&self) -> Option<f64> {
        let asked = match &self.pending_command.borrow().pending {
            Some(
                PendingScrollCommand::AnimateTo { target_pixels, .. }
                | PendingScrollCommand::JumpTo { target_pixels },
            ) => Some(*target_pixels),
            Some(PendingScrollCommand::Cancel) | None => None,
        };
        asked.or_else(|| (self.hooks()?.heading)())
    }

    /// The offset the window shows the content at: [`pixels`](Self::pixels), or where a run that is
    /// late for its frame has taken it since.
    pub(super) fn pixels_on_screen(&self) -> f64 {
        self.hooks()
            .and_then(|hooks| (hooks.on_screen)())
            .unwrap_or_else(|| self.pixels())
    }

    /// The wheel handling of the scrollable this controller is attached to:
    /// where a wheel tick over a scrollbar of it goes.
    pub(crate) fn wheel_port(&self) -> Option<Rc<WheelPort>> {
        self.hooks().map(|hooks| Rc::clone(&hooks.wheel))
    }

    /// Takes `page` for the one a viewport squeezed to nothing opens on, and tells who follows the
    /// position. Answers whether the viewport is squeezed so.
    pub(super) fn take_page_while_collapsed(&self, page: f64) -> Result<bool, MutatedDuringBuild> {
        let Some(before) = self.position.cached_page() else {
            return Ok(false);
        };
        self.check_build()?;
        let is_taken = self.position.set_cached_page_while_collapsed(page);
        // Said once: a listener may ask for the same page again.
        if is_taken && before.to_bits() != page.to_bits() {
            self.writer.notify();
        }
        Ok(is_taken)
    }

    /// Refuse a mutation while the attached scrollable's UI runtime builds.
    pub(super) fn check_build(&self) -> Result<(), MutatedDuringBuild> {
        MutatedDuringBuild::check(
            self.hooks()
                .is_some_and(|hooks| hooks.build_phase.is_building()),
            "ScrollController",
        )
    }

    /// Create a new controller pre-seeded at `initial_scroll_offset` pixels,
    /// before any layout has committed extents.
    ///
    /// The value seeds the position and is **not** clamped here — extents
    /// are unknown until the first layout — so the first
    /// `apply_content_dimensions` call a `Scrollable`/`Viewport` in
    /// [`position`](Self::position) mode commits during layout brings it into
    /// `[min_scroll_extent, max_scroll_extent]`. A NaN is zero.
    #[must_use]
    pub fn with_initial_scroll_offset(initial_scroll_offset: f64) -> Self {
        let (position, writer) = ScrollPosition::with_writer(initial_scroll_offset);
        Self {
            position,
            writer: Rc::new(writer),
            pending_command: Rc::new(RefCell::new(CommandSlot::default())),
            hooks: Rc::new(RefCell::new(None)),
        }
    }

    // -- Reads ---------------------------------------------------------------

    /// Current scroll offset in logical pixels.
    #[must_use]
    pub fn pixels(&self) -> f64 {
        self.position.pixels()
    }

    /// The minimum allowed pixel value (typically 0.0).
    #[must_use]
    pub fn min_scroll_extent(&self) -> f64 {
        self.position.min_scroll_extent()
    }

    /// The maximum allowed pixel value (content length − viewport length).
    #[must_use]
    pub fn max_scroll_extent(&self) -> f64 {
        self.position.max_scroll_extent()
    }

    /// Length of the visible window along the scroll axis in logical pixels.
    /// `0.0` until [`update_dimensions`](Self::update_dimensions) is called
    /// (or, in `position` mode, until the first layout commits it).
    #[must_use]
    pub fn viewport_dimension_pixels(&self) -> f64 {
        self.position.viewport_dimension()
    }

    /// Total scrollable range = `max_scroll_extent - min_scroll_extent`.
    #[must_use]
    pub fn scroll_extent(&self) -> f64 {
        self.max_scroll_extent() - self.min_scroll_extent()
    }

    // -- Requests ------------------------------------------------------------

    /// Jump to `pixels`, clamped to `[min_scroll_extent, max_scroll_extent]`
    /// when the jump lands. Notifies listeners on a real change; does not
    /// animate. A target that is not finite is dropped, with a diagnostic,
    /// and replaces nothing.
    ///
    /// Outside a scroll pass the jump lands before this returns. From inside
    /// one (a nested scroll participant, a position listener, a motion hook
    /// of the attached scrollable's chain) it is recorded and lands when the
    /// outermost pass on that chain returns, before the dispatch that ran it
    /// returns; until then [`pixels`](Self::pixels) reads the old offset. A
    /// later `jump_to` or [`animate_to`](Self::animate_to) replaces a jump
    /// that has not landed yet.
    ///
    /// When it lands it ends the run the scrollable drives (a fling, a
    /// settle, an animation) `Preempted`, synchronously and even when the
    /// offset does not change, never a contact or key still held, and moves
    /// the offset as one `Programmatic` step of a sequence of its own.
    ///
    /// # Errors
    ///
    /// [`MutatedDuringBuild`] while the attached scrollable's UI runtime is
    /// building; nothing is replaced and the offset is unchanged.
    pub fn jump_to(&self, pixels: f64) -> Result<(), MutatedDuringBuild> {
        self.check_build()?;
        self.jump(pixels);
        Ok(())
    }

    /// [`jump_to`](Self::jump_to) for a widget of the scroll module that
    /// moves the position from its own lifecycle, which may run while the
    /// scrollable's runtime builds: an anchored drag resting on an anchor as
    /// it lets go of the controller.
    pub(super) fn jump(&self, pixels: f64) {
        if !pixels.is_finite() {
            tracing::warn!(
                pixels,
                "a scroll jump to a target that is not finite was dropped"
            );
            return;
        }
        if self.hooks().is_some_and(|hooks| (hooks.in_pass)()) {
            let mut failure = FirstPanic::new();
            let (_, retired) = self.replace_pending_command(PendingScrollCommand::JumpTo {
                target_pixels: pixels,
            });
            failure.retire(retired);
            failure.resume();
            return;
        }
        let clamped = pixels.clamp(self.min_scroll_extent(), self.max_scroll_extent());
        let mut failure = FirstPanic::new();
        let (authority, retired) = self.replace_pending_command(PendingScrollCommand::Cancel);
        // Stopping can synchronously reenter through the driver's listeners.
        if let Some(hooks) = self.hooks() {
            failure.contain(|| (hooks.stop)());
            failure.retire(hooks);
        }
        let current = self
            .pending_command
            .borrow()
            .authority
            .as_ref()
            .is_some_and(|current| Rc::ptr_eq(current, &authority));
        if current {
            // The stop may have replaced the hooks: the jump goes through
            // whatever is installed now.
            // With no owner to step it through a chain, the controller
            // writes the clamped target itself.
            let writer = &self.writer;
            match self.hooks() {
                Some(hooks) => {
                    failure.contain(|| {
                        if !(hooks.jump)(clamped) {
                            writer.set_pixels(clamped, OffsetWriteCause::Programmatic);
                        }
                    });
                    failure.retire(hooks);
                }
                None => {
                    failure.contain(|| writer.set_pixels(clamped, OffsetWriteCause::Programmatic));
                }
            }
        }
        // Pixel publication precedes pending-curve destruction, so a newer jump
        // or animation cannot be overwritten by this jump's accepted tail.
        failure.retire(retired);
        failure.resume();
    }

    /// Say the content by another offset, in a range that ends at `max_scroll_extent`
    /// ([`ScrollOffsetWriter::restate`]). A motion in flight ends, since its offsets mean
    /// nothing now, and a command that waits is dropped; both after the new offset is in place.
    pub(super) fn restate(&self, pixels: f64, max_scroll_extent: f64) {
        let mut failure = FirstPanic::new();
        let waiting = self.take_pending_command();
        failure.contain(|| self.writer.restate(pixels, max_scroll_extent));
        if let Some(hooks) = self.hooks() {
            failure.contain(|| (hooks.stop)());
            failure.retire(hooks);
        }
        failure.retire(waiting);
        failure.resume();
    }

    /// Animate the scroll offset from its current value to `target_pixels`
    /// over `duration`, easing through `curve` — clamped to
    /// `[min_scroll_extent, max_scroll_extent]`, same as [`jump_to`](Self::jump_to).
    ///
    /// Any activity currently driving the position — a
    /// ballistic fling, or an earlier `animate_to` — is interrupted, and the
    /// new run starts from wherever the position currently sits. A user grab
    /// (`Scrollable`'s drag `on_start`) cancels the run for free, since it
    /// stops the very `AnimationController` this drives — see this module's
    /// docs and `scrollable.rs`.
    ///
    /// `duration == Duration::ZERO` jumps immediately via
    /// [`jump_to`](Self::jump_to) instead of scheduling a zero-length
    /// animation: animating needs a positive duration, and panicking on a public
    /// entry point is not this crate's contract (`docs/PANIC-POLICY.md`), so a
    /// zero duration falls back gracefully.
    ///
    /// # Tolerance short-circuit
    ///
    /// `ScrollController` is deliberately physics-agnostic (see this module's
    /// docs), so there is no physics-derived tolerance for "close enough to
    /// jump instead". Exact equality short-circuits only while at rest,
    /// which skips the queued-command round-trip's one-frame delay for the
    /// common "already there" case, but still queues (and pays that one frame)
    /// for a target merely *close* to, but not exactly at, the current
    /// position.
    ///
    /// See this module's docs for why this returns no completion future.
    ///
    /// # Errors
    ///
    /// [`MutatedDuringBuild`] while the attached scrollable's UI runtime is
    /// building; no command is queued.
    pub fn animate_to(
        &self,
        target_pixels: f64,
        duration: Duration,
        curve: SharedCurve,
    ) -> Result<(), MutatedDuringBuild> {
        let asked = if target_pixels.is_finite() {
            target_pixels.clamp(self.min_scroll_extent(), self.max_scroll_extent())
        } else {
            target_pixels
        };
        self.animate_toward(asked, duration, curve)
    }

    /// [`animate_to`](Self::animate_to) for an offset the content has, or is short of: the run ends at
    /// the end of the content, and at `asked_pixels` where the content grows to hold it meanwhile.
    pub(super) fn animate_toward(
        &self,
        asked_pixels: f64,
        duration: Duration,
        curve: SharedCurve,
    ) -> Result<(), MutatedDuringBuild> {
        self.check_build()?;
        if !asked_pixels.is_finite() {
            tracing::warn!(
                target_pixels = asked_pixels,
                "a scroll animation to a target that is not finite was dropped"
            );
            return Ok(());
        }
        if duration.is_zero() {
            self.jump(asked_pixels);
            return Ok(());
        }
        let target = asked_pixels.clamp(self.min_scroll_extent(), self.max_scroll_extent());
        if target == self.pixels() && !self.position.is_scrolling() {
            // Already resting there: jump (a no-op write, since the value doesn't
            // change) rather than queuing a command whose own servicing
            // would just reach `AnimationController::retarget`'s identical
            // "already at target" fast path one frame later. A moving position
            // instead retains its velocity and brakes through retarget.
            self.jump(target);
            return Ok(());
        }
        let mut failure = FirstPanic::new();
        let (_, retired) = self.replace_pending_command(PendingScrollCommand::AnimateTo {
            target_pixels: target,
            asked_pixels,
            duration,
            curve,
        });
        failure.retire(retired);
        // The attached scrollable services the slot when the position
        // notifies.
        let writer = &self.writer;
        failure.contain(|| writer.notify());
        failure.resume();
        Ok(())
    }

    /// Update the scroll extents and viewport dimension, then notify
    /// listeners exactly once, changed or not.
    ///
    /// This is the explicit, out-of-frame extent write for callers that
    /// don't route through `RenderViewport`'s own layout (tests, and manual
    /// wiring). When this controller's [`position`](Self::position) is
    /// injected into a `Scrollable`/`Viewport`, layout reports extents
    /// through the same shared position directly — see [`ScrollPosition`]'s
    /// docs for that coalesced-flush path.
    ///
    /// This method's own `apply_viewport_dimension`/`apply_content_dimensions`
    /// calls can themselves mark the position dirty and queue a coalesced
    /// flush (if a flush handle happens to be installed — e.g. this
    /// controller is also wired into a `Scrollable`). The writer's
    /// [`notify`](ScrollOffsetWriter::notify) consumes that queued flush's
    /// dirty state first, so it becomes a no-op instead of firing a second,
    /// redundant notification once the frame completes.
    ///
    /// # Arguments
    ///
    /// * `viewport_dimension_pixels` — viewport length along the scroll axis.
    /// * `min_scroll_extent` — smallest reachable pixel value (typically 0.0).
    /// * `max_scroll_extent` — largest reachable pixel value without
    ///   overscroll (≥ `min_scroll_extent`; equal when the content fits in the
    ///   viewport and scrolling is a no-op).
    ///
    /// # Errors
    ///
    /// [`InvalidExtents`] when a value is not finite, the viewport length is
    /// negative or `min_scroll_extent > max_scroll_extent`; the position is
    /// left as it was and nothing is notified.
    ///
    /// # Examples
    ///
    /// ```
    /// use flui_widgets::ScrollController;
    ///
    /// let controller = ScrollController::new();
    /// controller.update_dimensions(300.0, 0.0, 700.0)?;
    /// assert_eq!(controller.max_scroll_extent(), 700.0);
    /// assert!(controller.update_dimensions(300.0, 700.0, 0.0).is_err());
    /// assert_eq!(controller.max_scroll_extent(), 700.0);
    /// # Ok::<(), flui_widgets::InvalidExtents>(())
    /// ```
    pub fn update_dimensions(
        &self,
        viewport_dimension_pixels: f64,
        min_scroll_extent: f64,
        max_scroll_extent: f64,
    ) -> Result<(), InvalidExtents> {
        let valid = viewport_dimension_pixels.is_finite()
            && viewport_dimension_pixels >= 0.0
            && min_scroll_extent.is_finite()
            && max_scroll_extent.is_finite()
            && min_scroll_extent <= max_scroll_extent;
        if !valid {
            return Err(InvalidExtents {
                viewport_dimension: viewport_dimension_pixels,
                min_scroll_extent,
                max_scroll_extent,
            });
        }
        let mut position = self.position.clone();
        // Both write straight into the shared state (and clamp `pixels` to
        // the new range, same as before); the writer's `notify` below is
        // what makes this synchronous instead of the coalesced layout flush.
        let _ = position.apply_viewport_dimension(viewport_dimension_pixels);
        let _ = position.apply_content_dimensions(min_scroll_extent, max_scroll_extent);
        self.writer.notify();
        Ok(())
    }

    /// The shared [`ScrollPosition`] backing this controller.
    ///
    /// Inject this into a `Scrollable`/`Viewport`'s `.position(...)` builder
    /// so `RenderViewport` lays out at the offset this controller's writer
    /// moves and reports its committed content extents into the same state
    /// this controller reads. The position reads and subscribes; it cannot
    /// scroll.
    #[must_use]
    pub fn position(&self) -> ScrollPosition {
        self.position.clone()
    }

    /// Put the offset at `pixels`, unclamped and outside the nested scroll
    /// channel, in a test: for a starting state no input reaches and keeps,
    /// such as a bouncing list resting past its edge. Every other offset
    /// comes from input or from [`jump_to`](Self::jump_to) and
    /// [`animate_to`](Self::animate_to).
    #[cfg(any(test, feature = "testing"))]
    pub fn place_for_test(&self, pixels: f64) {
        self.writer
            .set_pixels(pixels, OffsetWriteCause::Programmatic);
    }

    // -- animate_to servicing (ScrollableState only) --------------------------

    /// Installs (or replaces) the hooks `jump_to` calls — see the `hooks`
    /// field's doc for why the synchronous stop exists alongside
    /// `PendingScrollCommand::Cancel` rather than instead of it. Idempotent:
    /// safe to call from `init_state` AND `did_update_view` (a controller
    /// swap must move the hooks onto the NEW controller), mirroring
    /// `ScrollPosition::set_flush_handle`'s own re-install tolerance.
    pub(crate) fn attach_hooks(&self, hooks: Rc<ScrollableHooks>) {
        let retired = self.hooks.replace(Some(hooks));
        drop(retired);
    }

    /// Detach only the hooks this owner installed. A later attachment may
    /// have replaced them on the same shared controller.
    pub(crate) fn detach_hooks(&self, owned: &Rc<ScrollableHooks>) -> bool {
        let retired = {
            let mut hooks = self.hooks.borrow_mut();
            if hooks
                .as_ref()
                .is_some_and(|current| Rc::ptr_eq(current, owned))
            {
                hooks.take()
            } else {
                None
            }
        };
        let removed = retired.is_some();
        drop(retired);
        removed
    }

    /// Overwrites the pending-command slot — a later command always
    /// supersedes an earlier, not-yet-serviced one.
    fn replace_pending_command(
        &self,
        command: PendingScrollCommand,
    ) -> (Rc<()>, Option<PendingScrollCommand>) {
        let authority = Rc::new(());
        let retired = {
            let mut slot = self.pending_command.borrow_mut();
            slot.authority = Some(Rc::clone(&authority));
            slot.pending.replace(command)
        };
        (authority, retired)
    }

    /// Takes (and clears) the pending command, if any.
    pub(super) fn take_pending_command(&self) -> Option<PendingScrollCommand> {
        self.pending_command.borrow_mut().pending.take()
    }

    /// Whether a command waits to be serviced.
    pub(super) fn has_pending_command(&self) -> bool {
        self.pending_command.borrow().pending.is_some()
    }

    /// The attached `Scrollable` lets go of this controller
    /// (`ScrollableState::dispose`, or a swap to another controller): an
    /// `animate_to` or cancel it did not service yet is dropped, so it does
    /// not resurface against a different `ScrollableState` the controller is
    /// attached to later. A jump that waited for a pass is an accepted
    /// target and is written, clamped, with no owner left.
    pub(crate) fn retire_pending_command(&self) {
        let pending = self.take_pending_command();
        if let Some(PendingScrollCommand::JumpTo { target_pixels }) = &pending {
            let target = target_pixels.clamp(self.min_scroll_extent(), self.max_scroll_extent());
            self.writer
                .set_pixels(target, OffsetWriteCause::Programmatic);
        }
    }

    /// Consume already-admitted command work outside the pending-slot guard,
    /// against `fling` — the same `AnimationController` a `Scrollable`'s
    /// ballistic runs drive. The attached scrollable's owner calls this from
    /// its notify-triggered command listener, so a command queued by
    /// `animate_to`/`jump_to` is serviced on the notify that follows it.
    ///
    /// Returns the run an `animate_to` started, while it moves; the owner
    /// raises the scroll activity for it.
    pub(super) fn service_command(
        &self,
        command: PendingScrollCommand,
        fling: &AnimationController,
    ) -> Option<AnimationRunFuture> {
        match command {
            PendingScrollCommand::AnimateTo {
                target_pixels,
                duration,
                curve,
                ..
            } => {
                if !target_pixels.is_finite() {
                    return None;
                }
                // External position writes can leave the driver behind. Sync
                // those writes, but keep a current driver's published velocity
                // and frame origin when interrupting its existing motion.
                let pixels = self.pixels();
                if fling.value() != pixels {
                    let _ = fling.set_value(pixels);
                }
                // Rejected or synchronously settled motion returns no run:
                // the owner raises the scroll activity only for a run that
                // moves, which the fling controller's settle ends.
                let run = fling
                    .retarget(target_pixels, &MotionSpec::Curve { duration, curve })
                    .ok()
                    .filter(|_| fling.status().is_directional())?;
                Some(run)
            }
            PendingScrollCommand::JumpTo { target_pixels } => {
                // No owner can step it through a chain: stop the driver and
                // write the clamped target.
                let _ = fling.stop();
                let target =
                    target_pixels.clamp(self.min_scroll_extent(), self.max_scroll_extent());
                self.writer
                    .set_pixels(target, OffsetWriteCause::Programmatic);
                None
            }
            PendingScrollCommand::Cancel => {
                let _ = fling.stop();
                None
            }
        }
    }

    // -- Listenable bridge ---------------------------------------------------

    /// Return an `Rc<dyn Listenable>` pointing at the same shared position.
    ///
    /// Used by `Scrollable` when implementing `AnimatedView::listenable()` —
    /// the `Rc` upcast avoids an extra allocation and keeps all clones
    /// sharing a single notifier.
    ///
    /// While somebody listens, a list that coasts makes a frame at each refresh, so that each step is
    /// heard; while nobody does, the window draws it between frames that are further apart.
    #[must_use]
    pub fn listenable(&self) -> std::rc::Rc<dyn Listenable> {
        self.position.listenable()
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    // -- animate_to / service_pending_command --------------------------------

    /// Builds an unbounded fling-style `AnimationController` — the same
    /// shape `ScrollableState::create_state` constructs (`scrollable.rs`):
    /// a driven value is never clamped by the controller itself, only by
    /// `animate_to`'s own pre-clamp of the target.
    fn fling_stub() -> AnimationController {
        AnimationController::builder(Duration::from_millis(1))
            .debug_label("ScrollController.animate_to")
            .unbounded()
            .build()
    }

    /// `jump_to` snapshots its cancellation hook before calling it. Stopping
    /// a driver can synchronously invoke a status listener that jumps through
    /// the same handle; that call must find no outstanding controller borrow.
    ///
    /// The risky call runs on a background thread with a bounded
    /// `recv_timeout`: a real deadlock would hang forever, so this turns a
    /// regression into a fast, clean test failure instead of hanging the
    /// whole suite.
    #[test]
    fn jump_to_does_not_deadlock_when_its_stop_hook_reenters_jump_to() {
        use flui_animation::Animation;

        let (tx, rx) = std::sync::mpsc::channel();
        // Construct and drive all UI state on the worker's own thread. Only
        // the watchdog channel crosses threads.
        std::thread::spawn(move || {
            let controller = ScrollController::new();
            controller
                .update_dimensions(300.0, 0.0, 500.0)
                .expect("ordered extents");
            let fling = fling_stub();

            // Establish a genuine RUNNING state FIRST, before any listener/hook
            // is wired up — otherwise starting the run itself would trigger the
            // reentrant cascade below synchronously, on this (main) thread,
            // before the sanity check even runs. `fling_stub` is unbounded, so
            // `forward()` targets an infinite bound and is refused;
            // `animate_to` with a large finite target is the unbounded-safe
            // substitute.
            fling
                .animate_to(1_000_000.0, None)
                .expect("fling_stub is not disposed, animate_to() must succeed");
            assert!(
                fling.status().is_directional(),
                "sanity: animate_to() leaves the fling controller running, so the \
             stop() fired from jump_to's hook below is a genuine status \
             transition (not a no-op the listener would never see)"
            );

            // A status listener that re-enters `jump_to` on the SAME controller —
            // fires synchronously from inside `fling.stop()` (called by the
            // installed hook), on whichever thread calls it.
            let reentrant_controller = controller.clone();
            fling
                .listen_status(std::rc::Rc::new(move |_status| {
                    reentrant_controller
                        .jump_to(0.0)
                        .expect("no build is running");
                }))
                .forget();

            let hook_target = fling;
            controller.attach_hooks(Rc::new(ScrollableHooks {
                stop: Box::new(move || {
                    let _ = hook_target.stop();
                }),
                jump: Box::new(|_| false),
                in_pass: Box::new(|| false),
                heading: Box::new(|| None),
                on_screen: Box::new(|| None),
                build_phase: flui_foundation::BuildPhase::new(),
                wheel: Rc::default(),
            }));

            controller.jump_to(100.0).expect("no build is running");
            let _ = tx.send(());
        });

        assert!(
            rx.recv_timeout(Duration::from_secs(2)).is_ok(),
            "jump_to must not deadlock when its stop_hook synchronously \
             re-enters jump_to via a status listener — snapshot the hook \
             and release its storage before invocation"
        );
    }

    #[test]
    fn animate_to_non_finite_target_is_dropped_without_queuing() {
        let controller = ScrollController::new();
        controller.update_dimensions(300.0, 0.0, 1000.0).unwrap();
        let curve = SharedCurve::new(flui_animation::curves::LINEAR);
        controller
            .animate_to(f64::NAN, Duration::from_millis(200), curve)
            .expect("no build is running");
        assert!(
            controller.pending_command.borrow().pending.is_none(),
            "animate_to(NaN) must drop the target rather than queuing PendingScrollCommand::AnimateTo with NaN"
        );
    }
}
