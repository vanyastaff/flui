//! Composite tap-and-drag gesture recogniser.
//!
//! The recogniser arbitrates between two gesture outcomes for a single
//! primary pointer:
//!
//! - **Tap**: pointer up before crossing drag slop → fire
//!   `on_tap_down` / `on_tap_up`.
//! - **Drag**: pointer crosses drag slop before up → fire
//!   `on_drag_start` / `on_drag_update` / `on_drag_end`.
//!
//! Neither outcome reaches user code before the gesture arena has accepted
//! this recogniser: crossing drag slop *claims* the arena and the drag starts
//! on acceptance; a tap's up waits for the arena verdict (the binding's sweep
//! on pointer up, or a competitor releasing its hold) and fires on
//! acceptance. A loss after `on_tap_down` or mid-drag fires `on_cancel`.
//!
//! Every outcome carries a **consecutive tap count**: `1` for an isolated
//! contact, `2` for a contact that lands within the double-tap timeout and
//! slop of the previous completed tap, `3` for the next, and so on — what a
//! text field needs to select a word on a double click and a line on a triple
//! click, and to extend that selection by dragging.
//!
//! # When to use
//!
//! Use this recogniser when a single widget should react to *both* a
//! quick tap and a drag. Examples include text-selection handles
//! (a canonical use), draggable list items with tap-to-select
//! semantics, and map pins (tap to inspect, drag to reposition).
//!
//! # Example
//!
//! ```rust
//! use flui_interaction::{gesture::{GestureArena, TapAndDragGestureRecognizer}};
//!
//! let recogniser = TapAndDragGestureRecognizer::builder(GestureArena::new())
//!     .on_tap_up(|details| { let _ = details.consecutive_tap_count; })
//!     .on_drag_update(|details| { let _ = details.local_position; })
//!     .build();
//! ```

use crate::containment::keep_first;
use flui_platform::input::capabilities::PointerKindSet;
use std::{
    cell::RefCell,
    rc::{Rc, Weak},
};

use flui_foundation::geometry::Offset;
use smallvec::SmallVec;
use web_time::Instant;

use super::{
    ArenaMembership, CancelOutcome, ContactEnd, PrimaryContact,
    callback_containment::{finish_containment, invoke_callback, retire_callbacks},
    recognizer::{
        EventTimeline, GestureRecognizer, event_time, is_primary_down, motion_history,
        position_in_frame, slop_travel,
    },
};
use crate::gesture::observer::GestureContest;
use crate::{
    containment::{FirstPanic, caught},
    events::{PointerEvent, PointerEventExt, PointerKind},
    gesture::arena::{
        GestureArenaEntry, GestureArenaMember, GestureDisposition, MotionRole, SweepModel,
    },
    gesture::settings::{GestureSettings, GestureSettingsProvider},
    gesture::{ContactPosition, PublishedMove, PublishedPosition, Velocity, VelocityTracker},
    ids::PointerId,
    pointer::PointerDispatch,
};
use flui_platform::input::pointer::DeviceId;

// ============================================================================
// Details types
// ============================================================================

/// Position, kind and consecutive-tap-count details for tap-down.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct TapDragDownDetails {
    /// Global position where pointer contacted the screen.
    pub global_position: Offset<f64>,
    /// Local position (relative to widget).
    pub local_position: Offset<f64>,
    /// Pointer device kind.
    pub kind: PointerKind,
    /// This contact's place in a run of consecutive taps, starting at `1`.
    pub consecutive_tap_count: u32,
}

/// Position, kind and consecutive-tap-count details for tap-up.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct TapDragUpDetails {
    /// Global position where pointer was released.
    pub global_position: Offset<f64>,
    /// Local position (relative to widget).
    pub local_position: Offset<f64>,
    /// Pointer device kind.
    pub kind: PointerKind,
    /// This tap's place in a run of consecutive taps, starting at `1`.
    pub consecutive_tap_count: u32,
}

/// Details for drag-start.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct TapDragStartDetails {
    /// Global position where the drag started (down position).
    pub global_position: Offset<f64>,
    /// Local position.
    pub local_position: Offset<f64>,
    /// Pointer device kind.
    pub kind: PointerKind,
    /// The dragging contact's place in a run of consecutive taps: `2` for a
    /// drag that follows one tap (double-click-drag).
    pub consecutive_tap_count: u32,
}

/// Details for drag-update.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct TapDragUpdateDetails {
    /// Current global position.
    pub global_position: Offset<f64>,
    /// Current local position.
    pub local_position: Offset<f64>,
    /// Delta since the previous update (since the down position for the
    /// first update).
    pub delta: Offset<f64>,
    /// Pointer device kind.
    pub kind: PointerKind,
    /// The dragging contact's place in a run of consecutive taps.
    pub consecutive_tap_count: u32,
}

/// Details for drag-end.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct TapDragEndDetails {
    /// Velocity at the end of the drag.
    pub velocity: Velocity,
    /// Final global position.
    pub global_position: Offset<f64>,
    /// Final local position.
    pub local_position: Offset<f64>,
    /// The dragging contact's place in a run of consecutive taps.
    pub consecutive_tap_count: u32,
}

// ============================================================================
// Callbacks
// ============================================================================

/// Callback fired once the arena has accepted the contact (at the latest
/// immediately before `on_tap_up` or `on_drag_start`).
pub type TapDragDownCallback = Rc<dyn Fn(TapDragDownDetails)>;
/// Callback fired when the pointer lifts before crossing drag slop (a tap).
pub type TapDragUpCallback = Rc<dyn Fn(TapDragUpDetails)>;
/// Callback fired when the drag begins (slop crossed and arena accepted).
pub type TapDragStartCallback = Rc<dyn Fn(TapDragStartDetails)>;
/// Callback fired for each pointer move while the drag is in progress.
pub type TapDragUpdateCallback = Rc<dyn Fn(TapDragUpdateDetails)>;
/// Callback fired when the pointer lifts and the drag completes.
pub type TapDragEndCallback = Rc<dyn Fn(TapDragEndDetails)>;
/// Callback fired when a sequence that already delivered `on_tap_down` or
/// `on_drag_start` ends without `on_tap_up` or `on_drag_end` (arena loss,
/// pointer cancel, a tap voided by drift).
pub type TapDragCancelCallback = Rc<dyn Fn()>;

// ============================================================================
// Recogniser
// ============================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    /// No pointer in flight.
    Ready,
    /// Pointer down, drag slop not crossed.
    Down,
    /// Drag slop crossed; the arena claim is pending.
    Claiming,
    /// Drag in progress.
    Dragging,
}

// Field names keep the `on_tap_down`/`on_drag_start`-style callback names.
#[expect(
    clippy::struct_field_names,
    reason = "the fields are named after the callbacks they hold, so each keeps its `on_*` name"
)]
#[derive(Default)]
struct TapDragCallbacks {
    on_tap_down: Option<TapDragDownCallback>,
    on_tap_up: Option<TapDragUpCallback>,
    on_drag_start: Option<TapDragStartCallback>,
    on_drag_update: Option<TapDragUpdateCallback>,
    on_drag_end: Option<TapDragEndCallback>,
    on_cancel: Option<TapDragCancelCallback>,
}

impl Drop for TapDragCallbacks {
    fn drop(&mut self) {
        retire_callbacks!(self; on_tap_down, on_tap_up, on_drag_start, on_drag_update, on_drag_end, on_cancel);
    }
}

/// The last completed tap, which the next contact may continue.
#[derive(Debug, Clone)]
struct LastTap {
    up_time: Instant,
    down_time: Instant,
    down_position: Offset<f64>,
    count: u32,
    settings: GestureSettings,
    kind: PointerKind,
    device: Option<DeviceId>,
}

/// A lifted viable tap awaiting an arena verdict after its contact retired.
#[derive(Debug, Clone)]
struct PendingTap {
    entry: GestureArenaEntry,
    initial: Offset<f64>,
    initial_global: Offset<f64>,
    kind: PointerKind,
    device: Option<DeviceId>,
    count: u32,
    settings: GestureSettings,
    down_time: Instant,
    up_time: Instant,
    up: TapDragUpDetails,
    tap_down_delivered: bool,
}

#[derive(Debug, Clone)]
struct TapDragState {
    /// Policy retained by this attempt and its consecutive-tap candidate.
    settings: GestureSettings,
    phase: Phase,
    pointer: Option<PointerId>,
    entry: Option<GestureArenaEntry>,
    /// The arena accepted this recogniser for the tracked contact.
    won: bool,
    tap_down_delivered: bool,
    /// `false` once the pointer wandered past tap slop.
    tap_viable: bool,
    kind: PointerKind,
    device: Option<DeviceId>,
    count: u32,
    initial: Offset<f64>,
    initial_global: Offset<f64>,
    last: Offset<f64>,
    last_global: Offset<f64>,
    /// Position of the last published drag update, smoothed after the drag
    /// starts when the settings select it.
    published: PublishedPosition,
    /// Event-clock time of the latest sample.
    last_time: Option<Instant>,
    velocity_tracker: VelocityTracker,
    timeline: EventTimeline,
    pending_up: Option<TapDragUpDetails>,
    up_time: Option<Instant>,
    down_time: Option<Instant>,
    /// Survives the sequence reset; a drag, cancel or loss clears it.
    last_tap: Option<LastTap>,
    /// Lifted viable taps awaiting deferred arena verdicts, keyed by contest.
    pending_taps: SmallVec<[PendingTap; 2]>,
    /// Contests whose `Notice::TapDown` is currently being delivered for a
    /// `PendingTap`, so reentrant `cancel()` cancels them and suppresses `TapUp`.
    delivering_pending: SmallVec<[GestureContest; 2]>,
}

impl Default for TapDragState {
    fn default() -> Self {
        Self {
            settings: GestureSettings::default(),
            phase: Phase::Ready,
            pointer: None,
            entry: None,
            won: false,
            tap_down_delivered: false,
            tap_viable: true,
            kind: PointerKind::Touch,
            device: None,
            count: 1,
            initial: Offset::ZERO,
            initial_global: Offset::ZERO,
            last: Offset::ZERO,
            last_global: Offset::ZERO,
            published: PublishedPosition::new(None, Offset::ZERO),
            last_time: None,
            velocity_tracker: VelocityTracker::new(),
            timeline: EventTimeline::default(),
            pending_up: None,
            up_time: None,
            down_time: None,
            last_tap: None,
            pending_taps: SmallVec::new(),
            delivering_pending: SmallVec::new(),
        }
    }
}

/// One transition's notices: at most a tap down, a drag start and its first
/// update. Inline, so a drag's moves allocate nothing per sample.
type Notices = SmallVec<[Notice; 3]>;

/// A user callback owed once the state lock is released.
enum Notice {
    TapDown(TapDragDownDetails),
    TapUp(TapDragUpDetails),
    DragStart(TapDragStartDetails),
    DragUpdate(TapDragUpdateDetails),
    DragEnd(TapDragEndDetails),
    Cancel,
}

/// Arena work owed once the state lock is released, run before notices.
enum ArenaStep {
    None,
    /// Claim the moving contact with its root-space displacement since Down.
    Claim(GestureArenaEntry, Offset<f64>),
    Withdraw(GestureArenaEntry),
    /// A self-driven arena is swept by its recogniser on pointer up.
    Sweep(GestureArenaEntry),
}

impl TapDragState {
    /// Clear the active sequence, keeping the consecutive-tap chain and any
    /// lifted taps awaiting deferred arena verdicts.
    fn reset_sequence(&mut self) {
        let last_tap = self.last_tap.take();
        let pending_taps = std::mem::take(&mut self.pending_taps);
        let delivering_pending = std::mem::take(&mut self.delivering_pending);
        *self = Self {
            last_tap,
            pending_taps,
            delivering_pending,
            ..Self::default()
        };
    }

    fn deliver_tap_down(&mut self, out: &mut Notices) {
        if !self.tap_down_delivered {
            self.tap_down_delivered = true;
            out.push(Notice::TapDown(TapDragDownDetails {
                global_position: self.initial_global,
                local_position: self.initial,
                kind: self.kind,
                consecutive_tap_count: self.count,
            }));
        }
    }

    fn start_drag(&mut self, out: &mut Notices) {
        self.deliver_tap_down(out);
        self.phase = Phase::Dragging;
        self.last_tap = None;
        out.push(Notice::DragStart(TapDragStartDetails {
            global_position: self.initial_global,
            local_position: self.initial,
            kind: self.kind,
            consecutive_tap_count: self.count,
        }));
        out.push(Notice::DragUpdate(TapDragUpdateDetails {
            global_position: self.last_global,
            local_position: self.last,
            delta: (self.last - self.initial).to_delta(),
            kind: self.kind,
            consecutive_tap_count: self.count,
        }));
        match self.last_time {
            Some(time) => self.published.begin(time, self.last, self.last_global),
            None => self.published.follow(self.last),
        }
    }

    fn drag_update(&self, PublishedMove { at, delta }: PublishedMove) -> Notice {
        Notice::DragUpdate(TapDragUpdateDetails {
            global_position: at.global,
            local_position: at.local,
            delta,
            kind: self.kind,
            consecutive_tap_count: self.count,
        })
    }

    fn complete_tap(&mut self, out: &mut Notices) {
        self.deliver_tap_down(out);
        if let (Some(up), Some(up_time), Some(down_time)) =
            (self.pending_up.take(), self.up_time, self.down_time)
        {
            out.push(Notice::TapUp(up));
            self.last_tap = Some(LastTap {
                up_time,
                down_time,
                down_position: self.initial,
                count: self.count,
                settings: self.settings.clone(),
                kind: self.kind,
                device: self.device,
            });
        }
        self.reset_sequence();
    }

    /// End the sequence without an outcome. Returns the arena entry, which
    /// the caller withdraws when it is still unresolved.
    fn abandon(&mut self, out: &mut Notices) -> Option<GestureArenaEntry> {
        if self.tap_down_delivered || self.phase == Phase::Dragging {
            out.push(Notice::Cancel);
        }
        let entry = self.entry.take();
        self.last_tap = None;
        self.reset_sequence();
        entry
    }
}

/// Composite tap-and-drag recogniser.
///
// The design notes open its source file. A second contact while one
/// is down does not join. Callbacks run after the recogniser has committed
/// its state, with no borrow held, so a callback may cancel the recogniser.
/// A panicking callback does not stop the transition: its remaining callbacks
/// are still delivered, and the first panic resumes afterwards. Callbacks
/// queued for a sequence that a callback ended reentrantly are dropped.
pub struct TapAndDragGestureRecognizer {
    contact: PrimaryContact,
    arena: crate::gesture::arena::GestureArena,
    gesture_state: RefCell<Option<Box<TapDragState>>>,
    callbacks: TapDragCallbacks,
    settings: GestureSettingsProvider,
    allowed_devices: PointerKindSet,
}

#[cfg(target_pointer_width = "64")]
const _: () = assert!(std::mem::size_of::<TapAndDragGestureRecognizer>() <= 352);

impl std::fmt::Debug for TapAndDragGestureRecognizer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut s = f.debug_struct("TapAndDragGestureRecognizer");
        s.field("contact", &self.contact);
        match self.gesture_state.try_borrow() {
            Ok(state) => s.field("gesture_state", &state.as_deref()),
            Err(_) => s.field("gesture_state", &"<borrowed>"),
        };
        s.field("settings", &self.settings).finish_non_exhaustive()
    }
}

/// Immutable callback and gesture policy construction.
#[must_use]
pub struct TapAndDragGestureRecognizerBuilder {
    arena: crate::gesture::arena::GestureArena,
    callbacks: TapDragCallbacks,
    settings: GestureSettingsProvider,
    allowed_devices: PointerKindSet,
}

impl std::fmt::Debug for TapAndDragGestureRecognizerBuilder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TapAndDragGestureRecognizerBuilder")
            .field("settings", &self.settings)
            .finish_non_exhaustive()
    }
}

impl TapAndDragGestureRecognizerBuilder {
    /// Freeze settings for contacts admitted by this recognizer.
    pub fn settings(mut self, settings: impl Into<GestureSettingsProvider>) -> Self {
        self.settings = settings.into();
        self
    }

    /// Admit only contacts of these device kinds, before any arena rule runs
    /// (ADR-0208 rule 1): a pen that draws beside a finger that scrolls. The
    /// full set, the default, admits every device.
    pub fn allowed_devices(mut self, devices: PointerKindSet) -> Self {
        self.allowed_devices = devices;
        self
    }

    /// Allocate the recognizer with weak arena identity.
    pub fn build(self) -> Rc<TapAndDragGestureRecognizer> {
        Rc::new_cyclic(|this: &Weak<TapAndDragGestureRecognizer>| {
            let member: Weak<dyn GestureArenaMember> = this.clone();
            TapAndDragGestureRecognizer {
                contact: PrimaryContact::new(
                    ArenaMembership::new(self.arena.clone(), member)
                        .with_motion_role(MotionRole::Free)
                        .winning_on_release(),
                ),
                arena: self.arena,
                gesture_state: RefCell::new(None),
                callbacks: self.callbacks,
                settings: self.settings,
                allowed_devices: self.allowed_devices,
            }
        })
    }

    /// Register the tap-down callback (fires once the arena has accepted the
    /// contact, at the latest right before `on_tap_up` or `on_drag_start`).
    pub fn on_tap_down(mut self, cb: impl Fn(TapDragDownDetails) + 'static) -> Self {
        self.callbacks.on_tap_down = Some(Rc::new(cb));
        self
    }

    /// Register the tap-up callback (fires when the pointer lifted before
    /// crossing tap slop and the arena accepted the tap).
    pub fn on_tap_up(mut self, cb: impl Fn(TapDragUpDetails) + 'static) -> Self {
        self.callbacks.on_tap_up = Some(Rc::new(cb));
        self
    }

    /// Register the drag-start callback (fires when the pointer crossed drag
    /// slop and the arena accepted the drag).
    pub fn on_drag_start(mut self, cb: impl Fn(TapDragStartDetails) + 'static) -> Self {
        self.callbacks.on_drag_start = Some(Rc::new(cb));
        self
    }

    /// Register the drag-update callback (fires once with the crossing move
    /// right after `on_drag_start`, then for each move while dragging).
    pub fn on_drag_update(mut self, cb: impl Fn(TapDragUpdateDetails) + 'static) -> Self {
        self.callbacks.on_drag_update = Some(Rc::new(cb));
        self
    }

    /// Register the drag-end callback (fires when the pointer lifts after a
    /// drag, with end-of-drag velocity).
    pub fn on_drag_end(mut self, cb: impl Fn(TapDragEndDetails) + 'static) -> Self {
        self.callbacks.on_drag_end = Some(Rc::new(cb));
        self
    }

    /// Register the cancel callback. See [`TapDragCancelCallback`] for when
    /// it fires.
    pub fn on_cancel(mut self, cb: impl Fn() + 'static) -> Self {
        self.callbacks.on_cancel = Some(Rc::new(cb));
        self
    }
}

impl TapAndDragGestureRecognizer {
    /// Begin construction with default gesture policy.
    pub fn builder(
        arena: crate::gesture::arena::GestureArena,
    ) -> TapAndDragGestureRecognizerBuilder {
        TapAndDragGestureRecognizerBuilder {
            arena,
            callbacks: TapDragCallbacks::default(),
            settings: GestureSettingsProvider::default(),
            allowed_devices: PointerKindSet::all(),
        }
    }

    // ========================================================================
    // Internal helpers
    // ========================================================================

    #[inline]
    fn state_mut(&self) -> std::cell::RefMut<'_, TapDragState> {
        std::cell::RefMut::map(self.gesture_state.borrow_mut(), |slot| {
            &mut **slot.get_or_insert_with(Default::default)
        })
    }

    #[inline]
    fn active_pointer(&self) -> Option<PointerId> {
        self.gesture_state
            .borrow()
            .as_ref()
            .and_then(|state| state.pointer)
    }

    /// Run the arena step, then deliver the notices in order. The state was
    /// committed beforehand; the first panic is resumed after the arena step
    /// ran and every notice of the transition was delivered.
    fn finish(&self, step: ArenaStep, notices: Notices) {
        let contact_id = self.contact.current().map(|contact| contact.id);
        let self_driven = self.arena.sweep_model() == SweepModel::SelfDriven;
        let resolved_step = matches!(step, ArenaStep::Withdraw(_) | ArenaStep::Sweep(_));
        let ends_sequence = self
            .gesture_state
            .borrow()
            .as_ref()
            .is_none_or(|state| state.phase == Phase::Ready);
        let retire_contact = |first: &mut FirstPanic| {
            if contact_id.is_some_and(|id| self.contact.is_current(id)) {
                if let Some(state) = self.gesture_state.borrow_mut().as_mut() {
                    state.tap_down_delivered = false;
                }
                keep_first(
                    first,
                    caught(|| {
                        if resolved_step {
                            self.contact.stop_tracking();
                        } else {
                            self.contact.finish(ContactEnd::Contending);
                        }
                    }),
                    "tap and drag completion",
                );
            }
        };
        let mut first = FirstPanic::new();
        // A self-driven sweep can synchronously invoke `accept_gesture` and
        // deliver terminal callbacks (`on_tap_up`) before `finish` reaches its
        // notice loop. Retire the ended contact before sweeping so those
        // callbacks see an idle contact.
        if ends_sequence && notices.is_empty() && matches!(step, ArenaStep::Sweep(_)) {
            retire_contact(&mut first);
        }
        match step {
            ArenaStep::None => {}
            ArenaStep::Claim(entry, displacement) => {
                keep_first(
                    &mut first,
                    caught(|| entry.claim_motion(displacement)),
                    "tap and drag claim",
                );
            }
            ArenaStep::Withdraw(entry) => {
                keep_first(
                    &mut first,
                    caught(|| {
                        entry.resolve(GestureDisposition::Rejected);
                    }),
                    "tap and drag withdraw",
                );
                // A failing withdrawal still leaves the contest ended.
                if self_driven {
                    keep_first(&mut first, caught(|| entry.sweep()), "tap and drag sweep");
                }
            }
            ArenaStep::Sweep(entry) => {
                keep_first(
                    &mut first,
                    caught(|| {
                        if self_driven {
                            entry.sweep();
                        }
                    }),
                    "tap and drag sweep",
                );
            }
        }
        // Every notice of a committed transition is delivered, so a panic in
        // `on_tap_down` cannot strand a started drag without its end or a tap
        // without its up. The first failure resumes after the rest.
        for notice in notices {
            // Before delivering a terminal notice (`TapUp`/`DragEnd`/`Cancel`)
            // on a sequence that returned to `Phase::Ready`, retire the contact
            // and clear `tap_down_delivered` so reentrant `cancel()` inside the
            // terminal callback sees `Idle` and `add_pointer()` succeeds, while
            // a preceding `Notice::TapDown` in the same batch can still cancel
            // and suppress the queued `Notice::TapUp`.
            let is_terminal = matches!(
                notice,
                Notice::TapUp(_) | Notice::DragEnd(_) | Notice::Cancel
            );
            if ends_sequence && is_terminal {
                if contact_id.is_some_and(|id| !self.contact.is_current(id)) {
                    break;
                }
                retire_contact(&mut first);
            } else if contact_id.is_some_and(|id| !self.contact.is_current(id)) {
                break;
            }
            keep_first(
                &mut first,
                caught(|| self.deliver(notice)),
                "tap and drag callback",
            );
        }
        if ends_sequence {
            retire_contact(&mut first);
        }
        // Entered while the thread is already unwinding, the failure is retained
        // rather than resumed: a second unwind would abort.
        finish_containment(first, std::thread::panicking());
    }

    fn deliver_pending(&self, notices: Notices) {
        let mut first = FirstPanic::new();
        for notice in notices {
            keep_first(
                &mut first,
                caught(|| self.deliver_without_active_state(notice)),
                "tap and drag pending callback",
            );
        }
        finish_containment(first, std::thread::panicking());
    }

    fn deliver_without_active_state(&self, notice: Notice) {
        let callbacks = &self.callbacks;
        match notice {
            Notice::TapDown(d) => {
                let cb = callbacks.on_tap_down.clone();
                invoke_callback(cb, || {}, |cb| cb(d));
            }
            Notice::TapUp(d) => {
                let cb = callbacks.on_tap_up.clone();
                invoke_callback(cb, || {}, |cb| cb(d));
            }
            Notice::DragStart(d) => {
                let cb = callbacks.on_drag_start.clone();
                invoke_callback(cb, || {}, |cb| cb(d));
            }
            Notice::DragUpdate(d) => {
                let cb = callbacks.on_drag_update.clone();
                invoke_callback(cb, || {}, |cb| cb(d));
            }
            Notice::DragEnd(d) => {
                let cb = callbacks.on_drag_end.clone();
                invoke_callback(cb, || {}, |cb| cb(d));
            }
            Notice::Cancel => {
                let cb = callbacks.on_cancel.clone();
                invoke_callback(cb, || {}, |cb| cb());
            }
        }
    }

    fn deliver(&self, notice: Notice) {
        if matches!(notice, Notice::TapDown(_)) {
            self.state_mut().tap_down_delivered = true;
        }
        self.deliver_without_active_state(notice);
    }

    /// A frame put the finger at another position than the last one did and
    /// brought no reading: a running drag publishes the way there.
    fn follow_frame(&self, in_frame: ContactPosition) {
        if self.contact.current().is_none() {
            return;
        }
        let mut notices = Notices::new();
        let mut state = self.state_mut();
        if matches!(state.phase, Phase::Dragging)
            && let Some(published) = state.published.publish_repeat(in_frame)
        {
            notices.push(state.drag_update(published));
        }
        drop(state);
        self.finish(ArenaStep::None, notices);
    }

    fn handle_move(
        &self,
        position: Offset<f64>,
        global_position: Offset<f64>,
        stamp: Option<u64>,
        in_frame: Option<ContactPosition>,
        history: impl Iterator<Item = ((Option<u64>, Offset<f64>), Offset<f64>)>,
    ) {
        if !position.is_finite() {
            return;
        }
        let Some(contact) = self.contact.current() else {
            return;
        };
        let kind = contact.kind;
        let settings = &contact.settings;
        let now = self.contact.arena().sample_now();
        if !self.contact.is_current(contact.id) {
            return;
        }
        let mut notices = Notices::new();
        let mut step = ArenaStep::None;
        let mut state = self.state_mut();
        let origin = match state.phase {
            Phase::Down | Phase::Claiming => state.initial,
            Phase::Dragging => state.last,
            Phase::Ready => position,
        };
        let delta = position - origin;
        if !delta.is_finite() {
            drop(state);
            self.cancel_active();
            return;
        }
        let mut exceeded_tap = false;
        let mut exceeded_drag = false;
        for ((stamp, position), global) in history {
            let delta = position - state.initial;
            if !delta.is_finite() {
                drop(state);
                self.cancel_active();
                return;
            }
            let travel = slop_travel(delta, global - state.initial_global);
            exceeded_tap |= settings.exceeds_hit_slop(kind, travel);
            exceeded_drag |= settings.exceeds_pan_slop_for(kind, travel);
            let timestamp = state.timeline.instant(stamp, now);
            state.velocity_tracker.add_position(timestamp, position);
        }
        let now = state.timeline.instant(stamp, now);
        state.kind = kind;
        state.last = position;
        if global_position.is_finite() {
            state.last_global = global_position;
        }
        let global_position = state.last_global;
        state.velocity_tracker.add_position(now, position);
        state.last_time = Some(now);
        match state.phase {
            Phase::Down => {
                let travel = slop_travel(delta, global_position - state.initial_global);
                if exceeded_tap || settings.exceeds_hit_slop(kind, travel) {
                    state.tap_viable = false;
                }
                if exceeded_drag || settings.exceeds_pan_slop_for(kind, travel) {
                    if state.won {
                        state.start_drag(&mut notices);
                    } else {
                        state.phase = Phase::Claiming;
                        if let Some(entry) = state.entry.clone() {
                            step = ArenaStep::Claim(entry, global_position - contact.global);
                        }
                    }
                }
            }
            Phase::Dragging => {
                // What is drawn under the finger follows the frame; slop and
                // velocity above read the raw sample.
                let measured = ContactPosition {
                    local: position,
                    global: global_position,
                };
                let published =
                    state
                        .published
                        .publish(now, measured, in_frame.unwrap_or(measured));
                notices.push(state.drag_update(published));
            }
            Phase::Ready | Phase::Claiming => {}
        }
        drop(state);
        self.finish(step, notices);
    }

    fn handle_up(&self, position: Offset<f64>, global_position: Offset<f64>, stamp: Option<u64>) {
        let Some(contact) = self.contact.current() else {
            return;
        };
        let kind = contact.kind;
        let now = self.contact.arena().sample_now();
        if !self.contact.is_current(contact.id) {
            return;
        }
        let mut notices = Notices::new();
        let mut state = self.state_mut();
        state.kind = kind;
        let position = if position.is_finite() {
            position
        } else {
            state.last
        };
        let global_position = if global_position.is_finite() {
            global_position
        } else {
            state.last_global
        };
        let step = match state.phase {
            Phase::Down if state.tap_viable => {
                let up = TapDragUpDetails {
                    global_position,
                    local_position: position,
                    kind,
                    consecutive_tap_count: state.count,
                };
                state.pending_up = Some(up.clone());
                state.up_time = Some(now);
                if state.won {
                    state.complete_tap(&mut notices);
                    ArenaStep::None
                } else if let (Some(entry), Some(down_time)) = (state.entry.take(), state.down_time)
                {
                    // Move the lifted tap into `pending_taps` and retire the
                    // active contact so subsequent presses are admitted and
                    // reused-pointer cancels cannot touch this contest.
                    let pending = PendingTap {
                        entry: entry.clone(),
                        initial: state.initial,
                        initial_global: state.initial_global,
                        kind,
                        device: state.device,
                        count: state.count,
                        settings: state.settings.clone(),
                        down_time,
                        up_time: now,
                        up,
                        tap_down_delivered: state.tap_down_delivered,
                    };
                    state.pending_taps.push(pending);
                    state.reset_sequence();
                    ArenaStep::Sweep(entry)
                } else {
                    state.reset_sequence();
                    ArenaStep::None
                }
            }
            Phase::Dragging => {
                let sample_time = state.timeline.instant(stamp, now);
                let velocity = state.velocity_tracker.velocity_at(sample_time);
                notices.push(Notice::DragEnd(TapDragEndDetails {
                    velocity,
                    global_position,
                    local_position: position,
                    consecutive_tap_count: state.count,
                }));
                let entry = state.entry.take();
                state.last_tap = None;
                state.reset_sequence();
                entry.map_or(ArenaStep::None, ArenaStep::Sweep)
            }
            // Neither a tap (drifted) nor a drag (never accepted): give the
            // arena up so a competitor can take it.
            Phase::Down | Phase::Claiming => state
                .abandon(&mut notices)
                .map_or(ArenaStep::None, ArenaStep::Withdraw),
            Phase::Ready => return,
        };
        drop(state);
        self.finish(step, notices);
    }

    fn cancel_active(&self) {
        if self.contact.current().is_none() {
            return;
        }
        let mut notices = Notices::new();
        if let Some(state) = self.gesture_state.borrow_mut().as_mut() {
            state.abandon(&mut notices);
        }
        let mut first = caught(|| {
            self.contact.cancel();
        });
        keep_first(
            &mut first,
            caught(|| self.deliver_pending(notices)),
            "tap and drag active cancel",
        );
        finish_containment(first, std::thread::panicking());
    }

    fn handle_cancel(&self) {
        self.cancel_active();
    }
}

impl Drop for TapAndDragGestureRecognizer {
    fn drop(&mut self) {
        if let Some(state) = self.gesture_state.get_mut().as_mut() {
            for pending in std::mem::take(&mut state.pending_taps) {
                pending.entry.withdraw_deferred();
            }
        }
    }
}

impl GestureRecognizer for TapAndDragGestureRecognizer {
    fn follows_frames(&self) -> bool {
        true
    }
    fn allowed_devices(&self) -> PointerKindSet {
        self.allowed_devices
    }
    /// A primary Down with a position in both spaces: its taps contend for
    /// the press.
    fn takes_down(&self, down: PointerDispatch<'_>) -> Option<super::recognizer::DownTake> {
        (is_primary_down(down.local)
            && down.local.position().is_some()
            && down.global.position().is_some())
        .then_some(super::recognizer::DownTake::Press)
    }
    /// Its taps are counted, and a drag may follow the last.
    fn gestures(&self) -> flui_foundation::PointerGestures {
        flui_foundation::PointerGestures::DOUBLE_TAP | flui_foundation::PointerGestures::DRAG
    }
    fn add_pointer(&self, down: PointerDispatch<'_>) {
        if self.takes_down(down).is_none() {
            return;
        }
        let PointerEvent::Down(data) = down.local else {
            return;
        };
        let (Some(pointer), Some(position), Some(global_position)) = (
            down.local.pointer_id(),
            down.local.position(),
            down.global.position(),
        ) else {
            return;
        };
        // per-impl span (trait fn disallows `#[instrument]`).
        let _span = tracing::trace_span!(
            target: "flui.input",
            "tap_and_drag.add_pointer",
            pointer = pointer.get().get(),
            event = crate::gesture::observability::GestureEvent::RecognizerAdded.as_str(),
        )
        .entered();
        let prospective_settings = self
            .settings
            .snapshot_for(super::recognizer::admission_kind(down.local));
        let now = self.contact.arena().sample_now();
        let continuation = self
            .gesture_state
            .borrow()
            .as_ref()
            .and_then(|state| state.last_tap.as_ref())
            .filter(|last| {
                last.kind == data.pointer.kind
                    && last.device == data.pointer.device
                    && last.settings.continues_taps(
                        last.kind,
                        now.saturating_duration_since(last.down_time),
                        now.saturating_duration_since(last.up_time),
                        position - last.down_position,
                    )
            })
            .cloned();
        let settings = continuation
            .as_ref()
            .map_or(prospective_settings, |last| last.settings.clone());
        let arena = self.contact.arena().clone();
        arena.run_owned_recovery(|recovery| {
            let Ok(id) = self.contact.begin_with_recovery(down, &settings, recovery) else {
                return;
            };
            if !self.contact.is_current(id) {
                return;
            }
            let entry = self.contact.entry();
            let mut state = self.state_mut();
            let count = continuation.map_or(1, |last| last.count.saturating_add(1));
            state.reset_sequence();
            state.settings = settings;
            state.down_time = Some(now);
            state.phase = Phase::Down;
            state.pointer = Some(pointer);
            state.entry = entry;
            state.count = count;
            state.initial = position;
            // A non-finite global position is never published: with no earlier
            // sample in this sequence, the local position stands in for it.
            let global_position = if global_position.is_finite() {
                global_position
            } else {
                position
            };
            state.initial_global = global_position;
            if let PointerEvent::Down(data) = down.local {
                state.kind = data.pointer.kind;
                state.device = data.pointer.device;
            }
            state.velocity_tracker =
                VelocityTracker::for_gesture(state.kind, state.settings.velocity_estimator());
            state.last = position;
            state.last_global = global_position;
            state.published = PublishedPosition::new(state.settings.position_smoothing(), position);
            // Until an event carries a timestamp, samples use the arena clock.
            let sample_time = state.timeline.instant(event_time(down.local), now);
            state.velocity_tracker.add_position(sample_time, position);
            state.last_time = Some(sample_time);
        });
    }

    fn handle_event(&self, dispatch: PointerDispatch<'_>) {
        let event = dispatch.local;
        // per-impl span (trait fn disallows `#[instrument]`).
        let _span = tracing::trace_span!(
            target: "flui.input",
            "tap_and_drag.handle_event",
            kind = crate::gesture::observability::pointer_event_kind(event),
            event = crate::gesture::observability::GestureEvent::EventReceived.as_str(),
        )
        .entered();
        if self.active_pointer() != event.pointer_id() {
            return;
        }
        // Read once, here: this is the only point at which the untransformed
        // position is available at all (issue #908).
        let global_position = dispatch.global.position().unwrap_or_else(|| {
            self.gesture_state
                .borrow()
                .as_ref()
                .map_or(Offset::ZERO, |state| state.last_global)
        });

        match event {
            PointerEvent::Down(data) => {
                let now = self.contact.arena().sample_now();
                let mut state = self.state_mut();
                state.kind = data.pointer.kind;
                state.timeline.instant(event_time(event), now);
            }
            PointerEvent::Move(movement) if movement.is_repeat() => {
                if let Some(in_frame) = position_in_frame(dispatch) {
                    self.follow_frame(in_frame);
                }
            }
            PointerEvent::Move(data) => {
                let pos = data.current().position.get();
                let history = motion_history(event)
                    .zip(motion_history(dispatch.global).map(|(_, global)| global));
                self.handle_move(
                    Offset::new(pos.x, pos.y),
                    global_position,
                    event_time(event),
                    position_in_frame(dispatch),
                    history,
                );
            }
            PointerEvent::Up(data) => {
                if data.button() != flui_platform::input::pointer::PointerButton::PRIMARY {
                    return;
                }
                let pos = data.sample.position.get();
                self.handle_up(
                    Offset::new(pos.x, pos.y),
                    global_position,
                    event_time(event),
                );
            }
            PointerEvent::Cancel(_) => self.handle_cancel(),
            _ => {}
        }
    }

    fn cancel(&self) -> CancelOutcome {
        let has_contact = self.contact.current().is_some();
        let (pending_taps, notices) = {
            let mut slot = self.gesture_state.borrow_mut();
            let Some(state) = slot.as_mut() else {
                if !has_contact {
                    return CancelOutcome::Idle;
                }
                let mut notices = Notices::new();
                slot.get_or_insert_with(Default::default)
                    .abandon(&mut notices);
                drop(slot);
                let mut first = FirstPanic::new();
                keep_first(
                    &mut first,
                    caught(|| {
                        self.contact.cancel();
                    }),
                    "tap and drag contact cancel",
                );
                keep_first(
                    &mut first,
                    caught(|| self.deliver_pending(notices)),
                    "tap and drag cancel callback",
                );
                finish_containment(first, std::thread::panicking());
                return CancelOutcome::Cancelled;
            };
            let delivering = std::mem::take(&mut state.delivering_pending);
            if !has_contact && state.pending_taps.is_empty() && delivering.is_empty() {
                return CancelOutcome::Idle;
            }
            let pending_taps = std::mem::take(&mut state.pending_taps);
            let mut notices = Notices::new();
            if has_contact {
                state.abandon(&mut notices);
            } else {
                state.last_tap = None;
            }
            for _ in delivering {
                notices.push(Notice::Cancel);
            }
            for pending in &pending_taps {
                if pending.tap_down_delivered {
                    notices.push(Notice::Cancel);
                }
            }
            (pending_taps, notices)
        };
        let mut first = FirstPanic::new();
        if has_contact {
            keep_first(
                &mut first,
                caught(|| {
                    self.contact.cancel();
                }),
                "tap and drag contact cancel",
            );
        }
        for pending in pending_taps {
            keep_first(
                &mut first,
                caught(|| pending.entry.resolve(GestureDisposition::Rejected)),
                "tap and drag pending cancel",
            );
        }
        keep_first(
            &mut first,
            caught(|| self.deliver_pending(notices)),
            "tap and drag cancel callback",
        );
        finish_containment(first, std::thread::panicking());
        CancelOutcome::Cancelled
    }
}

impl GestureArenaMember for TapAndDragGestureRecognizer {
    fn accept_gesture(&self, contest: GestureContest) {
        let mut notices = Notices::new();
        let mut slot = self.gesture_state.borrow_mut();
        let Some(state) = slot.as_mut() else {
            return;
        };
        if state
            .entry
            .as_ref()
            .is_some_and(|entry| entry.contest() == contest)
        {
            state.won = true;
            match state.phase {
                Phase::Down => state.deliver_tap_down(&mut notices),
                Phase::Claiming => state.start_drag(&mut notices),
                Phase::Dragging | Phase::Ready => {}
            }
            drop(slot);
            self.finish(ArenaStep::None, notices);
            return;
        }
        let Some(index) = state
            .pending_taps
            .iter()
            .position(|pending| pending.entry.contest() == contest)
        else {
            return;
        };
        let pending = state.pending_taps.remove(index);
        let down_notice =
            (!pending.tap_down_delivered).then_some(Notice::TapDown(TapDragDownDetails {
                global_position: pending.initial_global,
                local_position: pending.initial,
                kind: pending.kind,
                consecutive_tap_count: pending.count,
            }));
        let next_last_tap = LastTap {
            up_time: pending.up_time,
            down_time: pending.down_time,
            down_position: pending.initial,
            count: pending.count,
            settings: pending.settings,
            kind: pending.kind,
            device: pending.device,
        };
        let mut first = FirstPanic::new();
        if let Some(down_notice) = down_notice {
            state.delivering_pending.push(contest);
            drop(slot);
            keep_first(
                &mut first,
                caught(|| self.deliver_without_active_state(down_notice)),
                "tap and drag pending tap down",
            );
            let mut state = self.state_mut();
            let Some(pos) = state.delivering_pending.iter().position(|c| *c == contest) else {
                drop(state);
                finish_containment(first, std::thread::panicking());
                return;
            };
            state.delivering_pending.remove(pos);
            state.last_tap = Some(next_last_tap);
            drop(state);
        } else {
            state.last_tap = Some(next_last_tap);
            drop(slot);
        }
        keep_first(
            &mut first,
            caught(|| self.deliver_without_active_state(Notice::TapUp(pending.up))),
            "tap and drag pending tap up",
        );
        finish_containment(first, std::thread::panicking());
    }

    fn reject_gesture(&self, contest: GestureContest) {
        let mut notices = Notices::new();
        let mut slot = self.gesture_state.borrow_mut();
        let Some(state) = slot.as_mut() else {
            return;
        };
        if state
            .entry
            .as_ref()
            .is_some_and(|entry| entry.contest() == contest)
        {
            // The entry is already resolved; dropping it is all that is left.
            let _resolved = state.abandon(&mut notices);
            drop(slot);
            self.finish(ArenaStep::None, notices);
            return;
        }
        let Some(index) = state
            .pending_taps
            .iter()
            .position(|pending| pending.entry.contest() == contest)
        else {
            return;
        };
        let pending = state.pending_taps.remove(index);
        if pending.tap_down_delivered {
            notices.push(Notice::Cancel);
        }
        state.last_tap = None;
        drop(slot);
        self.deliver_pending(notices);
    }
}
