//! Gesture Binding - owner-runtime coordinator for pointer event handling
//!
//! GestureBinding is the main entry point for handling pointer events in the
//! gesture system. It is a thin composition root (ADR-0217 §2) over services
//! that hold no reference back to it or to each other:
//!
//! | Service | Holds |
//! |---|---|
//! | `PointerSequences` | admitted contacts, their routes, captures, resamplers and refusals |
//! | `MoveCoalescer` | one frame-coalesced move per pointer and surface |
//! | `ScrollSequences` | wheel and trackpad scroll latches per source and surface |
//! | `PanZoomSequences` | native pan/zoom leases per source and surface |
//! | `TouchpadSwipes` | the hit path each open touchpad swipe took at its start |
//! | [`MouseTracker`] | hover, enter/exit and cursor state per source and surface |
//! | `ArenaDriver` | the close-on-down / sweep-on-up arena lifecycle |
//! | `CloseCoordinator` | the closed flag and when a close retires state |
//!
//! Every service is keyed by [`InputSurface`]: the presentation's window, a
//! surface embedded in it ([`GestureBinding::embed_surface`]), or a popup of it. A contact stays
//! with the surface that admitted its Down; its tail is delivered there
//! wherever the platform reports it.
//!
//! A Down at the 32-contact limit first cancels the oldest contact
//! (`Cancel(Superseded)`), as a Down for a pointer whose contact never ended
//! cancels that one. A refused Down (identities exhausted) admits no route; its
//! Move/Up/Cancel tail stays refused until that contact terminates, or until
//! the mouse or pen moves with every button up, which is hover. Refusals occupy
//! a fixed array bounded by the same limit as admitted contacts. If it fills,
//! the binding suppresses every untracked pressed Move/Up/Cancel until a
//! lifecycle reset, while admitted contacts, hover and fresh valid Downs
//! continue. This conservative fallback prevents a hostile stream of distinct
//! refused identities from growing owner state indefinitely. A pressed Move
//! with no contact reaches the pointer router only: no target heard its Down.
//!
//! # Closing
//!
//! Closing sets a flag. Retired state leaves each service through its
//! `drain(&self)` (`RefCell::take`) once no dispatch of the binding is on the
//! stack: at once when the binding is idle, otherwise when the outermost
//! dispatch returns. A close requested from a callback first withdraws the
//! arena's and the pointer router's authority, so the rest of that dispatch
//! reaches no further handler; callbacks the drain runs (rejections, capture
//! loss, destructors) run after every service borrow is released, and input
//! they dispatch is refused by the closed binding.
//! `crates/flui-interaction/tests/binding_services.rs` pins this.
//!
//! # Lifecycle
//!
//! 1. **Pointer Down**: Hit test → cache result → dispatch → close arena
//! 2. **Contact Move**: Reuse the Down route → dispatch (coalesced)
//! 3. **Hover Move**: Fresh hit test → ephemeral dispatch (coalesced)
//! 4. **Pointer Up**: Use resolved Down route → dispatch → sweep arena → clear cache
//! 5. **Pointer Cancel**: Use resolved Down route → dispatch recognizer rejection →
//!    clear cache without a binding sweep
//! 6. **Enter/Leave**: cached route mid-contact; otherwise a fresh ephemeral
//!    hit test at the device's last-known hover position on that surface (the
//!    events carry no position of their own)
//!
//! # Scroll routing
//!
//! Scroll observers follow a fresh hit path for every packet. Consumption is
//! selected by the first handler returning `Stop`, then remains on that exact
//! target and admitted transform through the sequence, including at an extent
//! or after the target retires. End/Cancel, device removal and owner lifecycle
//! withdrawal release selection before callbacks. A phase-less wheel burst
//! expires after its preset's
//! [`contactless_latch_idle`](crate::gesture::GestureSettings::contactless_latch_idle)
//! (1500 ms by default) without a packet on the presentation's monotonic clock,
//! and a phased latch that never sends its end phase after
//! [`phased_latch_idle`](crate::gesture::GestureSettings::phased_latch_idle).
//! Source identity is the native `DeviceId`, or `PointerId` when the platform
//! supplies no device; tool and role remain mutable metadata. At most 32 sources
//! are admitted; overflow reaches fresh observers but cannot start an unlatched
//! consumptive sequence.
//! `crates/flui-interaction/tests/interaction_lane.rs` covers first failure, retired captures
//! and reentrant replacement; `crates/flui-widgets/tests/scroll.rs` covers nested scrollers
//! and clock-driven wheel inactivity through the widget consumer.
//!
//! Native pan/zoom uses an independent bounded source lease, selected on first
//! consumption and localized with its admitted transform while retaining the
//! actual root-space event. Repeated Start for the same contact replaces its
//! admission authority but preserves its consumer through old-session
//! cancellation; only a terminal edge permits the next fresh source to choose
//! a different target. `crates/flui-interaction/tests/interaction_lane.rs` covers native observer,
//! claimant and capture-retirement failures, replacement, and recovery.
//!
//! Hover paths retire opaque metadata individually after delivery, preserving
//! an already caught first failure while the remaining accepted frame peers
//! run. Replacing a queued hover commits the newer packet before retiring its
//! outgoing path. A metadata destructor that panics during an unwind aborts,
//! as in std (ADR-0281).
//! `crates/flui-interaction/tests/interaction_lane.rs` covers these boundaries and fresh recovery.
//!
//! # Example
//!
//! ```rust
//! use flui_interaction::{binding::GestureBinding, pointer::HitTestResult};
//! use flui_foundation::geometry::Point;
//! use flui_platform::{EventTime, input::pointer::{PointerButton, PointerButtons,
//!     PointerEvent, PointerId, PointerSource, PointerKind, PointerPosition,
//!     PointerPress, PointerSample}};
//!
//! let binding = GestureBinding::new();
//! let pointer = PointerSource::new(PointerId::try_from(1_u64)?, PointerKind::Touch);
//! let sample = PointerSample::new(EventTime::from_nanos(1),
//!     PointerPosition::try_new(Point::new(12.0, 24.0))?);
//! let event = PointerEvent::Down(PointerPress::new(pointer, PointerButton::PRIMARY,
//!     PointerButtons::NONE, sample));
//!
//! binding.handle_pointer_event(&event, |position| {
//!     assert_eq!(position.dx, 12.0);
//!     assert_eq!(position.dy, 24.0);
//!     // An embedding's render tree supplies entries here.
//!     HitTestResult::new()
//! });
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```

mod arena_driver;
mod close_coordinator;
mod down_arm;
mod hit_test_once;
mod move_coalescer;
mod pan_zoom_sequences;
mod pointer_frame;
mod pointer_sequences;
mod scroll_contact;
mod scroll_sequences;
mod surface_withdrawal;
mod tap_contact;
mod touchpad_swipes;

use crate::containment::keep_first;
use flui_foundation::ShortSort as _;
use std::{
    cell::{Cell, RefCell},
    num::NonZeroU64,
    rc::Rc,
};

use flui_foundation::geometry::Offset;
use flui_foundation::{IdExhausted, IdMint, InputSequenceId, MonotonicClock};
use flui_platform::input::pointer::{PanZoomEvent, ScrollEvent};
use smallvec::SmallVec;

use self::{
    arena_driver::ArenaDriver,
    close_coordinator::{CloseCoordinator, Retirement},
    hit_test_once::HitTestOnce,
    move_coalescer::{FrozenMove, MoveCoalescer, MoveKey, PendingMove, PendingMoveState},
    pan_zoom_sequences::{PanZoomAdmission, PanZoomSequences},
    pointer_sequences::{
        CachedPointerRoute, MAX_SIMULTANEOUS_POINTERS, PointerSequences, ResamplerSnapshot,
    },
    scroll_sequences::{ScrollAdmission, ScrollSequences},
    tap_contact::{OwedTap, TapEnd},
};
use crate::events::{
    CancelReason, DeviceId, PointerCancel, PointerEvent, PointerEventExt, PointerKind,
    PointerSource,
};
use crate::{
    close::{CloseMode, ClosePanic, CloseTombstone},
    containment::{FirstPanic, catch, caught},
    gesture::settings::{GestureProfiles, GestureSettings, GestureSettingsSource},
    gesture::{
        ContestCancel,
        arena::{
            DetachedArenaBatch, DispatchedInput, DispatchedInputCell, GestureArena, ScrollLatchEnd,
        },
    },
    ids::{EmbeddedSurfaceId, InputSurface, PointerId, SurfaceIdsExhausted},
    pointer::{
        DEFAULT_SAMPLE_PERIOD, DownHit, HitPaths, HitTestResult, MouseTracker,
        PanZoomAdmissionAuthority, PointerMotionKind, PointerRouter, ResolvedRouteToken,
        TapRegionRegistry, pointer_capture::ContactCapture,
    },
};

/// The entries of the hit path `result` a press marked first click
/// ([`PointerButtonEvent::is_first_click`](flui_platform::input::pointer::PointerButtonEvent::is_first_click))
/// reaches: the innermost box on the path that accepts the first click
/// ([`FirstClickTarget`](crate::pointer::FirstClickTarget)) and the entries its subtree
/// put on the path just before it
/// ([`HitTestEntry::subtree_entries`](crate::pointer::HitTestEntry::subtree_entries)). A
/// widget painted over the box, whether it took the hit or let it through, and the box's
/// ancestors are left out. `None` when no such box is on the path: the press only brought
/// the window forward.
fn first_click_route(result: &HitTestResult) -> Option<std::ops::RangeInclusive<usize>> {
    let path = result.path();
    let at = path.iter().position(|entry| {
        entry
            .metadata_as::<crate::pointer::FirstClickTarget>()
            .is_some()
    })?;
    Some(at.saturating_sub(path[at].subtree_entries)..=at)
}

/// Keep only the entries of `result` in `route`; the others' payloads are destroyed one at
/// a time under containment, the first failure kept in `first_panic`.
fn keep_only(
    result: &mut HitTestResult,
    route: std::ops::RangeInclusive<usize>,
    first_panic: &mut FirstPanic,
) {
    let path = result.path_mut();
    let mut left_out = HitTestResult::new();
    left_out.path_mut().extend(path.drain(route.end() + 1..));
    left_out.path_mut().extend(path.drain(..*route.start()));
    left_out.retire_metadata(first_panic);
}

fn terminal_hit_test(_: Offset<f64>) -> DownHit {
    unreachable!("BUG: terminal Cancel never hit-tests")
}

/// What a scroll, a pinch or a swipe comes from: the device where it is reported, else the pointer.
/// Two events of one source belong to one sequence whatever pointer each names.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub enum SignalSource {
    /// The device the platform reported.
    Device(DeviceId),
    /// The pointer, of a platform that names no device.
    Pointer(PointerId),
}

impl From<PointerSource> for SignalSource {
    fn from(pointer: PointerSource) -> Self {
        pointer
            .device
            .map_or(Self::Pointer(pointer.id), Self::Device)
    }
}

/// One contact's packet in flight; dropping it, also in an unwind, pops it.
struct InFlight<'a> {
    stack: &'a RefCell<SmallVec<[PointerId; 2]>>,
}

impl Drop for InFlight<'_> {
    fn drop(&mut self) {
        self.stack.borrow_mut().pop();
    }
}

/// Restores the arena's dispatched input sequence when a dispatch scope ends
/// or unwinds.
struct DispatchedGuard<'a> {
    arena: &'a GestureArena,
    outer: Option<DispatchedInput>,
}

impl Drop for DispatchedGuard<'_> {
    fn drop(&mut self) {
        self.arena.set_dispatched(self.outer);
    }
}

struct DetachedPointerSequence {
    cached: Option<CachedPointerRoute>,
    /// The terminal the regions that heard the contact's down are owed.
    tap: Option<OwedTap>,
    pending_moves: SmallVec<[PendingMoveState; 1]>,
    arena: DetachedArenaBatch,
}

#[derive(Clone, Copy)]
enum MotionFlush {
    Frame(Option<(web_time::Instant, web_time::Instant)>),
    BeforeInput,
}

/// What [`GestureBinding::dispatch_pointer_on`] did with one input.
#[must_use]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DispatchOutcome {
    sequence: Option<InputSequenceId>,
}

impl DispatchOutcome {
    /// The input sequence the event belonged to: its contact's, or its wheel
    /// or trackpad latch's. `None` for hover, device lifecycle, and input the
    /// binding refused.
    #[must_use]
    pub const fn sequence(&self) -> Option<InputSequenceId> {
        self.sequence
    }
}

/// A source of input that is not a pointer contact (ADR-0207 §4).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ContactlessSource {
    /// Keys driving a gesture's equivalent, such as arrow-key scrolling.
    Keyboard,
    /// An assistive-technology action.
    Assistive,
    /// The application itself: `reveal`, a programmatic scroll.
    Programmatic,
    /// Scrolling the framework drives while something is dragged near an edge.
    AutoScroll,
}

impl ContactlessSource {
    /// The reserved device a sequence of this source runs on.
    #[must_use]
    pub const fn device(self) -> DeviceId {
        match self {
            Self::Keyboard => DeviceId::KEYBOARD,
            Self::Assistive => DeviceId::ASSISTIVE,
            Self::Programmatic | Self::AutoScroll => DeviceId::PROGRAMMATIC,
        }
    }
}

/// A contactless input sequence a binding started: its identity and the
/// device it runs on, which with the surface keys its latches.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ContactlessSequence {
    /// The sequence's identity.
    pub id: InputSequenceId,
    /// The reserved device of its source.
    pub device: DeviceId,
}

/// A resampling policy change was requested while contact sequences were
/// active.
///
/// Sampling is a sequence-level invariant: one contact is either direct or
/// resampled for its entire lifetime. Rejecting a mid-sequence mode change
/// prevents duplicate queues and discontinuities in velocity estimation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error(
    "cannot change pointer resampling while {active_pointer_count} pointer sequence(s) are active"
)]
pub struct ResamplingModeChangeError {
    active_pointer_count: usize,
}

impl ResamplingModeChangeError {
    /// Number of active pointer sequences that prevented the change.
    #[inline]
    #[must_use]
    pub const fn active_pointer_count(self) -> usize {
        self.active_pointer_count
    }
}

/// An explicit resampling window did not advance beyond its sample time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("pointer sampling window must satisfy next_sample_time > sample_time")]
pub struct InvalidSamplingWindow;

/// Central coordinator for gesture event handling.
///
/// GestureBinding manages the complete lifecycle of pointer events:
/// - Performs hit testing on pointer down
/// - Caches hit test results for subsequent events
/// - Coalesces high-frequency pointer move events (100+ events/sec → 1 per
///   frame)
/// - Routes events through the PointerRouter
/// - Manages arena lifecycle (close on down, sweep on up)
///
/// # Ownership
///
/// A UI runtime owns one `GestureBinding`. Prefer accessing the binding through
/// the active `UiRuntime`; process-global gesture ownership is
/// intentionally not part of ADR-0027.
///
/// # Event Coalescing
///
/// Desktop platforms can generate 100+ mouse move events per second.
/// GestureBinding delivers one current move per pointer, surface and frame,
/// retaining earlier hardware samples in its coalesced history for velocity
/// consumers. Call `flush_pending_moves()` once per frame to process the events.
///
/// # Thread affinity
///
/// `GestureBinding` is owner-local and `!Send + !Sync` (ADR-0207 §8). Its
/// pointer router and executable gesture callbacks are not `Send + Sync`;
/// render hit-test entries and route tokens remain on the separate data plane.
pub struct GestureBinding {
    close: CloseCoordinator,
    capture_wake: RefCell<Option<std::rc::Weak<dyn Fn()>>>,
    contacts: PointerSequences,
    moves: MoveCoalescer,
    scrolls: ScrollSequences,
    pan_zooms: PanZoomSequences,
    touchpad_swipes: touchpad_swipes::TouchpadSwipes,

    /// Sampling mode captured by each pointer sequence at Down.
    ///
    /// Mode changes are accepted only while there are no active contacts.
    resampling_enabled: Cell<bool>,

    /// The time between two frames, which a sample looks ahead by. Read
    /// only while `resampling_enabled` is true.
    sample_period: Cell<web_time::Duration>,
    clock: Rc<dyn MonotonicClock>,

    /// Routes pointer events to registered handlers.
    pointer_router: PointerRouter,

    /// Per-surface, per-device enter/exit/hover/cursor state for this presentation.
    mouse_tracker: MouseTracker,

    /// Resolves conflicts between competing gesture recognizers.
    ///
    /// Binding-owned ([`SweepModel::BindingDriven`](crate::gesture::SweepModel)):
    /// this binding runs the close-on-down / sweep-on-up lifecycle itself in
    /// [`handle_pointer_event`](Self::handle_pointer_event), and an app shell
    /// hands a clone of this handle to the view subtree (via flui-widgets'
    /// `GestureArenaScope`) so every detector below competes here without any
    /// recognizer self-closing or self-sweeping the shared arena.
    arena: ArenaDriver,

    /// The per-kind gesture presets host observations resolve over.
    default_profiles: GestureSettingsSource,

    /// Issues embedded-surface identities; refuses at exhaustion.
    surfaces: IdMint<NonZeroU64>,

    /// Issues every input sequence identity this binding's contacts, wheel
    /// latches and contactless sources carry; refuses at exhaustion
    /// (ADR-0207 §4).
    sequences: Rc<IdMint<InputSequenceId>>,
    /// Contacts whose packet a dispatch on the stack is delivering, innermost
    /// last.
    in_flight: RefCell<SmallVec<[PointerId; 2]>>,
    /// Storage of the hit paths of this presentation.
    hit_paths: HitPaths,
    /// The presentation's tap regions (ADR-0424 §2). The build owner of the presentation
    /// holds the same `Rc`.
    tap_regions: Rc<TapRegionRegistry>,
    /// Tap terminals a close asked for from inside a dispatch took over: their end is
    /// committed, and the close's retirement tells them `Cancel` or nothing by its mode.
    owed_taps: RefCell<SmallVec<[OwedTap; 1]>>,
    /// Detached pan-zoom retirement tickets whose delivery was withheld by a close;
    /// `retire_closed` settles them in the close's mode.
    owed_pan_zoom_tickets: RefCell<Vec<pan_zoom_sequences::StagedTicket>>,
}

impl Default for GestureBinding {
    fn default() -> Self {
        Self::new()
    }
}

impl GestureBinding {
    /// Create a new GestureBinding with default settings.
    ///
    /// `GestureBinding` is owner-local; prefer using the binding owned by the
    /// active UI runtime over a process global.
    pub fn new() -> Self {
        Self::with_settings_and_clock(
            GestureSettings::default(),
            Rc::new(flui_foundation::SystemClock),
        )
    }

    /// Create with specific settings: one profile, or one per pointer kind.
    pub fn with_settings(settings: impl Into<GestureProfiles>) -> Self {
        Self::with_settings_and_clock(settings, Rc::new(flui_foundation::SystemClock))
    }

    /// Create against an explicit monotonic clock.
    ///
    /// This is the canonical constructor for deterministic runtimes such as
    /// a headless host's UI runtime: the binding, its arena, and every recognizer deadline
    /// observe the same clock instead of a test harness owning a second arena.
    pub fn with_clock(clock: Rc<dyn MonotonicClock>) -> Self {
        Self::with_settings_and_clock(GestureSettings::default(), clock)
    }

    /// Create against an explicit clock with chosen gesture presets, the
    /// baseline that host observations resolve over for each pointer kind
    /// (ADR-0212).
    pub fn with_settings_and_clock(
        settings: impl Into<GestureProfiles>,
        clock: Rc<dyn MonotonicClock>,
    ) -> Self {
        let default_profiles = GestureSettingsSource::new(settings);
        let sequences = Rc::new(IdMint::new());
        let arena = GestureArena::binding_driven(Rc::clone(&clock))
            .with_settings(default_profiles.provider());
        arena.share_sequence_mint(Rc::clone(&sequences));
        Self {
            close: CloseCoordinator::default(),
            capture_wake: RefCell::new(None),
            contacts: PointerSequences::default(),
            moves: MoveCoalescer::default(),
            scrolls: ScrollSequences::default(),
            pan_zooms: PanZoomSequences::default(),
            touchpad_swipes: touchpad_swipes::TouchpadSwipes::default(),
            resampling_enabled: Cell::new(false),
            sample_period: Cell::new(DEFAULT_SAMPLE_PERIOD),
            clock: Rc::clone(&clock),
            pointer_router: PointerRouter::new(),
            mouse_tracker: MouseTracker::new(),
            arena: ArenaDriver::new(arena),
            default_profiles,
            surfaces: IdMint::new(),
            sequences,
            in_flight: RefCell::default(),
            hit_paths: HitPaths::default(),
            tap_regions: TapRegionRegistry::new(),
            owed_taps: RefCell::default(),
            owed_pan_zoom_tickets: RefCell::default(),
        }
    }

    /// Publish the input being dispatched, in the arena's one cell: the
    /// outcome reports its sequence, a consumer reads it from the arena, and
    /// haptics requested meanwhile carry it. The admission that resolved the
    /// input publishes it; each dispatch restores the outer value on leaving.
    fn publish_dispatched(&self, input: DispatchedInput) {
        self.arena.arena().set_dispatched(Some(input));
    }

    /// Publish the sequence of the contact being dispatched and the surface
    /// that admitted its Down: a contest the contact opens meanwhile decides
    /// it, and ends when that surface is withdrawn.
    fn publish_contact_sequence(
        &self,
        pointer: PointerId,
        sequence: InputSequenceId,
        surface: InputSurface,
    ) {
        self.arena.note_contact(sequence, surface);
        self.publish_dispatched(DispatchedInput::Contact { pointer, sequence });
    }

    /// Mint the identity of a surface embedded in this binding's window: the
    /// mint under `UiRuntime::embed_surface`, which an embedder calls, since
    /// it also binds the render subtree the surface shows. An identity minted
    /// here alone shows no subtree, and the UI runtime refuses its input.
    ///
    /// Input routed through [`dispatch_pointer_on`](Self::dispatch_pointer_on)
    /// with this surface keeps its own hover, move coalescing and wheel and
    /// pan-zoom latches, apart from the window's, and the hit tests it is given
    /// answer in that surface's coordinates.
    /// [`withdraw_surface`](Self::withdraw_surface) ends what it has open.
    ///
    /// # Errors
    ///
    /// [`SurfaceIdsExhausted`] once every identity was minted; the binding then
    /// refuses permanently rather than reissue one.
    pub fn embed_surface(&self) -> Result<InputSurface, SurfaceIdsExhausted> {
        let id = self.surfaces.next().map_err(|_| SurfaceIdsExhausted)?;
        Ok(InputSurface::Embedded(EmbeddedSurfaceId::new(id)))
    }

    /// This binding with its next sequence identity `last + 1`, so a test can
    /// reach exhaustion without minting every identity before it.
    #[cfg(feature = "testing")]
    #[must_use]
    pub fn with_sequences_after(mut self, last: u64) -> Self {
        self.sequences = Rc::new(IdMint::starting_after(last));
        self.arena
            .arena()
            .share_sequence_mint(Rc::clone(&self.sequences));
        self
    }

    /// Start a contactless input sequence: an assistive action, keyboard
    /// scrolling, a programmatic scroll or an auto-scroll.
    ///
    /// The binding is the only issuer, so the sequence never shares an id with
    /// a contact or latch of this binding. Its device is the source's reserved
    /// one ([`ContactlessSource::device`]), which no hardware takes.
    ///
    /// # Errors
    ///
    /// [`IdExhausted`] once every identity was issued; the binding refuses
    /// permanently rather than reissue one.
    pub fn begin_contactless(
        &self,
        source: ContactlessSource,
    ) -> Result<ContactlessSequence, IdExhausted> {
        Ok(ContactlessSequence {
            id: self.sequences.next()?,
            device: source.device(),
        })
    }

    /// Run `body` as input of the contactless `sequence` this binding began
    /// ([`begin_contactless`](Self::begin_contactless)): a consumer it reaches
    /// reads the sequence from
    /// [`GestureArena::dispatched_sequence`](crate::gesture::GestureArena::dispatched_sequence),
    /// as it reads a contact's or a wheel latch's. The previous value comes
    /// back when `body` returns or unwinds. It runs as one dispatch of this
    /// binding.
    pub fn dispatch_contactless<R>(
        &self,
        sequence: InputSequenceId,
        body: impl FnOnce() -> R,
    ) -> R {
        struct Restore<'a> {
            arena: &'a GestureArena,
            outer: Option<DispatchedInput>,
        }
        impl Drop for Restore<'_> {
            fn drop(&mut self) {
                self.arena.set_dispatched(self.outer);
            }
        }
        let arena = self.arena.arena();
        // A dispatch of its own: a decision the body commits delivers to
        // gesture observers after the borrows are gone, and a close it
        // requests waits for the body to return.
        self.dispatch(|| {
            let _restore = Restore {
                outer: arena.set_dispatched(Some(DispatchedInput::Contactless(sequence))),
                arena,
            };
            body()
        })
    }

    /// Run `body` as one dispatch of this binding. A close requested while any
    /// dispatch runs retires the binding's state when the outermost returns,
    /// after `body`'s borrows are gone; a failure of `body` stays the first
    /// and makes that retirement preserving.
    fn dispatch<R>(&self, body: impl FnOnce() -> R) -> R {
        // Gesture observers run once the outermost dispatch is done, with no
        // binding or arena state borrowed, including after a failed dispatch:
        // the decisions it committed are still facts.
        let observers = std::rc::Rc::clone(self.arena.arena().observers());
        let hold = observers.hold();
        let frozen = self.is_hover_frozen();
        self.close.enter();
        let mut first = FirstPanic::new();
        let outcome = first.contain(|| {
            let value = body();
            // A verdict the body reached hands its continuing contact over.
            self.settle_claims().resume();
            value
        });
        self.leave_dispatch(&mut first);
        // Hover held still while a moving member owned a contact; once it
        // lets go, the next frame's refresh hit-tests where each source went.
        // Ending a latch schedules no frame of its own, so ask for one, also
        // when the dispatch that ended it failed, unless the binding closed.
        if frozen && !self.close.is_closed() && !self.is_hover_frozen() {
            self.mouse_tracker.note_hover_unfrozen();
            let _: Option<()> = first.contain(|| self.request_hover_refresh());
        }
        drop(hold);
        observers.deliver();
        match outcome {
            Some(value) => {
                first.resume();
                value
            }
            None => first
                .into_caught()
                .expect("BUG: a dispatch that returned nothing holds its panic")
                .raise(),
        }
    }

    /// Ask the presentation's frame requester for a frame, whose ambient
    /// refresh brings hover up to date. Without a requester there is no frame
    /// driver to ask.
    fn request_hover_refresh(&self) {
        let wake = self
            .capture_wake
            .borrow()
            .as_ref()
            .and_then(std::rc::Weak::upgrade);
        if let Some(wake) = wake {
            let mut failure = crate::close::ClosePanic::new();
            failure.invoke(|| wake());
            failure.retire(wake);
            failure.finish();
        }
    }

    /// Leave one dispatch. The outermost settles every close owed to it,
    /// including one a callback of that settlement requests, and keeps the
    /// first failure of a settlement in `first` unless it already holds one.
    /// A close settled after a failure is preserving.
    fn leave_dispatch(&self, first: &mut FirstPanic) {
        if !self.close.leave() {
            return;
        }
        while let Some(mode) = self.close.take_pending() {
            let mode = if first.is_held() {
                CloseMode::PreservingFailure
            } else {
                mode
            };
            // The drain is a dispatch too: a close it causes waits for this loop.
            self.close.enter();
            let _: Option<()> = first.contain(|| self.retire_closed(mode));
            self.close.leave();
        }
    }

    // ========================================================================
    // ========================================================================

    pub(crate) fn set_pointer_capture_wake(&self, wake: std::rc::Weak<dyn Fn()>) {
        self.arena.arena().set_deadline_wake(wake.clone());
        *self.capture_wake.borrow_mut() = Some(wake);
    }

    pub(crate) fn deadlines_with_recovery(
        &self,
        now: web_time::Instant,
        poll_due: bool,
        recovery: &mut flui_foundation::panic::RecoveryScope<'_>,
    ) {
        self.dispatch(|| {
            let arena = self.arena.arena();
            arena.with_recovery_context(recovery, |scope| {
                if poll_due {
                    arena.invoke_with_recovery(
                        flui_foundation::panic::FailureClass::Delivery,
                        scope,
                        |_| {
                            self.drain_capture_losses(None).resume();
                        },
                    );
                }
                let now = crate::events::event_time_of(self.clock.as_ref(), now);
                arena.deadlines_with_recovery(now, poll_due, scope);
            });
        });
    }

    /// Enable per-pointer event resampling on [`Self::flush_pending_moves`].
    ///
    /// Off by default. When on, every pointer that emits a `Move` event
    /// gets its own [`PointerEventResampler`](crate::pointer::PointerEventResampler) (one per `PointerId`),
    /// paced by [`Self::sample_period`]. On
    /// [`Self::flush_pending_moves`], each resampler is sampled once
    /// per frame and the resampled events are dispatched through the
    /// same routing path as direct events.
    ///
    /// Idempotent. A mode change is rejected while any contact is active:
    /// resampling is a property of the complete Down-to-Up sequence, not a
    /// switchable event filter.
    ///
    /// # Errors
    ///
    /// Returns [`ResamplingModeChangeError`] when `enabled` differs from the
    /// current mode and at least one pointer sequence is active.
    pub fn set_resampling_enabled(&self, enabled: bool) -> Result<(), ResamplingModeChangeError> {
        if self.resampling_enabled.get() == enabled {
            return Ok(());
        }
        let active_pointer_count = self.contacts.len();
        if active_pointer_count != 0 {
            return Err(ResamplingModeChangeError {
                active_pointer_count,
            });
        }
        self.resampling_enabled.set(enabled);
        Ok(())
    }

    /// Returns whether per-pointer resampling is enabled.
    #[inline]
    #[must_use]
    pub fn is_resampling_enabled(&self) -> bool {
        self.resampling_enabled.get()
    }

    /// Sets the time between two frames, which each resampler looks ahead by from its next sample
    /// on; zero stands for [`DEFAULT_SAMPLE_PERIOD`], since a sample needs a later one to look to.
    pub fn set_sample_period(&self, period: web_time::Duration) {
        let period = if period.is_zero() {
            DEFAULT_SAMPLE_PERIOD
        } else {
            period
        };
        self.sample_period.set(period);
    }

    /// The time between two frames that resampling looks ahead by.
    #[inline]
    #[must_use]
    pub fn sample_period(&self) -> web_time::Duration {
        self.sample_period.get()
    }

    /// Number of active per-pointer resamplers.
    #[inline]
    #[must_use]
    pub(crate) fn active_resampler_count(&self) -> usize {
        self.contacts.active_resampler_count()
    }

    /// Whether accepted contact samples still need an owner frame.
    /// An active contact with an empty queue creates no sampling demand.
    #[must_use]
    pub fn has_pending_pointer_samples(&self) -> bool {
        self.contacts.has_pending_samples()
    }

    // ========================================================================
    // Component Accessors
    // ========================================================================

    /// Get the pointer router.
    #[inline]
    pub fn pointer_router(&self) -> &PointerRouter {
        &self.pointer_router
    }

    /// The pointer left the hosting window: fire `on_exit` for every
    /// hovered region, on the window and every surface embedded in it, but not on a popup of it, which
    /// reports its own leave, and
    /// reset the cursor. The platform's window-leave signal
    /// (`CursorLeft`) routes here; without it a widget hovered at the moment
    /// the cursor crosses the window edge stays hovered forever. Must run
    /// inside the owner lane scope, like every other dispatch on this binding.
    ///
    /// Hover moves queued for the next frame are dropped first: delivered
    /// after the leave they would hover regions that heard their `on_exit`.
    pub fn handle_pointer_left_window(&self) {
        if self.close.is_closed() {
            return;
        }
        self.dispatch(|| {
            let mut first_panic = self.drop_queued_hovers(|(on, _), _| on.is_left_with_window());
            if !self.close.withholds_delivery() {
                let left = caught(|| self.mouse_tracker.dispatch_window_left());
                keep_first(&mut first_panic, left, "window left");
            }
            first_panic.resume();
        });
    }

    /// Drop the queued hover moves `leaving` selects, before the leave that
    /// ends their pointer's hover is delivered, retiring their hit paths
    /// outside the queue's borrow.
    fn drop_queued_hovers(&self, leaving: impl Fn(MoveKey, &PointerEvent) -> bool) -> FirstPanic {
        let mut first_panic = FirstPanic::new();
        for hit_test in self.moves.remove_queued_hovers(leaving) {
            hit_test.retire_metadata(&mut first_panic);
        }
        first_panic
    }

    /// Whether hover is frozen: a moving member owns a continuing contact (a
    /// latched scroll or drag), or a consumer claimed a trackpad pan-zoom
    /// session (ADR-0208 rule 6). Meanwhile no region is entered or exited
    /// and the cursor holds; moves only record where each source went, and
    /// the first refresh after the latch ends hit-tests there. A frame driver
    /// skips its ambient hover refresh
    /// ([`MouseTracker::refresh_devices`]) while this holds.
    #[must_use]
    pub fn is_hover_frozen(&self) -> bool {
        self.arena
            .arena()
            .is_motion_latched(|pointer| self.contacts.contains(pointer))
            || self.pan_zooms.any_claimed()
    }

    /// Whether `scroll` on `surface` goes on with a sequence something already took: that gets it
    /// though the pointer has left it since. For a host that shows the surface over content of its
    /// own, which scrolls too.
    #[must_use]
    pub fn is_scroll_claimed(&self, surface: InputSurface, scroll: &ScrollEvent) -> bool {
        let now = crate::events::interaction_now(self.clock.as_ref());
        self.scrolls.is_claimed(surface, scroll, now)
    }

    /// The paths a hit test of this presentation walks into.
    #[inline]
    #[must_use]
    pub fn hit_paths(&self) -> &HitPaths {
        &self.hit_paths
    }

    /// Mouse tracking state owned by the same presentation as gesture routes.
    #[inline]
    #[must_use]
    pub fn mouse_tracker(&self) -> &MouseTracker {
        &self.mouse_tracker
    }

    /// Get the gesture arena.
    #[inline]
    pub fn arena(&self) -> &GestureArena {
        self.arena.arena()
    }

    /// The presentation's tap regions (ADR-0424 §2): the registry every contact's down is
    /// classified against. The presentation's build owner holds the same `Rc`, through which
    /// a region's state registers.
    #[inline]
    pub fn tap_regions(&self) -> &Rc<TapRegionRegistry> {
        &self.tap_regions
    }

    /// The per-kind gesture presets host observations resolve over: the ones
    /// this binding was created with, or their latest replacement.
    #[must_use]
    pub fn default_profiles(&self) -> GestureProfiles {
        self.default_profiles.snapshot()
    }

    /// Replace the per-kind presets host observations resolve over; the
    /// arena checks new compositions against them at once. Returns whether
    /// they changed. The owner re-resolves the host's observations over them
    /// for new contacts; a contact already admitted keeps its settings.
    pub fn replace_default_profiles(&self, profiles: impl Into<GestureProfiles>) -> bool {
        self.default_profiles.replace(profiles)
    }

    // ========================================================================
    // Event Handling
    // ========================================================================

    /// Handle a pointer event the window reported.
    ///
    /// This is the main entry point for processing pointer events.
    /// The `hit_test_fn` is called on pointer down to determine which
    /// targets are under the pointer.
    ///
    /// # Arguments
    ///
    /// * `event` - The pointer event to handle
    /// * `hit_test_fn` - Function to perform hit testing (called on pointer
    ///   down)
    ///
    /// See the [`crate::binding`] module example for constructing a checked Down and supplying
    /// the hit-test callback.
    pub fn handle_pointer_event<F>(&self, event: &PointerEvent, hit_test_fn: F)
    where
        F: FnOnce(Offset<f64>) -> HitTestResult,
    {
        let _ = self.dispatch_pointer_on(InputSurface::Window, event, hit_test_fn);
    }

    /// Dispatch a pointer event `surface` reported, and report the input
    /// sequence it belonged to; `hit_test_fn` answers in that surface's
    /// coordinates.
    ///
    /// Hover, move coalescing and wheel and pan-zoom latches are kept per
    /// surface. A contact belongs to the surface that admitted its Down: its
    /// Move/Up/Cancel are delivered on that route even when another surface
    /// reports them, so a drag that leaves its surface stays with it.
    ///
    /// A Down mints its contact's [`InputSequenceId`]; the contact's Move, Up
    /// and Cancel carry the same one. A wheel or trackpad packet carries its
    /// latch's. Hover and device lifecycle belong to no sequence. A binding
    /// whose identities are exhausted refuses new contacts and latches.
    ///
    /// `hit_test_fn` answers a [`DownHit`], or a bare [`HitTestResult`] for a walk of the
    /// whole window that nothing cut. A Down's answer decides which tap regions hear the
    /// contact and on which side (ADR-0424 §3): an unanswered Down reaches no region, and a
    /// cut one is outside none.
    pub fn dispatch_pointer_on<F, H>(
        &self,
        surface: InputSurface,
        event: &PointerEvent,
        hit_test_fn: F,
    ) -> DispatchOutcome
    where
        F: FnOnce(Offset<f64>) -> H,
        H: Into<DownHit>,
    {
        let arena = self.arena.arena();
        let restore = self.scoped_dispatched();
        let mut hit_test = Some(|at| Into::<DownHit>::into(hit_test_fn(at)));
        self.dispatch_pointer_kernel(surface, event, HitTestOnce::new(&mut hit_test));
        let outcome = DispatchOutcome {
            sequence: crate::events::PointerEventExt::pointer_id(event)
                .and(arena.dispatched_sequence()),
        };
        drop(restore);
        outcome
    }

    /// Save the currently dispatched input sequence and restore it on drop,
    /// including on unwind.
    fn scoped_dispatched(&self) -> DispatchedGuard<'_> {
        let arena = self.arena.arena();
        DispatchedGuard {
            outer: arena.set_dispatched(None),
            arena,
        }
    }

    fn dispatch_pointer_kernel(
        &self,
        surface: InputSurface,
        event: &PointerEvent,
        hit_test: HitTestOnce<'_>,
    ) {
        if self.close.is_closed() {
            let mut failure = ClosePanic::for_rejection(self.close.tombstone().mode());
            failure.retire(hit_test);
            failure.finish();
            return;
        }
        self.dispatch(|| {
            let _in_flight = crate::events::PointerEventExt::pointer_id(event)
                .map(|pointer| self.deliver_packet_of(pointer));
            let ending = matches!(
                event,
                PointerEvent::Down(_) | PointerEvent::Up(_) | PointerEvent::Cancel(_)
            )
            .then(|| crate::events::PointerEventExt::pointer_id(event))
            .flatten();
            let mut first = self.drain_capture_losses(ending);
            if self.close.is_closed() {
                keep_first(
                    &mut first,
                    caught(|| drop(hit_test)),
                    "closed pointer hit test retirement",
                );
            } else {
                let delivered = caught(|| {
                    self.handle_pointer_event_kernel(surface, event, hit_test, &mut first);
                });
                keep_first(&mut first, delivered, "pointer input after capture loss");
            }
            first.resume();
        });
    }

    /// Handle pointer event without hit testing.
    ///
    /// Use this when you already have a hit test result or want to
    /// manually control hit testing.
    pub fn handle_pointer_event_with_result(&self, event: &PointerEvent, result: &HitTestResult) {
        self.handle_pointer_event(event, |_| result.clone());
    }

    // ========================================================================
    // Event Coalescing
    // ========================================================================

    /// Flush pending coalesced move events.
    ///
    /// Call this once per frame to process all coalesced pointer move events.
    /// Returns the number of events processed.
    ///
    /// # Example
    ///
    /// ```rust
    /// use flui_interaction::binding::GestureBinding;
    /// let binding = GestureBinding::new();
    /// // The presentation calls this before layout and paint each frame.
    /// assert_eq!(binding.flush_pending_moves(), 0); // no input queued yet
    /// ```
    pub fn flush_pending_moves(&self) -> usize {
        if self.close.is_closed() {
            return 0;
        }
        // Anchored at the binding's clock, never the wall clock: a replay
        // driven by a virtual clock samples the same window (ADR-0207 §2).
        let sample_window = self
            .is_resampling_enabled()
            .then(|| {
                let now = self.clock.now();
                now.checked_add(self.sample_period.get())
                    .map(|next| (now, next))
            })
            .flatten();
        self.dispatch(|| self.flush_pending_moves_kernel(MotionFlush::Frame(sample_window)))
    }

    /// Deliver this presentation's accepted measured motion before an observing
    /// input operation, without advancing frame time or ending contacts.
    /// Reentrant motion remains queued for a later operation or frame.
    ///
    /// The runtime calls this before Keyboard and IME dispatch. Ordinary frame
    /// interpolation remains the responsibility of [`Self::flush_pending_moves`].
    pub fn flush_pending_input(&self) -> usize {
        if self.close.is_closed() {
            return 0;
        }
        self.dispatch(|| self.flush_pending_moves_kernel(MotionFlush::BeforeInput))
    }

    /// Flush pending moves with an explicit sampling window.
    ///
    /// This is the deterministic entry point for replay and test clocks. It
    /// also makes the ownership boundary explicit: the presentation scheduler
    /// supplies frame time, while each active pointer sequence owns its
    /// resampler state.
    ///
    /// # Errors
    ///
    /// Returns [`InvalidSamplingWindow`] when
    /// `next_sample_time <= sample_time`.
    pub fn flush_pending_moves_at(
        &self,
        sample_time: web_time::Instant,
        next_sample_time: web_time::Instant,
    ) -> Result<usize, InvalidSamplingWindow> {
        if next_sample_time <= sample_time {
            return Err(InvalidSamplingWindow);
        }
        if self.close.is_closed() {
            return Ok(0);
        }
        Ok(self.dispatch(|| {
            self.flush_pending_moves_kernel(MotionFlush::Frame(Some((
                sample_time,
                next_sample_time,
            ))))
        }))
    }

    fn deliver_pending_moves(&self, mode: MotionFlush) -> usize {
        if self.contacts.is_retiring_any() {
            return 0;
        }
        // Most frames have no motion and no released capture to settle.
        if matches!(mode, MotionFlush::Frame(_))
            && !self.is_resampling_enabled()
            && !self.moves.has_queued()
            && !self.contacts.has_release_request()
        {
            return 0;
        }

        let mut first_panic = match mode {
            MotionFlush::Frame(_) => self.drain_capture_losses(None),
            MotionFlush::BeforeInput => FirstPanic::new(),
        };
        if self.close.withholds_delivery() {
            first_panic.resume();
            return 0;
        }
        // Freeze the complete direct/coalesced frame batch before any user
        // callback runs. Re-entrant moves replace their exact marker and
        // therefore always belong to the next frame.
        let drained = self.moves.freeze();

        let mut count = 0;
        let contact_captures: SmallVec<[Rc<ContactCapture>; 4]> =
            if matches!(mode, MotionFlush::BeforeInput) {
                drained
                    .iter()
                    .filter_map(|frozen| {
                        let PendingMove::Contact { sequence, .. } = &frozen.pending else {
                            return None;
                        };
                        self.contacts.capture_of(frozen.key.1, *sequence)
                    })
                    .collect()
            } else {
                SmallVec::new()
            };
        // Replacement queued markers do not revoke this committed input prefix.
        // Capture release must therefore also recognize its delivery authority.
        let contact_deliveries: SmallVec<[_; 4]> = contact_captures
            .iter()
            .map(|capture| capture.begin_delivery())
            .collect();
        if matches!(mode, MotionFlush::BeforeInput) {
            // Freeze every measured prefix before callbacks or capture-loss
            // settlement. A callback for A cannot pull newer B motion into this
            // accepted round. Capture guards protect each committed prefix from
            // reentrant release until all its measured packets are delivered.
            let measured: SmallVec<[_; 4]> = self
                .contacts
                .resampler_snapshots()
                .into_iter()
                .map(|snapshot| {
                    let events = snapshot.resampler.prepare_pending_events();
                    (snapshot, events)
                })
                .collect();
            let deliveries: SmallVec<[_; 4]> = measured
                .iter()
                .map(|(snapshot, _)| snapshot.capture.begin_delivery())
                .collect();
            let losses = self.drain_capture_losses(None);
            keep_first(&mut first_panic, losses, "input prefix capture loss");
            for (snapshot, events) in &measured {
                if self.close.withholds_delivery() {
                    break;
                }
                for event in events.deliveries() {
                    if self.close.withholds_delivery() {
                        break;
                    }
                    if self
                        .contacts
                        .is_current(snapshot.pointer_id, snapshot.sequence)
                    {
                        let _dispatched = self.scoped_dispatched();
                        self.publish_contact_sequence(
                            snapshot.pointer_id,
                            snapshot.sequence.0,
                            snapshot.surface,
                        );
                        let _in_flight = self.deliver_packet_of(snapshot.pointer_id);
                        let delivered = self.dispatch_event_with_capture(
                            &event,
                            snapshot.token.as_ref(),
                            Some(&snapshot.capture),
                        );
                        keep_first(&mut first_panic, delivered, "measured motion before input");
                        count += 1;
                    }
                }
            }
            drop(deliveries);
        }
        // A resampled contact has exactly one queue: the resampler owned by
        // its cached Down route. Snapshot route capabilities before callbacks
        // so no map borrow crosses executable user code.
        if !self.close.withholds_delivery()
            && self.is_resampling_enabled()
            && let MotionFlush::Frame(Some((sample_time, next_sample_time))) = mode
        {
            for snapshot in self.contacts.resampler_snapshots() {
                if self.close.withholds_delivery() {
                    break;
                }
                let ResamplerSnapshot {
                    pointer_id,
                    sequence,
                    surface,
                    token,
                    resampler,
                    capture,
                } = snapshot;
                let delivery = capture.begin_delivery();
                resampler.sample(sample_time, next_sample_time, |resampled| {
                    if !self.close.withholds_delivery()
                        && self.contacts.is_current(pointer_id, sequence)
                    {
                        let _dispatched = self.scoped_dispatched();
                        self.publish_contact_sequence(pointer_id, sequence.0, surface);
                        let _in_flight = self.deliver_packet_of(pointer_id);
                        let delivered = self.dispatch_event(&resampled, token.as_ref());
                        keep_first(&mut first_panic, delivered, "resampled pointer move");
                        count += 1;
                    }
                });
                drop(delivery);
            }
        }

        for FrozenMove {
            key,
            generation,
            pending,
        } in drained
        {
            if self.close.withholds_delivery() {
                if let PendingMove::Hover { hit_test, .. } = pending {
                    hit_test.retire_metadata(&mut first_panic);
                }
                drop(self.moves.remove_if_in_flight(key, generation));
                continue;
            }
            let pointer_id = key.1;
            if !self.moves.is_in_flight(key, generation) {
                let accepted_contact = matches!(mode, MotionFlush::BeforeInput)
                    && matches!(&pending, PendingMove::Contact { sequence, .. }
                        if self.contacts.is_current(pointer_id, *sequence));
                if !accepted_contact {
                    if let PendingMove::Hover { hit_test, .. } = pending {
                        hit_test.retire_metadata(&mut first_panic);
                    }
                    continue;
                }
            }
            match pending {
                PendingMove::Contact { event, sequence } => {
                    if self.contacts.is_current(pointer_id, sequence) {
                        let _dispatched = self.scoped_dispatched();
                        self.publish_contact_sequence(pointer_id, sequence.0, key.0);
                        let _in_flight = self.deliver_packet_of(pointer_id);
                        let delivered = self.dispatch_on_cached_route(pointer_id, &event);
                        keep_first(&mut first_panic, delivered, "coalesced contact move");
                        count += 1;
                    }
                }
                PendingMove::Hover { event, hit_test } => {
                    // `MouseRegion::on_hover` has no device-kind gate
                    // (unlike the mouse/stylus-only enter/exit tracking)
                    // and rides the same coalesced dispatch cadence as the
                    // ordinary hit-test targets, not the immediate
                    // per-raw-event enter/exit update. It interleaves with
                    // those ordinary targets in ONE per-entry, leaf-first
                    // walk (`dispatch_ephemeral_with_hover_interleaved`) so a
                    // `Listener` and a nested `MouseRegion` fire in hit-test
                    // order relative to each other, not as two separate full
                    // passes.
                    let delivered = if self.is_hover_frozen() {
                        self.dispatch_ephemeral(&event, &hit_test)
                    } else {
                        self.dispatch_ephemeral_with_hover_interleaved(&event, &hit_test)
                    };
                    keep_first(&mut first_panic, delivered, "coalesced hover move");
                    hit_test.retire_metadata(&mut first_panic);
                    count += 1;
                }
            }
            drop(self.moves.remove_if_in_flight(key, generation));
        }

        drop(contact_deliveries);
        let losses = self.drain_capture_losses(None);
        keep_first(&mut first_panic, losses, "frame capture loss");

        first_panic.resume();
        count
    }

    /// Check whether direct/coalesced motion, resampled motion, or a released
    /// pointer capture still needs a frame.
    #[inline]
    pub fn has_pending_motion(&self) -> bool {
        self.moves.has_queued()
            || self.contacts.has_pending_samples()
            || self.contacts.has_release_request()
    }

    /// Whether hover unfroze and still owes an ambient refresh pass on the
    /// next frame.
    #[inline]
    #[must_use]
    pub fn has_pending_hover_refresh(&self) -> bool {
        !self.close.is_closed()
            && !self.is_hover_frozen()
            && self.mouse_tracker.has_pending_refresh()
    }

    /// Get the number of queued motion events across both canonical paths.
    #[inline]
    pub fn pending_move_count(&self) -> usize {
        self.moves.queued_count() + self.contacts.pending_sample_count()
    }

    // ========================================================================
    // Pointer Sequence State
    // ========================================================================

    /// Check if there's a cached hit test for a pointer.
    #[inline]
    pub fn has_hit_test(&self, pointer_id: PointerId) -> bool {
        self.contacts.contains(pointer_id)
    }

    /// Cancel every binding-owned state slot for all active pointers.
    ///
    /// The route's targets hear nothing: no `Cancel` is dispatched to them. The arena
    /// abandons each contact and tells its members so, and then the tap regions a contact
    /// lists hear its `Cancel` (ADR-0424 §3).
    pub fn cancel_all_pointer_sequences(&self) {
        if self.close.is_closed() {
            return;
        }
        self.dispatch(|| {
            let Some(guard) = self.contacts.try_retire_all() else {
                return;
            };
            let panic = self.clear_all_pointer_state_capturing_panic();
            drop(guard);
            panic.resume();
        });
    }

    pub(crate) fn close_tombstones(&self) -> [CloseTombstone; 4] {
        [
            self.close.tombstone().clone(),
            self.arena.arena().close_tombstone(),
            self.pointer_router.close_tombstone(),
            self.mouse_tracker.close_tombstone(),
        ]
    }

    /// Close the binding. Idle, it retires its state now; from inside one of
    /// its own dispatches, it withdraws the arena's and the router's
    /// authority now and retires everything when the outermost dispatch
    /// returns.
    pub(crate) fn close_with_mode(&self, mode: CloseMode) {
        match self.close.close(mode) {
            Retirement::Now => self.dispatch(|| self.retire_closed(mode)),
            Retirement::AfterDispatch => {
                if mode == CloseMode::PreservingFailure {
                    for terminal in self.close_tombstones() {
                        terminal.preserve();
                    }
                }
                self.arena.withdraw();
                self.pointer_router.withdraw();
            }
        }
    }

    /// Drain every service of a closed binding and settle what they yield.
    fn retire_closed(&self, mode: CloseMode) {
        let _draining = self.close.draining();
        let mut failure = ClosePanic::for_close(mode, self.close.tombstone().clone());
        let drained_scrolls = self.scrolls.drain();
        let native_sequences = self.pan_zooms.drain();
        for contact in drained_scrolls {
            failure.invoke(|| scroll_contact::retire_contact(&contact));
            failure.retire(contact);
        }
        if !failure.preserving() {
            failure.invoke(|| {
                self.drain_capture_losses(None).resume();
            });
        }
        let mut owed_taps: SmallVec<[OwedTap; 2]> = self.owed_taps.take().into_iter().collect();
        let routes: Vec<_> = self
            .contacts
            .drain()
            .into_iter()
            .map(|(pointer, removed)| {
                let (route, owed) = removed.end(TapEnd::Cancel);
                owed_taps.extend(owed);
                (pointer, route)
            })
            .collect();
        for (_, route) in &routes {
            route.capture.close();
        }
        let moves = self.moves.drain();
        let swipes = self.touchpad_swipes.drain();
        let sync_preserved = |failure: &mut ClosePanic| {
            if self.close.tombstone().preserved() {
                failure.adopt(CloseMode::PreservingFailure);
            }
        };
        let mut native_tickets = self.owed_pan_zoom_tickets.take();
        for sequence in &native_sequences {
            native_tickets.extend(sequence.take_staged());
        }
        for (_, ticket) in native_tickets {
            sync_preserved(&mut failure);
            failure.run(|| (ticket.0)());
            sync_preserved(&mut failure);
            failure.retire(ticket.0);
        }
        for sequence in native_sequences {
            sync_preserved(&mut failure);
            failure.retire(sequence);
        }
        sync_preserved(&mut failure);
        let arena_mode = if failure.preserving() {
            CloseMode::PreservingFailure
        } else {
            CloseMode::Ordinary
        };
        failure.invoke(|| self.arena.drain(arena_mode));
        sync_preserved(&mut failure);
        // The regions are told where the arena's members are, in the mode its drain ran in:
        // an ordinary close tells `Cancel` until its first failure or preserving escalation,
        // and one that preserves a failure tells nobody.
        if arena_mode == CloseMode::Ordinary && !failure.preserving() {
            failure.invoke(|| {
                let mut first = FirstPanic::new();
                for owed in owed_taps {
                    if self.close.withholds_delivery() || first.is_held() {
                        drop(owed);
                        continue;
                    }
                    owed.tell_cancel_for_close(|| self.close.withholds_delivery(), &mut first);
                }
                first.resume();
            });
        } else {
            drop(owed_taps);
        }
        sync_preserved(&mut failure);
        let router_mode = if failure.preserving() {
            CloseMode::PreservingFailure
        } else {
            CloseMode::Ordinary
        };
        failure.invoke(|| self.pointer_router.close_with_mode(router_mode));
        for (_, route) in routes {
            if let Some(resampler) = route.resampler.as_ref() {
                resampler.clear();
            }
            if let Some(token) = route.token.as_ref() {
                token.retire_route_for_close(&mut failure);
            }
            failure.retire(route);
        }
        for (_, event) in moves {
            failure.retire(event);
        }
        // The arena drained above rejected each swipe's contest; its path
        // goes now.
        for swipe in swipes {
            let mut swipe_panic = FirstPanic::new();
            swipe.path.retire_metadata(&mut swipe_panic);
            failure.invoke(|| swipe_panic.resume());
        }
        if failure.preserving() {
            failure.invoke(|| self.arena.drain(CloseMode::PreservingFailure));
            failure.invoke(|| {
                self.pointer_router
                    .close_with_mode(CloseMode::PreservingFailure);
            });
        }
        failure.finish();
    }

    /// Refuse the contact of `pointer` that goes down over a picture its
    /// presentation no longer follows (ADR-0602 §4): nothing of it, another
    /// button pressed meanwhile included, reaches a target until a fresh Down
    /// from the same device.
    pub fn refuse_contact(&self, pointer: PointerSource) {
        self.contacts.refuse_released(pointer);
    }

    /// The contact of `pointer` that [`Self::refuse_contact`] refused ended.
    pub fn end_refused_contact(&self, pointer: PointerId) {
        self.contacts.finish_refusal(pointer);
    }

    /// Synthesize a terminal [`PointerEvent::Cancel`] for every pointer
    /// with an active contact sequence, delivered through the normal
    /// terminal path — recognizers observe a real Cancel (route dispatch,
    /// arena abandonment, cache release), exactly as if the platform had
    /// sent one.
    ///
    /// Call this when the window loses OS focus: a defocused window may
    /// never receive the Up matching an in-flight Down (alt-tab mid-drag),
    /// which would otherwise strand the sequence until a superseding Down.
    /// Platforms that honor this contract send a cancel for in-flight
    /// contacts when the view deactivates; FLUI's backends send no such
    /// event, so the app runner synthesizes it here.
    ///
    /// Unlike [`Self::cancel_all_pointer_sequences`], the teardown for pause and detach,
    /// whose route targets hear nothing, this delivers the Cancel to handlers, so a widget
    /// mid-drag can undo the gesture's visible effect. Hover state (pending hover moves,
    /// mouse tracker) is untouched: a pointer can keep hovering an unfocused window.
    pub fn cancel_active_pointers(&self) {
        if self.close.is_closed() {
            return;
        }
        self.dispatch(|| {
            let drained_scrolls = self.scrolls.drain();
            let native_sequences = self.pan_zooms.drain();
            // Forget the refusals of earlier contacts first: the capture
            // losses drained next, and the contacts cancelled below, record
            // refusals of their own that must survive this call.
            self.contacts.reset_refusals();
            let mut first_panic = self.drain_capture_losses(None);
            scroll_contact::retire_contacts(drained_scrolls, &mut first_panic);
            let contacts = self.contacts.contacts(None);
            self.retire_pan_zoom_sequences(native_sequences, &mut first_panic);
            // A swipe the platform will not end for an unfocused window ends
            // here, as a contact does.
            for swipe in self.touchpad_swipes.drain() {
                if self.close.withholds_delivery() {
                    swipe.path.retire_metadata(&mut first_panic);
                    continue;
                }
                self.cancel_touchpad_swipe(swipe, &mut first_panic);
            }
            for contact in contacts {
                if self.close.withholds_delivery() {
                    break;
                }
                // A handler run by an earlier iteration may have re-entered the
                // binding and terminated or replaced this sequence. The numeric
                // pointer identity alone does not identify that admission.
                if !self
                    .contacts
                    .is_current(contact.pointer.id, contact.sequence)
                {
                    continue;
                }
                let cancel = PointerEvent::Cancel(PointerCancel::new(
                    contact.pointer,
                    contact.time,
                    CancelReason::FocusLost,
                ));
                // The terminal arm never invokes the hit-test callback: Cancel
                // resolves over the route cached at Down. A panicking handler
                // must not exempt the remaining contacts from cancellation —
                // every snapshotted pointer is cancelled first, then the first
                // panic resumes (the same all-work-first posture the kernel
                // itself has within one sequence).
                let delivered = caught(|| {
                    let _dispatched = self.scoped_dispatched();
                    self.handle_pointer_event_after_signal_withdrawal(
                        contact.surface,
                        &cancel,
                        HitTestOnce::new(&mut Some(terminal_hit_test)),
                        &mut first_panic,
                    );
                });
                keep_first(&mut first_panic, delivered, "focus-loss pointer cancel");
                // The pointer may still be pressed: what the platform reports
                // of it until a fresh Down belongs to no contact, and is not
                // hover. A contact a handler admitted again meanwhile is its
                // own sequence and keeps it.
                if !self.contacts.contains(contact.pointer.id) {
                    self.contacts.refuse_released(contact.pointer);
                }
            }
            first_panic.resume();
        });
    }

    /// Defensive cleanup for app-lifecycle pause / detach transitions.
    ///
    /// Cancels every binding-owned pointer sequence. Call this from the app
    /// binding when `AppLifecycleState` transitions to `Paused`, `Hidden`, or
    /// `Detached` — pointer-down events landed before the lifecycle change may
    /// never receive a corresponding Up/Cancel (the platform may suspend us
    /// before the user lifts the finger). The Up/Cancel branch in
    /// [`Self::handle_pointer_event`] already drains entries on normal
    /// completion; this method covers abnormal interruption while a pointer is
    /// still down. It runs [`Self::cancel_all_pointer_sequences`]: silent for the route's
    /// targets, heard by the arena's members and the tap regions.
    pub fn handle_lifecycle_pause(&self) {
        if self.close.is_closed() {
            return;
        }
        self.dispatch(|| {
            let hit_tests = self.contacts.len();
            let resamplers = self.active_resampler_count();
            let pending_moves = self.moves.len();
            let arenas = self.arena.arena().len();
            // Mandatory state retirement precedes diagnostics, whose subscriber
            // is user code and can panic or reenter the binding.
            let mut first_panic = caught(|| self.cancel_all_pointer_sequences());
            let diagnostic = caught(|| {
                if hit_tests > 0 || resamplers > 0 || pending_moves > 0 || arenas > 0 {
                    tracing::debug!(
                        hit_tests,
                        resamplers,
                        pending_moves,
                        arenas,
                        "GestureBinding draining interrupted pointer state on lifecycle pause"
                    );
                }
            });
            keep_first(&mut first_panic, diagnostic, "lifecycle pause diagnostic");
            first_panic.resume();
        });
    }

    /// Get the number of active pointers (with cached hit tests).
    #[inline]
    pub fn active_pointer_count(&self) -> usize {
        self.contacts.len()
    }

    // ========================================================================
    // Arena Management
    // ========================================================================

    /// Resolve lone arena members queued during the preceding event/frame
    /// transaction.
    pub fn drain_deferred_arena_resolutions(&self) -> usize {
        if self.close.is_closed() {
            return 0;
        }
        self.dispatch(|| self.arena.arena().drain_deferred_resolutions())
    }

    /// Advance time-based recognizer deadlines (e.g. long-press hold).
    ///
    /// Call once per frame on the UI thread, beside [`Self::flush_pending_moves`].
    /// A recognizer deadline is otherwise only advanced opportunistically on the
    /// next pointer event, so a stationary held pointer past its deadline would
    /// never fire (e.g. long-press on a finger held perfectly still).
    pub fn tick_deadlines(&self) {
        if self.close.is_closed() {
            return;
        }
        self.dispatch(|| {
            let mut first = self.drain_capture_losses(None);
            let deadlines = caught(|| self.arena.arena().poll_deadlines());
            keep_first(&mut first, deadlines, "deadlines after capture loss");
            first.resume();
        });
    }

    /// Give the contact of `press` to the drag a platform's lift of it starts (ADR-0586 §2):
    /// the drag that succeeds a hold on it, or else an immediate drag that no long press
    /// waits beside. Returns whether one took it; otherwise the contact goes on as it was.
    pub(crate) fn lift(&self, press: flui_foundation::PressId) -> bool {
        if self.close.is_closed() || self.contacts.is_retiring_any() {
            return false;
        }
        let Some(pointer) = self.contacts.contact_of_press(press) else {
            return false;
        };
        self.dispatch(|| self.arena.arena().lift(pointer))
    }

    /// Whether any recognizer in the arena has an armed time-based deadline.
    ///
    /// The frame loop reads this right after [`tick_deadlines`](Self::tick_deadlines)
    /// to decide whether another frame must be requested: the tick only runs on
    /// frames, so without a frame scheduled at the deadline an idle app would
    /// never fire a held long-press or an expired double-tap window.
    pub fn has_pending_deadlines(&self) -> bool {
        self.arena.arena().has_pending_deadlines()
    }

    /// The earliest event time any armed recognizer deadline in this
    /// binding's arena will fire at, if any (ADR-0207 §2): the wake
    /// counterpart of [`has_pending_deadlines`](Self::has_pending_deadlines).
    /// A host answering when its loop wakes next reads this so a
    /// presentation with nothing else scheduled (no dirty tree, no running
    /// animation) still wakes at the right instant to resolve an in-flight
    /// long-press/double-tap deadline, rather than only lazily on the next
    /// unrelated event.
    pub fn next_deadline(&self) -> Option<flui_platform::EventTime> {
        self.arena.arena().next_deadline()
    }

    /// The instant `time` names on this binding's clock, so a host can turn a
    /// deadline into a native wake; `None` past the last representable one.
    pub(crate) fn instant_at(&self, time: flui_platform::EventTime) -> Option<web_time::Instant> {
        crate::events::instant_at(self.clock.as_ref(), time)
    }

    /// The clock this binding's deadlines read, shared with the haptics queue
    /// so both run on one timeline.
    pub(crate) fn clock(&self) -> &Rc<dyn MonotonicClock> {
        &self.clock
    }

    /// The live cell naming the input being dispatched, for the haptics
    /// handle that tags its requests with its sequence.
    pub(crate) fn dispatched_input_cell(&self) -> DispatchedInputCell {
        self.arena.arena().dispatched_cell()
    }

    // ========================================================================
    // Internal Methods
    // ========================================================================

    fn handle_pointer_event_kernel(
        &self,
        surface: InputSurface,
        event: &PointerEvent,
        hit_test: HitTestOnce<'_>,
        first: &mut FirstPanic,
    ) {
        if self.contacts.is_retiring_all() {
            return;
        }
        if let PointerEvent::Cancel(cancel) = event {
            let source = SignalSource::from(cancel.pointer);
            let orphans = self.scrolls.withdraw_source(source);
            self.cancel_orphaned_scroll_contacts(orphans, cancel.time, first);
            let native = self.pan_zooms.withdraw_source(source);
            self.retire_pan_zoom_sequences(native, first);
            for swipe in self.touchpad_swipes.take_pointer(cancel.pointer.id) {
                if self.close.withholds_delivery() {
                    swipe.path.retire_metadata(first);
                    continue;
                }
                self.cancel_touchpad_swipe(swipe, first);
            }
        }
        self.handle_pointer_event_after_signal_withdrawal(surface, event, hit_test, first);
    }

    /// Owner cancellation batches withdraw signal admissions before invoking
    /// their first callback. Later old contacts must not withdraw a newly
    /// admitted signal from an earlier callback in that same batch.
    fn handle_pointer_event_after_signal_withdrawal(
        &self,
        surface: InputSurface,
        event: &PointerEvent,
        hit_test: HitTestOnce<'_>,
        incoming: &mut FirstPanic,
    ) {
        if self.contacts.is_retiring_all() {
            return;
        }
        let Some(pointer_id) = crate::events::PointerEventExt::pointer_id(event) else {
            // Device lifecycle has no contact identity. It still reaches
            // global observers without fabricating a per-pointer route.
            let mut first_panic = std::mem::take(incoming);
            if let PointerEvent::DeviceRemoved(device) = event {
                // A removed device hovers nothing at the next frame.
                let dropped = self.drop_queued_hovers(|_, queued| {
                    crate::events::pointer_source(queued).and_then(|info| info.device)
                        == Some(device.device)
                });
                keep_first(&mut first_panic, dropped, "removed-device hover moves");
                let source = SignalSource::Device(device.device);
                let orphans = self.scrolls.withdraw_source(source);
                self.cancel_orphaned_scroll_contacts(orphans, device.time, &mut first_panic);
                let native = self.pan_zooms.withdraw_source(source);
                self.retire_pan_zoom_sequences(native, &mut first_panic);
                for swipe in self.touchpad_swipes.close_device(device.device) {
                    if self.close.withholds_delivery() {
                        swipe.path.retire_metadata(&mut first_panic);
                        continue;
                    }
                    self.cancel_touchpad_swipe(swipe, &mut first_panic);
                }
                for contact in self.contacts.contacts(Some(device.device)) {
                    if self.close.withholds_delivery() {
                        break;
                    }
                    if !self
                        .contacts
                        .is_current(contact.pointer.id, contact.sequence)
                    {
                        continue;
                    }
                    let cancel = PointerEvent::Cancel(PointerCancel::new(
                        contact.pointer,
                        device.time,
                        CancelReason::DeviceRemoved,
                    ));
                    let delivered = caught(|| {
                        let _dispatched = self.scoped_dispatched();
                        self.handle_pointer_event_after_signal_withdrawal(
                            contact.surface,
                            &cancel,
                            HitTestOnce::new(&mut Some(terminal_hit_test)),
                            &mut first_panic,
                        );
                    });
                    keep_first(
                        &mut first_panic,
                        delivered,
                        "removed-device contact cancellation",
                    );
                }
                if !self.close.withholds_delivery() {
                    let removed = caught(|| self.mouse_tracker.remove_device(device.device));
                    keep_first(&mut first_panic, removed, "removed-device hover cleanup");
                }
            }
            let delivered = self.dispatch_ephemeral(event, &HitTestResult::new());
            keep_first(&mut first_panic, delivered, "device lifecycle dispatch");
            first_panic.resume();
            return;
        };
        if self.contacts.is_retiring_all() || self.contacts.is_retiring(pointer_id) {
            tracing::debug!(
                ?pointer_id,
                "ignoring re-entrant input during pointer teardown"
            );
            return;
        }

        if matches!(event, PointerEvent::Move(_) | PointerEvent::ButtonChange(_))
            && self.contacts.release_requested(pointer_id)
        {
            return;
        }
        let refused_tail = self.contacts.refuses_tail(pointer_id, event.device_id());
        if matches!(
            event,
            PointerEvent::Move(_)
                | PointerEvent::Up(_)
                | PointerEvent::Cancel(_)
                | PointerEvent::ButtonChange(_)
        ) && let Some(pointer) = crate::events::pointer_source(event)
            && !self
                .contacts
                .observe(pointer, crate::events::event_time(event))
        {
            // Another device's packet under this contact's pointer id belongs
            // to no sequence of this binding.
            return;
        }
        // A Down mints its own sequence; a wheel or pan/zoom packet belongs to
        // its latch or lease even while the pointer holds a button.
        if !matches!(
            event,
            PointerEvent::Down(_)
                | PointerEvent::Scroll(_)
                | PointerEvent::PanZoom(_)
                | PointerEvent::TouchpadSwipe(_)
        ) && let Some((sequence, admitted_on)) = self.contacts.admission_of(pointer_id)
        {
            self.publish_contact_sequence(pointer_id, sequence, admitted_on);
        }
        match event {
            // A fresh Down ends whatever refusal its pointer carried.
            PointerEvent::Down(_) => self.contacts.finish_refusal(pointer_id),
            // A mouse or pen with every button up is hovering, whatever
            // contact of it was refused: its refusal ends and the move is hover.
            PointerEvent::Move(motion)
                if refused_tail
                    && motion.buttons.is_empty()
                    && matches!(
                        motion.pointer.kind,
                        PointerKind::Mouse | PointerKind::Pen { .. }
                    ) =>
            {
                self.contacts.finish_refusal(pointer_id);
            }
            PointerEvent::Move(_)
            | PointerEvent::Up(_)
            | PointerEvent::Cancel(_)
            | PointerEvent::ButtonChange(_)
                if refused_tail =>
            {
                if matches!(event, PointerEvent::Up(_) | PointerEvent::Cancel(_)) {
                    self.contacts.finish_refusal(pointer_id);
                }
                return;
            }
            _ => {}
        }

        match event {
            PointerEvent::Down(down) => {
                self.arm_down(surface, event, down, pointer_id, hit_test);
            }
            PointerEvent::Move(pointer_move) => {
                let position = event
                    .position()
                    .expect("BUG: Move carries a checked position");
                if let Some((sequence, admitted, resampler)) = self
                    .contacts
                    .advance(pointer_id, pointer_move.current().time)
                {
                    // The tap slop reads every admitted sample, before the move is
                    // coalesced or resampled: a contact that leaves and returns within
                    // one batch is no tap (ADR-0424 §1).
                    if let Some(tap) = self.contacts.tap_of(pointer_id) {
                        for sample in pointer_move
                            .coalesced()
                            .iter()
                            .chain(std::iter::once(pointer_move.current()))
                        {
                            let at = sample.position.get();
                            tap.latch_motion(Offset::new(at.x, at.y));
                        }
                    }
                    if self.is_resampling_enabled()
                        && let Some(resampler) = resampler
                    {
                        resampler.add_event_with_arrival(event.clone(), self.clock.now());
                    } else {
                        // A contact queues under the surface that admitted it.
                        self.queue_pending_move(
                            (admitted, pointer_id),
                            PendingMove::Contact {
                                event: event.clone(),
                                sequence,
                            },
                        );
                    }

                    // A metadata boundary may synchronously deliver an older
                    // packet whose callback replaces this contact's route or
                    // closes the binding.
                    if self.close.withholds_delivery()
                        || !self.contacts.is_current(pointer_id, sequence)
                    {
                        return;
                    }

                    if self.is_hover_frozen() {
                        self.mouse_tracker.follow_frozen_on(surface, event);
                    } else if MouseTracker::tracks(event) {
                        // Hover follows the surface under the pointer.
                        let mut first_panic = FirstPanic::new();
                        let fresh_hit_test = hit_test
                            .answer(position)
                            .into_path_retiring(&mut first_panic);
                        if !self.close.withholds_delivery() {
                            let updated = caught(|| {
                                self.mouse_tracker.update_with_motion_on(
                                    surface,
                                    event,
                                    PointerMotionKind::Contact,
                                    &fresh_hit_test,
                                );
                            });
                            keep_first(&mut first_panic, updated, "contact hover tracking");
                        }
                        fresh_hit_test.retire_metadata(&mut first_panic);
                        first_panic.resume();
                    }
                } else {
                    // A pressed pointer with no contact had its Down admitted
                    // nowhere here (a drag begun outside the window, a Down the
                    // lifecycle dropped or whose hit test failed): no target
                    // heard a Down, so none hears this as a drag. The router
                    // still observes it, and hover follows it.
                    let pressed = !pointer_move.buttons.is_empty()
                        || pointer_move.pointer.kind == PointerKind::Touch;
                    let tracked = MouseTracker::tracks(event);
                    let skipped_hit_test = pressed && (!tracked || self.is_hover_frozen());
                    let mut retired = FirstPanic::new();
                    let fresh_hit_test = if skipped_hit_test {
                        keep_first(
                            &mut retired,
                            caught(|| drop(hit_test)),
                            "unused move hit test drop",
                        );
                        HitTestResult::default()
                    } else {
                        hit_test.answer(position).into_path_retiring(&mut retired)
                    };
                    if self.close.withholds_delivery() {
                        fresh_hit_test.retire_metadata(&mut retired);
                        retired.resume();
                        return;
                    }
                    // Resolve what the path means to hover while it is
                    // borrowed, then queue the path itself: the tracker's
                    // callbacks may queue a newer move, which this one must
                    // not replace. Re-check `is_hover_frozen()` after `hit_test`
                    // so a reentrant unfreeze during `hit_test` still applies.
                    let hover = (tracked && !skipped_hit_test && !self.is_hover_frozen())
                        .then(|| MouseTracker::resolve_motion(&fresh_hit_test));
                    let (hit_test, kind) = if pressed {
                        fresh_hit_test.retire_metadata(&mut retired);
                        (HitTestResult::default(), PointerMotionKind::Contact)
                    } else {
                        (fresh_hit_test, PointerMotionKind::Hover)
                    };
                    let queued = caught(|| {
                        self.queue_pending_move(
                            (surface, pointer_id),
                            PendingMove::Hover {
                                event: event.clone(),
                                hit_test,
                            },
                        );
                    });
                    keep_first(&mut retired, queued, "queued hover move");
                    if self.close.withholds_delivery() {
                        keep_first(
                            &mut retired,
                            caught(|| drop(hover)),
                            "closed hover annotation drop",
                        );
                    } else if self.is_hover_frozen() {
                        keep_first(
                            &mut retired,
                            caught(|| drop(hover)),
                            "frozen hover annotation drop",
                        );
                        keep_first(
                            &mut retired,
                            caught(|| self.mouse_tracker.follow_frozen_on(surface, event)),
                            "frozen hover tracking",
                        );
                    } else if let Some(hover) = hover {
                        let delivered = caught(|| {
                            self.mouse_tracker
                                .apply_motion_on(surface, event, kind, hover);
                        });
                        keep_first(&mut retired, delivered, "hover tracking");
                    } else if tracked {
                        // Hover unfroze reentrantly after `hover` resolution was
                        // skipped: still record `last_position` and clear
                        // `refreshed_at` so the next refresh re-probes.
                        keep_first(
                            &mut retired,
                            caught(|| self.mouse_tracker.follow_frozen_on(surface, event)),
                            "reentrant unfrozen hover tracking",
                        );
                    }
                    retired.resume();
                }
            }
            PointerEvent::Up(_) | PointerEvent::Cancel(_) => {
                let guard = self
                    .contacts
                    .try_retire(pointer_id)
                    .expect("BUG: pointer teardown was checked before terminal event");
                let end = match event {
                    PointerEvent::Up(_) => TapEnd::Up {
                        at: event.position(),
                    },
                    _ => TapEnd::Cancel,
                };
                let detached = self.detach_pointer_sequence(pointer_id, end);
                let panic = self.finish_terminal_sequence(event, detached);
                self.arena.arena().release_motion_latch(pointer_id);
                drop(guard);
                panic.resume();
            }
            PointerEvent::Enter(_) | PointerEvent::Leave(_) => {
                // A hover move queued before the Leave would reach the frame
                // after it; the Leave ends the pointer's hover here and now.
                let mut first_panic = if matches!(event, PointerEvent::Leave(_)) {
                    self.drop_queued_hovers(|key, _| key == (surface, pointer_id))
                } else {
                    FirstPanic::new()
                };
                if self.close.withholds_delivery() {
                    keep_first(
                        &mut first_panic,
                        caught(|| drop(hit_test)),
                        "closed pointer boundary hit test drop",
                    );
                    first_panic.resume();
                    return;
                }
                // An active contact keeps capture semantics: deliver on the
                // route hit-tested at Down, like every other mid-contact
                // event of the sequence (a down pointer's events go over the
                // result stored for it at Down).
                if self.contacts.contains(pointer_id) {
                    keep_first(
                        &mut first_panic,
                        caught(|| drop(hit_test)),
                        "pointer boundary hit test drop",
                    );
                    keep_first(
                        &mut first_panic,
                        self.dispatch_on_cached_route(pointer_id, event),
                        "pointer boundary dispatch",
                    );
                } else {
                    // A HOVERING pointer - the only state in which a
                    // window-boundary Enter/Leave normally arrives - has no
                    // cached route, so resolve a fresh ephemeral path the
                    // way Scroll does. The event itself carries no position
                    // (the macOS and Android producers only identify the
                    // pointer), so the path is resolved at the device's
                    // last-known hover position on this surface. A device
                    // this surface has never seen has no position to
                    // resolve; the event still reaches the pointer router (an
                    // added/removed-class event dispatches with no hit path,
                    // router only).
                    let position = event.position().or_else(|| {
                        crate::events::pointer_source(event)
                            .and_then(|info| self.mouse_tracker.source_position_on(surface, info))
                    });
                    let mut answer = None;
                    let hit_outcome = match position {
                        Some(position) => caught(|| answer = Some(hit_test.answer(position))),
                        None => caught(|| drop(hit_test)),
                    };
                    let hit_failed = position.is_some() && answer.is_none();
                    keep_first(&mut first_panic, hit_outcome, "pointer boundary hit test");
                    let result = answer.map_or_else(HitTestResult::new, |hit| {
                        hit.into_path_retiring(&mut first_panic)
                    });
                    if !hit_failed {
                        keep_first(
                            &mut first_panic,
                            self.dispatch_ephemeral(event, &result),
                            "pointer boundary dispatch",
                        );
                    }
                    result.retire_metadata(&mut first_panic);
                }
                // A hovering source that leaves (a pen lifted out of range, a
                // mouse's own leave) exits what it hovered and gives the cursor
                // back. A contact keeps its hover until it ends.
                if !self.close.withholds_delivery()
                    && let PointerEvent::Leave(signal) = event
                    && !self.contacts.contains(pointer_id)
                {
                    let left = caught(|| {
                        self.mouse_tracker
                            .dispatch_source_left(surface, &signal.pointer);
                    });
                    keep_first(&mut first_panic, left, "pointer leave hover");
                }
                first_panic.resume();
            }
            PointerEvent::PanZoom(gesture) => {
                self.handle_pan_zoom(surface, event, gesture, hit_test, incoming);
            }
            PointerEvent::Scroll(scroll) => {
                self.handle_scroll(surface, event, scroll, hit_test);
            }
            PointerEvent::ButtonChange(_) => {
                let mut first_panic = FirstPanic::new();
                if let Some((sequence, admitted, token, resampler)) =
                    self.contacts.route_of(pointer_id)
                {
                    keep_first(
                        &mut first_panic,
                        caught(|| drop(hit_test)),
                        "button change hit test drop",
                    );
                    // Take the older accepted packet before any callback. A
                    // callback may enqueue its successor or replace this contact;
                    // neither belongs to the button edge admitted here.
                    let pending = self.moves.remove((admitted, pointer_id));
                    if let Some(PendingMove::Contact {
                        event: movement,
                        sequence: queued,
                    }) = pending.as_ref().and_then(|state| state.pending.as_ref())
                        && *queued == sequence
                        && self.contacts.is_current(pointer_id, sequence)
                    {
                        let delivered = self.dispatch_event(movement, token.as_ref());
                        keep_first(&mut first_panic, delivered, "button pending Move dispatch");
                    }
                    if self.is_resampling_enabled()
                        && let Some(resampler) = resampler
                        && let Some(time) = crate::events::event_time(event)
                    {
                        resampler.flush_through(time, |movement| {
                            if self.contacts.is_current(pointer_id, sequence) {
                                let delivered = self.dispatch_event(&movement, token.as_ref());
                                keep_first(
                                    &mut first_panic,
                                    delivered,
                                    "button measured Move dispatch",
                                );
                            }
                        });
                    }
                    // A failed movement still owes the accepted edge, but an
                    // ended or replaced sequence must not receive stale input.
                    if self.contacts.is_current(pointer_id, sequence) {
                        let delivered = self.dispatch_event(event, token.as_ref());
                        keep_first(&mut first_panic, delivered, "pointer button edge dispatch");
                    }
                } else {
                    let mut answer = None;
                    let position = event.position();
                    let hit_outcome = match position {
                        Some(at) => caught(|| answer = Some(hit_test.answer(at))),
                        None => caught(|| drop(hit_test)),
                    };
                    let hit_failed = position.is_some() && answer.is_none();
                    keep_first(&mut first_panic, hit_outcome, "button change hit test");
                    let result = answer.map_or_else(HitTestResult::new, |hit| {
                        hit.into_path_retiring(&mut first_panic)
                    });
                    if !hit_failed {
                        keep_first(
                            &mut first_panic,
                            self.dispatch_ephemeral(event, &result),
                            "button change ephemeral dispatch",
                        );
                    }
                    result.retire_metadata(&mut first_panic);
                }
                first_panic.resume();
            }
            PointerEvent::SmartZoom(_) => {
                // A discrete action, not a contact: delivered where the
                // pointer rests (or to global observers alone), never opening
                // a sequence. The innermost smart zoom target then claims a
                // smart zoom.
                let mut first_panic = FirstPanic::new();
                let mut answer = None;
                let position = event.position();
                let hit_outcome = match position {
                    Some(at) => caught(|| answer = Some(hit_test.answer(at))),
                    None => caught(|| drop(hit_test)),
                };
                let hit_failed = position.is_some() && answer.is_none();
                keep_first(&mut first_panic, hit_outcome, "smart zoom hit test");
                let result = answer.map_or_else(HitTestResult::new, |hit| {
                    hit.into_path_retiring(&mut first_panic)
                });
                if !hit_failed {
                    keep_first(
                        &mut first_panic,
                        self.dispatch_ephemeral(event, &result),
                        "smart zoom observers",
                    );
                    if !self.close.withholds_delivery()
                        && let PointerEvent::SmartZoom(zoom) = event
                    {
                        let claim = caught(|| {
                            result.dispatch_smart_zoom(zoom);
                        });
                        keep_first(&mut first_panic, claim, "smart zoom claim");
                    }
                }
                result.retire_metadata(&mut first_panic);
                first_panic.resume();
            }
            PointerEvent::TouchpadSwipe(swipe) => {
                self.handle_touchpad_swipe(surface, event, swipe, hit_test);
            }
            // A touchpad hold, like a locked pointer's motion, goes where its
            // contact went, the target its press found, or where the pointer
            // rests: the view that holds the pointer turns with it either way.
            PointerEvent::TouchpadHold(_) | PointerEvent::RawMotion(_) => {
                let mut first_panic = FirstPanic::new();
                if self.contacts.contains(pointer_id) {
                    keep_first(
                        &mut first_panic,
                        caught(|| drop(hit_test)),
                        "touchpad hold/raw motion hit test drop",
                    );
                    keep_first(
                        &mut first_panic,
                        self.dispatch_on_cached_route(pointer_id, event),
                        "touchpad hold/raw motion dispatch",
                    );
                } else {
                    let mut answer = None;
                    let position = event.position();
                    let hit_outcome = match position {
                        Some(at) => caught(|| answer = Some(hit_test.answer(at))),
                        None => caught(|| drop(hit_test)),
                    };
                    let hit_failed = position.is_some() && answer.is_none();
                    keep_first(
                        &mut first_panic,
                        hit_outcome,
                        "touchpad hold/raw motion hit test",
                    );
                    let result = answer.map_or_else(HitTestResult::new, |hit| {
                        hit.into_path_retiring(&mut first_panic)
                    });
                    if !hit_failed {
                        keep_first(
                            &mut first_panic,
                            self.dispatch_ephemeral(event, &result),
                            "touchpad hold/raw motion ephemeral dispatch",
                        );
                    }
                    result.retire_metadata(&mut first_panic);
                }
                first_panic.resume();
            }
            _ => {}
        }
    }

    fn handle_scroll(
        &self,
        surface: InputSurface,
        event: &PointerEvent,
        scroll: &ScrollEvent,
        hit_test: HitTestOnce<'_>,
    ) {
        // Commit source admission (or terminal withdrawal) before
        // hit testing and observers, which may reenter this binding.
        let mut orphans = Vec::new();
        let sequence = self.scrolls.prepare(
            surface,
            scroll,
            crate::events::interaction_now(self.clock.as_ref()),
            self.default_profiles.latch_idle(scroll.pointer.kind),
            &self.sequences,
            &mut orphans,
        );
        let momentum_dropped = self.scrolls.drops_momentum(surface, scroll);
        let dispatched = match &sequence {
            ScrollAdmission::Active(latch) => {
                Some((latch, latch.lapses_at().map(ScrollLatchEnd::IdleAt)))
            }
            ScrollAdmission::Terminal(Some(latch)) => {
                Some((latch, Some(ScrollLatchEnd::WithThisPacket)))
            }
            ScrollAdmission::Terminal(None) | ScrollAdmission::Refused => None,
        };
        if let Some((latch, end)) = dispatched {
            // The consumer names the deltas it takes by the latch's sequence,
            // and ends that sequence where the latch ends.
            self.publish_dispatched(DispatchedInput::Latch {
                sequence: latch.id,
                end,
            });
        }
        let position = event
            .position()
            .expect("BUG: Scroll carries a checked position");
        // Raw observers always follow the current focal point. Only
        // the consumptive channel stays with the first scroll claimant.
        let mut answer = None;
        let mut first_panic = FirstPanic::new();
        let hit_outcome = caught(|| answer = Some(hit_test.answer(position)));
        let hit_failed = hit_outcome.is_held();
        keep_first(&mut first_panic, hit_outcome, "scroll hit test");
        let fresh_result = answer.map_or_else(HitTestResult::new, |hit| {
            hit.into_path_retiring(&mut first_panic)
        });
        if !hit_failed {
            keep_first(
                &mut first_panic,
                self.dispatch_ephemeral(event, &fresh_result),
                "scroll observers",
            );
        }
        self.cancel_orphaned_scroll_contacts(orphans, scroll.time, &mut first_panic);
        if self.close.withholds_delivery() {
            if let ScrollAdmission::Terminal(Some(latch)) = &sequence
                && let Some(contact) = latch.contact.borrow_mut().take()
            {
                scroll_contact::retire_contacts(vec![contact], &mut first_panic);
            }
            fresh_result.retire_metadata(&mut first_panic);
            first_panic.resume();
            return;
        }
        if hit_failed {
            if let ScrollAdmission::Terminal(Some(latch)) = &sequence
                && let Some(contact) = latch.contact.borrow_mut().take()
            {
                self.cancel_orphaned_scroll_contacts(vec![contact], scroll.time, &mut first_panic);
            }
            fresh_result.retire_metadata(&mut first_panic);
            first_panic.resume();
            return;
        }
        let contact =
            self.drive_scroll_contact(surface, scroll, &sequence, &fresh_result, &mut first_panic);
        if self.close.withholds_delivery() {
            fresh_result.retire_metadata(&mut first_panic);
            first_panic.resume();
            return;
        }
        let claim = caught(|| {
            let replay = match contact {
                scroll_contact::ContactOutcome::Consumed => return,
                scroll_contact::ContactOutcome::None if momentum_dropped => return,
                scroll_contact::ContactOutcome::None => Vec::new(),
                scroll_contact::ContactOutcome::Replay(earlier) => earlier,
            };
            // The packets the contact kept back reach the scroll route first,
            // in order, so the wait for the verdict loses no motion.
            for earlier in &replay {
                self.deliver_scroll(surface, earlier, &sequence, &fresh_result);
            }
            let claimed = self.deliver_scroll(surface, scroll, &sequence, &fresh_result);
            tracing::trace!(
                claimed,
                scroll_targets = fresh_result.entries_with_scroll_targets().count(),
                "pointer-signal arbitration"
            );
        });
        keep_first(
            &mut first_panic,
            claim,
            "scroll claim after pointer dispatch",
        );
        fresh_result.retire_metadata(&mut first_panic);
        first_panic.resume();
    }

    /// Offer one packet of a scroll sequence to the consumptive channel: the
    /// route its latch holds, or the first scroll target that claims it.
    fn deliver_scroll(
        &self,
        surface: InputSurface,
        scroll: &ScrollEvent,
        sequence: &ScrollAdmission,
        fresh_result: &HitTestResult,
    ) -> bool {
        if self.close.withholds_delivery() {
            return false;
        }
        match sequence {
            ScrollAdmission::Terminal(ended) => {
                let claimed = ended.as_ref().and_then(|s| s.route.borrow().clone());
                match claimed {
                    Some(route) => route.dispatch(scroll, || {}),
                    // A final delta may be the first meaningful packet.
                    // It is deliverable, but cannot publish a lasting lease.
                    None => fresh_result.dispatch_scroll(scroll),
                }
            }
            ScrollAdmission::Refused => false,
            ScrollAdmission::Active(sequence) => {
                let claimed = sequence.route.borrow().clone();
                if let Some(route) = claimed {
                    // A gone target stays inert until the sequence ends;
                    // it never hands this gesture to a new hit path.
                    route.dispatch(scroll, || {})
                } else {
                    self.scrolls.is_current(surface, scroll.pointer, sequence)
                        && fresh_result.dispatch_scroll_with_claim(scroll, |route| {
                            if self.scrolls.is_current(surface, scroll.pointer, sequence) {
                                *sequence.route.borrow_mut() = Some(route);
                            }
                        })
                }
            }
        }
    }

    fn handle_pan_zoom(
        &self,
        surface: InputSurface,
        event: &PointerEvent,
        gesture: &PanZoomEvent,
        hit_test: HitTestOnce<'_>,
        incoming: &mut FirstPanic,
    ) {
        let (admission, replaced, prior) =
            self.pan_zooms.prepare(surface, gesture, &self.sequences);
        if let PanZoomAdmission::Active(session) | PanZoomAdmission::Terminal(Some(session)) =
            &admission
        {
            match crate::events::PointerEventExt::pointer_id(event) {
                Some(pointer) => self.publish_contact_sequence(pointer, session.id, surface),
                None => self.publish_dispatched(DispatchedInput::Contactless(session.id)),
            }
        }
        self.retire_pan_zoom_tickets(replaced, incoming);
        let mut first_panic = std::mem::take(incoming);
        if let Some(prior) = prior {
            keep_first(
                &mut first_panic,
                caught(|| drop(prior)),
                "replaced pan-zoom sequence retirement",
            );
        }
        if self.close.withholds_delivery() {
            if let PanZoomAdmission::Terminal(Some(sequence)) = &admission {
                self.owed_pan_zoom_tickets
                    .borrow_mut()
                    .extend(sequence.take_staged());
            }
            keep_first(
                &mut first_panic,
                caught(|| drop(admission)),
                "closed pan-zoom admission retirement",
            );
            keep_first(
                &mut first_panic,
                caught(|| drop(hit_test)),
                "closed pan-zoom hit test retirement",
            );
            first_panic.resume();
            return;
        }
        let position = event
            .position()
            .expect("BUG: PanZoom carries a checked position");
        // Raw observation follows fresh geometry. The session's consumer is
        // chosen along the path hit at its first packet's focal point (its
        // Start) and kept like a captured pointer: the focal point moves with
        // a pinch's translation (ADR-0217 §4) and must not carry the session
        // to whatever lies under it. Accepted consumption stays with its
        // exact owner across rebuilds.
        let mut answer = None;
        let hit_outcome = caught(|| answer = Some(hit_test.answer(position)));
        let hit_failed = hit_outcome.is_held();
        keep_first(
            &mut first_panic,
            hit_outcome,
            "native fresh observation geometry",
        );
        let fresh = answer.map_or_else(HitTestResult::new, |hit| {
            hit.into_path_retiring(&mut first_panic)
        });
        if !hit_failed {
            keep_first(
                &mut first_panic,
                self.dispatch_ephemeral(event, &fresh),
                "native observers after admission retirement",
            );
        }
        let path = match &admission {
            PanZoomAdmission::Active(sequence) if hit_failed => {
                sequence.path().unwrap_or_else(HitTestResult::new)
            }
            PanZoomAdmission::Active(sequence) => sequence.path_or_hit_test(|| fresh.clone()),
            PanZoomAdmission::Terminal(Some(sequence)) => {
                sequence.path().unwrap_or_else(|| fresh.clone())
            }
            PanZoomAdmission::Terminal(None) | PanZoomAdmission::Refused => fresh.clone(),
        };
        // Borrowed admission callbacks need the failure policy, while
        // this delivery keeps custody of the authoritative payload.
        let preserving_failure = Cell::new(first_panic.is_held());
        let pointer = *gesture.pointer();
        if self.close.withholds_delivery() {
            if let PanZoomAdmission::Terminal(Some(sequence)) = &admission {
                self.owed_pan_zoom_tickets
                    .borrow_mut()
                    .extend(sequence.take_staged());
            }
            keep_first(
                &mut first_panic,
                caught(|| drop(admission)),
                "closed pan-zoom admission retirement",
            );
            path.retire_metadata(&mut first_panic);
            fresh.retire_metadata(&mut first_panic);
            first_panic.resume();
            return;
        }
        let claim = caught(|| {
            let claimed = match &admission {
                PanZoomAdmission::Terminal(Some(sequence)) => {
                    let mut handled = false;
                    let mut first = std::mem::take(&mut first_panic);
                    let delivery = caught(|| {
                        let claimed = sequence.route.borrow().clone();
                        handled = claimed.map_or_else(
                            || {
                                path.dispatch_pan_zoom_admitted(
                                    gesture,
                                    &|_| {},
                                    &|route, ticket| {
                                        pan_zoom_sequences::retire_tickets(
                                            vec![(route, ticket)],
                                            &preserving_failure,
                                        );
                                    },
                                    Some(&|route| sequence.terminal_is_current(&route)),
                                )
                            },
                            |route| {
                                let current = || sequence.terminal_is_current(&route);
                                route.dispatch_admitted(
                                    gesture,
                                    || {},
                                    Some(PanZoomAdmissionAuthority {
                                        stage: &|ticket| {
                                            pan_zoom_sequences::retire_tickets(
                                                vec![(route.clone(), ticket)],
                                                &preserving_failure,
                                            );
                                        },
                                        claim: &|| {},
                                        terminal: Some(&current),
                                    }),
                                )
                            },
                        );
                    });
                    keep_first(&mut first, delivery, "native terminal delivery");
                    self.retire_pan_zoom_sequences(vec![Rc::clone(sequence)], &mut first);
                    first.resume();
                    handled
                }
                PanZoomAdmission::Terminal(None) => path.dispatch_pan_zoom_admitted(
                    gesture,
                    &|_| {},
                    &|route, ticket| {
                        pan_zoom_sequences::retire_tickets(
                            vec![(route, ticket)],
                            &preserving_failure,
                        );
                    },
                    Some(&|_| false),
                ),
                PanZoomAdmission::Refused => false,
                PanZoomAdmission::Active(sequence) => {
                    let claimed = sequence.route.borrow().clone();
                    if let Some(route) = claimed
                        && self.pan_zooms.is_current(surface, pointer, sequence)
                    {
                        let stage = |ticket| {
                            self.pan_zooms.stage(
                                surface,
                                pointer,
                                sequence,
                                (route.clone(), ticket),
                                &preserving_failure,
                            );
                        };
                        let claim = || {
                            self.pan_zooms.claim(
                                surface,
                                pointer,
                                sequence,
                                route.clone(),
                                &preserving_failure,
                            );
                        };
                        route.dispatch_admitted(
                            gesture,
                            || {},
                            Some(PanZoomAdmissionAuthority {
                                stage: &stage,
                                claim: &claim,
                                terminal: None,
                            }),
                        )
                    } else {
                        self.pan_zooms.is_current(surface, pointer, sequence)
                            && path.dispatch_pan_zoom_admitted(
                                gesture,
                                &|route| {
                                    self.pan_zooms.claim(
                                        surface,
                                        pointer,
                                        sequence,
                                        route,
                                        &preserving_failure,
                                    );
                                },
                                &|route, ticket| {
                                    self.pan_zooms.stage(
                                        surface,
                                        pointer,
                                        sequence,
                                        (route, ticket),
                                        &preserving_failure,
                                    );
                                },
                                None,
                            )
                    }
                }
            };
            tracing::trace!(
                claimed,
                pan_zoom_targets = path.entries_with_pan_zoom_targets().count(),
                "pan-zoom arbitration"
            );
        });
        keep_first(
            &mut first_panic,
            claim,
            "pan-zoom claim after pointer dispatch",
        );
        path.retire_metadata(&mut first_panic);
        fresh.retire_metadata(&mut first_panic);
        keep_first(
            &mut first_panic,
            caught(|| drop(admission)),
            "pan-zoom admission retirement",
        );
        first_panic.resume();
    }

    /// Detach `pointer_id`'s contact, committing `end` on its tap record before any callback
    /// runs.
    fn detach_pointer_sequence(
        &self,
        pointer_id: PointerId,
        end: TapEnd,
    ) -> DetachedPointerSequence {
        self.arena.arena().release_motion_latch(pointer_id);
        let (cached, tap) = match self.contacts.detach(pointer_id) {
            Some(removed) => {
                let (route, owed) = removed.end(end);
                (Some(route), owed)
            }
            None => (None, None),
        };
        let pending_moves = self.moves.remove_pointer(pointer_id);
        DetachedPointerSequence {
            cached,
            tap,
            pending_moves,
            arena: self.arena.detach(pointer_id),
        }
    }

    /// Settle release debt without running any callback under a state borrow.
    /// A detached frame payload is already committed to its observer round;
    /// defer its loss until that in-flight marker retires. A native terminal
    /// or replacement Down ends that generation under the existing stale-work
    /// policy and may settle it before admitting the newer transaction.
    fn drain_capture_losses(&self, ending: Option<PointerId>) -> FirstPanic {
        if self.close.withholds_delivery() || !self.contacts.has_release_request() {
            return FirstPanic::new();
        }
        let closing = self.close.is_closed() || self.contacts.is_retiring_all();
        let mut losses: SmallVec<[_; 4]> = self
            .contacts
            .release_requests()
            .into_iter()
            .filter(|request| {
                let contact = &request.contact;
                closing
                    || ending == Some(contact.pointer.id)
                    || (!request.delivering
                        && !self
                            .moves
                            .has_in_flight((contact.surface, contact.pointer.id)))
            })
            .map(|request| request.contact)
            .collect();
        losses.sort_short_by_key(|contact| contact.pointer.id);
        let mut first = FirstPanic::new();
        for contact in losses {
            if self.close.withholds_delivery() || (self.close.is_closed() && first.is_held()) {
                break;
            }
            let pointer = contact.pointer;
            if !self.contacts.is_current(pointer.id, contact.sequence) {
                continue;
            }
            let Some(guard) = self.contacts.try_retire(pointer.id) else {
                continue;
            };
            self.contacts.refuse_released(pointer);
            let detached = self.detach_pointer_sequence(pointer.id, TapEnd::Cancel);
            let cancel = PointerEvent::Cancel(PointerCancel::new(
                pointer,
                contact.time,
                CancelReason::CaptureLost,
            ));
            let dispatched = self.scoped_dispatched();
            self.publish_contact_sequence(pointer.id, contact.sequence.0, contact.surface);
            let delivered = self.finish_terminal_sequence(&cancel, detached);
            keep_first(&mut first, delivered, "released pointer capture");
            drop(dispatched);
            drop(guard);
        }
        first
    }

    /// Deliver the `Cancel(Claimed)` an arena hand-off owes the rest of each
    /// contact's route (ADR-0208 rule 5): once, outside every state borrow.
    /// The hand-off already restricts later packets to the owner's target,
    /// so a target that receives this cancellation hears nothing more of the
    /// contact.
    ///
    /// A contact whose packet an enclosing dispatch is still delivering keeps
    /// its debt for that dispatch: its targets past the callback that nested
    /// this one have yet to hear the packet.
    fn settle_claims(&self) -> FirstPanic {
        let mut first = FirstPanic::new();
        if !self.contacts.has_claim_debt() {
            return first;
        }
        for debt in self.contacts.claim_debts() {
            if self.in_flight.borrow().contains(&debt.contact.pointer.id)
                || debt.capture.is_delivering()
            {
                continue;
            }
            let Some(owner) = debt.capture.take_claim_debt() else {
                continue;
            };
            let contact = debt.contact;
            let Some(token) = debt.token.filter(|_| {
                self.contacts
                    .is_current(contact.pointer.id, contact.sequence)
            }) else {
                continue;
            };
            let _dispatched = self.scoped_dispatched();
            self.publish_contact_sequence(contact.pointer.id, contact.sequence.0, contact.surface);
            let delivered = self.cancel_claimed(contact.pointer, contact.time, token, owner);
            keep_first(&mut first, delivered, "claimed-contact cancellation");
        }
        first
    }

    /// Deliver `Cancel(Claimed)` to every target of `token`'s route but the
    /// claim's `owner`.
    fn cancel_claimed(
        &self,
        pointer: PointerSource,
        time: flui_platform::EventTime,
        token: ResolvedRouteToken,
        owner: crate::pointer::PointerTarget,
    ) -> FirstPanic {
        if self.close.withholds_delivery() {
            return FirstPanic::new();
        }
        let cancel = PointerEvent::Cancel(PointerCancel::new(pointer, time, CancelReason::Claimed));
        match token
            .lane_handle()
            .and_then(|handle| handle.invoke_pointer_route_except(token, &cancel, owner))
        {
            Ok(panic) => panic,
            Err(error) => {
                tracing::error!(?error, "claimed-contact cancellation failed");
                FirstPanic::new()
            }
        }
    }

    /// Mark `pointer`'s packet in flight until the guard drops: a dispatch
    /// nested in its callbacks leaves the contact's claim to this one.
    fn deliver_packet_of(&self, pointer: PointerId) -> InFlight<'_> {
        self.in_flight.borrow_mut().push(pointer);
        InFlight {
            stack: &self.in_flight,
        }
    }

    fn queue_pending_move(&self, key: MoveKey, mut pending: PendingMove) {
        let pointer_id = key.1;
        let generation = self.moves.allocate_generation();
        let mut previous = self.moves.remove(key);
        let mismatch = match (&mut previous, &mut pending) {
            (
                Some(PendingMoveState {
                    pending:
                        Some(PendingMove::Contact {
                            event: previous,
                            sequence: old,
                        }),
                    ..
                }),
                PendingMove::Contact {
                    event: latest,
                    sequence: new,
                },
            ) if old == new => match (previous, latest) {
                (PointerEvent::Move(older), PointerEvent::Move(newer)) => {
                    newer.try_coalesce_from(older).is_err()
                }
                _ => false,
            },
            (
                Some(PendingMoveState {
                    pending:
                        Some(PendingMove::Hover {
                            event: previous, ..
                        }),
                    ..
                }),
                PendingMove::Hover { event: latest, .. },
            ) => match (previous, latest) {
                (PointerEvent::Move(older), PointerEvent::Move(newer)) => {
                    newer.try_coalesce_from(older).is_err()
                }
                _ => false,
            },
            _ => false,
        };
        if mismatch {
            let prior = previous
                .take()
                .expect("BUG: a coalescing refusal has an older dispatch");
            // Both packets are accepted. Publish the newer delivery debt before
            // running the older packet's callbacks; reentry may replace or
            // cancel it, and no later insertion may resurrect that old debt.
            let replaced = self
                .moves
                .insert(key, PendingMoveState::queued(generation, pending));
            let mut first_panic = match catch(|| match prior.pending.as_ref() {
                Some(PendingMove::Contact { event, sequence })
                    if self.contacts.is_current(pointer_id, *sequence) =>
                {
                    self.dispatch_on_cached_route(pointer_id, event)
                }
                Some(PendingMove::Hover { event, hit_test }) => {
                    if self.is_hover_frozen() {
                        self.dispatch_ephemeral(event, hit_test)
                    } else {
                        self.dispatch_ephemeral_with_hover_interleaved(event, hit_test)
                    }
                }
                _ => FirstPanic::new(),
            }) {
                Ok(failure) => failure,
                Err(panic) => FirstPanic::from(panic),
            };
            let retired = caught(|| drop(prior));
            keep_first(
                &mut first_panic,
                retired,
                "older metadata packet retirement",
            );
            let retired = caught(|| drop(replaced));
            keep_first(
                &mut first_panic,
                retired,
                "replaced metadata packet retirement",
            );
            first_panic.resume();
            return;
        }
        let replaced = self
            .moves
            .insert(key, PendingMoveState::queued(generation, pending));
        // Commit the accepted replacement before retiring outgoing ownership,
        // and never retire a route or payload while holding a map guard.
        drop(previous);
        drop(replaced);
    }

    /// End `pointer_id`'s sequence because a newer contact takes its place.
    /// A contact whose Down was admitted hears one `Cancel(Superseded)` on
    /// its route, after the motion it was owed, as any terminal is delivered;
    /// what remains without a contact (a queued move, an open arena) is
    /// abandoned.
    fn supersede(&self, pointer_id: PointerId) -> FirstPanic {
        let Some(guard) = self.contacts.try_retire(pointer_id) else {
            return FirstPanic::new();
        };
        let detached = self.detach_pointer_sequence(pointer_id, TapEnd::Cancel);
        let cleanup = match detached.cached.as_ref() {
            Some(cached) => {
                let cancel = PointerEvent::Cancel(PointerCancel::new(
                    cached.pointer,
                    cached.time,
                    CancelReason::Superseded,
                ));
                // The cancellation belongs to the old contact's sequence; guard
                // so an early refusal in `arm_down` never leaks the old sequence.
                let _dispatched = self.scoped_dispatched();
                self.publish_contact_sequence(pointer_id, cached.sequence.0, cached.surface);
                let delivered = self.finish_terminal_sequence(&cancel, detached);
                self.arena.arena().release_motion_latch(pointer_id);
                delivered
            }
            None => Self::abandon_detached_sequence(detached),
        };
        drop(guard);
        cleanup
    }

    fn abandon_detached_sequence(detached: DetachedPointerSequence) -> FirstPanic {
        let DetachedPointerSequence {
            cached,
            tap,
            pending_moves,
            arena,
        } = detached;
        let mut first_panic =
            caught(|| GestureArena::abandon_detached(arena, ContestCancel::Abandoned));
        if let Some(tap) = tap {
            tap.tell(&mut first_panic);
        }
        if let Some(cached) = cached {
            if let Some(resampler) = cached.resampler.as_ref() {
                resampler.clear();
            }
            let release = Self::release_route_capturing_panic(cached.token.clone());
            keep_first(&mut first_panic, release, "abandoned pointer route release");
            let dropped = caught(|| drop(cached));
            keep_first(&mut first_panic, dropped, "abandoned cached route drop");
        }
        let dropped_move = caught(|| drop(pending_moves));
        keep_first(
            &mut first_panic,
            dropped_move,
            "abandoned pending move drop",
        );
        first_panic
    }

    fn finish_terminal_sequence(
        &self,
        terminal: &PointerEvent,
        detached: DetachedPointerSequence,
    ) -> FirstPanic {
        let DetachedPointerSequence {
            cached,
            tap,
            pending_moves,
            arena,
        } = detached;
        if let Some(resampler) = cached.as_ref().and_then(|c| c.resampler.as_ref()) {
            // The detached contact no longer owns a prepared delivery prefix.
            // Keep queued source samples for the terminal flush, but cancel
            // output already claimed by an outer, reentrant frame/input drive.
            resampler.cancel_prepared_events();
        }
        let mut first_panic = FirstPanic::new();
        let note_close_failure = |first: &FirstPanic| {
            if self.close.is_closed() && first.is_held() {
                self.close.tombstone().preserve();
            }
        };
        if !self.close.withholds_delivery()
            && let Some(cached) = cached.as_ref()
            && let Some(owner) = cached.capture.take_claim_debt()
            && let Some(token) = cached.token.clone()
        {
            let claimed_cancel = self.cancel_claimed(cached.pointer, cached.time, token, owner);
            keep_first(
                &mut first_panic,
                claimed_cancel,
                "terminal claimed-contact cancellation",
            );
            note_close_failure(&first_panic);
        }
        if !self.close.withholds_delivery()
            && let Some(cached) = cached.as_ref()
            && let Some(event) = pending_moves.iter().find_map(|state| match &state.pending {
                Some(PendingMove::Contact { event, sequence }) if *sequence == cached.sequence => {
                    Some(event)
                }
                _ => None,
            })
        {
            let delivered = self.dispatch_event_with_capture(
                event,
                cached.token.as_ref(),
                Some(&cached.capture),
            );
            keep_first(
                &mut first_panic,
                delivered,
                "terminal pending Move dispatch",
            );
            note_close_failure(&first_panic);
        }

        if let Some(cached) = cached.as_ref()
            && let Some(resampler) = cached.resampler.as_ref()
            && resampler.is_tracked()
        {
            if self.close.withholds_delivery() {
                resampler.clear();
            } else {
                resampler.stop(|event| {
                    if self.close.withholds_delivery() {
                        return;
                    }
                    let delivered = self.dispatch_event_with_capture(
                        &event,
                        cached.token.as_ref(),
                        Some(&cached.capture),
                    );
                    keep_first(
                        &mut first_panic,
                        delivered,
                        "terminal resampled Move dispatch",
                    );
                    note_close_failure(&first_panic);
                });
            }
        }

        // The regions hear the terminal after the motion the route was owed and before the
        // route's dispatch of it and the arena's sweep (ADR-0424 §1). A close asked for from
        // inside a dispatch takes the terminal over: its retirement tells `Cancel` or nothing.
        if let Some(tap) = tap {
            if self.close.withholds_delivery() {
                self.owed_taps.borrow_mut().push(tap);
            } else if self.close.is_closed() {
                tap.tell_cancel_for_close(|| self.close.withholds_delivery(), &mut first_panic);
                note_close_failure(&first_panic);
            } else if let Some(remaining) =
                tap.tell_while(|| self.close.withholds_delivery(), &mut first_panic)
            {
                self.owed_taps.borrow_mut().push(remaining);
                note_close_failure(&first_panic);
            } else {
                note_close_failure(&first_panic);
            }
        }

        if !self.close.withholds_delivery() {
            let delivered = self.dispatch_event_with_capture(
                terminal,
                cached.as_ref().and_then(|route| route.token.as_ref()),
                cached.as_ref().map(|route| &route.capture),
            );
            keep_first(&mut first_panic, delivered, "terminal pointer dispatch");
            note_close_failure(&first_panic);
        }

        if self.close.withholds_delivery() {
            self.arena.defer_withdrawn(arena);
        } else {
            let lifecycle = caught(|| self.arena.settle(terminal, arena));
            keep_first(
                &mut first_panic,
                lifecycle,
                "terminal gesture arena lifecycle",
            );
            note_close_failure(&first_panic);
        }

        if let Some(cached) = cached {
            let release = Self::release_route_capturing_panic(cached.token.clone());
            keep_first(&mut first_panic, release, "terminal route release");
            let dropped = caught(|| drop(cached));
            keep_first(&mut first_panic, dropped, "terminal cached route drop");
        }
        let dropped_move = caught(|| drop(pending_moves));
        keep_first(&mut first_panic, dropped_move, "terminal pending move drop");
        first_panic
    }

    /// Resolve a hit path into an owner-local route before the arena closes.
    ///
    /// Returns `None` when the path carries no pointer targets, or when the
    /// typed lane boundary rejects the resolution (no active lane, wrong
    /// UI runtime) — the failure is traced, never a panic, and the pointer router
    /// still routes the sequence.
    fn resolve_route(result: &HitTestResult) -> Option<ResolvedRouteToken> {
        let first = result
            .iter()
            .find_map(|entry| entry.pointer_target.as_ref())?;
        match first
            .lane_handle()
            .and_then(|handle| handle.resolve_pointer_route(result.path()))
        {
            Ok(resolution) => {
                for miss in resolution.misses() {
                    tracing::debug!(
                        path_index = miss.path_index(),
                        "hit path target unregistered before Down resolution"
                    );
                }
                Some(resolution.token())
            }
            Err(error) => {
                tracing::error!(
                    ?error,
                    "pointer route resolution failed; hit targets will not receive this sequence"
                );
                None
            }
        }
    }

    /// Release a cached route while returning a destructor panic to the
    /// transaction that still owns later cleanup.
    fn release_route_capturing_panic(token: Option<ResolvedRouteToken>) -> FirstPanic {
        let Some(token) = token else {
            return FirstPanic::new();
        };
        token.retire_route_capturing_panic()
    }

    /// Retire staged pan-zoom tickets while delivery is open, parking any
    /// remaining tickets in `self.owed_pan_zoom_tickets` once a close
    /// withholds delivery so `retire_closed` settles them in the close's mode.
    fn retire_pan_zoom_tickets(
        &self,
        tickets: impl IntoIterator<Item = pan_zoom_sequences::StagedTicket>,
        first: &mut FirstPanic,
    ) {
        let mut iter = tickets.into_iter();
        while let Some((route, ticket)) = iter.next() {
            if self.close.withholds_delivery() {
                let mut parked = self.owed_pan_zoom_tickets.borrow_mut();
                parked.push((route, ticket));
                parked.extend(iter);
                return;
            }
            pan_zoom_sequences::retire_tickets_capturing_panic(vec![(route, ticket)], first, false);
        }
    }

    fn retire_pan_zoom_sequences(
        &self,
        sequences: Vec<Rc<pan_zoom_sequences::PanZoomSequence>>,
        first: &mut FirstPanic,
    ) {
        let mut tickets = Vec::new();
        for sequence in &sequences {
            tickets.extend(sequence.take_staged());
        }
        self.retire_pan_zoom_tickets(tickets, first);
        for sequence in sequences {
            keep_first(
                first,
                caught(|| drop(sequence)),
                "pan-zoom sequence retirement",
            );
        }
    }

    /// Detach and clean every interrupted pointer transaction.
    fn clear_all_pointer_state_capturing_panic(&self) -> FirstPanic {
        let drained_scrolls = self.scrolls.drain();
        let native_sequences = self.pan_zooms.drain();
        let mut first_panic = self.drain_capture_losses(None);
        scroll_contact::retire_contacts(drained_scrolls, &mut first_panic);
        let mut owed_taps: SmallVec<[OwedTap; 2]> = SmallVec::new();
        let cached_routes: Vec<_> = self
            .contacts
            .drain()
            .into_iter()
            .map(|(pointer, removed)| {
                let (route, owed) = removed.end(TapEnd::Cancel);
                owed_taps.extend(owed);
                (pointer, route)
            })
            .collect();
        for (_, cached) in &cached_routes {
            cached.capture.end();
        }
        let pending_moves = self.moves.drain();
        let swipes = self.touchpad_swipes.drain();
        self.retire_pan_zoom_sequences(native_sequences, &mut first_panic);

        // Every map above is empty before any arena callback or destructor
        // runs. Arena abandonment likewise removes all exact slots before
        // notifying members.
        if !self.close.withholds_delivery() {
            let abandoned = caught(|| self.arena.arena().abandon_all());
            keep_first(
                &mut first_panic,
                abandoned,
                "interrupted pointer arena cleanup",
            );
        }
        // The route's targets hear nothing of a pause; the arena's members heard their
        // abandonment above, and the regions that heard a down hear its cancel.
        for owed in owed_taps {
            if self.close.withholds_delivery() {
                self.owed_taps.borrow_mut().push(owed);
            } else if let Some(remaining) =
                owed.tell_while(|| self.close.withholds_delivery(), &mut first_panic)
            {
                self.owed_taps.borrow_mut().push(remaining);
            }
        }

        for (_, cached) in cached_routes {
            if let Some(resampler) = cached.resampler.as_ref() {
                resampler.clear();
            }
            let route_cleanup = Self::release_route_capturing_panic(cached.token.clone());
            keep_first(
                &mut first_panic,
                route_cleanup,
                "interrupted pointer route cleanup",
            );
            let cached_drop = caught(|| drop(cached));
            keep_first(
                &mut first_panic,
                cached_drop,
                "interrupted cached hit-test cleanup",
            );
        }
        for (_, event) in pending_moves {
            let pending_drop = caught(|| drop(event));
            keep_first(
                &mut first_panic,
                pending_drop,
                "interrupted pending-move cleanup",
            );
        }
        for swipe in swipes {
            swipe.path.retire_metadata(&mut first_panic);
        }
        first_panic
    }

    /// Invoke the resolved hit route, then route through the pointer router.
    ///
    /// The binding is the final/root hit-test entry, so leaf hit targets
    /// run before its `PointerRouter` and arena lifecycle. Returns the first
    /// panic in that transaction order so the caller can finish later phases
    /// and mandatory cleanup before resuming it.
    fn dispatch_event(
        &self,
        event: &PointerEvent,
        token: Option<&ResolvedRouteToken>,
    ) -> FirstPanic {
        let capture = crate::events::PointerEventExt::pointer_id(event)
            .and_then(|pointer| self.contacts.capture_for(pointer, token));
        self.dispatch_event_with_capture(event, token, capture.as_ref())
    }

    fn dispatch_event_with_capture(
        &self,
        event: &PointerEvent,
        token: Option<&ResolvedRouteToken>,
        capture: Option<&Rc<ContactCapture>>,
    ) -> FirstPanic {
        // A close requested from a callback withdraws the binding's routes for
        // the rest of the dispatch in flight; only the cancellations its own
        // drain owes still reach them.
        let mut first_panic = match token {
            Some(token) if !self.close.withholds_delivery() => {
                match token.lane_handle().and_then(|handle| {
                    handle.invoke_pointer_route_with_capture(token.clone(), event, capture)
                }) {
                    Ok(panic) => panic,
                    Err(error) => {
                        tracing::error!(?error, "cached pointer route invocation failed");
                        FirstPanic::new()
                    }
                }
            }
            _ => FirstPanic::new(),
        };

        let router_panic = self.pointer_router.route_capturing_panics(event);
        keep_first(&mut first_panic, router_panic, "pointer router");
        first_panic
    }

    /// Dispatch on the route cached for `pointer_id`, if any.
    ///
    /// The cached token is cloned out before dispatch so no map borrow
    /// guard is held while handlers re-enter the binding.
    fn dispatch_on_cached_route(&self, pointer_id: PointerId, event: &PointerEvent) -> FirstPanic {
        let Some(token) = self.contacts.token(pointer_id) else {
            return FirstPanic::new();
        };
        self.dispatch_event(event, token.as_ref())
    }

    /// Route `event` and deliver it over a one-shot route for `result`.
    ///
    /// Used for events with no cached Down route (e.g. a scroll landing on an
    /// untracked pointer): hit targets run leaf-first and release their
    /// ephemeral route, then the root pointer router runs. The first panic is
    /// returned only after both phases have completed.
    fn dispatch_ephemeral(&self, event: &PointerEvent, result: &HitTestResult) -> FirstPanic {
        let mut first_panic = if self.close.withholds_delivery() {
            FirstPanic::new()
        } else {
            result.dispatch_capturing_panic(event)
        };
        let router_panic = self.pointer_router.route_capturing_panics(event);
        keep_first(&mut first_panic, router_panic, "pointer router");
        first_panic
    }

    /// As [`dispatch_ephemeral`](Self::dispatch_ephemeral), but every
    /// ordinary pointer target AND every mouse-hover region on `result`'s
    /// path deliver together, leaf-first, in one per-entry pass instead of
    /// [`dispatch_ephemeral`](Self::dispatch_ephemeral)'s ordinary-targets-only
    /// walk followed by a separate full pass over mouse regions.
    ///
    /// Used for the coalesced hover-move arm of
    /// [`flush_pending_moves_kernel`](Self::flush_pending_moves_kernel) and for
    /// flushing a mismatched prior hover move in [`queue_pending_move`](Self::queue_pending_move):
    /// a hover move never has a cached Down route, so this, like
    /// [`dispatch_ephemeral`](Self::dispatch_ephemeral), resolves and
    /// releases everything within this one call, then still runs the root
    /// pointer router after the walk (the binding is the path's
    /// least-specific entry and routes the event last).
    fn dispatch_ephemeral_with_hover_interleaved(
        &self,
        event: &PointerEvent,
        result: &HitTestResult,
    ) -> FirstPanic {
        let mut first_panic = if self.close.withholds_delivery() {
            FirstPanic::new()
        } else {
            result.dispatch_hover_interleaved_capturing_panic(event)
        };
        let router_panic = self.pointer_router.route_capturing_panics(event);
        keep_first(&mut first_panic, router_panic, "pointer router");
        first_panic
    }
}

impl std::fmt::Debug for GestureBinding {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GestureBinding")
            .field("active_pointers", &self.contacts.len())
            .field("pending_moves", &self.moves.len())
            .field("arena_count", &self.arena.arena().len())
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests;
