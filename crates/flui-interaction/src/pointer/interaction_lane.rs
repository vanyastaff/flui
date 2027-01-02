//! Owner-local interaction callback storage for ADR-0027.
//!
//! Executable interaction handlers and the opaque target identities that name
//! them stay on the owner thread behind `Rc` and `Weak` pointers. Production
//! pointer dispatch resolves hit-test `PointerTarget`s directly through their
//! owning lane, invokes the retained owner-local cells synchronously, and
//! releases cached routes at the end of the pointer sequence.

use crate::containment::keep_first;
use flui_foundation::ShortSort as _;
use flui_foundation::{AtomicIdMint, IdExhausted, IdMint};
use rustc_hash::{FxHashMap, FxHashSet};
use std::any::Any;
use std::cell::{Cell, RefCell};
use std::fmt;
use std::hash::{Hash, Hasher};
use std::num::NonZeroU64;
use std::rc::{Rc, Weak};

use flui_foundation::geometry::Matrix4;
use flui_foundation::geometry::{Offset, Rect, Size};
use flui_painting::paint::{Path, Shader};

use super::hit_test::{
    EventPropagation, HitTestEntry, HitTestResult, LocalEvent, transform_pointer_event,
};
use super::pointer_capture::{CaptureRequest, ContactCapture, PointerCapture, PointerCaptureError};
use crate::containment::{FirstPanic, catch, caught};
use crate::events::{
    PanZoomEvent, PointerEvent, PointerEventExt, PointerSource, ScrollEvent, SmartZoomEvent,
};

static NEXT_LANE_ID: AtomicIdMint<NonZeroU64> = AtomicIdMint::new();

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
struct LaneId(NonZeroU64);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
struct TargetId(NonZeroU64);

#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
struct RouteId(NonZeroU64);

/// Why an owner-local interaction operation could not complete.
#[doc(hidden)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum InteractionDispatchError {
    /// A private monotonic identity source has no unused values remaining.
    #[error("interaction identity space is exhausted")]
    IdentifierExhausted,
    /// The addressed interaction lane is not currently entered.
    #[error("no interaction ui_runtime is active")]
    InactiveRuntime,
    /// The supplied ticket belongs to another interaction lane.
    #[error("interaction capability or ticket belongs to another interaction lane")]
    WrongRuntime,
    /// The lane that minted the capability has been dropped.
    #[error("interaction owner is gone")]
    OwnerGone,
    /// A target is no longer available for a new route resolution or mutation.
    #[error("interaction target is gone")]
    TargetGone,
    /// A cached route has already been released.
    #[error("resolved interaction route is stale")]
    StaleRoute,
    /// The render tree is checked out by a frame phase and cannot be read.
    #[error("the render tree is busy and cannot answer a hit test right now")]
    TreeBusy,
}

macro_rules! impl_lane_ticket {
    ($name:ident, $field:ident) => {
        impl PartialEq for $name {
            fn eq(&self, other: &Self) -> bool {
                self.lane_id == other.lane_id && self.$field == other.$field
            }
        }

        impl Eq for $name {}

        impl Hash for $name {
            fn hash<H: Hasher>(&self, state: &mut H) {
                self.lane_id.hash(state);
                self.$field.hash(state);
            }
        }

        impl fmt::Debug for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.debug_struct(stringify!($name)).finish_non_exhaustive()
            }
        }

        impl $name {
            pub(crate) fn lane_handle(
                &self,
            ) -> Result<InteractionDispatchHandle, InteractionDispatchError> {
                LocalLaneInner::unscoped_handle(self.lane_id, &self.lane)
            }
        }
    };
}

impl PointerTarget {
    /// Remove an internal proxy pointer target from its lane even when called
    /// outside `lane.enter(...)` (for example during binding close or focus loss).
    pub(crate) fn retire_proxy(&self) {
        let Some(lane) = self.lane.upgrade() else {
            return;
        };
        let removed = {
            lane.untrack_owner(self.target_id);
            lane.scroll_contact_feeds
                .borrow_mut()
                .remove(&self.target_id);
            lane.targets.borrow_mut().remove(&self.target_id)
        };
        if let Some(cell) = &removed {
            cell.retired.set(true);
        }
        drop(removed);
    }
}

impl ScrollTarget {
    /// Handle carrying the presentation owner latch of this scroll target so
    /// temporary arbitration proxies retire when that presentation closes.
    pub(crate) fn owner_lane_handle(
        &self,
    ) -> Result<InteractionDispatchHandle, InteractionDispatchError> {
        let lane = self
            .lane
            .upgrade()
            .ok_or(InteractionDispatchError::OwnerGone)?;
        if lane.owner.is_closed() {
            return Err(InteractionDispatchError::OwnerGone);
        }
        if lane.entered_depth.get() == 0 {
            return Err(InteractionDispatchError::InactiveRuntime);
        }
        if !lane.scroll_targets.borrow().contains_key(&self.target_id) {
            return Err(InteractionDispatchError::TargetGone);
        }
        Ok(InteractionDispatchHandle {
            lane_id: self.lane_id,
            lane: Weak::clone(&self.lane),
            owner: lane.owner_latch(self.target_id),
        })
    }
}

/// Opaque owner-local identity for an ordinary pointer event target.
///
/// Framework authors store this value in render objects and hit-test entries
/// instead of storing an executable callback there. It is minted when a
/// pointer handler is registered with the active interaction lane and is valid
/// only with the lane that created it.
///
/// `PointerTarget` is `!Send + !Sync` and holds a weak reference to its lane,
/// so it does not keep a handler or its lane alive: resolving a route acquires
/// that owner-local lifetime. Its identity is intentionally opaque, with no raw
/// constructor, raw accessor, default, or serialization contract.
#[derive(Clone)]
pub struct PointerTarget {
    lane_id: LaneId,
    lane: Weak<LocalLaneInner>,
    target_id: TargetId,
}

impl_lane_ticket!(PointerTarget, target_id);

/// Opaque owner-local identity for a framework mouse-region target.
///
/// Framework authors use this type in mouse-region render data and hit-test
/// annotations rather than carrying owner-local callbacks through the render
/// tree. Its separate type prevents pointer and mouse target identities from
/// being mixed accidentally.
///
/// Like [`PointerTarget`], it is an owner-local `!Send + !Sync` identity bound
/// to its originating interaction lane. Registration and resolution remain
/// framework-composition responsibilities; the identity exposes no raw value,
/// constructor, default, or serialization contract.
#[derive(Clone)]
pub struct MouseRegionTarget {
    lane_id: LaneId,
    lane: Weak<LocalLaneInner>,
    target_id: TargetId,
}

impl_lane_ticket!(MouseRegionTarget, target_id);

impl MouseRegionTarget {
    pub(super) fn resolve(
        &self,
    ) -> Result<(Rc<MouseRegionCell>, OwnerLatch), InteractionDispatchError> {
        let lane = self
            .lane
            .upgrade()
            .ok_or(InteractionDispatchError::OwnerGone)?;
        if lane.owner.is_closed() {
            return Err(InteractionDispatchError::OwnerGone);
        }
        if lane.entered_depth.get() == 0 {
            return Err(InteractionDispatchError::InactiveRuntime);
        }
        let cell = lane
            .mouse_targets
            .borrow()
            .get(&self.target_id)
            .cloned()
            .ok_or(InteractionDispatchError::TargetGone)?;
        Ok((cell, lane.owner_latch(self.target_id)))
    }
}

/// Opaque owner-local identity for a scroll/pointer-signal target.
///
/// Hit-test entries store this value instead of storing executable scroll
/// callbacks in the data plane. The callback itself remains in the active
/// owner lane and is invoked synchronously during scroll dispatch.
#[derive(Clone)]
pub struct ScrollTarget {
    lane_id: LaneId,
    lane: Weak<LocalLaneInner>,
    target_id: TargetId,
}

impl_lane_ticket!(ScrollTarget, target_id);

/// Opaque owner-local identity for a trackpad pan-zoom target.
///
/// The counterpart of [`ScrollTarget`] for the pan-zoom lane: hit-test
/// entries carry this identity, and the claiming handler itself stays in the
/// active owner lane, invoked synchronously during pan-zoom dispatch. A
/// separate type keeps a wheel claim and a pinch claim from addressing each
/// other's handler.
#[derive(Clone)]
pub struct PanZoomTarget {
    lane_id: LaneId,
    lane: Weak<LocalLaneInner>,
    target_id: TargetId,
}

impl_lane_ticket!(PanZoomTarget, target_id);

/// Opaque owner-local identity for a smart zoom target.
///
/// The counterpart of [`ScrollTarget`] for the platform's smart zoom
/// ([`SmartZoomEvent`]): hit-test entries carry this identity, the claiming
/// handler stays in the active owner lane, and the first target on the path,
/// leaf first, that answers [`EventPropagation::Stop`] takes the event.
#[derive(Clone)]
pub struct SmartZoomTarget {
    lane_id: LaneId,
    lane: Weak<LocalLaneInner>,
    target_id: TargetId,
}

impl_lane_ticket!(SmartZoomTarget, target_id);

/// Opaque owner-local identity for a path clipper.
///
/// Render objects store this value instead of storing a `Fn(Size) -> Path`
/// callback. The executable clipper remains in the owner lane and is resolved
/// synchronously when the render object needs the path for paint or hit-test.
#[derive(Clone)]
pub struct PathClipTarget {
    lane_id: LaneId,
    lane: Weak<LocalLaneInner>,
    target_id: TargetId,
}

impl_lane_ticket!(PathClipTarget, target_id);

/// Opaque owner-local identity for a shader-mask factory.
///
/// Render objects store this value instead of storing a `Fn(Rect) -> Shader`
/// callback. The executable factory remains in the owner lane and is resolved
/// synchronously when the render object paints with its local bounds.
#[derive(Clone)]
pub struct ShaderMaskTarget {
    lane_id: LaneId,
    lane: Weak<LocalLaneInner>,
    target_id: TargetId,
}

impl_lane_ticket!(ShaderMaskTarget, target_id);

/// Opaque owner-local identity for a payload of any type.
///
/// The untyped counterpart of the targets above, for a widget whose
/// executable state is richer than one callback shape: a drag target's slot,
/// a semantics node's action table. The payload stays in the owner lane as
/// an `Rc<dyn Any>`; render objects and hit-test metadata carry only this
/// ticket, and the owner resolves it back synchronously on the owner thread,
/// inside the active lane, when it dispatches to the payload.
///
/// Like every other target it is an owner-local `!Send + !Sync` identity bound
/// to its originating lane, with no raw constructor, accessor, default, or
/// serialization contract.
#[derive(Clone)]
pub struct LocalPayloadTarget {
    lane_id: LaneId,
    lane: Weak<LocalLaneInner>,
    target_id: TargetId,
}

impl_lane_ticket!(LocalPayloadTarget, target_id);

/// Which registration a [`LocalPayloadTarget`] names, without the lane it is reached through: a
/// request made on the owner thread that ends on another one names its receiver by it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct LocalPayloadId {
    lane: LaneId,
    target: TargetId,
}

impl LocalPayloadTarget {
    pub(crate) fn id(&self) -> LocalPayloadId {
        LocalPayloadId {
            lane: self.lane_id,
            target: self.target_id,
        }
    }
}

/// Opaque key for an owner-local resolved route.
///
/// It carries its minting lane identity, so UI runtime recreation cannot make an old
/// token address a route in the new owner.
#[doc(hidden)]
#[derive(Clone)]
pub struct ResolvedRouteToken {
    lane_id: LaneId,
    lane: Weak<LocalLaneInner>,
    route_id: RouteId,
}

impl_lane_ticket!(ResolvedRouteToken, route_id);

impl ResolvedRouteToken {
    /// Remove this cached route from its lane even when called outside
    /// `lane.enter(...)` (for example during lifecycle pause, focus-loss
    /// teardown, or binding close), retiring each handler cell individually
    /// under `FirstPanic` containment.
    pub(crate) fn retire_route_capturing_panic(&self) -> FirstPanic {
        let Some(lane) = self.lane.upgrade() else {
            return FirstPanic::new();
        };
        let Some(removed) = lane.routes.borrow_mut().remove(&self.route_id) else {
            return FirstPanic::new();
        };
        retire_resolved_route_entries(removed)
    }

    /// Remove this cached route from its lane during a binding close even when
    /// called outside `lane.enter(...)`, retiring its handler cells under
    /// `failure`.
    pub(crate) fn retire_route_for_close(&self, failure: &mut crate::close::ClosePanic) {
        let Some(lane) = self.lane.upgrade() else {
            return;
        };
        let Some(removed) = lane.routes.borrow_mut().remove(&self.route_id) else {
            return;
        };
        match Rc::try_unwrap(removed) {
            Ok(mut route) => {
                for entry in std::mem::take(&mut route.entries) {
                    failure.retire(entry.handler_cell);
                }
            }
            Err(shared) => failure.retire(shared),
        }
    }
}

fn retire_resolved_route_entries(removed: Rc<ResolvedHitRoute>) -> FirstPanic {
    let mut first = FirstPanic::new();
    match Rc::try_unwrap(removed) {
        Ok(mut route) => {
            for entry in std::mem::take(&mut route.entries) {
                keep_first(
                    &mut first,
                    caught(|| drop(entry.handler_cell)),
                    "cached route handler retirement",
                );
            }
        }
        Err(shared) => keep_first(
            &mut first,
            caught(|| drop(shared)),
            "cached route retirement",
        ),
    }
    first
}

/// One target omitted while resolving a partial route.
#[doc(hidden)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum RouteResolutionMiss {
    /// The same-lane target was no longer registered.
    TargetGone {
        /// Zero-based position in the requested hit path.
        path_index: usize,
    },
}

impl RouteResolutionMiss {
    /// The missing target's position in the requested hit path.
    #[must_use]
    pub(crate) const fn path_index(self) -> usize {
        match self {
            Self::TargetGone { path_index } => path_index,
        }
    }
}

/// Result of resolving a hit path, including ordered same-lane misses.
#[doc(hidden)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RouteResolution {
    token: ResolvedRouteToken,
    misses: Vec<RouteResolutionMiss>,
}

impl RouteResolution {
    /// The token naming the resolved live subset.
    #[must_use]
    pub fn token(&self) -> ResolvedRouteToken {
        self.token.clone()
    }

    /// Missing targets in their original path order.
    #[must_use]
    pub fn misses(&self) -> &[RouteResolutionMiss] {
        &self.misses
    }
}

/// Which targets a lane had minted at one point: those registered later are the ones
/// [`InteractionDispatchHandle::withdraw_targets_since`] takes out.
#[doc(hidden)]
#[derive(Clone, Copy, Debug)]
pub struct TargetMark {
    lane_id: LaneId,
    last: u64,
}

/// One lane-local id domain, refusing with the lane's error once spent.
struct MonotonicIdSource(IdMint<NonZeroU64>);

impl MonotonicIdSource {
    const fn new() -> Self {
        Self(IdMint::new())
    }

    fn try_next(&self) -> Result<NonZeroU64, InteractionDispatchError> {
        self.0
            .next()
            .map_err(|IdExhausted| InteractionDispatchError::IdentifierExhausted)
    }

    fn last(&self) -> u64 {
        self.0.last()
    }
}

fn try_mint_lane_id(source: &AtomicIdMint<NonZeroU64>) -> Result<LaneId, InteractionDispatchError> {
    source
        .next()
        .map(LaneId)
        .map_err(|IdExhausted| InteractionDispatchError::IdentifierExhausted)
}

/// One pointer event as delivered to one hit-test target, in both of the
/// coordinate spaces a handler can legitimately need.
///
/// Dispatch localises the owned event's measured and predicted positions into
/// the receiving entry's space. The original root-space event travels beside
/// it, including events whose platform supplied no position.
///
/// Both fields borrow values the dispatch already owns, so building one costs
/// no clone and no matrix work beyond the localisation dispatch performs
/// anyway.
///
#[derive(Clone, Copy, Debug)]
pub struct PointerDispatch<'a> {
    /// The event rewritten into the receiving target's own space — the value
    /// a handler wants for anything measured against its own box.
    pub local: &'a PointerEvent,
    /// The event exactly as the platform delivered it, in the root's space.
    ///
    /// Never re-derived from a transform, so a frame that moves the receiving
    /// target between one event and the next cannot shift it.
    pub global: &'a PointerEvent,
    capture: Option<CaptureRequest<'a>>,
    root_to_local: Option<&'a Matrix4>,
}

impl<'a> PointerDispatch<'a> {
    /// A dispatch to a target sitting in the root's own space, where the two
    /// spaces coincide.
    ///
    /// This is the honest spelling for a caller that genuinely has one
    /// untransformed event — a synthetic event in a test, or an entry whose
    /// hit-test path composed no transform at all. It is never the right way
    /// to pass an already-localised event: that would claim a local point is
    /// a global one, which is the defect this type exists to prevent.
    #[must_use]
    pub fn at_root(event: &'a PointerEvent) -> Self {
        Self {
            local: event,
            global: event,
            capture: None,
            root_to_local: None,
        }
    }

    /// Borrow a local and root-space event without admitted capture authority.
    #[must_use]
    pub const fn new(local: &'a PointerEvent, global: &'a PointerEvent) -> Self {
        Self {
            local,
            global,
            capture: None,
            root_to_local: None,
        }
    }

    /// Name the transform that rewrote the event from the root's space into
    /// the target's, so a recognizer measures motion along its own axes.
    #[must_use]
    pub(crate) const fn with_root_to_local(mut self, transform: &'a Matrix4) -> Self {
        self.root_to_local = Some(transform);
        self
    }

    /// The transform that rewrote the event from the root's space into the
    /// target's, if the route named one.
    pub(crate) const fn root_to_local(&self) -> Option<&'a Matrix4> {
        self.root_to_local
    }

    /// The route target delivering this dispatch, as an arena admission
    /// records it; `None` for a dispatch outside a binding-admitted route.
    pub(crate) fn feeder(&self) -> Option<super::pointer_capture::ContactFeeder> {
        self.capture.map(CaptureRequest::feeder)
    }

    /// Claim exclusive delivery of later contact packets to this Down target.
    ///
    /// The original Down still reaches every target in its committed route.
    /// The first successful claimant wins; retaining the returned token keeps
    /// the claim until native termination or deferred explicit release.
    ///
    /// # Errors
    ///
    /// Returns [`PointerCaptureError`] for a non-Down event, a synthetic
    /// dispatch, a prior claim, or a contact whose authority has ended.
    pub fn capture(self) -> Result<PointerCapture, PointerCaptureError> {
        let PointerEvent::Down(press) = self.global else {
            return Err(PointerCaptureError::NotDown);
        };
        self.capture
            .ok_or(PointerCaptureError::Unavailable)?
            .claim(press.pointer)
    }
}

/// A pointer target's owner-local handler: what dispatch delivers to the
/// target, and what a [`PressProbe`] asks of it. A closure registered with
/// [`InteractionDispatchHandle::register_pointer`] is one that only delivers.
pub trait PointerTargetHandler: 'static {
    /// Deliver `dispatch` to the target.
    fn deliver(&self, dispatch: PointerDispatch<'_>);

    /// Whether the target would contend for the press whose Down `down`
    /// carries, asked without delivering anything: a listener answers what
    /// its recognizers would do with the Down
    /// ([`RecognizerSet::claims_press`](crate::gesture::RecognizerSet::claims_press)).
    /// `false` by default: a raw handler observes a Down without claiming it;
    /// one that does claim (a text link's tap over its span) says so.
    fn claims_press(&self, down: PointerDispatch<'_>) -> bool {
        let _ = down;
        false
    }

    /// The gestures the target takes that ask more of a pointer than a press: what a listener's recognizers
    /// answer ([`RecognizerSet::gestures`](crate::gesture::RecognizerSet::gestures)). None by default:
    /// a raw handler reads events, and what it makes of them it alone knows.
    fn gestures(&self) -> flui_foundation::PointerGestures {
        flui_foundation::PointerGestures::NONE
    }
}

/// A closure registered as a pointer handler: it delivers and claims no press.
struct ObservingHandler<F>(F);

impl<F: Fn(PointerDispatch<'_>) + 'static> PointerTargetHandler for ObservingHandler<F> {
    fn deliver(&self, dispatch: PointerDispatch<'_>) {
        (self.0)(dispatch);
    }
}

type PointerHandler = Rc<dyn PointerTargetHandler>;

/// A smart zoom in the receiving target's space and the root's space.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct SmartZoomDispatch {
    /// The zoom localized to the receiving target.
    pub local: SmartZoomEvent,
    /// The zoom as the presentation delivered it.
    pub global: SmartZoomEvent,
}

impl SmartZoomDispatch {
    /// The zoom as `local` in the target's space and `global` in the root's.
    #[must_use]
    pub const fn new(local: SmartZoomEvent, global: SmartZoomEvent) -> Self {
        Self { local, global }
    }
}

/// A native gesture in the receiving target's space and the root's space.
#[derive(Clone, Copy)]
pub struct PanZoomDispatch<'a> {
    /// The gesture localized to the receiving target.
    pub local: &'a PanZoomEvent,
    /// The original gesture delivered by the presentation.
    pub global: &'a PanZoomEvent,
    admission: Option<PanZoomAdmissionAuthority<'a>>,
}

#[derive(Clone, Copy)]
pub(crate) struct PanZoomAdmissionAuthority<'a> {
    pub stage: &'a dyn Fn(PanZoomRetirement),
    pub claim: &'a dyn Fn(),
    pub terminal: Option<&'a dyn Fn() -> bool>,
}

pub(crate) struct PanZoomRetirement(pub Rc<dyn Fn()>, pub Option<Rc<dyn Fn() -> bool>>);

impl std::fmt::Debug for PanZoomDispatch<'_> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("PanZoomDispatch")
            .field("local", self.local)
            .field("global", self.global)
            .finish_non_exhaustive()
    }
}

impl<'a> PanZoomDispatch<'a> {
    /// Borrow localized and root-space input without binding admission authority.
    #[must_use]
    pub const fn new(local: &'a PanZoomEvent, global: &'a PanZoomEvent) -> Self {
        Self {
            local,
            global,
            admission: None,
        }
    }

    /// Borrow an input whose local and root coordinate spaces coincide.
    #[must_use]
    pub const fn at_root(event: &'a PanZoomEvent) -> Self {
        Self::new(event, event)
    }

    pub(crate) const fn admitted(
        local: &'a PanZoomEvent,
        global: &'a PanZoomEvent,
        admission: PanZoomAdmissionAuthority<'a>,
    ) -> Self {
        Self {
            local,
            global,
            admission: Some(admission),
        }
    }

    /// Associate exact-generation cleanup with this binding-owned native Start.
    /// Synthetic dispatches have no admission authority and return false.
    pub fn on_retirement(self, retire: impl Fn() + 'static) -> bool {
        if !matches!(
            self.global.phase,
            flui_platform::input::pointer::PanZoomPhase::Start
        ) {
            return false;
        }
        let Some(admission) = self.admission else {
            return false;
        };
        (admission.stage)(PanZoomRetirement(Rc::new(retire), None));
        true
    }

    pub(crate) fn on_generation_retirement(
        self,
        current: impl Fn() -> bool + 'static,
        retire: impl Fn() + 'static,
    ) {
        if matches!(
            self.global.phase,
            flui_platform::input::pointer::PanZoomPhase::Start
        ) && let Some(admission) = self.admission
        {
            (admission.stage)(PanZoomRetirement(Rc::new(retire), Some(Rc::new(current))));
        }
    }

    pub(crate) fn native_terminal_is_current(self) -> bool {
        self.admission
            .and_then(|admission| admission.terminal)
            .is_none_or(|current| current())
    }

    /// Commit this recognized Update's delivery owner before publishing callbacks.
    pub fn claim(self) {
        if matches!(
            self.global.phase,
            flui_platform::input::pointer::PanZoomPhase::Update(_)
        ) && let Some(admission) = self.admission
        {
            (admission.claim)();
        }
    }
}

type PathClipper = Rc<dyn Fn(Size) -> Path + 'static>;
type ShaderMaskFactory = Rc<dyn Fn(Rect<f64>) -> Shader + 'static>;

/// Callback for mouse enter events.
pub type MouseEnterCallback = Rc<dyn Fn(PointerSource, Offset<f64>) + 'static>;

/// Callback for mouse exit events.
pub type MouseExitCallback = Rc<dyn Fn(PointerSource, Offset<f64>) + 'static>;

/// Callback for mouse hover events.
pub type MouseHoverCallback = Rc<dyn Fn(PointerSource, Offset<f64>) + 'static>;

/// Owner-local callback set for one mouse region target.
#[doc(hidden)]
#[derive(Clone, Default)]
pub struct MouseRegionCallbacks {
    /// Called when the mouse enters this region.
    pub on_enter: Option<MouseEnterCallback>,
    /// Called when the mouse exits this region.
    pub on_exit: Option<MouseExitCallback>,
    /// Called when the mouse hovers over this region.
    pub on_hover: Option<MouseHoverCallback>,
}

impl fmt::Debug for MouseRegionCallbacks {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MouseRegionCallbacks")
            .field("has_on_enter", &self.on_enter.is_some())
            .field("has_on_exit", &self.on_exit.is_some())
            .field("has_on_hover", &self.on_hover.is_some())
            .finish_non_exhaustive()
    }
}

struct HandlerCell {
    current: RefCell<PointerHandler>,
    /// Unregistered: a route resolved before still owes the target its
    /// contact's end (ADR-0164), and nothing else.
    retired: Cell<bool>,
}

impl HandlerCell {
    fn new(handler: PointerHandler) -> Self {
        Self {
            current: RefCell::new(handler),
            retired: Cell::new(false),
        }
    }

    /// Whether this target still hears `event`: a retired one hears only
    /// the Up or Cancel that ends a contact it was routed.
    fn hears(&self, event: &PointerEvent) -> bool {
        !self.retired.get() || matches!(event, PointerEvent::Up(_) | PointerEvent::Cancel(_))
    }

    fn snapshot(&self) -> PointerHandler {
        Rc::clone(&self.current.borrow())
    }

    fn replace(&self, handler: PointerHandler) -> PointerHandler {
        std::mem::replace(&mut *self.current.borrow_mut(), handler)
    }
}

pub(super) struct MouseRegionCell {
    current: RefCell<MouseRegionCallbacks>,
}

impl MouseRegionCell {
    fn new(callbacks: MouseRegionCallbacks) -> Self {
        Self {
            current: RefCell::new(callbacks),
        }
    }

    pub(super) fn snapshot(&self) -> MouseRegionCallbacks {
        self.current.borrow().clone()
    }

    fn hover_callback(&self) -> Option<MouseHoverCallback> {
        self.current.borrow().on_hover.clone()
    }

    fn replace(&self, callbacks: MouseRegionCallbacks) -> MouseRegionCallbacks {
        std::mem::replace(&mut *self.current.borrow_mut(), callbacks)
    }

    pub(super) fn retire_with_first_panic(cell: Rc<Self>, first_panic: &mut FirstPanic) {
        match Rc::try_unwrap(cell) {
            Ok(cell) => {
                let callbacks = cell.current.into_inner();
                retire_mouse_region_callbacks(callbacks, first_panic);
            }
            Err(shared) => keep_first(
                first_panic,
                caught(|| drop(shared)),
                "mouse region cell cleanup",
            ),
        }
    }

    pub(super) fn retire(cell: Rc<Self>, failure: &mut crate::close::ClosePanic) {
        match Rc::try_unwrap(cell) {
            Ok(cell) => {
                let callbacks = cell.current.into_inner();
                retire_mouse_region_callbacks_for_close(callbacks, failure);
            }
            Err(shared) => failure.retire(shared),
        }
    }
}

/// Separate callback owners must not drop in one frame or two panicking
/// destructors would abort the process.
fn retire_mouse_region_callbacks(callbacks: MouseRegionCallbacks, first_panic: &mut FirstPanic) {
    keep_first(
        first_panic,
        caught(|| drop(callbacks.on_enter)),
        "mouse enter callback cleanup",
    );
    keep_first(
        first_panic,
        caught(|| drop(callbacks.on_exit)),
        "mouse exit callback cleanup",
    );
    keep_first(
        first_panic,
        caught(|| drop(callbacks.on_hover)),
        "mouse hover callback cleanup",
    );
}

fn retire_mouse_region_callbacks_for_close(
    callbacks: MouseRegionCallbacks,
    failure: &mut crate::close::ClosePanic,
) {
    // These are separate callback owners, not one user aggregate.
    failure.retire(callbacks.on_enter);
    failure.retire(callbacks.on_exit);
    failure.retire(callbacks.on_hover);
}

fn drop_mouse_region_callbacks(callbacks: MouseRegionCallbacks) {
    let mut first = FirstPanic::new();
    retire_mouse_region_callbacks(callbacks, &mut first);
    first.resume();
}

/// The current handler of a claiming target (scroll, pan-zoom, smart zoom),
/// replaceable without changing the target's identity.
struct ClaimCell<H: ?Sized> {
    current: RefCell<Rc<H>>,
}

impl<H: ?Sized> ClaimCell<H> {
    fn new(handler: Rc<H>) -> Self {
        Self {
            current: RefCell::new(handler),
        }
    }

    fn snapshot(&self) -> Rc<H> {
        Rc::clone(&self.current.borrow())
    }

    fn replace(&self, handler: Rc<H>) -> Rc<H> {
        std::mem::replace(&mut *self.current.borrow_mut(), handler)
    }
}

type ScrollCell = ClaimCell<dyn Fn(&ScrollEvent) -> EventPropagation + 'static>;
type PanZoomCell = ClaimCell<dyn Fn(PanZoomDispatch<'_>) -> EventPropagation + 'static>;
type SmartZoomCell = ClaimCell<dyn Fn(SmartZoomDispatch) -> EventPropagation + 'static>;

struct PathClipCell {
    current: RefCell<PathClipper>,
    /// The path the current function last gave, and the size it gave it for.
    given: RefCell<Option<(Size, Path)>>,
}

impl PathClipCell {
    fn new(clipper: PathClipper) -> Self {
        Self {
            current: RefCell::new(clipper),
            given: RefCell::new(None),
        }
    }

    fn snapshot(&self) -> PathClipper {
        Rc::clone(&self.current.borrow())
    }

    fn replace(&self, clipper: PathClipper) -> PathClipper {
        self.given.replace(None);
        std::mem::replace(&mut *self.current.borrow_mut(), clipper)
    }

    fn given(&self, size: Size) -> Option<Path> {
        self.given
            .borrow()
            .as_ref()
            .and_then(|(asked, path)| (*asked == size).then(|| path.clone()))
    }

    /// Asks the function, with nothing borrowed, and keeps its answer. A function replaced while
    /// it ran leaves nothing for its successor.
    fn ask(&self, clipper: &PathClipper, size: Size) -> Path {
        self.given.replace(None);
        let path = clipper(size);
        if Rc::ptr_eq(clipper, &self.current.borrow()) {
            self.given.replace(Some((size, path.clone())));
        }
        path
    }
}

struct ShaderMaskCell {
    current: RefCell<ShaderMaskFactory>,
}

impl ShaderMaskCell {
    fn new(factory: ShaderMaskFactory) -> Self {
        Self {
            current: RefCell::new(factory),
        }
    }

    fn snapshot(&self) -> ShaderMaskFactory {
        Rc::clone(&self.current.borrow())
    }

    fn replace(&self, factory: ShaderMaskFactory) -> ShaderMaskFactory {
        std::mem::replace(&mut *self.current.borrow_mut(), factory)
    }
}

/// How a resolved entry maps the dispatched global event into its local space.
#[derive(Clone, Copy)]
pub(super) enum LocalEventTransform {
    /// The entry captured no transform; it receives the global event.
    Global,
    /// A pure finite 2D translation `(dx, dy)` (determinant is 1.0, avoiding
    /// both 4x4 cofactor inversion and projective ray-plane unprojection).
    Offset(Offset<f64>),
    /// The already-composed global-to-local transform, applied directly.
    Local(Matrix4),
    /// The captured transform is singular; the entry is skipped, matching the
    /// pre-route dispatch behavior for non-invertible transforms.
    NonInvertible,
}

/// Whether `transform` is a pure finite 2D translation (`z = 0`, unit linear
/// part, no perspective).
#[inline]
fn is_pure_2d_translation(transform: &Matrix4) -> bool {
    let m = &transform.m;
    m[0] == 1.0
        && m[1] == 0.0
        && m[2] == 0.0
        && m[3] == 0.0
        && m[4] == 0.0
        && m[5] == 1.0
        && m[6] == 0.0
        && m[7] == 0.0
        && m[8] == 0.0
        && m[9] == 0.0
        && m[10] == 1.0
        && m[11] == 0.0
        && m[14] == 0.0
        && m[15] == 1.0
        && m[12].is_finite()
        && m[13].is_finite()
}

impl LocalEventTransform {
    #[inline]
    pub(super) fn capture_entry(transform: &super::hit_test::EntryTransform) -> Self {
        use super::hit_test::EntryTransform;
        match transform {
            EntryTransform::None | EntryTransform::Identity => Self::Global,
            EntryTransform::Offset(offset) => {
                if offset.dx == 0.0 && offset.dy == 0.0 {
                    Self::Global
                } else if offset.dx.is_finite() && offset.dy.is_finite() {
                    Self::Offset(*offset)
                } else {
                    Self::NonInvertible
                }
            }
            EntryTransform::Matrix(matrix) => Self::capture(Some(matrix.as_ref())),
        }
    }

    pub(super) fn capture(transform: Option<&Matrix4>) -> Self {
        match transform {
            None => Self::Global,
            // A composed root identity changes no source reading. Borrow the
            // original event, including both histories, instead of owning a
            // localized copy. Approximate identity would erase real motion.
            Some(transform) if *transform == Matrix4::IDENTITY => Self::Global,
            Some(transform) if is_pure_2d_translation(transform) => {
                Self::Offset(Offset::new(transform.m[12], transform.m[13]))
            }
            // `HitTestResult` composes `transform` by left-multiplying each
            // ancestor level's own inverse as the walk descends (see
            // `HitTestEntry::transform`'s doc), so it already maps global to
            // local; the computed inverse is used only for admission, not
            // applied to the point again. This also refuses invalid composed
            // transforms on entries supplied directly by callers outside the
            // pipeline's guarded traversal (ADR-0113).
            Some(transform) => {
                if transform.is_invertible() {
                    Self::Local(*transform)
                } else {
                    Self::NonInvertible
                }
            }
        }
    }

    pub(super) fn is_local(&self) -> bool {
        matches!(self, Self::Offset(_) | Self::Local(_))
    }
}

struct ResolvedHitEntry {
    target: PointerTarget,
    owner: OwnerLatch,
    handler_cell: Rc<HandlerCell>,
    local_transform: LocalEventTransform,
}

struct ResolvedHitRoute {
    entries: Vec<ResolvedHitEntry>,
    /// What an entry in a space of its own hears, kept between deliveries. Taken
    /// out for one: a delivery a callback starts meanwhile localizes into its own.
    local_event: Cell<LocalEvent>,
}

impl Drop for ResolvedHitRoute {
    /// A saved route can outlive its target's owner and hold the last clone of
    /// a cell; its capture is then destroyed here. Entries are destroyed one at
    /// a time under containment: the first failing destructor is raised after
    /// the rest are destroyed, and a later one is discarded (ADR-0281 §3).
    /// While the thread already unwinds the first failure is discarded too,
    /// since raising it there would abort.
    fn drop(&mut self) {
        let incoming_failure = std::thread::panicking();
        let mut first = flui_foundation::panic::FirstPanic::new();
        for entry in std::mem::take(&mut self.entries) {
            first.contain(|| drop(entry));
        }
        if !incoming_failure {
            first.resume();
        }
    }
}

impl ResolvedHitRoute {
    /// Deliver `event` to every entry leaf-first, isolating per-target panics.
    ///
    /// The first panic payload is captured and returned so the dispatch owner
    /// can perform mandatory cleanup (arena close/sweep, route release) before
    /// resuming it; later panics are discarded without replacing the first, so
    /// one target's panic never starves the entries after it.
    fn invoke(
        &self,
        event: &PointerEvent,
        capture: Option<&Rc<ContactCapture>>,
        excluded: Option<PointerTarget>,
    ) -> FirstPanic {
        let mut first_panic = FirstPanic::new();
        // Freeze the admitted selection for this observer round. A callback
        // may release its token or end the contact reentrantly, but it cannot
        // change which entries were committed to this packet's delivery.
        let selected = (!matches!(event, PointerEvent::Down(_)))
            .then(|| capture.and_then(|capture| capture.delivery_target()))
            .flatten();
        let mut local_event = self.local_event.take();
        for entry in &self.entries {
            if selected
                .as_ref()
                .is_some_and(|target| *target != entry.target)
                || excluded.as_ref() == Some(&entry.target)
            {
                continue;
            }
            if entry.owner.is_closed() || !entry.handler_cell.hears(event) {
                continue;
            }
            let mut translation_matrix = Matrix4::IDENTITY;
            let local = match &entry.local_transform {
                LocalEventTransform::Global => None,
                LocalEventTransform::Offset(offset) => {
                    let Some(event) = local_event.localize_offset(event, *offset) else {
                        continue;
                    };
                    translation_matrix = Matrix4::translation(offset.dx, offset.dy, 0.0);
                    Some(event)
                }
                LocalEventTransform::Local(local) => {
                    let Some(event) = local_event.localize(event, local) else {
                        continue;
                    };
                    Some(event)
                }
                LocalEventTransform::NonInvertible => continue,
            };
            let handler = entry.handler_cell.snapshot();
            // No localised event means the entry composed no transform, so its
            // own space IS the root's.
            let dispatch = PointerDispatch {
                local: local.unwrap_or(event),
                global: event,
                capture: capture.map(|contact| CaptureRequest {
                    contact,
                    target: &entry.target,
                }),
                root_to_local: match &entry.local_transform {
                    LocalEventTransform::Offset(_) => Some(&translation_matrix),
                    LocalEventTransform::Local(local) => Some(local),
                    LocalEventTransform::Global | LocalEventTransform::NonInvertible => None,
                },
            };
            let delivered = caught(|| {
                handler.deliver(dispatch);
            });
            keep_first(&mut first_panic, delivered, "pointer target");

            // Re-entrant replacement or unregistration can make this snapshot
            // the callback's final owner. Keep that destructor inside the same
            // dispatch transaction so later hit targets, the pointer router,
            // and lifecycle cleanup still run before the first unwind resumes.
            let snapshot_cleanup = caught(|| drop(handler));
            keep_first(
                &mut first_panic,
                snapshot_cleanup,
                "pointer target snapshot cleanup",
            );
        }
        self.local_event.set(local_event);
        first_panic
    }
}

/// One hit-path entry resolved for
/// [`InteractionDispatchHandle::dispatch_hover_interleaved`]: whichever of a
/// pointer-target handler and a mouse-hover callback that entry carries,
/// captured together so a single per-entry invocation pass can deliver both
/// in the SAME step rather than as two independent full passes.
///
/// Distinct from [`ResolvedHitEntry`]/[`ResolvedHitRoute`] (the batched
/// pointer-only route Down, cached contact moves, Up, and Cancel dispatch
/// through): those resolve and invoke pointer targets as their own complete
/// pass, with no mouse-hover awareness at all, and are cached under a
/// [`ResolvedRouteToken`] for reuse across a whole pointer sequence. A hover
/// move never has a cached Down route to reuse, so this type is resolved and
/// invoked once, inline, with nothing stored in `lane.routes`.
struct ResolvedHoverInterleavedEntry {
    pointer: Option<(Rc<HandlerCell>, LocalEventTransform, OwnerLatch)>,
    hover_cell: Option<(Rc<MouseRegionCell>, OwnerLatch)>,
}

/// Runs a fresh hit test against a live render tree.
///
/// The lane cannot perform a hit test itself: [`HitTestResult`] is defined
/// here, but the render tree that fills one lives two layers up
/// (`flui_rendering::PipelineOwner`), and this crate must not depend upward to
/// reach it. So the capability is *declared* here, where its UI runtime identity and
/// thread affinity already live, and *installed* by whoever owns the tree —
/// the same division `TextInputHandle` uses.
pub trait HitTestProbe {
    /// Fill `result` with everything under `position`, leaf-first, for a
    /// pointer of `kind` (an expanded hit area sizes its minimum target for
    /// it).
    ///
    /// `position` is a point of the window's content in logical pixels, or past its edge. An
    /// event of a pointer on a popup names a point of the popup's surface instead.
    ///
    /// # Errors
    ///
    /// [`InteractionDispatchError::TreeBusy`] when a frame phase holds the
    /// tree and it cannot be read. Answering an empty path there would be a
    /// lie a caller cannot detect — a drag over a live target would read as a
    /// drag over nothing.
    fn probe(
        &self,
        position: Offset<f64>,
        kind: crate::events::PointerKind,
        result: &mut HitTestResult,
    ) -> Result<(), InteractionDispatchError>;

    /// Whether the page of a popup of the window is shown at `position`, in the same coordinates:
    /// a pointer there has not left the window (ADR-0536 §6). A tree that holds no popup answers
    /// `false`, as by default.
    ///
    /// # Errors
    ///
    /// As [`probe`](Self::probe).
    fn shows_popup_at(&self, _position: Offset<f64>) -> Result<bool, InteractionDispatchError> {
        Ok(false)
    }
}

/// An owned answer to one hit test, detached from the tree that produced it.
///
/// Owned rather than borrowed on purpose. The issue this implements asks for a
/// result "valid for immediate synchronous dispatch only", and a borrow would
/// enforce that by making the tree unusable for the borrow's whole life —
/// which is the opposite of what a drag needs, since dispatching to a target
/// is exactly when the tree must be free again. Owning the entries instead
/// makes a stale snapshot *useless* rather than *unsound*: the ids in it name
/// render objects that may since have moved or gone, so acting on one across a
/// frame boundary addresses the past, and nothing in the type system pretends
/// otherwise. Take one, dispatch from it, drop it.
#[derive(Debug, Clone)]
pub struct HitTestSnapshot {
    position: Offset<f64>,
    path: Vec<HitTestEntry>,
}

impl HitTestSnapshot {
    /// The global position this snapshot was taken at.
    #[must_use]
    pub fn position(&self) -> Offset<f64> {
        self.position
    }

    /// Everything under [`Self::position`], leaf-first — the same order and
    /// the same entries a pointer-down route would have resolved.
    #[must_use]
    pub fn path(&self) -> &[HitTestEntry] {
        &self.path
    }

    /// Whether anything at all was hit.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.path.is_empty()
    }
}

impl Drop for HitTestSnapshot {
    fn drop(&mut self) {
        let mut first = crate::containment::FirstPanic::new();
        crate::pointer::hit_test::retire_hit_entries(&mut self.path, &mut first);
        first.resume();
    }
}

/// The axis a scroll target scrolls along and the probe that says whether it has
/// anywhere to go (ADR-0251).
type ScrollAxisDeclaration = (flui_foundation::geometry::Axis, Rc<dyn Fn() -> bool>);

struct LocalLaneInner {
    owner: Rc<DispatchOwner>,
    target_owners: RefCell<FxHashMap<TargetId, Rc<DispatchOwner>>>,
    lane_id: LaneId,
    entered_depth: Cell<usize>,
    target_ids: MonotonicIdSource,
    route_ids: MonotonicIdSource,
    targets: RefCell<FxHashMap<TargetId, Rc<HandlerCell>>>,
    mouse_targets: RefCell<FxHashMap<TargetId, Rc<MouseRegionCell>>>,
    scroll_targets: RefCell<FxHashMap<TargetId, Rc<ScrollCell>>>,
    pan_zoom_targets: RefCell<FxHashMap<TargetId, Rc<PanZoomCell>>>,
    smart_zoom_targets: RefCell<FxHashMap<TargetId, Rc<SmartZoomCell>>>,
    path_clip_targets: RefCell<FxHashMap<TargetId, Rc<PathClipCell>>>,
    shader_mask_targets: RefCell<FxHashMap<TargetId, Rc<ShaderMaskCell>>>,
    payload_targets: RefCell<FxHashMap<TargetId, Rc<dyn Any>>>,
    /// Pointer targets that declared they feed a drag-family recognizer
    /// (ADR-0251 §2).
    scroll_contact_feeds: RefCell<FxHashSet<TargetId>>,
    /// The axis each scroll target scrolls along, for targets that take part in
    /// a scroll-fed contact as a competitor (ADR-0251 §2).
    scroll_target_axes: RefCell<FxHashMap<TargetId, ScrollAxisDeclaration>>,
    routes: RefCell<FxHashMap<RouteId, Rc<ResolvedHitRoute>>>,
}

impl LocalLaneInner {
    fn owner_latch(&self, id: TargetId) -> OwnerLatch {
        OwnerLatch {
            lane: Rc::clone(&self.owner),
            presentation: self.target_owners.borrow().get(&id).cloned(),
        }
    }

    #[inline]
    fn untrack_owner(&self, id: TargetId) {
        let owner = self.target_owners.borrow_mut().remove(&id);
        if let Some(owner) = owner {
            owner.targets.borrow_mut().remove(&id);
        }
    }

    /// Detach the targets `ids` from the lane, their declarations included, into a custody that
    /// destroys their captures under `failure`.
    ///
    /// Every one is out of the lane before the first capture is destroyed, which may reenter it.
    /// A cached route that still holds one of the cells keeps it.
    fn detach_targets(
        &self,
        ids: &[TargetId],
        failure: crate::close::ClosePanic,
    ) -> DispatchCustody {
        {
            let mut owners = self.target_owners.borrow_mut();
            let mut feeds = self.scroll_contact_feeds.borrow_mut();
            for id in ids {
                if let Some(owner) = owners.remove(id) {
                    owner.targets.borrow_mut().remove(id);
                }
                feeds.remove(id);
            }
        }
        let pointers = take_targets(&self.targets, ids);
        for cell in &pointers {
            cell.retired.set(true);
        }
        DispatchCustody {
            failure: Some(failure),
            pointers,
            mice: take_targets(&self.mouse_targets, ids),
            scrolls: take_targets(&self.scroll_targets, ids),
            scroll_axes: take_targets(&self.scroll_target_axes, ids),
            pans: take_targets(&self.pan_zoom_targets, ids),
            smart_zooms: take_targets(&self.smart_zoom_targets, ids),
            clips: take_targets(&self.path_clip_targets, ids),
            masks: take_targets(&self.shader_mask_targets, ids),
            payloads: take_targets(&self.payload_targets, ids),
        }
    }

    fn unscoped_handle(
        lane_id: LaneId,
        weak: &Weak<Self>,
    ) -> Result<InteractionDispatchHandle, InteractionDispatchError> {
        let lane = weak.upgrade().ok_or(InteractionDispatchError::OwnerGone)?;
        if lane.owner.is_closed() {
            return Err(InteractionDispatchError::OwnerGone);
        }
        if lane.entered_depth.get() == 0 {
            return Err(InteractionDispatchError::InactiveRuntime);
        }
        Ok(InteractionDispatchHandle {
            lane_id,
            lane: Weak::clone(weak),
            owner: OwnerLatch {
                lane: Rc::clone(&lane.owner),
                presentation: None,
            },
        })
    }
}

/// Owner-affine storage for local interaction handlers and resolved routes.
///
/// This runtime-composition type is public only for sibling FLUI crates. It is
/// structurally `!Send + !Sync` through its `Rc` storage.
#[doc(hidden)]
pub struct InteractionLane {
    inner: Rc<LocalLaneInner>,
}

impl InteractionLane {
    /// Create a lane on the current owner thread.
    ///
    /// # Errors
    ///
    /// Returns [`InteractionDispatchError::IdentifierExhausted`] if the private
    /// process-wide lane identity source has no unused value remaining.
    pub fn try_new() -> Result<Self, InteractionDispatchError> {
        let lane_id = try_mint_lane_id(&NEXT_LANE_ID)?;
        let inner = Rc::new(LocalLaneInner {
            owner: Rc::new(DispatchOwner::default()),
            target_owners: RefCell::new(FxHashMap::default()),
            lane_id,
            entered_depth: Cell::new(0),
            target_ids: MonotonicIdSource::new(),
            route_ids: MonotonicIdSource::new(),
            targets: RefCell::new(FxHashMap::default()),
            mouse_targets: RefCell::new(FxHashMap::default()),
            scroll_targets: RefCell::new(FxHashMap::default()),
            pan_zoom_targets: RefCell::new(FxHashMap::default()),
            smart_zoom_targets: RefCell::new(FxHashMap::default()),
            path_clip_targets: RefCell::new(FxHashMap::default()),
            shader_mask_targets: RefCell::new(FxHashMap::default()),
            payload_targets: RefCell::new(FxHashMap::default()),
            scroll_contact_feeds: RefCell::new(FxHashSet::default()),
            scroll_target_axes: RefCell::new(FxHashMap::default()),
            routes: RefCell::new(FxHashMap::default()),
        });
        Ok(Self { inner })
    }

    /// Mint the owner-local least-privilege capability for this lane.
    #[must_use]
    pub fn dispatch_handle(&self) -> InteractionDispatchHandle {
        InteractionDispatchHandle {
            lane_id: self.inner.lane_id,
            lane: Rc::downgrade(&self.inner),
            owner: OwnerLatch {
                lane: Rc::clone(&self.inner.owner),
                presentation: None,
            },
        }
    }

    /// Activate this lane for the dynamic extent of `callback`.
    pub fn enter<R>(&self, callback: impl FnOnce() -> R) -> R {
        let next = self
            .inner
            .entered_depth
            .get()
            .checked_add(1)
            .expect("BUG: interaction lane entry depth exhausted");
        self.inner.entered_depth.set(next);
        let _activation = LaneActivation { lane: &self.inner };
        callback()
    }
}

/// The fresh-hit-test capability, and only that.
///
/// Reached from widget code as `LifecycleContext::hit_test_handle()`. Acquire it
/// in `init_state` / `did_change_dependencies` and call it from a gesture
/// callback; the frame-capability scope guard rejects acquisition inside
/// `build`, layout, or paint, because a hit test mid-frame reads a tree that
/// phase is still mutating.
///
/// It pairs two things that belong to different scopes: UI runtime identity, from
/// the UI runtime-wide dispatch handle, and the tree, from the **presentation** that
/// minted this handle. A UI runtime may host several presentations, each with its
/// own `PipelineOwner`, so a probe held once per UI runtime would answer every
/// presentation with the first one's tree.
#[derive(Clone)]
pub struct HitTestHandle {
    dispatch: InteractionDispatchHandle,
    probe: Rc<dyn HitTestProbe>,
}

impl HitTestHandle {
    /// Pair a UI runtime ticket with the probe for one presentation's tree.
    #[must_use]
    pub fn new(dispatch: InteractionDispatchHandle, probe: Rc<dyn HitTestProbe>) -> Self {
        Self { dispatch, probe }
    }

    /// Run a fresh hit test at `position` and return an owned snapshot.
    ///
    /// This is the capability a drag needs: the reference's `_DragAvatar`
    /// re-tests at the pointer's *current* global position on every move,
    /// deliberately ignoring wherever the drag's own pointer went down. FLUI's
    /// dispatch resolves a route once at `PointerDown` and replays it, so
    /// without this there is no way to discover a target the drag has since
    /// moved over.
    ///
    /// `position` is a point of the window's content in logical pixels, or past its edge, where
    /// the pages of its popups are hit too; an event of a pointer on a popup names a point of the
    /// popup's surface instead. `kind` is the pointer asking.
    ///
    /// # Errors
    ///
    /// The UI runtime checks [`InteractionDispatchHandle::check_ui_runtime`] makes, plus
    /// [`TreeBusy`](InteractionDispatchError::TreeBusy) when a frame phase
    /// holds the render tree and
    /// [`OwnerGone`](InteractionDispatchError::OwnerGone) when the
    /// presentation has closed.
    pub fn hit_test_at(
        &self,
        position: Offset<f64>,
        kind: crate::events::PointerKind,
    ) -> Result<HitTestSnapshot, InteractionDispatchError> {
        self.dispatch.check_ui_runtime()?;

        let mut result = HitTestResult::new();
        self.probe.probe(position, kind, &mut result)?;
        Ok(HitTestSnapshot {
            position,
            path: result.into_path(),
        })
    }

    /// Whether the page of a popup of the window is shown at `position`, a point
    /// [`hit_test_at`](Self::hit_test_at) would take.
    ///
    /// # Errors
    ///
    /// As [`hit_test_at`](Self::hit_test_at).
    pub fn shows_popup_at(&self, position: Offset<f64>) -> Result<bool, InteractionDispatchError> {
        self.dispatch.check_ui_runtime()?;
        self.probe.shows_popup_at(position)
    }
}

impl fmt::Debug for HitTestHandle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HitTestHandle").finish_non_exhaustive()
    }
}

impl fmt::Debug for InteractionLane {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("InteractionLane").finish_non_exhaustive()
    }
}

impl Drop for InteractionLane {
    fn drop(&mut self) {
        let mut failure = crate::close::ClosePanic::for_close(
            crate::close::CloseMode::Ordinary,
            self.inner.owner.mode.clone(),
        );
        self.inner.owner.closed.set(true);

        let routes = self.inner.routes.take();
        let targets = self.inner.targets.take();
        let mouse_targets = self.inner.mouse_targets.take();
        let scroll_targets = self.inner.scroll_targets.take();
        let scroll_target_axes = self.inner.scroll_target_axes.take();
        let _ = self.inner.scroll_contact_feeds.take();
        let pan_zoom_targets = self.inner.pan_zoom_targets.take();
        let smart_zoom_targets = self.inner.smart_zoom_targets.take();
        let path_clip_targets = self.inner.path_clip_targets.take();
        let shader_mask_targets = self.inner.shader_mask_targets.take();
        let payload_targets = self.inner.payload_targets.take();

        // Registry removal and every storage withdrawal precede user Drop.
        // One boundary carries the first failure across all storage families;
        // catch_unwind alone would lose it before retiring the next family.
        for route in ordered_lane_values(routes) {
            match Rc::try_unwrap(route) {
                Ok(mut route) => {
                    for entry in std::mem::take(&mut route.entries) {
                        failure.retire(entry.handler_cell);
                    }
                }
                Err(shared) => failure.retire(shared),
            }
        }
        for target in ordered_lane_values(targets) {
            failure.retire(target);
        }
        for cell in ordered_lane_values(mouse_targets) {
            MouseRegionCell::retire(cell, &mut failure);
        }
        for target in ordered_lane_values(scroll_targets) {
            failure.retire(target);
        }
        for (_, can_scroll) in ordered_lane_values(scroll_target_axes) {
            failure.retire(can_scroll);
        }
        for target in ordered_lane_values(pan_zoom_targets) {
            failure.retire(target);
        }
        for target in ordered_lane_values(smart_zoom_targets) {
            failure.retire(target);
        }
        for target in ordered_lane_values(path_clip_targets) {
            failure.retire(target);
        }
        for target in ordered_lane_values(shader_mask_targets) {
            failure.retire(target);
        }
        for payload in ordered_lane_values(payload_targets) {
            failure.retire(payload);
        }
        failure.finish();
    }
}

fn ordered_lane_values<K: Ord + Copy, V>(values: FxHashMap<K, V>) -> impl Iterator<Item = V> {
    let mut values: Vec<_> = values.into_iter().collect();
    values.sort_short_by_key(|(id, _)| *id);
    values.into_iter().map(|(_, value)| value)
}

struct LaneActivation<'lane> {
    lane: &'lane LocalLaneInner,
}

impl Drop for LaneActivation<'_> {
    fn drop(&mut self) {
        self.lane
            .entered_depth
            .set(self.lane.entered_depth.get() - 1);
    }
}

/// Owner-local ticket for interaction registration and route access.
///
/// It carries a weak pointer to its lane and terminal lane/presentation
/// authority. Calls succeed while its lane is entered on the owner thread.
#[doc(hidden)]
#[derive(Clone)]
pub struct InteractionDispatchHandle {
    lane_id: LaneId,
    lane: Weak<LocalLaneInner>,
    owner: OwnerLatch,
}

/// Asks one UI runtime's pointer targets whether they would take a press,
/// without delivering anything: what a platform asks before its own gesture
/// takes a touch over a widget (iOS's text interaction near a selection
/// handle). Each target's own handler answers
/// ([`PointerTargetHandler::claims_press`]): a listener asks its recognizer
/// set the question its dispatch gates `add_pointer` by, so the probe keeps no
/// copy of any target's answer.
///
/// It asks the same handlers which gestures they take beside a press ([`Self::gestures`]), for an audit (ADR-0596).
///
/// A probe holds a weak pointer to its lane. It answers on the lane's owner
/// thread while the lane lives, inside or outside the UI runtime's scope, since
/// a platform's question arrives between owner turns; once the lane is gone it
/// refuses with a typed error, which a caller treats as "do not begin".
#[derive(Clone)]
pub struct PressProbe {
    lane_id: LaneId,
    lane: Weak<LocalLaneInner>,
}

impl std::fmt::Debug for PressProbe {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PressProbe").finish_non_exhaustive()
    }
}

impl PressProbe {
    /// Whether `target` would contend for the press whose Down `dispatch`
    /// carries, in `target`'s space (`dispatch.local`) and the root's
    /// (`dispatch.global`): what its handler answers
    /// ([`PointerTargetHandler::claims_press`]); `false` for a target another
    /// lane registered, one since unregistered, or one retired. The handler's
    /// answer may run user code (recognizers' admission predicates): it runs
    /// with no lane borrow held, and a panic in it unwinds out of this call.
    ///
    /// # Errors
    ///
    /// [`OwnerGone`](InteractionDispatchError::OwnerGone) once the lane is
    /// gone: no answer, which a caller treats as "do not begin", never as
    /// "nothing takes it".
    pub fn claims_press(
        &self,
        target: PointerTarget,
        dispatch: PointerDispatch<'_>,
    ) -> Result<bool, InteractionDispatchError> {
        let handler = self.handler_of(&target)?;
        Ok(handler.is_some_and(|handler| handler.claims_press(dispatch)))
    }

    /// The gestures `target` takes that ask more of a pointer than a press ([`PointerTargetHandler::gestures`]);
    /// none for a target another lane registered, one since unregistered, or one retired. A recognizer of an
    /// application answers for itself: it runs with no lane borrow held, and a panic in it unwinds out of this call.
    ///
    /// # Errors
    ///
    /// As [`Self::claims_press`].
    pub fn gestures(
        &self,
        target: &PointerTarget,
    ) -> Result<flui_foundation::PointerGestures, InteractionDispatchError> {
        let handler = self.handler_of(target)?;
        Ok(
            handler.map_or(flui_foundation::PointerGestures::NONE, |handler| {
                handler.gestures()
            }),
        )
    }

    /// The handler `target` stands for on this lane, borrowed from nothing.
    fn handler_of(
        &self,
        target: &PointerTarget,
    ) -> Result<Option<PointerHandler>, InteractionDispatchError> {
        let lane = self
            .lane
            .upgrade()
            .filter(|lane| !lane.owner.is_closed())
            .ok_or(InteractionDispatchError::OwnerGone)?;
        if target.lane_id != self.lane_id {
            return Ok(None);
        }
        let handler = lane
            .targets
            .borrow()
            .get(&target.target_id)
            .filter(|cell| !cell.retired.get())
            .map(|cell| cell.snapshot());
        Ok(handler)
    }

    /// Whether the hit `entry` would contend for a primary press of a `kind`
    /// contact going down at `global`, in the root's space:
    /// [`Self::claims_press`] for that Down, localised into the entry's space
    /// as dispatch localises it. `false` for an entry without a pointer
    /// target, and for a point that is not finite or does not meet the
    /// entry's plane.
    ///
    /// # Errors
    ///
    /// As [`Self::claims_press`].
    pub fn claims_press_on(
        &self,
        entry: &HitTestEntry,
        global: Offset<f64>,
        kind: crate::events::PointerKind,
    ) -> Result<bool, InteractionDispatchError> {
        use crate::events::{
            PointerButton, PointerButtons, PointerId, PointerPosition, PointerPress, PointerRole,
            PointerSample, PointerSource,
        };
        if self
            .lane
            .upgrade()
            .is_none_or(|lane| lane.owner.is_closed())
        {
            return Err(InteractionDispatchError::OwnerGone);
        }
        let Some(target) = entry.pointer_target.clone() else {
            return Ok(false);
        };
        let Ok(position) =
            PointerPosition::try_new(flui_foundation::geometry::Point::new(global.dx, global.dy))
        else {
            return Ok(false);
        };
        let down = PointerEvent::Down(PointerPress::new(
            PointerSource::new(PointerId::new(std::num::NonZeroU64::MIN), kind)
                .with_role(PointerRole::Primary),
            PointerButton::PRIMARY,
            PointerButtons::NONE,
            PointerSample::new(flui_platform::EventTime::from_nanos(0), position),
        ));
        let local = match entry.transform() {
            Some(transform) => match transform_pointer_event(&down, &transform) {
                Some(local) => local,
                None => return Ok(false),
            },
            None => down.clone(),
        };
        self.claims_press(target, PointerDispatch::new(&local, &down))
    }
}

#[derive(Default)]
struct DispatchOwner {
    closed: Cell<bool>,
    mode: crate::close::CloseTombstone,
    targets: RefCell<FxHashSet<TargetId>>,
}

impl DispatchOwner {
    fn is_closed(&self) -> bool {
        self.closed.get()
    }
}

/// The terminal latch of the owner that registered one dispatch target.
///
/// A dispatch snapshots callbacks before invoking any of them, and a callback
/// can close its presentation reentrantly. Every snapshot carries this latch
/// and is skipped once the latch is closed.
#[derive(Clone)]
pub(crate) struct OwnerLatch {
    lane: Rc<DispatchOwner>,
    presentation: Option<Rc<DispatchOwner>>,
}

impl OwnerLatch {
    /// Whether the registering owner has closed since the snapshot.
    pub(crate) fn is_closed(&self) -> bool {
        self.lane.is_closed()
            || self
                .presentation
                .as_ref()
                .is_some_and(|owner| owner.is_closed())
    }

    fn rejection_mode(&self) -> crate::close::CloseMode {
        let preserving = crate::close::CloseMode::PreservingFailure;
        if self.lane.mode.mode() == preserving
            || self
                .presentation
                .as_ref()
                .is_some_and(|owner| owner.mode.mode() == preserving)
        {
            preserving
        } else {
            crate::close::CloseMode::Ordinary
        }
    }
}

/// Run one target's snapshotted callback, then destroy the snapshot and the
/// target cell. The callback can close its presentation, leaving these as the
/// capture's last owners. Each is destroyed under containment: the callback's
/// failure, or else the first failing destructor, is the one resumed, and a
/// later destructor panic is discarded behind it (ADR-0281 §3).
fn invoke_snapshot<C, S, R>(cell: C, snapshot: S, call: impl FnOnce(&C, &S) -> R) -> R {
    let outcome = catch(|| call(&cell, &snapshot));
    let mut first = FirstPanic::new();
    let retired = caught(|| drop(snapshot));
    keep_first(&mut first, retired, "dispatch snapshot retirement");
    let retired = caught(|| drop(cell));
    keep_first(&mut first, retired, "dispatch target retirement");
    match outcome {
        Ok(value) => {
            first.resume();
            value
        }
        Err(failure) => {
            drop(first);
            failure.raise()
        }
    }
}

/// What a presentation's dispatch owner held when its authority was withdrawn.
///
/// Withdrawal detaches every target from the lane at once; the captures are
/// destroyed only by [`DispatchCustody::retire`], once the presentation has
/// withdrawn its other capabilities too, so a reentrant destructor finds the
/// whole presentation closed (ADR-0123). Dropped without `retire`, it retires
/// its contents under the active unwind's policy.
#[doc(hidden)]
#[must_use = "withdrawn dispatch captures must be retired"]
pub struct DispatchCustody {
    failure: Option<crate::close::ClosePanic>,
    pointers: Vec<Rc<HandlerCell>>,
    mice: Vec<Rc<MouseRegionCell>>,
    scrolls: Vec<Rc<ScrollCell>>,
    scroll_axes: Vec<ScrollAxisDeclaration>,
    pans: Vec<Rc<PanZoomCell>>,
    smart_zooms: Vec<Rc<SmartZoomCell>>,
    clips: Vec<Rc<PathClipCell>>,
    masks: Vec<Rc<ShaderMaskCell>>,
    payloads: Vec<Rc<dyn Any>>,
}

impl DispatchCustody {
    /// The custody of an owner whose lane is gone, and its captures with it.
    fn of_nothing(failure: crate::close::ClosePanic) -> Self {
        Self {
            failure: Some(failure),
            pointers: Vec::new(),
            mice: Vec::new(),
            scrolls: Vec::new(),
            scroll_axes: Vec::new(),
            pans: Vec::new(),
            smart_zooms: Vec::new(),
            clips: Vec::new(),
            masks: Vec::new(),
            payloads: Vec::new(),
        }
    }

    /// Destroy the withdrawn captures, or retain them once `mode` (or a
    /// failure during retirement) is preserving. The first failure resumes.
    pub(crate) fn retire(mut self, mode: crate::close::CloseMode) {
        if let Some(failure) = self.retire_contents(mode) {
            failure.finish();
        }
    }

    fn retire_contents(
        &mut self,
        mode: crate::close::CloseMode,
    ) -> Option<crate::close::ClosePanic> {
        let mut failure = self.failure.take()?;
        failure.adopt(mode);
        for cell in std::mem::take(&mut self.pointers) {
            failure.retire(cell);
        }
        for cell in std::mem::take(&mut self.mice) {
            // A tracker annotation may still hold the cell; only the
            // callbacks it carried are user-owned.
            let callbacks = cell.replace(MouseRegionCallbacks::default());
            failure.retire(callbacks.on_enter);
            failure.retire(callbacks.on_exit);
            failure.retire(callbacks.on_hover);
            failure.retire(cell);
        }
        for cell in std::mem::take(&mut self.scrolls) {
            failure.retire(cell);
        }
        for declaration in std::mem::take(&mut self.scroll_axes) {
            failure.retire(declaration);
        }
        for cell in std::mem::take(&mut self.pans) {
            failure.retire(cell);
        }
        for cell in std::mem::take(&mut self.smart_zooms) {
            failure.retire(cell);
        }
        for cell in std::mem::take(&mut self.clips) {
            failure.retire(cell);
        }
        for cell in std::mem::take(&mut self.masks) {
            failure.retire(cell);
        }
        for payload in std::mem::take(&mut self.payloads) {
            failure.retire(payload);
        }
        Some(failure)
    }
}

impl fmt::Debug for DispatchCustody {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DispatchCustody")
            .field("pointers", &self.pointers.len())
            .field("mice", &self.mice.len())
            .finish_non_exhaustive()
    }
}

impl Drop for DispatchCustody {
    fn drop(&mut self) {
        let mode = if std::thread::panicking() {
            crate::close::CloseMode::PreservingFailure
        } else {
            crate::close::CloseMode::Ordinary
        };
        if let Some(failure) = self.retire_contents(mode) {
            failure.finish_contained();
        }
    }
}

impl InteractionDispatchHandle {
    pub(crate) fn scoped_owner(&self) -> Self {
        Self {
            lane_id: self.lane_id,
            lane: Weak::clone(&self.lane),
            owner: OwnerLatch {
                lane: Rc::clone(&self.owner.lane),
                presentation: Some(Rc::new(DispatchOwner::default())),
            },
        }
    }

    /// Admit a value, or destroy it under the rejection's containment once
    /// the owner has closed (ADR-0281 §3).
    fn admit<T>(&self, value: T) -> Result<T, InteractionDispatchError> {
        if self.owner.is_closed() {
            let mut failure = crate::close::ClosePanic::for_rejection(self.owner.rejection_mode());
            failure.retire(value);
            failure.finish();
            return Err(InteractionDispatchError::OwnerGone);
        }
        Ok(value)
    }

    fn admit_mouse_region(
        &self,
        callbacks: MouseRegionCallbacks,
    ) -> Result<MouseRegionCallbacks, InteractionDispatchError> {
        if self.owner.is_closed() {
            let mut failure = crate::close::ClosePanic::for_rejection(self.owner.rejection_mode());
            retire_mouse_region_callbacks_for_close(callbacks, &mut failure);
            failure.finish();
            return Err(InteractionDispatchError::OwnerGone);
        }
        Ok(callbacks)
    }

    fn stamp(&self, lane: &LocalLaneInner, id: TargetId) {
        if let Some(owner) = &self.owner.presentation {
            owner.targets.borrow_mut().insert(id);
            lane.target_owners.borrow_mut().insert(id, Rc::clone(owner));
        }
    }

    pub(crate) fn close_tombstone(&self) -> crate::close::CloseTombstone {
        self.owner
            .presentation
            .as_ref()
            .unwrap_or(&self.owner.lane)
            .mode
            .clone()
    }

    pub(crate) fn close_owner(&self, mode: crate::close::CloseMode) {
        if let Some(custody) = self.withdraw_owner(mode) {
            custody.retire(mode);
        }
    }

    pub(crate) fn close_owner_in(&self, lane: &InteractionLane, mode: crate::close::CloseMode) {
        if let Some(custody) = self.withdraw_owner_in(lane, mode) {
            custody.retire(mode);
        }
    }

    /// Withdraw this owner's authority on the owner thread, keeping custody
    /// of its captures for a later [`DispatchCustody::retire`].
    pub(crate) fn withdraw_owner(&self, mode: crate::close::CloseMode) -> Option<DispatchCustody> {
        let lane = self.lane.upgrade();
        self.withdraw_owner_inner(lane.as_deref(), mode)
    }

    /// Withdraw through the physical lane during UI runtime destruction.
    pub(crate) fn withdraw_owner_in(
        &self,
        lane: &InteractionLane,
        mode: crate::close::CloseMode,
    ) -> Option<DispatchCustody> {
        assert!(
            self.lane_id == lane.inner.lane_id,
            "BUG: terminal dispatch owner belongs to another ui_runtime"
        );
        self.withdraw_owner_inner(Some(&lane.inner), mode)
    }

    fn withdraw_owner_inner(
        &self,
        lane: Option<&LocalLaneInner>,
        mode: crate::close::CloseMode,
    ) -> Option<DispatchCustody> {
        let owner = self.owner.presentation.as_ref()?;
        // The close's reentry window stays open until the custody retires.
        let failure = crate::close::ClosePanic::for_close(mode, owner.mode.clone());
        owner.closed.set(true);
        let Some(lane) = lane else {
            return Some(DispatchCustody::of_nothing(failure));
        };
        let mut ids: Vec<_> = owner.targets.borrow_mut().drain().collect();
        ids.sort_short();
        Some(lane.detach_targets(&ids, failure))
    }

    /// Which targets the lane has minted so far, for
    /// [`Self::withdraw_targets_since`]; `None` once the lane is gone.
    pub fn target_mark(&self) -> Option<TargetMark> {
        let lane = self.lane.upgrade()?;
        Some(TargetMark {
            lane_id: self.lane_id,
            last: lane.target_ids.last(),
        })
    }

    /// Withdraw every target this owner registered since `mark` that is still
    /// registered, for a creation that failed before a render object held them
    /// and could release them. An identity kept elsewhere answers
    /// [`InteractionDispatchError::TargetGone`] from then on.
    ///
    /// # Panics
    ///
    /// Resumes the first panic of a destructor among what their handlers
    /// captured, once every target is withdrawn and its handler destroyed.
    pub fn withdraw_targets_since(&self, mark: TargetMark) {
        if mark.lane_id != self.lane_id {
            return;
        }
        let Some(lane) = self.lane.upgrade() else {
            return;
        };
        let ids: Vec<_> = {
            let owners = lane.target_owners.borrow();
            (mark.last..lane.target_ids.last())
                .filter_map(|before| NonZeroU64::new(before + 1))
                .map(TargetId)
                .filter(|id| match &self.owner.presentation {
                    Some(owner) => owners.get(id).is_some_and(|held| Rc::ptr_eq(held, owner)),
                    None => !owners.contains_key(id),
                })
                .collect()
        };
        let mode = self.owner.rejection_mode();
        let failure = crate::close::ClosePanic::for_rejection(mode);
        lane.detach_targets(&ids, failure).retire(mode);
    }

    fn active_lane(&self) -> Result<Rc<LocalLaneInner>, InteractionDispatchError> {
        if self.owner.is_closed() {
            return Err(InteractionDispatchError::OwnerGone);
        }
        let lane = self
            .lane
            .upgrade()
            .ok_or(InteractionDispatchError::OwnerGone)?;
        if lane.entered_depth.get() == 0 {
            return Err(InteractionDispatchError::InactiveRuntime);
        }
        Ok(lane)
    }

    /// Confirm this handle may act on its UI runtime right now: its lane is
    /// alive, unclosed and entered on this owner thread.
    ///
    /// # Errors
    ///
    /// [`InactiveRuntime`](InteractionDispatchError::InactiveRuntime) or
    /// [`OwnerGone`](InteractionDispatchError::OwnerGone).
    pub fn check_ui_runtime(&self) -> Result<(), InteractionDispatchError> {
        self.active_lane().map(|_lane| ())
    }

    fn validate_lane(&self, lane_id: LaneId) -> Result<(), InteractionDispatchError> {
        if lane_id == self.lane_id {
            Ok(())
        } else {
            Err(InteractionDispatchError::WrongRuntime)
        }
    }

    /// Admit a mutation of `target`: it belongs to this UI runtime and, through a
    /// presentation-scoped handle, to the owner that registered it. Another
    /// presentation sharing the UI runtime cannot replace, remove or detach it.
    fn validate_target(
        &self,
        lane: &LocalLaneInner,
        lane_id: LaneId,
        target_id: TargetId,
    ) -> Result<(), InteractionDispatchError> {
        self.validate_lane(lane_id)?;
        if let Some(owner) = &self.owner.presentation {
            let owned = lane
                .target_owners
                .borrow()
                .get(&target_id)
                .is_some_and(|held| Rc::ptr_eq(held, owner));
            if !owned {
                return Err(InteractionDispatchError::TargetGone);
            }
        }
        Ok(())
    }

    /// Register an ordinary pointer handler in the active owner lane: it
    /// observes what is delivered and claims no press a [`PressProbe`] asks
    /// about.
    pub fn register_pointer(
        &self,
        handler: impl Fn(PointerDispatch<'_>) + 'static,
    ) -> Result<PointerTarget, InteractionDispatchError> {
        self.register_pointer_handler(ObservingHandler(handler))
    }

    /// Register a pointer handler that also answers whether its target
    /// would contend for a press ([`PointerTargetHandler::claims_press`]).
    pub fn register_pointer_handler(
        &self,
        handler: impl PointerTargetHandler,
    ) -> Result<PointerTarget, InteractionDispatchError> {
        let handler = self.admit(handler)?;
        let lane = self.active_lane()?;
        let target_id = TargetId(lane.target_ids.try_next()?);
        self.stamp(&lane, target_id);
        lane.targets
            .borrow_mut()
            .insert(target_id, Rc::new(HandlerCell::new(Rc::new(handler))));
        Ok(PointerTarget {
            lane_id: self.lane_id,
            lane: Rc::downgrade(&lane),
            target_id,
        })
    }

    /// Replace a target's current pointer handler without changing its identity.
    pub fn replace_pointer(
        &self,
        target: PointerTarget,
        handler: impl Fn(PointerDispatch<'_>) + 'static,
    ) -> Result<(), InteractionDispatchError> {
        self.replace_pointer_handler(target, ObservingHandler(handler))
    }

    /// Replace a target's current handler with one that also answers a
    /// [`PressProbe`], without changing its identity.
    pub fn replace_pointer_handler(
        &self,
        target: PointerTarget,
        handler: impl PointerTargetHandler,
    ) -> Result<(), InteractionDispatchError> {
        let handler = self.admit(handler)?;
        let lane = self.active_lane()?;
        self.validate_target(&lane, target.lane_id, target.target_id)?;
        let cell = lane
            .targets
            .borrow()
            .get(&target.target_id)
            .cloned()
            .ok_or(InteractionDispatchError::TargetGone)?;
        let old_handler = cell.replace(Rc::new(handler));
        drop(old_handler);
        Ok(())
    }

    /// Declare that `target` feeds a drag-family recognizer, so a touchpad pan
    /// that opens an arena contact (ADR-0251) delivers its samples to it.
    ///
    /// A raw pointer handler never declares: it keeps receiving the scroll
    /// packets and no synthetic sample.
    pub fn declare_scroll_contact_feed(
        &self,
        target: PointerTarget,
    ) -> Result<(), InteractionDispatchError> {
        let lane = self.active_lane()?;
        self.validate_target(&lane, target.lane_id, target.target_id)?;
        if !lane.targets.borrow().contains_key(&target.target_id) {
            return Err(InteractionDispatchError::TargetGone);
        }
        lane.scroll_contact_feeds
            .borrow_mut()
            .insert(target.target_id);
        Ok(())
    }

    /// Take back a [`declare_scroll_contact_feed`](Self::declare_scroll_contact_feed),
    /// for a target whose recognizers no longer feed.
    pub fn withdraw_scroll_contact_feed(
        &self,
        target: PointerTarget,
    ) -> Result<(), InteractionDispatchError> {
        let lane = self.active_lane()?;
        self.validate_target(&lane, target.lane_id, target.target_id)?;
        lane.scroll_contact_feeds
            .borrow_mut()
            .remove(&target.target_id);
        Ok(())
    }

    /// The probe that asks this lane's pointer targets whether they would
    /// take a press.
    #[must_use]
    pub fn press_probe(&self) -> PressProbe {
        PressProbe {
            lane_id: self.lane_id,
            lane: Weak::clone(&self.lane),
        }
    }

    /// Whether `target` declared itself a scroll-contact feed.
    pub(crate) fn feeds_scroll_contacts(&self, target: &PointerTarget) -> bool {
        self.active_lane().is_ok_and(|lane| {
            self.validate_lane(target.lane_id).is_ok()
                && lane
                    .scroll_contact_feeds
                    .borrow()
                    .contains(&target.target_id)
        })
    }

    /// Remove a target from future route resolution. A route already resolved
    /// over it delivers it only the Up or Cancel that ends its contact.
    pub fn unregister_pointer(
        &self,
        target: PointerTarget,
    ) -> Result<(), InteractionDispatchError> {
        let lane = self.active_lane()?;
        self.validate_target(&lane, target.lane_id, target.target_id)?;
        let removed = lane
            .targets
            .borrow_mut()
            .remove(&target.target_id)
            .ok_or(InteractionDispatchError::TargetGone)?;
        removed.retired.set(true);
        lane.untrack_owner(target.target_id);
        lane.scroll_contact_feeds
            .borrow_mut()
            .remove(&target.target_id);
        drop(removed);
        Ok(())
    }

    /// Register mouse-region callbacks in the active owner lane.
    pub fn register_mouse_region(
        &self,
        callbacks: MouseRegionCallbacks,
    ) -> Result<MouseRegionTarget, InteractionDispatchError> {
        let callbacks = self.admit_mouse_region(callbacks)?;
        let lane = match self.active_lane() {
            Ok(lane) => lane,
            Err(error) => {
                drop_mouse_region_callbacks(callbacks);
                return Err(error);
            }
        };
        let target_id = match lane.target_ids.try_next() {
            Ok(id) => TargetId(id),
            Err(error) => {
                drop_mouse_region_callbacks(callbacks);
                return Err(error);
            }
        };
        self.stamp(&lane, target_id);
        lane.mouse_targets
            .borrow_mut()
            .insert(target_id, Rc::new(MouseRegionCell::new(callbacks)));
        Ok(MouseRegionTarget {
            lane_id: self.lane_id,
            lane: Rc::downgrade(&lane),
            target_id,
        })
    }

    /// Replace a mouse-region target's callbacks without changing identity.
    pub fn replace_mouse_region(
        &self,
        target: MouseRegionTarget,
        callbacks: MouseRegionCallbacks,
    ) -> Result<(), InteractionDispatchError> {
        let callbacks = self.admit_mouse_region(callbacks)?;
        let lane = match self.active_lane() {
            Ok(lane) => lane,
            Err(error) => {
                drop_mouse_region_callbacks(callbacks);
                return Err(error);
            }
        };
        if let Err(error) = self.validate_target(&lane, target.lane_id, target.target_id) {
            drop_mouse_region_callbacks(callbacks);
            return Err(error);
        }
        let cell = lane.mouse_targets.borrow().get(&target.target_id).cloned();
        let Some(cell) = cell else {
            drop_mouse_region_callbacks(callbacks);
            return Err(InteractionDispatchError::TargetGone);
        };
        let old_callbacks = cell.replace(callbacks);
        drop_mouse_region_callbacks(old_callbacks);
        Ok(())
    }

    /// Remove a mouse-region target from future annotation resolution,
    /// without touching the target's shared cell contents.
    ///
    /// This is a lane-level primitive, not the still-mounted-region case: a
    /// render object that is merely rebuilt with an empty callback set stays
    /// registered (see `MouseRegion::part`,
    /// `crates/flui-widgets/src/interaction/mouse_region.rs`, which calls
    /// [`replace_mouse_region`](Self::replace_mouse_region) with the empty
    /// set instead of this method: a mounted region's callbacks are replaced
    /// in place, never unregistered). What remains for this method is releasing a
    /// target this lane no longer wants to resolve fresh annotations
    /// against. Because it only drops the *lane's* map entry, an existing
    /// strong `Rc` clone held elsewhere — e.g.
    /// [`MouseTracker`](super::MouseTracker)'s own per-region cache,
    /// populated the last time this target was resolved from a hit test —
    /// keeps observing whatever the cell's contents happen to be until that
    /// clone is itself dropped, which is how a target already mid-resolution
    /// can still deliver one last, correctly-scoped callback. Use
    /// [`detach_mouse_region`](Self::detach_mouse_region) instead when the
    /// goal is to guarantee no further delivery at all, including from an
    /// already-cached clone — that is what a permanently unmounted render
    /// object needs.
    pub fn unregister_mouse_region(
        &self,
        target: MouseRegionTarget,
    ) -> Result<(), InteractionDispatchError> {
        let cell = self.take_mouse_region_cell(target)?;
        let mut first = FirstPanic::new();
        MouseRegionCell::retire_with_first_panic(cell, &mut first);
        first.resume();
        Ok(())
    }

    /// Remove a mouse-region target AND immediately invalidate its cell's
    /// callbacks in place, for a region whose render object is being
    /// permanently detached (unmounted) — see
    /// [`unregister_mouse_region`](Self::unregister_mouse_region) for the
    /// softer lane-level primitive and why a still-mounted, rebuilt-with-no-
    /// callbacks region uses neither of these two methods at all.
    ///
    /// [`MouseTracker`](super::MouseTracker) caches an `Rc` clone of this
    /// same cell across frames (its `annotations` map, keyed by region id)
    /// so it can resolve an exit callback for a region that no longer
    /// appears in a fresh hit test. Removing only this lane's own map entry
    /// leaves that cached clone's callbacks intact, so a stationary
    /// device's next postframe recheck
    /// ([`MouseTracker::refresh_devices`](super::MouseTracker::refresh_devices))
    /// would still invoke the unmounted region's `on_exit` — the spurious
    /// exit a detached region must never produce. Overwriting the shared
    /// cell's contents here is the invalidation: every remaining holder of the `Rc`,
    /// including that cached clone, observes empty callbacks on its next
    /// `snapshot()`.
    pub fn detach_mouse_region(
        &self,
        target: MouseRegionTarget,
    ) -> Result<(), InteractionDispatchError> {
        let cell = self.take_mouse_region_cell(target)?;
        let old_callbacks = cell.replace(MouseRegionCallbacks::default());
        let mut first = FirstPanic::new();
        retire_mouse_region_callbacks(old_callbacks, &mut first);
        MouseRegionCell::retire_with_first_panic(cell, &mut first);
        first.resume();
        Ok(())
    }

    /// Shared removal step for [`unregister_mouse_region`](Self::unregister_mouse_region)
    /// and [`detach_mouse_region`](Self::detach_mouse_region): take this
    /// lane's own map entry, leaving the caller to decide whether the
    /// returned cell's callbacks should also be invalidated in place.
    fn take_mouse_region_cell(
        &self,
        target: MouseRegionTarget,
    ) -> Result<Rc<MouseRegionCell>, InteractionDispatchError> {
        let lane = self.active_lane()?;
        self.validate_target(&lane, target.lane_id, target.target_id)?;
        lane.untrack_owner(target.target_id);
        lane.mouse_targets
            .borrow_mut()
            .remove(&target.target_id)
            .ok_or(InteractionDispatchError::TargetGone)
    }

    pub(super) fn resolve_mouse_region(
        &self,
        target: &MouseRegionTarget,
    ) -> Result<(Rc<MouseRegionCell>, OwnerLatch), InteractionDispatchError> {
        let lane = self.active_lane()?;
        self.validate_lane(target.lane_id)?;
        let cell = lane
            .mouse_targets
            .borrow()
            .get(&target.target_id)
            .cloned()
            .ok_or(InteractionDispatchError::TargetGone)?;
        Ok((cell, lane.owner_latch(target.target_id)))
    }

    /// Register a scroll/pointer-signal handler in the active owner lane.
    pub fn register_scroll(
        &self,
        handler: impl Fn(&ScrollEvent) -> EventPropagation + 'static,
    ) -> Result<ScrollTarget, InteractionDispatchError> {
        let handler = self.admit(handler)?;
        let lane = self.active_lane()?;
        let target_id = TargetId(lane.target_ids.try_next()?);
        self.stamp(&lane, target_id);
        lane.scroll_targets
            .borrow_mut()
            .insert(target_id, Rc::new(ScrollCell::new(Rc::new(handler))));
        Ok(ScrollTarget {
            lane_id: self.lane_id,
            lane: Rc::downgrade(&lane),
            target_id,
        })
    }

    /// Replace a scroll target's current handler without changing identity.
    pub fn replace_scroll(
        &self,
        target: ScrollTarget,
        handler: impl Fn(&ScrollEvent) -> EventPropagation + 'static,
    ) -> Result<(), InteractionDispatchError> {
        let handler = self.admit(handler)?;
        let lane = self.active_lane()?;
        self.validate_target(&lane, target.lane_id, target.target_id)?;
        let cell = lane
            .scroll_targets
            .borrow()
            .get(&target.target_id)
            .cloned()
            .ok_or(InteractionDispatchError::TargetGone)?;
        let old_handler = cell.replace(Rc::new(handler));
        drop(old_handler);
        Ok(())
    }

    /// Remove a scroll target from future dispatch.
    pub fn unregister_scroll(&self, target: ScrollTarget) -> Result<(), InteractionDispatchError> {
        let lane = self.active_lane()?;
        self.validate_target(&lane, target.lane_id, target.target_id)?;
        let removed = lane
            .scroll_targets
            .borrow_mut()
            .remove(&target.target_id)
            .ok_or(InteractionDispatchError::TargetGone)?;
        lane.untrack_owner(target.target_id);
        let declared = lane
            .scroll_target_axes
            .borrow_mut()
            .remove(&target.target_id);
        let mut first = FirstPanic::new();
        keep_first(
            &mut first,
            caught(|| drop(removed)),
            "scroll target cleanup",
        );
        keep_first(
            &mut first,
            caught(|| drop(declared)),
            "scroll target axis cleanup",
        );
        first.resume();
        Ok(())
    }

    /// Declare the axis `target` scrolls along, so a touchpad pan that opens an
    /// arena contact (ADR-0251) lets it compete with the recognizers that
    /// feed on it. `can_scroll` says, when the pan begins, whether the target
    /// has anywhere to go on that axis; a target that cannot sits the contest
    /// out. A scroll target that never declares keeps receiving every scroll
    /// packet, and a pan beside a feed goes to the feed alone.
    ///
    /// `can_scroll` runs inside the binding's dispatch: it reads state and
    /// calls no user code that re-enters input.
    pub fn declare_scroll_target_axis(
        &self,
        target: ScrollTarget,
        axis: flui_foundation::geometry::Axis,
        can_scroll: impl Fn() -> bool + 'static,
    ) -> Result<(), InteractionDispatchError> {
        let can_scroll = self.admit(can_scroll)?;
        let lane = self.active_lane()?;
        self.validate_target(&lane, target.lane_id, target.target_id)?;
        if !lane.scroll_targets.borrow().contains_key(&target.target_id) {
            return Err(InteractionDispatchError::TargetGone);
        }
        let replaced = lane
            .scroll_target_axes
            .borrow_mut()
            .insert(target.target_id, (axis, Rc::new(can_scroll)));
        drop(replaced);
        Ok(())
    }

    /// Take back a [`declare_scroll_target_axis`](Self::declare_scroll_target_axis).
    pub fn withdraw_scroll_target_axis(
        &self,
        target: ScrollTarget,
    ) -> Result<(), InteractionDispatchError> {
        let lane = self.active_lane()?;
        self.validate_target(&lane, target.lane_id, target.target_id)?;
        let declared = lane
            .scroll_target_axes
            .borrow_mut()
            .remove(&target.target_id);
        drop(declared);
        Ok(())
    }

    /// The axis `target` declared and its probe, if it declared.
    pub(crate) fn scroll_target_axis(
        &self,
        target: &ScrollTarget,
    ) -> Option<ScrollAxisDeclaration> {
        let lane = self.active_lane().ok()?;
        self.validate_lane(target.lane_id).ok()?;
        let declared = lane.scroll_target_axes.borrow();
        let (axis, can_scroll) = declared.get(&target.target_id)?;
        Some((*axis, Rc::clone(can_scroll)))
    }

    /// Invoke one registered scroll target synchronously.
    pub fn invoke_scroll_target(
        &self,
        target: ScrollTarget,
        event: &ScrollEvent,
    ) -> Result<EventPropagation, InteractionDispatchError> {
        self.invoke_scroll_target_with_claim(target, event, || {})
    }

    /// Publish a consumed route before retiring its snapshotted captures.
    /// The hook belongs to the binding, not the consumer callback channel.
    pub(crate) fn invoke_scroll_target_with_claim(
        &self,
        target: ScrollTarget,
        event: &ScrollEvent,
        claimed: impl FnOnce(),
    ) -> Result<EventPropagation, InteractionDispatchError> {
        let lane = self.active_lane()?;
        self.validate_lane(target.lane_id)?;
        let cell = lane
            .scroll_targets
            .borrow()
            .get(&target.target_id)
            .cloned()
            .ok_or(InteractionDispatchError::TargetGone)?;
        let latch = lane.owner_latch(target.target_id);
        if latch.is_closed() {
            return Err(InteractionDispatchError::TargetGone);
        }
        let handler = cell.snapshot();
        Ok(invoke_snapshot(cell, handler, |_cell, handler| {
            let propagation = handler(event);
            if propagation.should_stop() {
                claimed();
            }
            propagation
        }))
    }

    /// Register a trackpad pan-zoom claim handler in the active owner lane.
    ///
    /// # Errors
    ///
    /// Returns [`InteractionDispatchError`] when no lane is active on this
    /// thread, or when the lane's private identity source is exhausted.
    pub fn register_pan_zoom(
        &self,
        handler: impl Fn(PanZoomDispatch<'_>) -> EventPropagation + 'static,
    ) -> Result<PanZoomTarget, InteractionDispatchError> {
        let handler = self.admit(handler)?;
        let lane = self.active_lane()?;
        let target_id = TargetId(lane.target_ids.try_next()?);
        self.stamp(&lane, target_id);
        lane.pan_zoom_targets
            .borrow_mut()
            .insert(target_id, Rc::new(PanZoomCell::new(Rc::new(handler))));
        Ok(PanZoomTarget {
            lane_id: self.lane_id,
            lane: Rc::downgrade(&lane),
            target_id,
        })
    }

    /// Replace a pan-zoom target's current handler without changing identity.
    ///
    /// # Errors
    ///
    /// Returns [`InteractionDispatchError`] when no lane is active, when the
    /// target belongs to a different lane, or when it is already gone.
    pub fn replace_pan_zoom(
        &self,
        target: PanZoomTarget,
        handler: impl Fn(PanZoomDispatch<'_>) -> EventPropagation + 'static,
    ) -> Result<(), InteractionDispatchError> {
        let handler = self.admit(handler)?;
        let lane = self.active_lane()?;
        self.validate_target(&lane, target.lane_id, target.target_id)?;
        let cell = lane
            .pan_zoom_targets
            .borrow()
            .get(&target.target_id)
            .cloned()
            .ok_or(InteractionDispatchError::TargetGone)?;
        let old_handler = cell.replace(Rc::new(handler));
        drop(old_handler);
        Ok(())
    }

    /// Remove a pan-zoom target from future dispatch.
    ///
    /// # Errors
    ///
    /// Returns [`InteractionDispatchError`] when no lane is active, when the
    /// target belongs to a different lane, or when it is already gone.
    pub fn unregister_pan_zoom(
        &self,
        target: PanZoomTarget,
    ) -> Result<(), InteractionDispatchError> {
        let lane = self.active_lane()?;
        self.validate_target(&lane, target.lane_id, target.target_id)?;
        let removed = lane
            .pan_zoom_targets
            .borrow_mut()
            .remove(&target.target_id)
            .ok_or(InteractionDispatchError::TargetGone)?;
        lane.untrack_owner(target.target_id);
        drop(removed);
        Ok(())
    }

    /// Invoke one registered pan-zoom target synchronously.
    ///
    /// # Errors
    ///
    /// Returns [`InteractionDispatchError`] when no lane is active, when the
    /// target belongs to a different lane, or when it is already gone.
    pub fn invoke_pan_zoom_target(
        &self,
        target: PanZoomTarget,
        event: PanZoomDispatch<'_>,
    ) -> Result<EventPropagation, InteractionDispatchError> {
        self.invoke_pan_zoom_target_with_claim(target, event, || {})
    }

    pub(crate) fn invoke_pan_zoom_target_with_claim(
        &self,
        target: PanZoomTarget,
        event: PanZoomDispatch<'_>,
        claimed: impl FnOnce(),
    ) -> Result<EventPropagation, InteractionDispatchError> {
        let lane = self.active_lane()?;
        self.validate_lane(target.lane_id)?;
        let cell = lane
            .pan_zoom_targets
            .borrow()
            .get(&target.target_id)
            .cloned()
            .ok_or(InteractionDispatchError::TargetGone)?;
        let latch = lane.owner_latch(target.target_id);
        if latch.is_closed() {
            return Err(InteractionDispatchError::TargetGone);
        }
        let handler = cell.snapshot();
        Ok(invoke_snapshot(cell, handler, |_cell, handler| {
            let propagation = handler(event);
            if propagation.should_stop() {
                claimed();
            }
            propagation
        }))
    }

    /// Register a smart zoom claim handler in the active owner lane.
    ///
    /// # Errors
    ///
    /// Returns [`InteractionDispatchError`] when no lane is active on this
    /// thread, or when the lane's private identity source is exhausted.
    pub fn register_smart_zoom(
        &self,
        handler: impl Fn(SmartZoomDispatch) -> EventPropagation + 'static,
    ) -> Result<SmartZoomTarget, InteractionDispatchError> {
        let handler = self.admit(handler)?;
        let lane = self.active_lane()?;
        let target_id = TargetId(lane.target_ids.try_next()?);
        self.stamp(&lane, target_id);
        lane.smart_zoom_targets
            .borrow_mut()
            .insert(target_id, Rc::new(SmartZoomCell::new(Rc::new(handler))));
        Ok(SmartZoomTarget {
            lane_id: self.lane_id,
            lane: Rc::downgrade(&lane),
            target_id,
        })
    }

    /// Replace a smart zoom target's current handler without changing
    /// identity.
    ///
    /// # Errors
    ///
    /// Returns [`InteractionDispatchError`] when no lane is active, when the
    /// target belongs to a different lane, or when it is already gone.
    pub fn replace_smart_zoom(
        &self,
        target: SmartZoomTarget,
        handler: impl Fn(SmartZoomDispatch) -> EventPropagation + 'static,
    ) -> Result<(), InteractionDispatchError> {
        let handler = self.admit(handler)?;
        let lane = self.active_lane()?;
        self.validate_target(&lane, target.lane_id, target.target_id)?;
        let cell = lane
            .smart_zoom_targets
            .borrow()
            .get(&target.target_id)
            .cloned()
            .ok_or(InteractionDispatchError::TargetGone)?;
        let old_handler = cell.replace(Rc::new(handler));
        drop(old_handler);
        Ok(())
    }

    /// Remove a smart zoom target from future dispatch.
    ///
    /// # Errors
    ///
    /// Returns [`InteractionDispatchError`] when no lane is active, when the
    /// target belongs to a different lane, or when it is already gone.
    pub fn unregister_smart_zoom(
        &self,
        target: SmartZoomTarget,
    ) -> Result<(), InteractionDispatchError> {
        let lane = self.active_lane()?;
        self.validate_target(&lane, target.lane_id, target.target_id)?;
        let removed = lane
            .smart_zoom_targets
            .borrow_mut()
            .remove(&target.target_id)
            .ok_or(InteractionDispatchError::TargetGone)?;
        lane.untrack_owner(target.target_id);
        drop(removed);
        Ok(())
    }

    /// Invoke one registered smart zoom target synchronously.
    ///
    /// # Errors
    ///
    /// Returns [`InteractionDispatchError`] when no lane is active, when the
    /// target belongs to a different lane, or when it is already gone.
    pub(crate) fn invoke_smart_zoom_target(
        &self,
        target: SmartZoomTarget,
        event: SmartZoomDispatch,
    ) -> Result<EventPropagation, InteractionDispatchError> {
        let lane = self.active_lane()?;
        self.validate_lane(target.lane_id)?;
        let cell = lane
            .smart_zoom_targets
            .borrow()
            .get(&target.target_id)
            .cloned()
            .ok_or(InteractionDispatchError::TargetGone)?;
        let latch = lane.owner_latch(target.target_id);
        if latch.is_closed() {
            return Err(InteractionDispatchError::TargetGone);
        }
        let handler = cell.snapshot();
        Ok(invoke_snapshot(cell, handler, |_cell, handler| {
            handler(event)
        }))
    }

    /// Register a path clipper in the active owner lane.
    pub fn register_path_clipper(
        &self,
        clipper: impl Fn(Size) -> Path + 'static,
    ) -> Result<PathClipTarget, InteractionDispatchError> {
        let clipper = self.admit(clipper)?;
        let lane = self.active_lane()?;
        let target_id = TargetId(lane.target_ids.try_next()?);
        self.stamp(&lane, target_id);
        lane.path_clip_targets
            .borrow_mut()
            .insert(target_id, Rc::new(PathClipCell::new(Rc::new(clipper))));
        Ok(PathClipTarget {
            lane_id: self.lane_id,
            lane: Rc::downgrade(&lane),
            target_id,
        })
    }

    /// Replace a path clipper without changing its data-plane identity.
    pub fn replace_path_clipper(
        &self,
        target: PathClipTarget,
        clipper: impl Fn(Size) -> Path + 'static,
    ) -> Result<(), InteractionDispatchError> {
        let clipper = self.admit(clipper)?;
        let lane = self.active_lane()?;
        self.validate_target(&lane, target.lane_id, target.target_id)?;
        let cell = lane
            .path_clip_targets
            .borrow()
            .get(&target.target_id)
            .cloned()
            .ok_or(InteractionDispatchError::TargetGone)?;
        let old_clipper = cell.replace(Rc::new(clipper));
        drop(old_clipper);
        Ok(())
    }

    /// Remove a path clipper from future resolution.
    pub fn unregister_path_clipper(
        &self,
        target: PathClipTarget,
    ) -> Result<(), InteractionDispatchError> {
        let lane = self.active_lane()?;
        self.validate_target(&lane, target.lane_id, target.target_id)?;
        let removed = lane
            .path_clip_targets
            .borrow_mut()
            .remove(&target.target_id)
            .ok_or(InteractionDispatchError::TargetGone)?;
        lane.untrack_owner(target.target_id);
        drop(removed);
        Ok(())
    }

    /// Ask a registered path clipper for its path, and keep the answer for
    /// [`read_path_clipper`](Self::read_path_clipper).
    pub fn invoke_path_clipper(
        &self,
        target: PathClipTarget,
        size: Size,
    ) -> Result<Path, InteractionDispatchError> {
        Ok(Self::ask_path(self.path_clip_cell(target)?, size))
    }

    /// The path a registered path clipper last gave for `size`; the clipper is
    /// asked when it gave none since it was registered or replaced.
    pub fn read_path_clipper(
        &self,
        target: PathClipTarget,
        size: Size,
    ) -> Result<Path, InteractionDispatchError> {
        let cell = self.path_clip_cell(target)?;
        if let Some(path) = cell.given(size) {
            return Ok(path);
        }
        Ok(Self::ask_path(cell, size))
    }

    fn ask_path(cell: Rc<PathClipCell>, size: Size) -> Path {
        let snapshot = cell.snapshot();
        invoke_snapshot(cell, snapshot, |cell, clipper| cell.ask(clipper, size))
    }

    fn path_clip_cell(
        &self,
        target: PathClipTarget,
    ) -> Result<Rc<PathClipCell>, InteractionDispatchError> {
        let lane = self.active_lane()?;
        self.validate_lane(target.lane_id)?;
        let cell = lane
            .path_clip_targets
            .borrow()
            .get(&target.target_id)
            .cloned()
            .ok_or(InteractionDispatchError::TargetGone)?;
        if lane.owner_latch(target.target_id).is_closed() {
            return Err(InteractionDispatchError::TargetGone);
        }
        Ok(cell)
    }

    /// Register a shader-mask factory in the active owner lane.
    pub fn register_shader_mask(
        &self,
        factory: impl Fn(Rect<f64>) -> Shader + 'static,
    ) -> Result<ShaderMaskTarget, InteractionDispatchError> {
        let factory = self.admit(factory)?;
        let lane = self.active_lane()?;
        let target_id = TargetId(lane.target_ids.try_next()?);
        self.stamp(&lane, target_id);
        lane.shader_mask_targets
            .borrow_mut()
            .insert(target_id, Rc::new(ShaderMaskCell::new(Rc::new(factory))));
        Ok(ShaderMaskTarget {
            lane_id: self.lane_id,
            lane: Rc::downgrade(&lane),
            target_id,
        })
    }

    /// Replace a shader-mask factory without changing its data-plane identity.
    pub fn replace_shader_mask(
        &self,
        target: ShaderMaskTarget,
        factory: impl Fn(Rect<f64>) -> Shader + 'static,
    ) -> Result<(), InteractionDispatchError> {
        let factory = self.admit(factory)?;
        let lane = self.active_lane()?;
        self.validate_target(&lane, target.lane_id, target.target_id)?;
        let cell = lane
            .shader_mask_targets
            .borrow()
            .get(&target.target_id)
            .cloned()
            .ok_or(InteractionDispatchError::TargetGone)?;
        let old_factory = cell.replace(Rc::new(factory));
        drop(old_factory);
        Ok(())
    }

    /// Remove a shader-mask factory from future resolution.
    pub fn unregister_shader_mask(
        &self,
        target: ShaderMaskTarget,
    ) -> Result<(), InteractionDispatchError> {
        let lane = self.active_lane()?;
        self.validate_target(&lane, target.lane_id, target.target_id)?;
        let removed = lane
            .shader_mask_targets
            .borrow_mut()
            .remove(&target.target_id)
            .ok_or(InteractionDispatchError::TargetGone)?;
        lane.untrack_owner(target.target_id);
        drop(removed);
        Ok(())
    }

    /// Invoke a registered shader-mask factory synchronously.
    pub fn invoke_shader_mask(
        &self,
        target: ShaderMaskTarget,
        bounds: Rect<f64>,
    ) -> Result<Shader, InteractionDispatchError> {
        let lane = self.active_lane()?;
        self.validate_lane(target.lane_id)?;
        let cell = lane
            .shader_mask_targets
            .borrow()
            .get(&target.target_id)
            .cloned()
            .ok_or(InteractionDispatchError::TargetGone)?;
        let latch = lane.owner_latch(target.target_id);
        if latch.is_closed() {
            return Err(InteractionDispatchError::TargetGone);
        }
        let factory = cell.snapshot();
        Ok(invoke_snapshot(cell, factory, |_cell, factory| {
            factory(bounds)
        }))
    }

    /// Register an owner-local payload in the active owner lane.
    ///
    /// # Errors
    ///
    /// Returns [`InteractionDispatchError`] when no lane is active on this
    /// thread, or when the lane's private identity source is exhausted.
    pub fn register_local_payload(
        &self,
        payload: Rc<dyn Any>,
    ) -> Result<LocalPayloadTarget, InteractionDispatchError> {
        let payload = self.admit(payload)?;
        let lane = self.active_lane()?;
        let target_id = TargetId(lane.target_ids.try_next()?);
        self.stamp(&lane, target_id);
        lane.payload_targets.borrow_mut().insert(target_id, payload);
        Ok(LocalPayloadTarget {
            lane_id: self.lane_id,
            lane: Rc::downgrade(&lane),
            target_id,
        })
    }

    /// Replace a payload without changing its data-plane identity.
    ///
    /// The previous payload is dropped after the lane's borrow is released,
    /// so its destructor may re-enter this handle.
    ///
    /// # Errors
    ///
    /// Returns [`InteractionDispatchError`] when no lane is active, when the
    /// target belongs to a different lane, or when it is already gone.
    pub fn replace_local_payload(
        &self,
        target: LocalPayloadTarget,
        payload: Rc<dyn Any>,
    ) -> Result<(), InteractionDispatchError> {
        let payload = self.admit(payload)?;
        let lane = self.active_lane()?;
        self.validate_target(&lane, target.lane_id, target.target_id)?;
        let previous = {
            let mut payloads = lane.payload_targets.borrow_mut();
            let slot = payloads
                .get_mut(&target.target_id)
                .ok_or(InteractionDispatchError::TargetGone)?;
            std::mem::replace(slot, payload)
        };
        drop(previous);
        Ok(())
    }

    /// Remove a payload from future resolution.
    ///
    /// A caller that resolved the payload earlier keeps its own strong
    /// reference until it drops it.
    ///
    /// # Errors
    ///
    /// Returns [`InteractionDispatchError`] when no lane is active, when the
    /// target belongs to a different lane, or when it is already gone.
    pub fn unregister_local_payload(
        &self,
        target: LocalPayloadTarget,
    ) -> Result<(), InteractionDispatchError> {
        let lane = self.active_lane()?;
        self.validate_target(&lane, target.lane_id, target.target_id)?;
        let removed = lane
            .payload_targets
            .borrow_mut()
            .remove(&target.target_id)
            .ok_or(InteractionDispatchError::TargetGone)?;
        lane.untrack_owner(target.target_id);
        drop(removed);
        Ok(())
    }

    /// Resolve a payload to a strong owner-local reference.
    ///
    /// # Errors
    ///
    /// Returns [`InteractionDispatchError`] when no lane is active, when the
    /// target belongs to a different lane, or when it is already gone.
    pub fn resolve_local_payload(
        &self,
        target: LocalPayloadTarget,
    ) -> Result<Rc<dyn Any>, InteractionDispatchError> {
        let lane = self.active_lane()?;
        self.validate_lane(target.lane_id)?;
        lane.payload_targets
            .borrow()
            .get(&target.target_id)
            .cloned()
            .ok_or(InteractionDispatchError::TargetGone)
    }

    /// Resolve the target-bearing entries of a hit path into one ordered
    /// owner-local route, capturing each entry's local transform.
    ///
    /// Entries without a pointer target (the majority of render objects) are
    /// skipped silently. A registered-then-removed same-lane target is
    /// reported by its position in `path` and does not suppress live
    /// neighbors. A foreign-lane target rejects the whole request.
    pub fn resolve_pointer_route(
        &self,
        path: &[HitTestEntry],
    ) -> Result<RouteResolution, InteractionDispatchError> {
        let lane = self.active_lane()?;
        for target in path
            .iter()
            .filter_map(|entry| entry.pointer_target.as_ref())
        {
            self.validate_lane(target.lane_id)?;
        }

        let (entries, misses) = {
            let registered = lane.targets.borrow();
            let mut entries = Vec::new();
            let mut misses = Vec::new();
            for (path_index, entry) in path.iter().enumerate() {
                let Some(target) = entry.pointer_target.clone() else {
                    continue;
                };
                if let Some(cell) = registered.get(&target.target_id) {
                    let target_id = target.target_id;
                    entries.push(ResolvedHitEntry {
                        target,
                        owner: lane.owner_latch(target_id),
                        handler_cell: Rc::clone(cell),
                        local_transform: LocalEventTransform::capture_entry(&entry.transform),
                    });
                } else {
                    misses.push(RouteResolutionMiss::TargetGone { path_index });
                }
            }
            (entries, misses)
        };

        let route_id = RouteId(lane.route_ids.try_next()?);
        lane.routes.borrow_mut().insert(
            route_id,
            Rc::new(ResolvedHitRoute {
                entries,
                local_event: Cell::default(),
            }),
        );
        Ok(RouteResolution {
            token: ResolvedRouteToken {
                lane_id: self.lane_id,
                lane: Rc::downgrade(&lane),
                route_id,
            },
            misses,
        })
    }

    /// Invoke an already-resolved pointer route synchronously, leaf-first.
    ///
    /// Every live entry receives its locally transformed event; a per-target
    /// panic is isolated and delivery continues to later entries. The first
    /// captured panic is returned so the caller can perform its mandatory
    /// cleanup before resuming it.
    pub fn invoke_pointer_route(
        &self,
        token: ResolvedRouteToken,
        event: &PointerEvent,
    ) -> Result<FirstPanic, InteractionDispatchError> {
        self.invoke_pointer_route_with_capture(token, event, None)
    }

    pub(crate) fn invoke_pointer_route_with_capture(
        &self,
        token: ResolvedRouteToken,
        event: &PointerEvent,
        capture: Option<&Rc<ContactCapture>>,
    ) -> Result<FirstPanic, InteractionDispatchError> {
        self.invoke_resolved_route(token, event, capture, None)
    }

    /// Deliver `event` to every entry of the route but `excluded`: the
    /// `Cancel(Claimed)` the targets an arena hand-off left behind receive
    /// (ADR-0208 rule 5).
    pub(crate) fn invoke_pointer_route_except(
        &self,
        token: ResolvedRouteToken,
        event: &PointerEvent,
        excluded: PointerTarget,
    ) -> Result<FirstPanic, InteractionDispatchError> {
        self.invoke_resolved_route(token, event, None, Some(excluded))
    }

    fn invoke_resolved_route(
        &self,
        token: ResolvedRouteToken,
        event: &PointerEvent,
        capture: Option<&Rc<ContactCapture>>,
        excluded: Option<PointerTarget>,
    ) -> Result<FirstPanic, InteractionDispatchError> {
        let lane = self.active_lane()?;
        self.validate_lane(token.lane_id)?;
        let route = lane
            .routes
            .borrow()
            .get(&token.route_id)
            .cloned()
            .ok_or(InteractionDispatchError::StaleRoute)?;
        let mut first_panic = route.invoke(event, capture, excluded);
        // A hit callback may release this token re-entrantly, leaving the
        // invocation snapshot as the route's final owner. Keep its entry and
        // HandlerCell destructors in the transaction returned to the binding,
        // rather than unwinding before the root router and arena lifecycle.
        let snapshot_cleanup = caught(|| drop(route));
        keep_first(
            &mut first_panic,
            snapshot_cleanup,
            "resolved pointer route snapshot cleanup",
        );
        Ok(first_panic)
    }

    /// Release a cached route after its pointer sequence completes.
    pub fn release_route(&self, token: ResolvedRouteToken) -> Result<(), InteractionDispatchError> {
        let lane = self.active_lane()?;
        self.validate_lane(token.lane_id)?;
        let removed = lane
            .routes
            .borrow_mut()
            .remove(&token.route_id)
            .ok_or(InteractionDispatchError::StaleRoute)?;
        retire_resolved_route_entries(removed).resume();
        Ok(())
    }

    /// Dispatch an ephemeral pointer event directly along `path` without
    /// inserting or removing a `ResolvedHitRoute` in `lane.routes`.
    pub(super) fn dispatch_ephemeral_pointer(
        &self,
        path: &[HitTestEntry],
        event: &PointerEvent,
    ) -> FirstPanic {
        if !path.iter().any(|entry| entry.pointer_target.is_some()) {
            return FirstPanic::new();
        }
        let lane = match self.active_lane() {
            Ok(lane) => lane,
            Err(error) => {
                tracing::error!(
                    ?error,
                    "pointer dispatch outside an active interaction lane; event not delivered"
                );
                return FirstPanic::new();
            }
        };
        for entry in path {
            if let Some(target) = entry.pointer_target.as_ref()
                && let Err(error) = self.validate_lane(target.lane_id)
            {
                tracing::error!(
                    ?error,
                    "pointer route resolution failed; event not delivered"
                );
                return FirstPanic::new();
            }
        }
        let mut misses: smallvec::SmallVec<[usize; 4]> = smallvec::SmallVec::new();
        let resolved: smallvec::SmallVec<[(Rc<HandlerCell>, LocalEventTransform, OwnerLatch); 8]> = {
            let targets = lane.targets.borrow();
            path.iter()
                .enumerate()
                .filter_map(|(path_index, entry)| {
                    let target = entry.pointer_target.as_ref()?;
                    if let Some(cell) = targets.get(&target.target_id).cloned() {
                        Some((
                            cell,
                            LocalEventTransform::capture_entry(&entry.transform),
                            lane.owner_latch(target.target_id),
                        ))
                    } else {
                        misses.push(path_index);
                        None
                    }
                })
                .collect()
        };
        for path_index in misses {
            tracing::debug!(path_index, "hit path target unregistered before resolution");
        }
        let mut first_panic = FirstPanic::new();
        let mut local_event = LocalEvent::default();
        for (cell, transform, latch) in resolved {
            if !latch.is_closed()
                && cell.hears(event)
                && !matches!(transform, LocalEventTransform::NonInvertible)
            {
                let mut translation_matrix = Matrix4::IDENTITY;
                let heard = match &transform {
                    LocalEventTransform::Offset(offset) => {
                        translation_matrix = Matrix4::translation(offset.dx, offset.dy, 0.0);
                        local_event.localize_offset(event, *offset)
                    }
                    LocalEventTransform::Local(local) => local_event.localize(event, local),
                    LocalEventTransform::Global | LocalEventTransform::NonInvertible => None,
                };
                if !transform.is_local() || heard.is_some() {
                    let handler = cell.snapshot();
                    let dispatch = match heard {
                        Some(local) => {
                            let dispatch = PointerDispatch::new(local, event);
                            match &transform {
                                LocalEventTransform::Offset(_) => {
                                    dispatch.with_root_to_local(&translation_matrix)
                                }
                                LocalEventTransform::Local(matrix) => {
                                    dispatch.with_root_to_local(matrix)
                                }
                                _ => dispatch,
                            }
                        }
                        None => PointerDispatch::at_root(event),
                    };
                    let delivered = caught(|| {
                        handler.deliver(dispatch);
                    });
                    keep_first(&mut first_panic, delivered, "pointer target (ephemeral)");
                    let snapshot_cleanup = caught(|| drop(handler));
                    keep_first(
                        &mut first_panic,
                        snapshot_cleanup,
                        "pointer target snapshot cleanup (ephemeral)",
                    );
                }
            }
            let cell_cleanup = caught(|| drop(cell));
            keep_first(
                &mut first_panic,
                cell_cleanup,
                "pointer target cell cleanup (ephemeral)",
            );
        }
        first_panic
    }

    /// Resolve and invoke a hit path's pointer targets and mouse-hover
    /// regions together, leaf-first, in a single per-entry pass — so a
    /// `Listener` and a nested `MouseRegion` on the same path fire in
    /// hit-test order relative to EACH OTHER (one per-entry loop over the
    /// leaf-first path) instead of two independent full passes over it.
    ///
    /// Used only by the coalesced ephemeral hover-move dispatch
    /// (`GestureBinding::flush_pending_moves_kernel`'s `PendingMove::Hover`
    /// arm). A hover move never has a cached Down route, so unlike
    /// [`resolve_pointer_route`](Self::resolve_pointer_route)/
    /// [`invoke_pointer_route`](Self::invoke_pointer_route) (shared by Down,
    /// cached contact moves, Up, and Cancel), nothing here is stored in
    /// `lane.routes` for later reuse or release — resolution and invocation
    /// both happen in this one call, and every OTHER event kind keeps
    /// dispatching exactly as before.
    ///
    /// Every pointer-target entry is resolved upfront, before any callback
    /// runs — matching the batched route's re-entrancy guarantee: a callback
    /// that unregisters a LATER entry's target mid-walk does not suppress
    /// that later entry, because its handler cell was already captured. A
    /// foreign-lane pointer target aborts the whole dispatch (matching
    /// `resolve_pointer_route`'s `?`-propagated validation); a foreign-lane
    /// or since-unregistered mouse-hover target is skipped and traced
    /// per-entry instead (matching [`resolve_mouse_region`](Self::resolve_mouse_region)'s
    /// existing per-annotation behavior), so one absent region does not drop
    /// its neighbors.
    pub(super) fn dispatch_hover_interleaved(
        &self,
        path: &[HitTestEntry],
        event: &PointerEvent,
    ) -> FirstPanic {
        if !path.iter().any(|entry| {
            entry.pointer_target.is_some() || entry.mouse_tracker_annotation().is_some()
        }) {
            return FirstPanic::new();
        }
        let lane = match self.active_lane() {
            Ok(lane) => lane,
            Err(error) => {
                tracing::error!(
                    ?error,
                    "hover-interleaved dispatch outside an active interaction lane; \
                     event not delivered"
                );
                return FirstPanic::new();
            }
        };
        for entry in path {
            if let Some(target) = entry.pointer_target.as_ref()
                && let Err(error) = self.validate_lane(target.lane_id)
            {
                tracing::error!(
                    ?error,
                    "pointer target from a foreign lane during interleaved hover dispatch; \
                     event not delivered"
                );
                return FirstPanic::new();
            }
        }

        // Mirrors `MouseTracker::dispatch_hover`'s own gate: only a
        // buttons-empty `Move` carries hover semantics (a contact drag is
        // not a hover). Gating resolution (not just invocation) means a
        // non-hover-shaped event never resolves mouse-region callbacks at
        // all.
        let hover_qualifies = matches!(
            event,
            PointerEvent::Move(update) if update.buttons.is_empty()
        );

        // Resolve pointer cells first and drop the `targets` borrow before
        // resolving mouse regions or emitting tracing events, which may reenter
        // the lane.
        struct StagedHoverInterleavedEntry<'a> {
            pointer: Option<(Rc<HandlerCell>, LocalEventTransform, OwnerLatch)>,
            mouse_target: Option<(crate::ids::RegionId, &'a MouseRegionTarget)>,
        }
        let staged: smallvec::SmallVec<[StagedHoverInterleavedEntry<'_>; 8]> = {
            let targets = lane.targets.borrow();
            path.iter()
                .filter_map(|entry| {
                    let pointer = entry.pointer_target.as_ref().and_then(|target| {
                        targets.get(&target.target_id).cloned().map(|cell| {
                            (
                                cell,
                                LocalEventTransform::capture_entry(&entry.transform),
                                lane.owner_latch(target.target_id),
                            )
                        })
                    });
                    let mouse_target = hover_qualifies
                        .then_some(entry.mouse_tracker_annotation())
                        .flatten()
                        .map(|annotation| (annotation.region_id, &annotation.target));
                    (pointer.is_some() || mouse_target.is_some()).then_some(
                        StagedHoverInterleavedEntry {
                            pointer,
                            mouse_target,
                        },
                    )
                })
                .collect()
        };
        let mut seen_regions: smallvec::SmallVec<[crate::ids::RegionId; 8]> =
            smallvec::SmallVec::new();
        let resolved: smallvec::SmallVec<[ResolvedHoverInterleavedEntry; 8]> = staged
            .into_iter()
            .filter_map(|staged| {
                let StagedHoverInterleavedEntry {
                    pointer,
                    mouse_target,
                } = staged;
                let hover_cell = mouse_target.and_then(|(region_id, target)| {
                    if seen_regions.contains(&region_id) {
                        return None;
                    }
                    match self.resolve_mouse_region(target) {
                        Ok((cell, latch)) => {
                            seen_regions.push(region_id);
                            Some((cell, latch))
                        }
                        Err(error) => {
                            tracing::debug!(
                                ?error,
                                "mouse-hover target unavailable during interleaved dispatch"
                            );
                            None
                        }
                    }
                });
                (pointer.is_some() || hover_cell.is_some()).then_some(
                    ResolvedHoverInterleavedEntry {
                        pointer,
                        hover_cell,
                    },
                )
            })
            .collect();

        let pointer = crate::events::pointer_source(event).copied();
        let position = event.position();
        let mut first_panic = FirstPanic::new();
        let mut local_event = LocalEvent::default();
        for entry in resolved {
            if let Some((cell, transform, latch)) = entry.pointer {
                let mut translation_matrix = Matrix4::IDENTITY;
                let heard = match &transform {
                    LocalEventTransform::Offset(offset) => {
                        translation_matrix = Matrix4::translation(offset.dx, offset.dy, 0.0);
                        local_event.localize_offset(event, *offset)
                    }
                    LocalEventTransform::Local(local) => local_event.localize(event, local),
                    LocalEventTransform::Global | LocalEventTransform::NonInvertible => None,
                };
                // An earlier callback may have closed this entry's owner or
                // unregistered this target.
                if !latch.is_closed()
                    && cell.hears(event)
                    && !matches!(transform, LocalEventTransform::NonInvertible)
                    && (!transform.is_local() || heard.is_some())
                {
                    let handler = cell.snapshot();
                    let dispatch = match heard {
                        Some(local) => {
                            let dispatch = PointerDispatch::new(local, event);
                            match &transform {
                                LocalEventTransform::Offset(_) => {
                                    dispatch.with_root_to_local(&translation_matrix)
                                }
                                LocalEventTransform::Local(matrix) => {
                                    dispatch.with_root_to_local(matrix)
                                }
                                _ => dispatch,
                            }
                        }
                        None => PointerDispatch::at_root(event),
                    };
                    let delivered = caught(|| {
                        handler.deliver(dispatch);
                    });
                    keep_first(
                        &mut first_panic,
                        delivered,
                        "pointer target (hover-interleaved)",
                    );
                    // Same re-entrancy care as `ResolvedHitRoute::invoke`: keep
                    // the snapshot's destructor inside this transaction rather
                    // than unwinding before later entries and the caller's
                    // mandatory cleanup run.
                    let snapshot_cleanup = caught(|| drop(handler));
                    keep_first(
                        &mut first_panic,
                        snapshot_cleanup,
                        "pointer target snapshot cleanup (hover-interleaved)",
                    );
                }
                let cell_cleanup = caught(|| drop(cell));
                keep_first(
                    &mut first_panic,
                    cell_cleanup,
                    "pointer target cell cleanup (hover-interleaved)",
                );
            }
            if let Some((cell, latch)) = entry.hover_cell {
                if !latch.is_closed()
                    && let (Some(pointer), Some(position)) = (pointer, position)
                    && let Some(callback) = cell.hover_callback()
                {
                    let delivered = caught(|| callback(pointer, position));
                    keep_first(
                        &mut first_panic,
                        delivered,
                        "mouse hover callback (hover-interleaved)",
                    );
                    let snapshot_cleanup = caught(|| drop(callback));
                    keep_first(
                        &mut first_panic,
                        snapshot_cleanup,
                        "mouse hover snapshot cleanup (hover-interleaved)",
                    );
                }
                MouseRegionCell::retire_with_first_panic(cell, &mut first_panic);
            }
        }
        first_panic
    }
}

impl InteractionLane {
    #[cfg(test)]
    pub(crate) fn pointer_target_count(&self) -> usize {
        self.inner.targets.borrow().len()
    }
}

fn take_targets<T>(targets: &RefCell<FxHashMap<TargetId, T>>, ids: &[TargetId]) -> Vec<T> {
    let mut targets = targets.borrow_mut();
    ids.iter().filter_map(|id| targets.remove(id)).collect()
}

impl fmt::Debug for InteractionDispatchHandle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("InteractionDispatchHandle")
            .finish_non_exhaustive()
    }
}

/// Ask a path clipper target for its path through its owner lane.
///
/// Render objects use this narrow function to keep executable clipper closures
/// out of render storage while still resolving a size-dependent clip path at
/// paint time. The path is kept for [`read_path_clip_target`].
pub fn resolve_path_clip_target(
    target: PathClipTarget,
    size: Size,
) -> Result<Path, InteractionDispatchError> {
    target.lane_handle()?.invoke_path_clipper(target, size)
}

/// The path a path clipper target last gave for `size`, for a hit test and the
/// semantics: they read what the last paint drew, and a pointer that moves over
/// a clip runs its function once and not at each event. The function is asked
/// when it gave no path since it was registered or replaced, or gave it for
/// another size.
///
/// # Errors
///
/// As [`resolve_path_clip_target`]: the lane is not entered, or is gone, or the
/// target is unregistered.
pub fn read_path_clip_target(
    target: PathClipTarget,
    size: Size,
) -> Result<Path, InteractionDispatchError> {
    target.lane_handle()?.read_path_clipper(target, size)
}

/// Resolve a shader-mask target through its owner lane.
///
/// Render objects use this narrow function to keep executable shader factories
/// out of render storage while still resolving a bounds-dependent shader at
/// paint time.
pub fn resolve_shader_mask_target(
    target: ShaderMaskTarget,
    bounds: Rect<f64>,
) -> Result<Shader, InteractionDispatchError> {
    target.lane_handle()?.invoke_shader_mask(target, bounds)
}

/// Resolve an owner-local payload through its owner lane.
///
/// The dispatcher that found `target` in render data or hit-test metadata
/// calls this on the owner thread and downcasts the result to the type the
/// registering widget stored. Holding the returned `Rc` keeps the payload
/// alive past a later unregistration, the same as a resolved pointer route.
///
/// # Errors
///
/// [`InactiveRuntime`](InteractionDispatchError::InactiveRuntime) when `target`'s
/// lane is not entered, [`OwnerGone`](InteractionDispatchError::OwnerGone) once
/// that lane has dropped, and [`TargetGone`](InteractionDispatchError::TargetGone)
/// once the payload was unregistered.
pub fn resolve_local_payload(
    target: LocalPayloadTarget,
) -> Result<Rc<dyn Any>, InteractionDispatchError> {
    target.lane_handle()?.resolve_local_payload(target)
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::rc::Rc;

    use static_assertions::assert_not_impl_any;

    use super::*;
    use crate::events::{PointerKind, make_down_event};
    use flui_foundation::geometry::Offset;

    assert_not_impl_any!(HandlerCell: Send, Sync);
    assert_not_impl_any!(ScrollCell: Send, Sync);
    assert_not_impl_any!(PathClipCell: Send, Sync);
    assert_not_impl_any!(ShaderMaskCell: Send, Sync);
    assert_not_impl_any!(ResolvedHitEntry: Send, Sync);
    assert_not_impl_any!(ResolvedHitRoute: Send, Sync);

    fn event() -> PointerEvent {
        make_down_event(Offset::ZERO, PointerKind::Touch).expect("finite input")
    }

    /// A transform-less hit entry addressing `target`, for resolver tests.
    fn hit_entry(target: PointerTarget) -> HitTestEntry {
        HitTestEntry::new(flui_foundation::RenderId::new(1)).pointer_target(target)
    }

    // Lane isolation matrix: per-target panics and reentrant replacement drops.
    #[test]
    fn invoke_isolates_per_target_panics_and_returns_the_first_payload() {
        let lane = InteractionLane::try_new().expect("lane");
        let handle = lane.dispatch_handle();
        let order = Rc::new(RefCell::new(Vec::new()));
        lane.enter(|| {
            let first_order = Rc::clone(&order);
            let first = handle
                .register_pointer(move |_| first_order.borrow_mut().push(1))
                .expect("register first");
            let panicking = handle
                .register_pointer(|_| panic!("first target panic"))
                .expect("register panicking");
            let also_panicking = handle
                .register_pointer(|_| panic!("second target panic"))
                .expect("register second panicking");
            let last_order = Rc::clone(&order);
            let last = handle
                .register_pointer(move |_| last_order.borrow_mut().push(2))
                .expect("register last");

            let route = handle
                .resolve_pointer_route(&[
                    hit_entry(first),
                    hit_entry(panicking),
                    hit_entry(also_panicking),
                    hit_entry(last),
                ])
                .expect("resolve")
                .token();
            let captured = handle
                .invoke_pointer_route(route, &event())
                .expect("route is live");
            assert!(captured.is_held(), "first panic must be captured");

            // Delivery continued past both panicking targets.
            assert_eq!(&*order.borrow(), &[1, 2]);

            // The captured payload is the FIRST panic, resumable by the owner.
            let resumed = flui_foundation::panic::catch(|| captured.resume())
                .expect_err("resume must propagate the panic");
            let message = resumed
                .payload()
                .downcast_ref::<&str>()
                .copied()
                .expect("panic payload is the original &str");
            assert_eq!(message, "first target panic");
        });
    }

    // Owner-local payload tickets: identity, replacement, removal, ui_runtime
    // checks and lane-drop release, each alone.
    #[test]
    fn resolve_returns_the_registered_payload() {
        let lane = InteractionLane::try_new().expect("lane");
        let handle = lane.dispatch_handle();
        lane.enter(|| {
            let payload: Rc<dyn Any> = Rc::new(7_u32);
            let target = handle
                .register_local_payload(Rc::clone(&payload))
                .expect("register");
            let resolved = resolve_local_payload(target).expect("resolve");
            assert!(Rc::ptr_eq(&resolved, &payload));
        });
    }

    #[test]
    fn replace_keeps_the_ticket_and_swaps_the_payload() {
        let lane = InteractionLane::try_new().expect("lane");
        let handle = lane.dispatch_handle();
        lane.enter(|| {
            let target = handle
                .register_local_payload(Rc::new(1_u32))
                .expect("register");
            handle
                .replace_local_payload(target.clone(), Rc::new(2_u32))
                .expect("replace");
            let resolved = resolve_local_payload(target).expect("resolve");
            assert_eq!(resolved.downcast_ref::<u32>(), Some(&2));
        });
    }

    #[test]
    fn an_unregistered_payload_is_target_gone() {
        let lane = InteractionLane::try_new().expect("lane");
        let handle = lane.dispatch_handle();
        lane.enter(|| {
            let target = handle
                .register_local_payload(Rc::new(()))
                .expect("register");
            handle
                .unregister_local_payload(target.clone())
                .expect("unregister");
            assert_eq!(
                resolve_local_payload(target.clone()).err(),
                Some(InteractionDispatchError::TargetGone)
            );
            assert_eq!(
                handle.replace_local_payload(target, Rc::new(())).err(),
                Some(InteractionDispatchError::TargetGone)
            );
        });
    }

    #[test]
    fn resolving_outside_any_lane_is_inactive_ui_runtime() {
        let lane = InteractionLane::try_new().expect("lane");
        let handle = lane.dispatch_handle();
        let target = lane.enter(|| {
            handle
                .register_local_payload(Rc::new(()))
                .expect("register")
        });
        assert_eq!(
            resolve_local_payload(target).err(),
            Some(InteractionDispatchError::InactiveRuntime)
        );
    }

    #[test]
    fn another_lanes_ticket_is_wrong_ui_runtime() {
        let first = InteractionLane::try_new().expect("first lane");
        let second = InteractionLane::try_new().expect("second lane");
        let first_handle = first.dispatch_handle();
        let second_handle = second.dispatch_handle();
        let target = first.enter(|| {
            first_handle
                .register_local_payload(Rc::new(()))
                .expect("register")
        });
        second.enter(|| {
            assert_eq!(
                second_handle.resolve_local_payload(target.clone()).err(),
                Some(InteractionDispatchError::WrongRuntime)
            );
            assert_eq!(
                resolve_local_payload(target).err(),
                Some(InteractionDispatchError::InactiveRuntime)
            );
        });
    }

    #[test]
    fn dropping_the_lane_releases_its_payloads() {
        let lane = InteractionLane::try_new().expect("lane");
        let handle = lane.dispatch_handle();
        let payload: Rc<dyn Any> = Rc::new(3_u32);
        let weak = Rc::downgrade(&payload);
        lane.enter(|| {
            let _target = handle.register_local_payload(payload).expect("register");
        });
        assert!(weak.upgrade().is_some(), "the lane holds the payload");
        drop(lane);
        assert!(weak.upgrade().is_none(), "the lane released it on drop");
    }

    struct ReentrantReplacementDropProbe {
        handle: InteractionDispatchHandle,
        completed: Rc<Cell<bool>>,
    }

    impl Drop for ReentrantReplacementDropProbe {
        fn drop(&mut self) {
            let nested_target = self
                .handle
                .register_pointer(|_| {})
                .expect("replacement drop may register through the public handle");
            self.handle
                .unregister_pointer(nested_target)
                .expect("replacement drop may unregister through the public handle");
            self.completed.set(true);
        }
    }

    #[test]
    fn replacement_drop_can_reenter_public_registration_api() {
        let lane = InteractionLane::try_new().expect("lane");
        let handle = lane.dispatch_handle();
        let completed = Rc::new(Cell::new(false));
        lane.enter(|| {
            let probe = ReentrantReplacementDropProbe {
                handle: handle.clone(),
                completed: Rc::clone(&completed),
            };
            let target = handle
                .register_pointer(move |_| {
                    let _keep_probe_alive = &probe;
                })
                .expect("register probe");

            handle
                .replace_pointer(target, |_| {})
                .expect("replace probe handler");
            assert!(completed.get());
        });
    }

    #[test]
    fn retire_proxy_marks_pointer_retired_for_resolved_routes() {
        let lane = InteractionLane::try_new().expect("lane");
        let handle = lane.dispatch_handle();
        let moves = Rc::new(Cell::new(0_u32));
        let moves_cb = Rc::clone(&moves);
        let move_event = crate::events::make_move_event_for_id(
            crate::ids::PointerId::try_from(1).expect("pid"),
            Offset::new(10.0, 10.0),
            crate::events::PointerKind::Touch,
        )
        .expect("move");

        lane.enter(|| {
            let target = handle
                .register_pointer(move |dispatch| {
                    if matches!(dispatch.local, PointerEvent::Move(_)) {
                        moves_cb.set(moves_cb.get() + 1);
                    }
                })
                .expect("register proxy");
            let route = handle
                .resolve_pointer_route(&[HitTestEntry::new(flui_foundation::RenderId::new(1))
                    .pointer_target(target.clone())])
                .expect("resolve route")
                .token();
            target.retire_proxy();
            handle
                .invoke_pointer_route(route, &move_event)
                .expect("invoke route")
                .resume();
        });
        assert_eq!(
            moves.get(),
            0,
            "retire_proxy must mark the handler retired so resolved routes skip Move"
        );
    }
}
