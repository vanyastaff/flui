//! [`GestureDetector`] — typed gesture slots (tap, double tap, long press,
//! multi-contact tap, force press, drag, transform) whose recognizers a
//! [`RawGestureDetector`] mounts.

use std::{
    any::TypeId,
    cell::{Cell, OnceCell, Ref, RefCell},
    rc::{Rc, Weak},
};

use flui_foundation::geometry::{Offset, Point};
use flui_foundation::{CreationSite, PressId, ValueKey};
use flui_interaction::events::{PointerButton, PointerEvent};
use flui_interaction::gesture::{
    DownTake, GestureComposition, MultiTapDetails, PanZoomDisposition, ScaleEndDetails,
    ScaleGestureRecognizer, ScaleStartDetails, ScaleStartMode, ScaleUpdateDetails,
    SmartZoomDetails,
};
use flui_interaction::pointer::HitTestBehavior;
use flui_interaction::pointer::{EventPropagation, PanZoomDispatch};
use flui_interaction::{
    gesture::{
        AxisLock, CancelOutcome, DoubleTapDetails, DoubleTapGestureRecognizer, DragAxis,
        DragDownDetails, DragEndDetails, DragGestureRecognizer, DragPointerStrategy,
        DragStartDetails, DragUpdateDetails, ForcePressDetails, ForcePressGestureRecognizer,
        GestureArenaMember, GestureContest, GestureRecognizer, LongPressGestureRecognizer,
        MultiTapGestureRecognizer, PointerGestures, RecognizerSet, TapDetails, TapDownDetails,
        TapGestureRecognizer, TapUpDetails, TransformLock, cancel_all,
    },
    pointer::PointerDispatch,
};
use flui_platform::EventTime;
use flui_platform::input::capabilities::PointerKindSet;
use flui_platform::input::pointer::{PanZoomEvent, PanZoomPhase, PanZoomTransform, PointerSource};
use flui_semantics::ActionOutcome;
use flui_semantics::arguments::{ArgumentForms, ArgumentValues, WrongArguments};
use flui_view::prelude::*;

use super::raw_gesture_detector::{
    ContactAdmission, ErasedFactory, FactoryEntry, GestureRecognizerFactory, KeptFactories,
    LiveRecognizer, RawGestureDetector, RecognizerContext,
};
use crate::Semantics;
use crate::widget_state::WidgetStatesController;
use flui_view::handler::{EventCallback, ValueCallback, event_callback, value_callback};

/// Whether an unadmitted native update would act: the event, and how far its
/// focal point moved since the session's start (the pinch's translation).
type NativeScaleAdmission = Rc<dyn Fn(&PanZoomEvent, Offset<f64>) -> bool>;

// ============================================================================
// Slots
// ============================================================================

/// The callbacks of a [`DragSlot`].
#[derive(Clone, Default)]
struct DragCallbacks {
    down: Option<ValueCallback<DragDownDetails>>,
    start: Option<ValueCallback<DragStartDetails>>,
    update: Option<ValueCallback<DragUpdateDetails>>,
    end: Option<ValueCallback<DragEndDetails>>,
    cancel: Option<EventCallback>,
}

/// One drag recognizer for a [`GestureDetector`]: its axis, the devices it
/// admits, how contacts hand the drag on, and its callbacks.
///
/// A detector holds at most one drag slot, so two drag families that would
/// compete for the same motion on one detector cannot be configured: a free
/// pan already spans both axes. Detectors nested in the tree still compete
/// in the arena, where an axial drag takes a motion its axis carries at least
/// cos 45° of from a free pan (ADR-0208 rule 2).
#[derive(Clone)]
#[must_use]
pub struct DragSlot {
    axis: DragAxis,
    devices: PointerKindSet,
    strategy: DragPointerStrategy,
    axis_lock: AxisLock,
    callbacks: DragCallbacks,
}

impl DragSlot {
    fn along(axis: DragAxis) -> Self {
        Self {
            axis,
            devices: PointerKindSet::all(),
            strategy: DragPointerStrategy::PrimaryOnly,
            axis_lock: AxisLock::default(),
            callbacks: DragCallbacks::default(),
        }
    }

    /// Rail a pan that starts near an axis onto it (default
    /// [`Free`](AxisLock::Free)): its updates and release velocity follow
    /// that axis alone, for touch and touchpad (ADR-0208 §4). An axial drag
    /// is on its axis already. A mounted detector whose lock changes cancels
    /// the drag in progress.
    pub fn axis_lock(mut self, lock: AxisLock) -> Self {
        self.axis_lock = lock;
        self
    }

    /// A drag in any direction: it claims a contact past the pan slop and
    /// reports the full motion.
    pub fn pan() -> Self {
        Self::along(DragAxis::Free)
    }

    /// A drag along the horizontal axis: it claims a contact only past the
    /// horizontal slop and reports motion projected onto that axis.
    pub fn horizontal() -> Self {
        Self::along(DragAxis::Horizontal)
    }

    /// A drag along the vertical axis: it claims a contact only past the
    /// vertical slop and reports motion projected onto that axis.
    pub fn vertical() -> Self {
        Self::along(DragAxis::Vertical)
    }

    /// Admit only contacts of these device kinds (default: all), before any
    /// arena rule runs (ADR-0208 rule 1).
    pub fn allowed_devices(mut self, devices: PointerKindSet) -> Self {
        self.devices = devices;
        self
    }

    /// How contacts continue the drag (default
    /// [`PrimaryOnly`](DragPointerStrategy::PrimaryOnly)). A mounted detector
    /// whose strategy changes cancels the drag in progress; the next Down uses
    /// the new one.
    pub fn pointer_strategy(mut self, strategy: DragPointerStrategy) -> Self {
        self.strategy = strategy;
        self
    }

    /// Called when a contact that may begin the drag goes down, before any
    /// movement threshold is met.
    #[track_caller]
    pub fn on_down<F, R>(mut self, callback: F) -> Self
    where
        F: Fn(&mut EventContext<'_>, DragDownDetails) -> R + 'static,
        R: EventOutcome,
    {
        self.callbacks.down = Some(value_callback(callback));
        self
    }

    /// Called once when the drag begins (the contact crosses the slop).
    #[track_caller]
    pub fn on_start<F, R>(mut self, callback: F) -> Self
    where
        F: Fn(&mut EventContext<'_>, DragStartDetails) -> R + 'static,
        R: EventOutcome,
    {
        self.callbacks.start = Some(value_callback(callback));
        self
    }

    /// Called for each move of a drag in progress, with the delta since the
    /// previous update. A scope whose settings select position smoothing
    /// smooths the positions reported after recognition.
    #[track_caller]
    pub fn on_update<F, R>(mut self, callback: F) -> Self
    where
        F: Fn(&mut EventContext<'_>, DragUpdateDetails) -> R + 'static,
        R: EventOutcome,
    {
        self.callbacks.update = Some(value_callback(callback));
        self
    }

    /// Called once when the drag ends, with the release velocity. An accepted
    /// drag that is cancelled ends here too, with [`DragEndDetails::reason`]
    /// set to [`flui_interaction::gesture::GestureEndReason::Cancelled`].
    #[track_caller]
    pub fn on_end<F, R>(mut self, callback: F) -> Self
    where
        F: Fn(&mut EventContext<'_>, DragEndDetails) -> R + 'static,
        R: EventOutcome,
    {
        self.callbacks.end = Some(value_callback(callback));
        self
    }

    /// Called when a contact admitted after [`on_down`](Self::on_down) ends
    /// before the drag started: another member won the arena, or the contact
    /// was cancelled.
    #[track_caller]
    pub fn on_cancel<F, R>(mut self, callback: F) -> Self
    where
        F: Fn(&mut EventContext<'_>) -> R + 'static,
        R: EventOutcome,
    {
        self.callbacks.cancel = Some(event_callback(callback));
        self
    }
}

impl std::fmt::Debug for DragSlot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DragSlot")
            .field("axis", &self.axis)
            .field("devices", &self.devices)
            .field("strategy", &self.strategy)
            .field("axis_lock", &self.axis_lock)
            .finish_non_exhaustive()
    }
}

/// The callbacks of a [`TransformSlot`].
#[derive(Clone, Default)]
struct TransformCallbacks {
    start: Option<ValueCallback<ScaleStartDetails>>,
    update: Option<ValueCallback<ScaleUpdateDetails>>,
    end: Option<ValueCallback<ScaleEndDetails>>,
    cancel: Option<EventCallback>,
    native_admission: Option<NativeScaleAdmission>,
}

impl TransformCallbacks {
    fn is_active(&self) -> bool {
        self.start.is_some() || self.update.is_some() || self.end.is_some() || self.cancel.is_some()
    }
}

/// The scale-and-rotate recognizer of a [`GestureDetector`]: two or more
/// contacts, or a native trackpad pinch. Native input is claimed leaf-first
/// before any callback runs, so an enclosing detector does not also recognize
/// the same pinch.
#[derive(Clone, Default)]
#[must_use]
pub struct TransformSlot {
    start_mode: ScaleStartMode,
    axis_lock: AxisLock,
    transform_lock: TransformLock,
    callbacks: TransformCallbacks,
}

impl TransformSlot {
    /// A transform slot with no callbacks yet.
    pub fn new() -> Self {
        Self::default()
    }

    /// Rail focal motion that starts near an axis onto it, for touch and
    /// touchpad (default [`Free`](AxisLock::Free); ADR-0208 §4). A mounted
    /// detector whose lock changes cancels the transform in progress.
    pub fn axis_lock(mut self, lock: AxisLock) -> Self {
        self.axis_lock = lock;
        self
    }

    /// Keep rotation or scale at identity in a transform that begins as a
    /// pan (default [`None`](TransformLock::None); ADR-0208 §4). A mounted
    /// detector whose lock changes cancels the transform in progress.
    pub fn transform_lock(mut self, lock: TransformLock) -> Self {
        self.transform_lock = lock;
        self
    }

    /// Called when a multi-contact or native trackpad scale begins.
    #[track_caller]
    pub fn on_start<F, R>(mut self, callback: F) -> Self
    where
        F: Fn(&mut EventContext<'_>, ScaleStartDetails) -> R + 'static,
        R: EventOutcome,
    {
        self.callbacks.start = Some(value_callback(callback));
        self
    }

    /// Called with the gesture's cumulative scale and incremental focal motion.
    #[track_caller]
    pub fn on_update<F, R>(mut self, callback: F) -> Self
    where
        F: Fn(&mut EventContext<'_>, ScaleUpdateDetails) -> R + 'static,
        R: EventOutcome,
    {
        self.callbacks.update = Some(value_callback(callback));
        self
    }

    /// Called when the scale ends, with its scalar and focal velocities.
    #[track_caller]
    pub fn on_end<F, R>(mut self, callback: F) -> Self
    where
        F: Fn(&mut EventContext<'_>, ScaleEndDetails) -> R + 'static,
        R: EventOutcome,
    {
        self.callbacks.end = Some(value_callback(callback));
        self
    }

    /// Called when an admitted scale is cancelled.
    #[track_caller]
    pub fn on_cancel<F, R>(mut self, callback: F) -> Self
    where
        F: Fn(&mut EventContext<'_>) -> R + 'static,
        R: EventOutcome,
    {
        self.callbacks.cancel = Some(event_callback(callback));
        self
    }

    /// Begin recognition with one contact as a pan that becomes a scale when
    /// more join. Only a widget whose detector carries no drag slot uses it,
    /// so the one-contact motion has one recognizer.
    pub(crate) fn start_mode(mut self, mode: ScaleStartMode) -> Self {
        self.start_mode = mode;
        self
    }

    /// Admit a native update only when `admit` accepts it.
    pub(crate) fn native_admission(
        mut self,
        admit: impl Fn(&PanZoomEvent, Offset<f64>) -> bool + 'static,
    ) -> Self {
        self.callbacks.native_admission = Some(Rc::new(admit));
        self
    }
}

impl std::fmt::Debug for TransformSlot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TransformSlot")
            .field("start_mode", &self.start_mode)
            .field("axis_lock", &self.axis_lock)
            .field("transform_lock", &self.transform_lock)
            .finish_non_exhaustive()
    }
}

/// The callbacks of a [`ForcePressSlot`].
#[derive(Clone, Default)]
struct ForcePressCallbacks {
    start: Option<ValueCallback<ForcePressDetails>>,
    update: Option<ValueCallback<ForcePressDetails>>,
    peak: Option<ValueCallback<ForcePressDetails>>,
    end: Option<ValueCallback<ForcePressDetails>>,
}

/// The pressure recognizer of a [`GestureDetector`]: a contact whose device
/// measures pressure and presses past a start threshold, then a peak.
///
/// Recognition needs a measured reading; a device that reports no pressure
/// never starts a force press.
#[derive(Clone)]
#[must_use]
pub struct ForcePressSlot {
    start_pressure: f64,
    peak_pressure: f64,
    callbacks: ForcePressCallbacks,
}

impl Default for ForcePressSlot {
    fn default() -> Self {
        Self {
            start_pressure: flui_interaction::gesture::FORCE_PRESS_START_PRESSURE,
            peak_pressure: flui_interaction::gesture::FORCE_PRESS_PEAK_PRESSURE,
            callbacks: ForcePressCallbacks::default(),
        }
    }
}

impl ForcePressSlot {
    /// A force-press slot with the default thresholds and no callbacks yet.
    pub fn new() -> Self {
        Self::default()
    }

    /// The normalized pressure that starts the press, clamped to `0..=1`; a
    /// non-finite value is ignored.
    pub fn start_pressure(mut self, pressure: f64) -> Self {
        if pressure.is_finite() {
            self.start_pressure = pressure.clamp(0.0, 1.0);
        }
        self
    }

    /// The normalized pressure reported as the peak, clamped to `0..=1`; a
    /// non-finite value is ignored.
    pub fn peak_pressure(mut self, pressure: f64) -> Self {
        if pressure.is_finite() {
            self.peak_pressure = pressure.clamp(0.0, 1.0);
        }
        self
    }

    /// Called when the press passes the start pressure and wins its arena.
    #[track_caller]
    pub fn on_start<F, R>(mut self, callback: F) -> Self
    where
        F: Fn(&mut EventContext<'_>, ForcePressDetails) -> R + 'static,
        R: EventOutcome,
    {
        self.callbacks.start = Some(value_callback(callback));
        self
    }

    /// Called for each measured sample of a press in progress.
    #[track_caller]
    pub fn on_update<F, R>(mut self, callback: F) -> Self
    where
        F: Fn(&mut EventContext<'_>, ForcePressDetails) -> R + 'static,
        R: EventOutcome,
    {
        self.callbacks.update = Some(value_callback(callback));
        self
    }

    /// Called once when the press first reaches the peak pressure.
    #[track_caller]
    pub fn on_peak<F, R>(mut self, callback: F) -> Self
    where
        F: Fn(&mut EventContext<'_>, ForcePressDetails) -> R + 'static,
        R: EventOutcome,
    {
        self.callbacks.peak = Some(value_callback(callback));
        self
    }

    /// Called when a started press ends.
    #[track_caller]
    pub fn on_end<F, R>(mut self, callback: F) -> Self
    where
        F: Fn(&mut EventContext<'_>, ForcePressDetails) -> R + 'static,
        R: EventOutcome,
    {
        self.callbacks.end = Some(value_callback(callback));
        self
    }
}

impl std::fmt::Debug for ForcePressSlot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ForcePressSlot")
            .field("start_pressure", &self.start_pressure)
            .field("peak_pressure", &self.peak_pressure)
            .finish_non_exhaustive()
    }
}

/// The press callbacks few controls set: tap edges, secondary tap, long press
/// and double tap. Kept behind one shared allocation so a lone tap costs two
/// words for its callback and two for `pressed` and `extras`.
#[derive(Clone, Default)]
pub(super) struct PressExtras {
    pub(super) tap_down: Option<ValueCallback<TapDownDetails>>,
    pub(super) tap_up: Option<ValueCallback<TapUpDetails>>,
    pub(super) tap_cancel: Option<ValueCallback<TapDetails>>,
    pub(super) secondary_tap: Option<EventCallback>,
    pub(super) long_press: Option<EventCallback>,
    pub(super) double_tap: Option<EventCallback>,
    pub(super) double_tap_down: Option<ValueCallback<DoubleTapDetails>>,
}

/// The single-contact press callbacks: tap, secondary tap, long press and
/// double tap. They share one composition, so they are one recognizer group.
#[derive(Clone, Default)]
pub(super) struct PressCallbacks {
    pub(super) tap: Option<EventCallback>,
    /// Where the tap writes [`WidgetState::Pressed`](crate::WidgetState::Pressed): set at its down,
    /// cleared at its up or cancel, before the callback of that edge runs.
    pressed: Option<WidgetStatesController>,
    extras: Option<Rc<PressExtras>>,
}

const _: () = assert!(std::mem::size_of::<PressCallbacks>() <= 32);

impl PressCallbacks {
    /// The lone tap.
    pub(super) fn tap(tap: Option<EventCallback>) -> Self {
        Self {
            tap,
            ..Self::default()
        }
    }

    pub(super) fn extras(&self) -> Option<&PressExtras> {
        self.extras.as_deref()
    }

    pub(super) fn extras_mut(&mut self) -> &mut PressExtras {
        Rc::make_mut(self.extras.get_or_insert_with(Default::default))
    }

    pub(super) fn tap_down(&self) -> Option<&ValueCallback<TapDownDetails>> {
        self.extras()?.tap_down.as_ref()
    }

    pub(super) fn tap_up(&self) -> Option<&ValueCallback<TapUpDetails>> {
        self.extras()?.tap_up.as_ref()
    }

    pub(super) fn tap_cancel(&self) -> Option<&ValueCallback<TapDetails>> {
        self.extras()?.tap_cancel.as_ref()
    }

    pub(super) fn secondary_tap(&self) -> Option<&EventCallback> {
        self.extras()?.secondary_tap.as_ref()
    }

    pub(super) fn long_press(&self) -> Option<&EventCallback> {
        self.extras()?.long_press.as_ref()
    }

    pub(super) fn double_tap(&self) -> Option<&EventCallback> {
        self.extras()?.double_tap.as_ref()
    }

    pub(super) fn double_tap_down(&self) -> Option<&ValueCallback<DoubleTapDetails>> {
        self.extras()?.double_tap_down.as_ref()
    }

    /// Whether a slot set now gives `member` something to do with a press of
    /// `button`: the tap a primary press for the tap family, and a secondary
    /// press for the secondary tap (a control's pressed state follows the
    /// tap it admits and admits none itself); the long press and
    /// the double tap a primary press for their own slots. The members are
    /// built with every callback of their kind and read these slots live, so
    /// this is each member's gate on a Down: its admission in the press
    /// group's set, and the group's answer to [`PressRecognizers::takes_down`].
    fn acts_on(&self, member: PressMember, button: PointerButton) -> bool {
        let primary = button == PointerButton::PRIMARY;
        match member {
            PressMember::Tap if primary => {
                self.tap.is_some()
                    || self.tap_down().is_some()
                    || self.tap_up().is_some()
                    || self.tap_cancel().is_some()
            }
            PressMember::Tap => {
                button == PointerButton::SECONDARY && self.secondary_tap().is_some()
            }
            PressMember::LongPress => primary && self.long_press().is_some(),
            PressMember::DoubleTap => {
                primary && (self.double_tap().is_some() || self.double_tap_down().is_some())
            }
        }
    }

    /// The gestures the slots set now take that ask more than a press.
    fn gestures(&self) -> PointerGestures {
        let Some(extras) = self.extras() else {
            return PointerGestures::NONE;
        };
        let slots = [
            (
                extras.secondary_tap.is_some(),
                PointerGestures::SECONDARY_TAP,
            ),
            (extras.long_press.is_some(), PointerGestures::LONG_PRESS),
            (
                extras.double_tap.is_some() || extras.double_tap_down.is_some(),
                PointerGestures::DOUBLE_TAP,
            ),
        ];
        slots
            .into_iter()
            .filter(|(is_set, _)| *is_set)
            .fold(PointerGestures::NONE, |all, (_, one)| all | one)
    }

    pub(super) fn shape(&self) -> PressShape {
        let Some(extras) = self.extras() else {
            return PressShape {
                tap: self.tap.is_some(),
                long_press: false,
                double_tap: false,
            };
        };
        PressShape {
            tap: self.tap.is_some()
                || extras.tap_down.is_some()
                || extras.tap_up.is_some()
                || extras.tap_cancel.is_some()
                || extras.secondary_tap.is_some(),
            long_press: extras.long_press.is_some(),
            double_tap: extras.double_tap.is_some() || extras.double_tap_down.is_some(),
        }
    }
}

/// Which press recognizers a detector mounts. A change of shape replaces the
/// group, so a lone double tap never meets a tap that would steal its first
/// up.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(super) struct PressShape {
    tap: bool,
    long_press: bool,
    double_tap: bool,
}

/// One recognizer of the press group ([`PressMembers`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PressMember {
    Tap,
    LongPress,
    DoubleTap,
}

impl PressShape {
    /// The members this shape builds.
    fn members(self) -> impl Iterator<Item = PressMember> {
        [
            (self.tap, PressMember::Tap),
            (self.long_press, PressMember::LongPress),
            (self.double_tap, PressMember::DoubleTap),
        ]
        .into_iter()
        .filter_map(|(built, member)| built.then_some(member))
    }
}

/// `member`'s admission in the press group's set: a Down of a button a slot
/// gives it something to do with now ([`PressCallbacks::acts_on`]).
fn member_admission(
    member: PressMember,
    live: &Rc<dyn PressLive>,
) -> impl Fn(PointerDispatch<'_>) -> bool + 'static {
    let live = Rc::clone(live);
    move |down: PointerDispatch<'_>| {
        let PointerEvent::Down(press) = down.local else {
            return false;
        };
        live.press().acts_on(member, press.button())
    }
}

impl PressShape {
    /// The lone tap.
    pub(super) const TAP: Self = Self {
        tap: true,
        long_press: false,
        double_tap: false,
    };

    fn is_empty(self) -> bool {
        !(self.tap || self.long_press || self.double_tap)
    }

    /// Whether the tap waits for the double tap to fail, which composes the
    /// arena handle the two join through.
    fn is_composed(self) -> bool {
        self.tap && self.double_tap
    }
}

// The recognizer takes the same validated count the detector does.
use flui_interaction::gesture::MultiTapCount;

#[derive(Clone)]
struct MultiTapSlot {
    pointers: MultiTapCount,
    callback: ValueCallback<MultiTapDetails>,
}

// ============================================================================
// The detector
// ============================================================================

/// Detects gestures on its child and invokes the matching callback.
///
/// Each gesture is a typed slot. Setting a slot mounts its recognizer; the
/// detector hands them to a [`RawGestureDetector`], which owns the
/// recognizers, keeps them across rebuilds and retires them, so this widget
/// adds callbacks, assistive-technology actions and native pinch routing and
/// no recognition of its own:
///
/// - **tap** ([`on_tap`](Self::on_tap)) and **secondary tap**
///   ([`on_secondary_tap`](Self::on_secondary_tap)) — a down and up without
///   moving past the touch slop.
/// - **long press** ([`on_long_press`](Self::on_long_press)) — the contact
///   held still past the long-press deadline, which the binding polls.
/// - **double tap** ([`on_double_tap`](Self::on_double_tap),
///   [`on_double_tap_down`](Self::on_double_tap_down)) — two quick taps. With
///   `on_tap` the two compose so that the tap waits for the double tap to
///   fail: two quick taps fire `on_double_tap` once and never `on_tap`, and a
///   lone tap fires `on_tap` once the window closes.
/// - **multi-contact tap** ([`on_multi_tap`](Self::on_multi_tap)) — several
///   contacts down and released together.
/// - **force press** ([`force_press`](Self::force_press)) — a pressure
///   gesture on a device that measures pressure.
/// - **drag** ([`drag`](Self::drag)) — one [`DragSlot`]: a free pan or a
///   drag along one axis.
/// - **transform** ([`transform`](Self::transform)) — one [`TransformSlot`]:
///   scale and rotation with two contacts, or a native trackpad pinch.
///
/// The slots compete in the presentation's arena, so one contact fires at
/// most one gesture: a quick down and up resolves to the tap, a hold to the
/// long press, a motion past the slop to the drag. A detector has one drag
/// slot, so two drag families that would split the same motion between them
/// cannot be configured; setting [`drag`](Self::drag) again replaces the slot.
///
/// A rebuild that keeps a slot's configuration keeps its recognizer and the
/// contact it tracks, and reads the new callbacks at the next event. A rebuild
/// that changes a drag's axis, devices or strategy, the set of press
/// gestures, a force-press threshold or a multi-tap count replaces that
/// recognizer: the replacement is mounted before the outgoing one is
/// cancelled, and the cancellation reports to the current callbacks. A slot
/// that is cleared retires its recognizer without invoking the removed
/// callbacks.
///
/// # Alternatives
///
/// `GestureDetector` is a mechanism, not a behavioural widget (ADR-0216 §1):
/// it neither takes nor offers [`GestureAlternatives`](crate::GestureAlternatives).
/// A widget whose path or multipoint gesture performs an operation takes the
/// alternatives in its own constructor and mounts this detector inside them,
/// performing the gesture's command through
/// [`CommandHandle`](crate::CommandHandle). The detector's own taps and long
/// presses need no path, and assistive technology reaches them directly, as
/// below.
///
/// # Assistive-technology activation
///
/// A detector with `on_tap` advertises a semantics *tap* action, and one with
/// `on_long_press` a *show context menu* action, so a screen reader's
/// activate gesture presses the control with no pointer event. The
/// [`Semantics`] node is not a boundary: the action merges into the nearest
/// ancestor node, which for a Material button is the button's own node.
///
/// The platform's request runs the current callback inside its own
/// [`EventContext`], in the dispatch that resolved it, the way a key's
/// activation does, so its signal writes are accepted there. A request that
/// arrives after the detector is disposed runs nothing.
///
/// # Event context
///
/// Every callback receives the dispatch's `&mut EventContext<'_>` first, so it
/// writes a signal directly (ADR-0086):
///
/// ```rust
/// use flui_foundation::geometry::Offset;
/// use flui_view::{BuildContextExt, LifecycleContext, SignalWriteExt};
/// use flui_widgets::{DragSlot, GestureDetector};
///
/// fn detector(ctx: &dyn LifecycleContext) -> GestureDetector {
///     let count = ctx.signal(0_u32);
///     let offset = ctx.signal(Offset::<f64>::ZERO);
///     GestureDetector::new()
///         .on_tap(move |ctx| count.update(ctx, |n| *n += 1))
///         .drag(DragSlot::pan().on_update(move |ctx, details| {
///             offset.update(ctx, |o| *o += details.delta)
///         }))
/// }
/// ```
///
/// A callback may return `()` or the `Result` of a write; a refused write is
/// logged on the `flui.signals` target. A closure bound with `let` before it
/// is passed needs [`callback`] or [`callback_with`] to fix its signature.
///
/// # Arena and settings
///
/// The recognizers join the arena of the enclosing
/// `flui_view::environment::GestureArenaScope` and read its gesture
/// settings per pointer kind at admission, including the position smoothing
/// a scope selects. A scope whose settings change replaces every recognizer.
/// Mounting outside a scope is an invariant violation.
///
/// # Hit behavior
///
/// The default is [`DeferToChild`](HitTestBehavior::DeferToChild): a gesture is
/// recognized only when the contact lands on a hit-testable descendant. Override
/// with [`behavior`](Self::behavior) — for example, scroll areas use
/// [`Opaque`](HitTestBehavior::Opaque) so they fire regardless of content.
#[derive(Clone, StatefulView)]
pub struct GestureDetector {
    press: PressCallbacks,
    drag: Option<DragSlot>,
    rare: Option<Rc<RareGestureSlots>>,
    /// How the underlying listener participates in hit-testing.
    behavior: HitTestBehavior,
    told_gestures: PointerGestures,
    child: Child,
    #[view(site)]
    site: CreationSite,
}

/// The gesture slots few detectors set, kept out of line so a press-or-drag
/// [`GestureDetector`] stays compact (`<= 160 B`) without adding a heap
/// allocation when a detector with `on_tap` and `drag` rebuilds.
#[derive(Clone, Default)]
struct RareGestureSlots {
    multi_tap: Option<MultiTapSlot>,
    force_press: Option<ForcePressSlot>,
    transform: Option<TransformSlot>,
    smart_zoom: Option<ValueCallback<SmartZoomDetails>>,
    recognizer_owner: Option<Rc<()>>,
    admission: Option<ContactAdmission>,
}

const _: () = assert!(std::mem::size_of::<GestureDetector>() <= 160);

impl Default for GestureDetector {
    #[track_caller]
    fn default() -> Self {
        Self {
            press: PressCallbacks::default(),
            drag: None,
            rare: None,
            behavior: HitTestBehavior::DeferToChild,
            told_gestures: PointerGestures::ALL,
            child: Child::empty(),
            site: CreationSite::here(),
        }
    }
}

impl std::fmt::Debug for GestureDetector {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let rare = self.rare.as_deref();
        f.debug_struct("GestureDetector")
            .field("on_tap", &self.press.tap.is_some())
            .field("on_tap_down", &self.press.tap_down().is_some())
            .field("on_tap_up", &self.press.tap_up().is_some())
            .field("on_tap_cancel", &self.press.tap_cancel().is_some())
            .field("on_secondary_tap", &self.press.secondary_tap().is_some())
            .field("on_long_press", &self.press.long_press().is_some())
            .field("on_double_tap", &self.press.double_tap().is_some())
            .field(
                "on_double_tap_down",
                &self.press.double_tap_down().is_some(),
            )
            .field(
                "multi_tap",
                &rare.and_then(|r| r.multi_tap.as_ref().map(|slot| slot.pointers)),
            )
            .field("force_press", &rare.and_then(|r| r.force_press.as_ref()))
            .field("drag", &self.drag)
            .field("transform", &rare.and_then(|r| r.transform.as_ref()))
            .field(
                "on_smart_zoom",
                &rare.is_some_and(|r| r.smart_zoom.is_some()),
            )
            .field("behavior", &self.behavior)
            .finish_non_exhaustive()
    }
}

impl GestureDetector {
    /// A detector with no slots yet.
    #[must_use]
    #[track_caller]
    pub fn new() -> Self {
        Self::default()
    }

    fn rare_mut(&mut self) -> &mut RareGestureSlots {
        Rc::make_mut(self.rare.get_or_insert_with(Default::default))
    }

    /// Replace every recognizer when a consumer's actual owner changes.
    #[must_use]
    pub(crate) fn recognizer_owner(mut self, owner: Rc<()>) -> Self {
        self.rare_mut().recognizer_owner = Some(owner);
        self
    }

    /// Hand a contact to the slots only when `admission` accepts its Down;
    /// a refused contact reaches whatever else is hit.
    #[must_use]
    pub fn admission(mut self, admission: ContactAdmission) -> Self {
        self.rare_mut().admission = Some(admission);
        self
    }

    /// Called when the child is tapped (a primary-button down and up without
    /// moving past the touch slop).
    #[must_use]
    #[track_caller]
    pub fn on_tap<F, R>(mut self, callback: F) -> Self
    where
        F: Fn(&mut EventContext<'_>) -> R + 'static,
        R: EventOutcome,
    {
        self.press.tap = Some(event_callback(callback));
        self
    }

    /// Called when a primary contact that could still become a tap is shown
    /// as pressed: at once when no rival holds the contact, otherwise after
    /// the press timeout or at the win, whichever comes first. A detector around
    /// another that would run this tap is told only at a win (ADR-0595). The
    /// [`TapDownDetails`] name the contact (`pointer`), which a later
    /// [`on_tap_up`](Self::on_tap_up) or [`on_tap_cancel`](Self::on_tap_cancel)
    /// of the same press names too.
    #[must_use]
    #[track_caller]
    pub fn on_tap_down<F, R>(mut self, callback: F) -> Self
    where
        F: Fn(&mut EventContext<'_>, TapDownDetails) -> R + 'static,
        R: EventOutcome,
    {
        self.press.extras_mut().tap_down = Some(value_callback(callback));
        self
    }

    /// Called when a primary contact that was shown as pressed lifts as a
    /// tap, just before [`on_tap`](Self::on_tap).
    #[must_use]
    #[track_caller]
    pub fn on_tap_up<F, R>(mut self, callback: F) -> Self
    where
        F: Fn(&mut EventContext<'_>, TapUpDetails) -> R + 'static,
        R: EventOutcome,
    {
        self.press.extras_mut().tap_up = Some(value_callback(callback));
        self
    }

    /// Called when a primary contact that [`on_tap_down`](Self::on_tap_down)
    /// reported stops being a tap: it moved past the touch slop, lost the
    /// gesture arena (to a scrolling ancestor, say) or was cancelled. Fires
    /// at most once per press, only after its `on_tap_down`, and never for a
    /// contact that taps, so a down-minus-cancel count never goes negative.
    /// A contact lost before it was shown as pressed reports nothing. The
    /// [`TapDetails`] name the contact (`pointer`), so a caller tracking
    /// several can end only that one. Contacts are tracked only while a tap
    /// callback is set.
    #[must_use]
    #[track_caller]
    pub fn on_tap_cancel<F, R>(mut self, callback: F) -> Self
    where
        F: Fn(&mut EventContext<'_>, TapDetails) -> R + 'static,
        R: EventOutcome,
    {
        self.press.extras_mut().tap_cancel = Some(value_callback(callback));
        self
    }

    /// Called when the child receives a secondary-button tap.
    #[must_use]
    #[track_caller]
    pub fn on_secondary_tap<F, R>(mut self, callback: F) -> Self
    where
        F: Fn(&mut EventContext<'_>) -> R + 'static,
        R: EventOutcome,
    {
        self.press.extras_mut().secondary_tap = Some(event_callback(callback));
        self
    }

    /// Called when the child is long-pressed (the contact held still past the
    /// long-press deadline, which the presentation binding polls).
    #[must_use]
    #[track_caller]
    pub fn on_long_press<F, R>(mut self, callback: F) -> Self
    where
        F: Fn(&mut EventContext<'_>) -> R + 'static,
        R: EventOutcome,
    {
        self.press.extras_mut().long_press = Some(event_callback(callback));
        self
    }

    /// Called when the child is double-tapped (two quick taps within the
    /// double-tap window, timed on the arena clock).
    ///
    /// With [`on_tap`](Self::on_tap), the tap waits for the double tap to
    /// fail: two quick taps fire this once and never `on_tap`; a lone tap is
    /// held until the window closes, then fires `on_tap` once.
    #[must_use]
    #[track_caller]
    pub fn on_double_tap<F, R>(mut self, callback: F) -> Self
    where
        F: Fn(&mut EventContext<'_>) -> R + 'static,
        R: EventOutcome,
    {
        self.press.extras_mut().double_tap = Some(event_callback(callback));
        self
    }

    /// Called the instant the second contact of a double tap goes down, with
    /// its position.
    ///
    /// It fires before, and independently of,
    /// [`on_double_tap`](Self::on_double_tap): the second contact is already
    /// validated against the first, so a consumer that acts on the position
    /// (word selection) need not wait for the second up. Both fire for a
    /// double tap that completes; only this one fires if the second contact
    /// is then dragged or cancelled.
    #[must_use]
    #[track_caller]
    pub fn on_double_tap_down<F, R>(mut self, callback: F) -> Self
    where
        F: Fn(&mut EventContext<'_>, DoubleTapDetails) -> R + 'static,
        R: EventOutcome,
    {
        self.press.extras_mut().double_tap_down = Some(value_callback(callback));
        self
    }

    /// Called when `pointers` contacts go down together and all release
    /// without moving past the tap slop.
    #[must_use]
    #[track_caller]
    pub fn on_multi_tap<F, R>(mut self, pointers: MultiTapCount, callback: F) -> Self
    where
        F: Fn(&mut EventContext<'_>, MultiTapDetails) -> R + 'static,
        R: EventOutcome,
    {
        self.rare_mut().multi_tap = Some(MultiTapSlot {
            pointers,
            callback: value_callback(callback),
        });
        self
    }

    /// Called for a smart zoom over the child: zoom to fit what lies under
    /// [`SmartZoomDetails::local_position`], or back out.
    ///
    /// The platform's own gesture (a two-finger double-tap on a macOS
    /// trackpad) arrives here, its [`source`](SmartZoomDetails::source)
    /// saying so. The innermost detector with this callback takes the zoom,
    /// so an image inside a zoomable page answers before the page.
    #[must_use]
    #[track_caller]
    pub fn on_smart_zoom<F, R>(mut self, callback: F) -> Self
    where
        F: Fn(&mut EventContext<'_>, SmartZoomDetails) -> R + 'static,
        R: EventOutcome,
    {
        self.rare_mut().smart_zoom = Some(value_callback(callback));
        self
    }

    /// Recognize a force press with `slot`'s thresholds and callbacks.
    #[must_use]
    pub fn force_press(mut self, slot: ForcePressSlot) -> Self {
        self.rare_mut().force_press = Some(slot);
        self
    }

    /// Recognize a drag with `slot`'s axis, policy and callbacks, replacing
    /// any drag slot set before.
    #[must_use]
    pub fn drag(mut self, slot: DragSlot) -> Self {
        self.drag = Some(slot);
        self
    }

    /// Recognize scale and rotation with `slot`'s callbacks.
    #[must_use]
    pub fn transform(mut self, slot: TransformSlot) -> Self {
        self.rare_mut().transform = Some(slot);
        self
    }

    /// Say why nothing but the gesture can do what it does: drawing by hand, a signature. An audit of the
    /// screen then asks for no other way (`audit.screen`'s `no_alternative`), of this one alone and of nothing
    /// within it. Where another way can be, offer it instead: an action of the element
    /// ([`Semantics::on_increment`],
    /// [`Semantics::custom_action`]) or a
    /// [`GestureAlternatives`](crate::GestureAlternatives).
    #[must_use]
    pub fn essential_gestures(mut self, why: &'static str) -> Self {
        // For the reader of the call: held, it would cost every detector its place.
        let _ = why;
        self.told_gestures = PointerGestures::NONE;
        self
    }

    /// Say what else on the screen does what the gestures do: the button that opens the drawer a strip of the edge
    /// is swiped for. An audit takes the word, of this detector alone, and asks for no other way. An action of
    /// the element or of one around it needs no word: the audit finds it by itself.
    #[must_use]
    pub fn gestures_offered_by(mut self, what: &'static str) -> Self {
        // As in `essential_gestures`.
        let _ = what;
        self.told_gestures = PointerGestures::NONE;
        self
    }

    /// Answer an audit as `told` says: a recognizer stays mounted while
    /// its owner passes over what it tells.
    #[must_use]
    pub(crate) fn told_gestures(mut self, told: PointerGestures) -> Self {
        self.told_gestures = told;
        self
    }

    /// Override the hit-test behavior (default:
    /// [`DeferToChild`](HitTestBehavior::DeferToChild)). Set
    /// [`Opaque`](HitTestBehavior::Opaque) for a scroll area or any gesture
    /// target that must fire even when the child has no hittable surface.
    #[must_use]
    pub fn behavior(mut self, behavior: HitTestBehavior) -> Self {
        self.behavior = behavior;
        self
    }

    /// Set the child the gestures are detected on.
    #[must_use]
    pub fn child(mut self, child: impl IntoView) -> Self {
        self.child = Child::some(child.into_view());
        self
    }
}

// ============================================================================
// Live callbacks
// ============================================================================

/// Cold callbacks of [`LiveCallbacks`], allocated only when a detector mounts
/// a multi-tap, force-press, transform, or smart-zoom slot, and updated in
/// place across rebuilds.
#[derive(Default)]
struct ColdLiveCallbacks {
    multi_tap: Option<ValueCallback<MultiTapDetails>>,
    force_press: ForcePressCallbacks,
    transform: TransformCallbacks,
    smart_zoom: Option<ValueCallback<SmartZoomDetails>>,
}

/// The callbacks the mounted recognizers invoke, refreshed from the view on
/// every `build`. Recognizers read them at event time, so a rebuild with new
/// closures is honored without replacing the recognizer, and a cleared slot's
/// callbacks are never invoked again.
#[derive(Default)]
struct LiveCallbacks {
    press: RefCell<PressCallbacks>,
    drag: RefCell<DragCallbacks>,
    cold: RefCell<Option<Box<ColdLiveCallbacks>>>,
}

const _: () = assert!(std::mem::size_of::<LiveCallbacks>() <= 144);

impl LiveCallbacks {
    fn refresh(&self, view: &GestureDetector) {
        let outgoing_press = self.press.replace(view.press.clone());
        let outgoing_drag = self.drag.replace(
            view.drag
                .as_ref()
                .map_or_default(|slot| slot.callbacks.clone()),
        );
        let outgoing_cold = {
            let mut cold_slot = self.cold.borrow_mut();
            match view.rare.as_deref() {
                Some(rare)
                    if rare.multi_tap.is_some()
                        || rare.force_press.is_some()
                        || rare.transform.is_some()
                        || rare.smart_zoom.is_some() =>
                {
                    let next = ColdLiveCallbacks {
                        multi_tap: rare.multi_tap.as_ref().map(|slot| slot.callback.clone()),
                        force_press: rare
                            .force_press
                            .as_ref()
                            .map_or_default(|slot| slot.callbacks.clone()),
                        transform: rare
                            .transform
                            .as_ref()
                            .map_or_default(|slot| slot.callbacks.clone()),
                        smart_zoom: rare.smart_zoom.clone(),
                    };
                    if let Some(existing) = cold_slot.as_deref_mut() {
                        Some(std::mem::replace(existing, next))
                    } else {
                        *cold_slot = Some(Box::new(next));
                        None
                    }
                }
                _ => cold_slot.take().map(|boxed| *boxed),
            }
        };
        // Outgoing closures drop after every borrow is released: a capture's
        // `Drop` may reenter the detector.
        drop((outgoing_press, outgoing_drag, outgoing_cold));
    }

    fn read_cold<R>(&self, f: impl FnOnce(&ColdLiveCallbacks) -> Option<R>) -> Option<R> {
        self.cold.borrow().as_deref().and_then(f)
    }
}

/// [`deliver_for_press`] for a callback no press is named to.
fn deliver<T>(
    live: &LiveCallbacks,
    writer: &WriterSource,
    read: impl FnOnce(&LiveCallbacks) -> Option<ValueCallback<T>>,
    value: T,
) {
    deliver_for_press(live, writer, None, read, value);
}

/// Run the callback `read` takes from the live slots, inside one write that
/// answers `press`. The slot borrow ends before the callback runs.
fn deliver_for_press<T>(
    live: &LiveCallbacks,
    writer: &WriterSource,
    press: Option<PressId>,
    read: impl FnOnce(&LiveCallbacks) -> Option<ValueCallback<T>>,
    value: T,
) {
    if let Some(callback) = read(live) {
        writer.write_for_press(press, |ctx| callback(ctx, value));
    }
}

/// Run `callback` inside `ctx`; with none, what was asked for is gone.
fn run(callback: Option<EventCallback>, ctx: &mut EventContext<'_>) -> ActionOutcome {
    let Some(callback) = callback else {
        return ActionOutcome::NotPerformed;
    };
    callback(ctx);
    ActionOutcome::Performed
}

/// Run the press callback `read` takes from the live slots inside `ctx`, an
/// assistive-technology request's dispatch, while the detector is mounted.
/// The slot borrow ends before the callback runs.
fn activate(
    live: &LiveCallbacks,
    mounted: &Cell<bool>,
    ctx: &mut EventContext<'_>,
    read: impl FnOnce(&PressCallbacks) -> Option<EventCallback>,
) -> ActionOutcome {
    if !mounted.get() {
        return ActionOutcome::NotPerformed;
    }
    let callback = read(&live.press.borrow());
    run(callback, ctx)
}

/// [`deliver`] for a callback without a value.
fn deliver_event(
    live: &LiveCallbacks,
    writer: &WriterSource,
    read: impl FnOnce(&LiveCallbacks) -> Option<EventCallback>,
) {
    if let Some(callback) = read(live) {
        writer.write(|ctx| callback(ctx));
    }
}

// ============================================================================
// Factories
// ============================================================================

/// Where a press group reads its callbacks at event time: a detector's live
/// slots, or the one cell of a control that only taps.
trait PressLive {
    fn press(&self) -> PressRead<'_>;
}

/// The callbacks as a holder has them: its own slots borrowed, or the ones
/// a smaller holder stands for.
enum PressRead<'a> {
    Borrowed(Ref<'a, PressCallbacks>),
    Owned(PressCallbacks),
}

impl std::ops::Deref for PressRead<'_> {
    type Target = PressCallbacks;

    fn deref(&self) -> &PressCallbacks {
        match self {
            Self::Borrowed(press) => press,
            Self::Owned(press) => press,
        }
    }
}

impl PressLive for LiveCallbacks {
    fn press(&self) -> PressRead<'_> {
        PressRead::Borrowed(self.press.borrow())
    }
}

/// Write the pressed state of the control the live slots belong to, if it
/// keeps one. The slot borrow ends before the controller notifies.
fn mark_pressed(live: &dyn PressLive, pressed: bool) {
    let states = live.press().pressed.clone();
    if let Some(states) = states {
        states.set_contact_pressed(pressed);
    }
}

/// Run the press callback `read` takes from the live slots, inside one
/// write. The slot borrow ends before the callback runs.
fn deliver_press<T>(
    live: &dyn PressLive,
    writer: &WriterSource,
    press: Option<PressId>,
    read: impl FnOnce(&PressCallbacks) -> Option<ValueCallback<T>>,
    value: T,
) {
    let callback = read(&live.press());
    if let Some(callback) = callback {
        writer.write_for_press(press, |ctx| callback(ctx, value));
    }
}

/// [`deliver_press`] for a callback without a value.
fn deliver_press_event(
    live: &dyn PressLive,
    writer: &WriterSource,
    press: Option<PressId>,
    read: impl FnOnce(&PressCallbacks) -> Option<EventCallback>,
) {
    let callback = read(&live.press());
    if let Some(callback) = callback {
        writer.write_for_press(press, |ctx| callback(ctx));
    }
}

/// The press group: tap, long press and double tap, in that arena order, with
/// the tap waiting for the double tap to fail when both are mounted.
///
/// A group whose members share the arena handle builds them at the first
/// contact it is offered. Until then a recognizer holds nothing a contact
/// could have changed, so a control that is mounted and never pressed pays
/// for the group alone. A tap beside a double tap composes its arena branch
/// when the group is created, where a refused composition is reported.
struct PressRecognizers {
    shape: PressShape,
    live: Rc<dyn PressLive>,
    ctx: RecognizerContext,
    /// Boxed, so a group no contact reached holds one null pointer in place
    /// of the members' set and handles.
    members: OnceCell<Box<PressMembers>>,
}

struct PressMembers {
    set: RecognizerSet,
    tap: Option<Rc<TapGestureRecognizer>>,
    long_press: Option<Rc<LongPressGestureRecognizer>>,
    double_tap: Option<Rc<DoubleTapGestureRecognizer>>,
}

impl PressMembers {
    fn build(shape: PressShape, live: &Rc<dyn PressLive>, ctx: &RecognizerContext) -> Self {
        let arena = ctx.arena();
        let settings = ctx.settings();
        let (double_tap_arena, tap_arena) = if shape.is_composed() {
            match arena.compose(GestureComposition::RequireFailure) {
                Ok(branches) => branches.into_branches(),
                Err(error) => {
                    composition_diagnostic(&error);
                    (arena.clone(), arena.clone())
                }
            }
        } else {
            (arena.clone(), arena.clone())
        };
        let tap = shape.tap.then(|| {
            let (primary, secondary) = (Rc::clone(live), Rc::clone(live));
            let (primary_writer, secondary_writer) = (ctx.writer().clone(), ctx.writer().clone());
            let (cancel, cancel_writer) = (Rc::clone(live), ctx.writer().clone());
            let (down, down_writer) = (Rc::clone(live), ctx.writer().clone());
            let (up, up_writer) = (Rc::clone(live), ctx.writer().clone());
            TapGestureRecognizer::builder(tap_arena)
                .settings(settings.clone())
                .on_tap(move |details| {
                    deliver_press_event(&*primary, &primary_writer, details.press, |press| {
                        press.tap.clone()
                    });
                })
                .on_tap_down(move |details| {
                    mark_pressed(&*down, true);
                    deliver_press(
                        &*down,
                        &down_writer,
                        details.press,
                        |press| press.tap_down().cloned(),
                        details,
                    );
                })
                .on_tap_up(move |details| {
                    mark_pressed(&*up, false);
                    deliver_press(
                        &*up,
                        &up_writer,
                        details.press,
                        |press| press.tap_up().cloned(),
                        details,
                    );
                })
                .on_tap_cancel(move |details| {
                    mark_pressed(&*cancel, false);
                    deliver_press(
                        &*cancel,
                        &cancel_writer,
                        details.press,
                        |press| press.tap_cancel().cloned(),
                        details,
                    );
                })
                .on_secondary_tap(move |details| {
                    deliver_press_event(&*secondary, &secondary_writer, details.press, |press| {
                        press.secondary_tap().cloned()
                    });
                })
                .build()
        });
        let long_press = shape.long_press.then(|| {
            let live = Rc::clone(live);
            let writer = ctx.writer().clone();
            LongPressGestureRecognizer::builder(arena.clone())
                .settings(settings.clone())
                .on_long_press_start(move |details| {
                    deliver_press_event(&*live, &writer, details.press, |press| {
                        press.long_press().cloned()
                    });
                })
                .build()
        });
        let double_tap = shape.double_tap.then(|| {
            let (done, down) = (Rc::clone(live), Rc::clone(live));
            let (done_writer, down_writer) = (ctx.writer().clone(), ctx.writer().clone());
            DoubleTapGestureRecognizer::builder(double_tap_arena)
                .settings(settings.clone())
                .on_double_tap(move |details| {
                    deliver_press_event(&*done, &done_writer, details.press, |press| {
                        press.double_tap().cloned()
                    });
                })
                .on_double_tap_down(move |details| {
                    deliver_press(
                        &*down,
                        &down_writer,
                        details.press,
                        |press| press.double_tap_down().cloned(),
                        details,
                    );
                })
                .build()
        });
        // Each member joins only a Down its own slots act on: a tap wired
        // for every button but given only `on_tap` does not join a secondary
        // click.
        let mut set = RecognizerSet::default();
        if let Some(tap) = &tap {
            set.attach_when(tap, member_admission(PressMember::Tap, live));
        }
        if let Some(long_press) = &long_press {
            set.attach_when(long_press, member_admission(PressMember::LongPress, live));
        }
        if let Some(double_tap) = &double_tap {
            set.attach_when(double_tap, member_admission(PressMember::DoubleTap, live));
        }
        Self {
            set,
            tap,
            long_press,
            double_tap,
        }
    }

    fn recognizers(&self) -> impl Iterator<Item = &dyn GestureRecognizer> {
        let tap = self.tap.as_deref().map(|r| r as &dyn GestureRecognizer);
        let long_press = self
            .long_press
            .as_deref()
            .map(|r| r as &dyn GestureRecognizer);
        let double_tap = self
            .double_tap
            .as_deref()
            .map(|r| r as &dyn GestureRecognizer);
        tap.into_iter().chain(long_press).chain(double_tap)
    }
}

impl PressRecognizers {
    /// A group of `shape` over `live`. A tap beside a double tap composes
    /// its arena branch now, where a refused composition is reported; any
    /// other group builds its members at its first contact.
    fn create(shape: PressShape, live: Rc<dyn PressLive>, ctx: &RecognizerContext) -> Rc<Self> {
        let recognizers = Rc::new(Self {
            shape,
            live,
            ctx: ctx.clone(),
            members: OnceCell::new(),
        });
        if shape.is_composed() {
            recognizers.members();
        }
        recognizers
    }

    /// The members, built now if no contact was offered before.
    fn members(&self) -> &PressMembers {
        self.members
            .get_or_init(|| Box::new(PressMembers::build(self.shape, &self.live, &self.ctx)))
    }
}

impl GestureArenaMember for PressRecognizers {
    // The members join the arena themselves.
    fn accept_gesture(&self, _: GestureContest) {}
    fn reject_gesture(&self, _: GestureContest) {}
}

impl GestureRecognizer for PressRecognizers {
    /// A press when a member this shape builds has a slot that acts on the
    /// Down's button now ([`PressCallbacks::acts_on`], the admission each
    /// member joins the set with: a detector with only a secondary tap refuses
    /// a primary touch); every member contends for the press itself. Answered
    /// from the shape and the slots, without building the members a contact
    /// has not needed yet.
    fn takes_down(&self, down: PointerDispatch<'_>) -> Option<DownTake> {
        let PointerEvent::Down(press) = down.local else {
            return None;
        };
        let live = self.live.press();
        self.shape
            .members()
            .any(|member| live.acts_on(member, press.button()))
            .then_some(DownTake::Press)
    }

    /// What the slots set now act on: a tap is mounted for every button.
    fn gestures(&self) -> PointerGestures {
        self.live.press().gestures()
    }

    /// Offered only a Down [`Self::takes_down`] takes: the set the detector
    /// attaches the group to holds that gate.
    fn add_pointer(&self, down: PointerDispatch<'_>) {
        self.members().set.dispatch(down);
    }

    /// Members that were never offered a contact track none.
    fn handle_event(&self, dispatch: PointerDispatch<'_>) {
        if let Some(members) = self.members.get() {
            members.set.dispatch(dispatch);
        }
    }

    fn cancel(&self) -> CancelOutcome {
        self.members.get().map_or(CancelOutcome::Idle, |members| {
            cancel_all(members.recognizers())
        })
    }
}

struct PressFactory {
    shape: PressShape,
    live: Rc<dyn PressLive>,
}

impl GestureRecognizerFactory for PressFactory {
    type Recognizer = PressRecognizers;

    fn create(&self, ctx: &RecognizerContext) -> Rc<PressRecognizers> {
        PressRecognizers::create(self.shape, Rc::clone(&self.live), ctx)
    }

    // The shape is in the key and the callbacks are read live.
    fn update(&self, _: &PressRecognizers) {}
}

/// The tap of a control that mounts its own recognizers instead of building
/// a [`GestureDetector`]: the press group a detector with the same press
/// slots (the tap family, [`on_secondary_tap`](GestureDetector::on_secondary_tap),
/// [`on_long_press`](GestureDetector::on_long_press) and
/// [`on_double_tap`](GestureDetector::on_double_tap)) mounts, so the control
/// competes in the gesture arena exactly as that detector does.
pub(super) struct TapSlot {
    live: Rc<TapLive>,
}

/// Where a control's tap slot reads the callbacks of its presses. A
/// control that only taps hands the value it already shares (a button's
/// press action), so the slot costs it nothing a bare callback would not.
pub(super) trait PressSource {
    /// The press callbacks as they are now: cheap clones, read at
    /// event time. Its implementations run no user code here.
    fn callbacks(&self) -> PressCallbacks;

    /// The recognizers [`callbacks`](Self::callbacks) would mount, read
    /// without cloning them.
    fn shape(&self) -> PressShape;

    /// The tap that assistive technology or an agent asks for, whose callback runs with the source borrowed by
    /// nobody. A source with only callbacks takes no arguments and answers that it did what was asked.
    ///
    /// # Errors
    ///
    /// [`WrongArguments`] where the tap does not take a value: nothing was done.
    fn click(
        &self,
        ctx: &mut EventContext<'_>,
        given: &ArgumentValues,
    ) -> Result<ActionOutcome, WrongArguments> {
        click_callback(self.callbacks().tap, ctx, given)
    }

    /// What an agent reads that [`click`](Self::click) takes.
    fn click_arguments(&self) -> ArgumentForms {
        ArgumentForms::default()
    }
}

/// The click of a control that has a callback alone: it takes no arguments, and did what it was asked for.
///
/// # Errors
///
/// [`WrongArguments`] where the call gives any: nothing was done.
pub(super) fn click_callback(
    tap: Option<EventCallback>,
    ctx: &mut EventContext<'_>,
    given: &ArgumentValues,
) -> Result<ActionOutcome, WrongArguments> {
    given.none_is_known::<()>()?;
    Ok(run(tap, ctx))
}

/// What a control's tap reads at event time. The one cell is the control's
/// callbacks, the source its press group reads and the factory of that
/// group, so a mounted control keeps one allocation for the three.
struct TapLive(RefCell<TapCallbacks>);

#[derive(Default)]
struct TapCallbacks {
    tap: Option<Rc<dyn PressSource>>,
    /// As [`PressCallbacks::pressed`].
    pressed: Option<WidgetStatesController>,
}

impl PressLive for TapLive {
    fn press(&self) -> PressRead<'_> {
        let live = self.0.borrow();
        // Outside this module a source sets the tap family, the secondary tap,
        // the long press and the double tap: the slots of the group it mounts.
        let mut press = live.tap.as_deref().map_or_default(PressSource::callbacks);
        press.pressed.clone_from(&live.pressed);
        PressRead::Owned(press)
    }
}

impl TapLive {
    /// The group the source's slots make: the lone tap unless it also long
    /// presses or double taps. Reading it clones the source's callbacks and
    /// runs none.
    fn shape(&self) -> PressShape {
        self.0
            .borrow()
            .tap
            .as_deref()
            .map_or(PressShape::TAP, PressSource::shape)
    }
}

impl ErasedFactory for TapLive {
    // The type identifies the lone tap; a slot of another shape is keyed by
    // it (`TapSlot::factory`), so a change of shape replaces the group.
    fn factory_type(&self) -> TypeId {
        TypeId::of::<Self>()
    }

    fn create_live(self: Rc<Self>, ctx: &RecognizerContext) -> Rc<dyn LiveRecognizer> {
        PressRecognizers::create(self.shape(), self, ctx)
    }

    // The callbacks are read live.
    fn update_live(&self, _: &dyn LiveRecognizer) {}
}

impl TapSlot {
    /// A slot that calls the presses `tap` gives, and writes the pressed
    /// state of its contact to `pressed` while there is a tap to press.
    pub(super) fn new(
        tap: Option<Rc<dyn PressSource>>,
        pressed: Option<&WidgetStatesController>,
    ) -> Self {
        Self {
            live: Rc::new(TapLive(RefCell::new(Self::callbacks(tap, pressed)))),
        }
    }

    fn callbacks(
        tap: Option<Rc<dyn PressSource>>,
        pressed: Option<&WidgetStatesController>,
    ) -> TapCallbacks {
        TapCallbacks {
            pressed: pressed.filter(|_| tap.is_some()).cloned(),
            tap,
        }
    }

    /// Replace the callback. A live recognizer reads it at event time, so a
    /// contact in progress ends in the new one.
    pub(super) fn set(
        &self,
        tap: Option<Rc<dyn PressSource>>,
        pressed: Option<&WidgetStatesController>,
    ) {
        // The outgoing closure drops after the borrow is released: a
        // capture's `Drop` may reenter the control.
        let outgoing = self.live.0.replace(Self::callbacks(tap, pressed));
        drop(outgoing);
    }

    /// Whether the slot calls anything.
    pub(super) fn is_set(&self) -> bool {
        self.live.0.borrow().tap.is_some()
    }

    /// The activation assistive technology invokes: the callback the slot
    /// holds when the request arrives, run inside that request's dispatch.
    /// The slot borrow ends before the callback runs.
    #[track_caller]
    pub(super) fn click(
        &self,
    ) -> impl Fn(&mut EventContext<'_>, &ArgumentValues) -> Result<ActionOutcome, WrongArguments>
    + 'static
    + use<> {
        let live = Rc::clone(&self.live);
        move |ctx, given| {
            let source = live.0.borrow().tap.clone();
            source.map_or(Ok(ActionOutcome::NotPerformed), |source| {
                source.click(ctx, given)
            })
        }
    }

    /// What an agent reads that [`click`](Self::click) takes.
    pub(super) fn click_arguments(&self) -> ArgumentForms {
        let live = self.live.0.borrow();
        live.tap
            .as_deref()
            .map_or_default(PressSource::click_arguments)
    }

    /// Whether the slot's source has a tap handler: assistive technology
    /// then offers [`click`](Self::click), which runs it. A source with only
    /// the down, up or cancel of the tap family offers none, since a click
    /// would run nothing.
    pub(super) fn taps(&self) -> bool {
        self.live.press().tap.is_some()
    }

    /// Whether the slot's source long presses: assistive technology then
    /// offers [`show_context_menu`](Self::show_context_menu), as a detector
    /// with `on_long_press` does.
    pub(super) fn long_presses(&self) -> bool {
        self.live.shape().long_press
    }

    /// The long press assistive technology invokes as *show context menu*,
    /// read and run as [`click`](Self::click) is.
    #[track_caller]
    pub(super) fn show_context_menu(
        &self,
    ) -> impl Fn(&mut EventContext<'_>) -> ActionOutcome + 'static + use<> {
        let live = Rc::clone(&self.live);
        move |ctx| {
            let callback = live
                .0
                .borrow()
                .tap
                .as_deref()
                .and_then(|source| source.callbacks().long_press().cloned());
            run(callback, ctx)
        }
    }

    /// The recognizer to mount: the press group while there is a callback,
    /// none otherwise. The lone tap is named by the slot's type alone and
    /// allocates nothing; another shape is keyed by it, so a control that
    /// gains or loses its long press or double tap replaces the group.
    pub(super) fn factory(&self) -> Option<FactoryEntry> {
        self.is_set().then(|| {
            let factory = Rc::clone(&self.live) as Rc<dyn ErasedFactory>;
            match self.live.shape() {
                PressShape::TAP => FactoryEntry::shared(factory),
                shape => FactoryEntry::shared_keyed(ValueKey::new(shape), factory),
            }
        })
    }
}

struct MultiTapFactory {
    pointers: MultiTapCount,
    live: Rc<LiveCallbacks>,
}

impl GestureRecognizerFactory for MultiTapFactory {
    type Recognizer = MultiTapGestureRecognizer;

    fn create(&self, ctx: &RecognizerContext) -> Rc<MultiTapGestureRecognizer> {
        let live = Rc::clone(&self.live);
        let writer = ctx.writer().clone();
        MultiTapGestureRecognizer::builder(ctx.arena().clone(), self.pointers)
            .settings(ctx.settings().clone())
            .on_multi_tap(move |details| {
                deliver_for_press(
                    &live,
                    &writer,
                    details.press,
                    |live| live.read_cold(|cold| cold.multi_tap.clone()),
                    details,
                );
            })
            .build()
    }

    // The count is in the key and the callback is read live.
    fn update(&self, _: &MultiTapGestureRecognizer) {}
}

struct ForcePressFactory {
    live: Rc<LiveCallbacks>,
    start_pressure: f64,
    peak_pressure: f64,
}

impl GestureRecognizerFactory for ForcePressFactory {
    type Recognizer = ForcePressGestureRecognizer;

    fn create(&self, ctx: &RecognizerContext) -> Rc<ForcePressGestureRecognizer> {
        let (start, update, peak, end) = (
            Rc::clone(&self.live),
            Rc::clone(&self.live),
            Rc::clone(&self.live),
            Rc::clone(&self.live),
        );
        let (start_writer, update_writer, peak_writer, end_writer) = (
            ctx.writer().clone(),
            ctx.writer().clone(),
            ctx.writer().clone(),
            ctx.writer().clone(),
        );
        ForcePressGestureRecognizer::builder(ctx.arena().clone())
            .settings(ctx.settings().clone())
            .start_pressure(self.start_pressure)
            .peak_pressure(self.peak_pressure)
            .on_start(move |details| {
                deliver(
                    &start,
                    &start_writer,
                    |live| live.read_cold(|cold| cold.force_press.start.clone()),
                    details,
                );
            })
            .on_update(move |details| {
                deliver(
                    &update,
                    &update_writer,
                    |live| live.read_cold(|cold| cold.force_press.update.clone()),
                    details,
                );
            })
            .on_peak(move |details| {
                deliver(
                    &peak,
                    &peak_writer,
                    |live| live.read_cold(|cold| cold.force_press.peak.clone()),
                    details,
                );
            })
            .on_end(move |details| {
                deliver(
                    &end,
                    &end_writer,
                    |live| live.read_cold(|cold| cold.force_press.end.clone()),
                    details,
                );
            })
            .build()
    }

    // The thresholds are in the key and the callbacks are read live.
    fn update(&self, _: &ForcePressGestureRecognizer) {}
}

struct DragFactory {
    axis: DragAxis,
    devices: PointerKindSet,
    strategy: DragPointerStrategy,
    axis_lock: AxisLock,
    live: Rc<LiveCallbacks>,
}

impl GestureRecognizerFactory for DragFactory {
    type Recognizer = DragGestureRecognizer;

    fn create(&self, ctx: &RecognizerContext) -> Rc<DragGestureRecognizer> {
        let (down, start, update, end, cancel) = (
            Rc::clone(&self.live),
            Rc::clone(&self.live),
            Rc::clone(&self.live),
            Rc::clone(&self.live),
            Rc::clone(&self.live),
        );
        let (down_writer, start_writer, update_writer, end_writer, cancel_writer) = (
            ctx.writer().clone(),
            ctx.writer().clone(),
            ctx.writer().clone(),
            ctx.writer().clone(),
            ctx.writer().clone(),
        );
        DragGestureRecognizer::builder(ctx.arena().clone(), self.axis)
            .allowed_devices(self.devices)
            .pointer_strategy(self.strategy)
            .axis_lock(self.axis_lock)
            .settings(ctx.settings().clone())
            .on_down(move |details| {
                deliver_for_press(
                    &down,
                    &down_writer,
                    details.press,
                    |live| live.drag.borrow().down.clone(),
                    details,
                );
            })
            .on_start(move |details| {
                deliver_for_press(
                    &start,
                    &start_writer,
                    details.press,
                    |live| live.drag.borrow().start.clone(),
                    details,
                );
            })
            .on_update(move |details| {
                deliver(
                    &update,
                    &update_writer,
                    |live| live.drag.borrow().update.clone(),
                    details,
                );
            })
            .on_end(move |details| {
                deliver_for_press(
                    &end,
                    &end_writer,
                    details.press,
                    |live| live.drag.borrow().end.clone(),
                    details,
                );
            })
            .on_cancel(move || {
                deliver_event(&cancel, &cancel_writer, |live| {
                    live.drag.borrow().cancel.clone()
                });
            })
            .build()
    }

    // The axis, devices, strategy and lock are in the key and the callbacks
    // are read live.
    fn update(&self, _: &DragGestureRecognizer) {}
}

/// The transform recognizer the detector's native pinch route claims for.
type ScaleLink = RefCell<Weak<ScaleGestureRecognizer>>;

struct TransformFactory {
    start_mode: ScaleStartMode,
    axis_lock: AxisLock,
    transform_lock: TransformLock,
    live: Rc<LiveCallbacks>,
    link: Rc<ScaleLink>,
    route: Rc<RefCell<NativeScaleRoute>>,
}

impl GestureRecognizerFactory for TransformFactory {
    type Recognizer = ScaleGestureRecognizer;

    fn create(&self, ctx: &RecognizerContext) -> Rc<ScaleGestureRecognizer> {
        let (start, update, end, cancel) = (
            Rc::clone(&self.live),
            Rc::clone(&self.live),
            Rc::clone(&self.live),
            Rc::clone(&self.live),
        );
        let (start_writer, update_writer, end_writer, cancel_writer) = (
            ctx.writer().clone(),
            ctx.writer().clone(),
            ctx.writer().clone(),
            ctx.writer().clone(),
        );
        let recognizer = ScaleGestureRecognizer::builder(ctx.arena().clone())
            .settings(ctx.settings().clone())
            .start_mode(self.start_mode)
            .axis_lock(self.axis_lock)
            .transform_lock(self.transform_lock)
            .on_start(move |details| {
                deliver(
                    &start,
                    &start_writer,
                    |live| live.read_cold(|cold| cold.transform.start.clone()),
                    details,
                );
            })
            .on_update(move |details| {
                deliver(
                    &update,
                    &update_writer,
                    |live| live.read_cold(|cold| cold.transform.update.clone()),
                    details,
                );
            })
            .on_end(move |details| {
                deliver(
                    &end,
                    &end_writer,
                    |live| live.read_cold(|cold| cold.transform.end.clone()),
                    details,
                );
            })
            .on_cancel(move || {
                deliver_event(&cancel, &cancel_writer, |live| {
                    live.read_cold(|cold| cold.transform.cancel.clone())
                });
            })
            .build();
        // The replacement owns the native route from here: a session the
        // outgoing recognizer staged cannot reach it.
        *self.link.borrow_mut() = Rc::downgrade(&recognizer);
        *self.route.borrow_mut() = NativeScaleRoute::default();
        recognizer
    }

    // The start mode and locks are in the key and the callbacks are read
    // live.
    fn update(&self, _: &ScaleGestureRecognizer) {}
}

/// The build diagnostic for a refused composition (ADR-0208 §3): the press
/// recognizers then compete in the enclosing branch uncomposed.
fn composition_diagnostic(error: &flui_interaction::gesture::CompositionError) {
    tracing::warn!(
        target: "flui.input.gesture_detector",
        %error,
        "GestureDetector: composition refused; its recognizers compete uncomposed"
    );
}

// ============================================================================
// Native pinch routing
// ============================================================================

#[derive(Default)]
struct NativeScaleRoute {
    pending: Option<PendingNativeScale>,
    active: Option<(PointerSource, Rc<()>)>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum NativeBeginAdmission {
    Staging,
    Admitted,
    Rejected,
}

#[derive(Clone)]
struct PendingNativeScale {
    source: PointerSource,
    time: EventTime,
    /// The local focal point at Start: translation is measured from it.
    focal: Point<f64>,
    admission: NativeBeginAdmission,
    generation: Rc<()>,
}

fn same_native_source(left: &PointerSource, right: &PointerSource) -> bool {
    left.id == right.id && left.device == right.device
}

/// What the native pinch route reads besides the recognizer.
struct NativeScaleGate<'a> {
    mounted: &'a Cell<bool>,
    live: &'a LiveCallbacks,
}

impl NativeScaleGate<'_> {
    fn active(&self) -> bool {
        self.mounted.get()
            && self
                .live
                .cold
                .borrow()
                .as_deref()
                .is_some_and(|cold| cold.transform.is_active())
    }
}

fn claim_native_scale(
    recognizer: &ScaleGestureRecognizer,
    gate: &NativeScaleGate<'_>,
    route: &Rc<RefCell<NativeScaleRoute>>,
    dispatch: PanZoomDispatch<'_>,
) -> EventPropagation {
    let event = dispatch.local;
    match event.phase {
        PanZoomPhase::Start => {
            let generation = Rc::new(());
            let retired = {
                let mut route = route.borrow_mut();
                if route
                    .active
                    .as_ref()
                    .is_some_and(|(active, _)| !same_native_source(active, event.pointer()))
                {
                    return EventPropagation::Continue;
                }
                let retired = route.active.take().is_some();
                route.pending = Some(PendingNativeScale {
                    source: *event.pointer(),
                    time: event.time,
                    focal: event.position.get(),
                    admission: NativeBeginAdmission::Staging,
                    generation: generation.clone(),
                });
                retired
            };
            let pending_route = Rc::downgrade(route);
            let _ = dispatch.on_retirement(move || {
                if let Some(route) = pending_route.upgrade() {
                    let mut route = route.borrow_mut();
                    if route
                        .pending
                        .as_ref()
                        .is_some_and(|pending| Rc::ptr_eq(&pending.generation, &generation))
                    {
                        route.pending = None;
                    }
                    if route
                        .active
                        .as_ref()
                        .is_some_and(|(_, active)| Rc::ptr_eq(active, &generation))
                    {
                        route.active = None;
                    }
                }
            });
            // Start captures the dormant actor's profile immediately. Claiming
            // and recognized callbacks still wait for an admitted real Update.
            let disposition = recognizer.handle_pan_zoom(dispatch);
            {
                let mut route = route.borrow_mut();
                if let Some(pending) = route.pending.as_mut()
                    && pending.admission == NativeBeginAdmission::Staging
                    && same_native_source(&pending.source, event.pointer())
                    && pending.time == event.time
                {
                    pending.admission = if disposition == PanZoomDisposition::Admitted {
                        NativeBeginAdmission::Admitted
                    } else {
                        NativeBeginAdmission::Rejected
                    };
                }
            }
            if retired {
                EventPropagation::Stop
            } else {
                EventPropagation::Continue
            }
        }
        PanZoomPhase::Update(transform) => {
            let active = route.borrow().active.as_ref().map(|(source, _)| *source);
            if let Some(active) = active {
                if !same_native_source(&active, event.pointer()) {
                    return EventPropagation::Continue;
                }
            } else {
                if route.borrow().pending.as_ref().is_some_and(|pending| {
                    same_native_source(&pending.source, event.pointer())
                        && pending.admission == NativeBeginAdmission::Rejected
                }) {
                    return EventPropagation::Continue;
                }
                // Translation during a pinch is the focal point moving since
                // Start (ADR-0217 §4); the points are finite by construction.
                let translation = route
                    .borrow()
                    .pending
                    .as_ref()
                    .filter(|pending| same_native_source(&pending.source, event.pointer()))
                    .map_or(Offset::ZERO, |pending| {
                        let now = event.position.get();
                        Offset::new(now.x - pending.focal.x, now.y - pending.focal.y)
                    });
                if !gate.active()
                    || !translation.is_finite()
                    || (transform == PanZoomTransform::IDENTITY && translation == Offset::ZERO)
                {
                    return EventPropagation::Continue;
                }
                if !matches!(dispatch.global.phase, PanZoomPhase::Update(_)) {
                    return EventPropagation::Continue;
                }
                let admission = gate
                    .live
                    .read_cold(|cold| cold.transform.native_admission.clone());
                if admission.is_some_and(|admit| !admit(event, translation)) {
                    return EventPropagation::Continue;
                }
                {
                    let mut route = route.borrow_mut();
                    if route.pending.as_ref().is_some_and(|pending| {
                        same_native_source(&pending.source, event.pointer())
                            && pending.time <= event.time
                    }) {
                        let pending = route
                            .pending
                            .take()
                            .expect("BUG: matching pending native admission");
                        route.active = Some((*event.pointer(), pending.generation));
                    }
                }
            }
            let handled = recognizer.handle_pan_zoom(dispatch);
            if handled == PanZoomDisposition::Handled || active.is_some() {
                EventPropagation::Stop
            } else {
                let mut route = route.borrow_mut();
                if route
                    .active
                    .as_ref()
                    .is_some_and(|(active, _)| same_native_source(active, event.pointer()))
                {
                    route.active = None;
                }
                EventPropagation::Continue
            }
        }
        PanZoomPhase::End | PanZoomPhase::Cancelled => {
            let (active, staged) = {
                let mut route = route.borrow_mut();
                let staged = if let Some(pending) = route.pending.as_ref()
                    && same_native_source(&pending.source, event.pointer())
                {
                    let admitted = pending.admission != NativeBeginAdmission::Rejected;
                    route.pending = None;
                    admitted
                } else {
                    false
                };
                let active = route
                    .active
                    .as_ref()
                    .is_some_and(|(active, _)| same_native_source(active, event.pointer()));
                if active {
                    route.active = None;
                }
                (active, staged)
            };
            if active || staged {
                let _ = recognizer.handle_pan_zoom(dispatch);
            }
            if active {
                EventPropagation::Stop
            } else {
                EventPropagation::Continue
            }
        }
        _ => EventPropagation::Continue,
    }
}

// ============================================================================
// State
// ============================================================================

/// The detector's mounted state: the live callbacks its recognizers read,
/// and the native pinch route. The recognizers themselves live in the
/// [`RawGestureDetector`] it builds.
pub struct GestureDetectorState {
    live: Rc<LiveCallbacks>,
    /// Shared admission authority for native pinch and assistive activation.
    mounted: Rc<Cell<bool>>,
    /// Bumped when the consumer's recognizer owner changes; every factory key
    /// carries it, so the change replaces every recognizer. The detector
    /// compares a key only with the one before it, so wrapping cannot alias a
    /// live owner.
    owner_generation: u64,
    scale_link: Rc<ScaleLink>,
    native_scale_route: Rc<RefCell<NativeScaleRoute>>,
    /// What names the recognizers to the raw detector: each factory reads only its key and the
    /// fields above.
    factories: KeptFactories,
}

impl std::fmt::Debug for GestureDetectorState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GestureDetectorState")
            .field("mounted", &self.mounted.get())
            .finish_non_exhaustive()
    }
}

impl StatefulView for GestureDetector {
    type State = GestureDetectorState;

    fn create_state(&self, _ctx: &dyn LifecycleContext) -> Self::State {
        let live = Rc::new(LiveCallbacks::default());
        live.refresh(self);
        GestureDetectorState {
            live,
            mounted: Rc::new(Cell::new(true)),
            owner_generation: 0,
            scale_link: Rc::new(RefCell::new(Weak::new())),
            native_scale_route: Rc::new(RefCell::new(NativeScaleRoute::default())),
            factories: KeptFactories::default(),
        }
    }
}

impl GestureDetectorState {
    /// The semantics node advertising this detector's activations to
    /// assistive technology, or `None` when it has nothing to advertise.
    ///
    /// Each handler runs the current callback inside the platform request's
    /// own [`EventContext`], as a pointer or a key would.
    /// The tap and long-press actions assistive technology can invoke. A
    /// detector with neither still gets the (empty, contributing nothing)
    /// annotation, so that setting or clearing `on_tap` keeps the subtree's
    /// shape and the child's state.
    fn semantics_actions(&self, view: &GestureDetector) -> Semantics {
        let mut semantics = Semantics::new();
        if view.press.tap.is_some() {
            let (live, mounted) = (Rc::clone(&self.live), Rc::clone(&self.mounted));
            semantics = semantics
                .on_click(move |ctx| activate(&live, &mounted, ctx, |press| press.tap.clone()));
        }
        if view.press.long_press().is_some() {
            let (live, mounted) = (Rc::clone(&self.live), Rc::clone(&self.mounted));
            semantics = semantics.on_show_context_menu(move |ctx| {
                activate(&live, &mounted, ctx, |press| press.long_press().cloned())
            });
        }
        semantics
    }

    /// The raw detector mounting one recognizer per configured slot, each
    /// keyed by the configuration its recognizer is built with.
    fn raw_detector(&self, view: &GestureDetector) -> RawGestureDetector {
        let owner = self.owner_generation;
        let rare = view.rare.as_deref();
        let mut raw = RawGestureDetector::new()
            .behavior(view.behavior)
            .told_gestures(view.told_gestures)
            .contact_input();
        if let Some(admission) = rare.and_then(|r| r.admission.as_ref()) {
            raw = raw.admission(admission.clone());
        }
        let shape = view.press.shape();
        if !shape.is_empty() {
            raw = raw.entry(
                self.factories
                    .entry(ValueKey::new((owner, shape)), || PressFactory {
                        shape,
                        live: self.live.clone(),
                    }),
            );
        }
        if let Some(slot) = rare.and_then(|r| r.multi_tap.as_ref()) {
            raw = raw.entry(
                self.factories
                    .entry(ValueKey::new((owner, slot.pointers)), || MultiTapFactory {
                        pointers: slot.pointers,
                        live: Rc::clone(&self.live),
                    }),
            );
        }
        if let Some(slot) = rare.and_then(|r| r.force_press.as_ref()) {
            raw = raw.entry(self.factories.entry(
                ValueKey::new((
                    owner,
                    slot.start_pressure.to_bits(),
                    slot.peak_pressure.to_bits(),
                )),
                || ForcePressFactory {
                    live: Rc::clone(&self.live),
                    start_pressure: slot.start_pressure,
                    peak_pressure: slot.peak_pressure,
                },
            ));
        }
        if let Some(slot) = &view.drag {
            raw = raw.entry(self.factories.entry(
                ValueKey::new((
                    owner,
                    slot.axis,
                    slot.devices,
                    slot.strategy,
                    slot.axis_lock,
                )),
                || DragFactory {
                    axis: slot.axis,
                    devices: slot.devices,
                    strategy: slot.strategy,
                    axis_lock: slot.axis_lock,
                    live: Rc::clone(&self.live),
                },
            ));
        }
        if let Some(slot) = rare.and_then(|r| r.transform.as_ref()) {
            raw = raw
                .entry(self.factories.entry(
                    ValueKey::new((owner, slot.start_mode, slot.axis_lock, slot.transform_lock)),
                    || TransformFactory {
                        start_mode: slot.start_mode,
                        axis_lock: slot.axis_lock,
                        transform_lock: slot.transform_lock,
                        live: Rc::clone(&self.live),
                        link: Rc::clone(&self.scale_link),
                        route: Rc::clone(&self.native_scale_route),
                    },
                ))
                .pan_zoom_claim({
                    let live = Rc::clone(&self.live);
                    let mounted = Rc::clone(&self.mounted);
                    let link = Rc::clone(&self.scale_link);
                    let route = Rc::clone(&self.native_scale_route);
                    move |dispatch| {
                        if !mounted.get() {
                            return EventPropagation::Continue;
                        }
                        let recognizer = link.borrow().upgrade();
                        let Some(recognizer) = recognizer else {
                            return EventPropagation::Continue;
                        };
                        let gate = NativeScaleGate {
                            mounted: &mounted,
                            live: &live,
                        };
                        claim_native_scale(&recognizer, &gate, &route, dispatch)
                    }
                });
        }
        if rare.is_some_and(|r| r.smart_zoom.is_some()) {
            let live = Rc::clone(&self.live);
            let mounted = Rc::clone(&self.mounted);
            raw = raw.smart_zoom_claim(move |dispatch, writer| {
                if !mounted.get() {
                    return EventPropagation::Continue;
                }
                // The slot borrow ends before the callback runs.
                let callback = live.read_cold(|cold| cold.smart_zoom.clone());
                let Some(callback) = callback else {
                    return EventPropagation::Continue;
                };
                let details = SmartZoomDetails::from_platform(dispatch);
                writer.write(|ctx| callback(ctx, details));
                EventPropagation::Stop
            });
        }
        raw
    }
}

impl ViewState<GestureDetector> for GestureDetectorState {
    fn did_update_view(&mut self, old_view: &GestureDetector, new_view: &GestureDetector) {
        let old_owner = old_view
            .rare
            .as_deref()
            .and_then(|r| r.recognizer_owner.as_ref());
        let new_owner = new_view
            .rare
            .as_deref()
            .and_then(|r| r.recognizer_owner.as_ref());
        let owner_changed = match (old_owner, new_owner) {
            (None, None) => false,
            (Some(old), Some(new)) => !Rc::ptr_eq(old, new),
            _ => true,
        };
        if owner_changed {
            self.owner_generation = self.owner_generation.wrapping_add(1);
        }
    }

    fn build(&self, view: &GestureDetector, _ctx: &dyn BuildContext) -> impl IntoView {
        self.live.refresh(view);
        let raw = self.raw_detector(view);
        let raw = match view.child.clone().into_inner() {
            Some(child) => raw.child(child),
            None => raw,
        };
        self.semantics_actions(view).child(raw)
    }

    fn dispose(&mut self) {
        // Revoke native pinch and semantics admission before the raw
        // detector's retirement can run cancellation callbacks.
        self.mounted.set(false);
    }
}
