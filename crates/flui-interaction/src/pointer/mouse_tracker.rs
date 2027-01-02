//! Mouse tracking for hover, enter, and exit events.
//!
//! Hardware identity keys state when reported; otherwise the contact identity
//! keys a separate fallback namespace. Callbacks receive the complete source
//! [`PointerSource`], preserving that distinction without a sentinel device.
//!
//! The tracker owns per-device enter/exit/cursor state, gated to
//! `Mouse | Pen`. `MouseRegion::on_hover` is deliberately
//! **not** part of that device state machine, and has no device-kind gate:
//! it fires for any hover-shaped move reaching a hit-test target.
//! Executable region callbacks do not live in render objects or hit-test
//! entries either way: hit testing contributes a data-only
//! [`MouseRegionTarget`], resolved through the active owner-local
//! [`InteractionLane`](super::InteractionLane).
//!
//! [`MouseTracker::dispatch_hover`] is the self-contained, directly testable
//! form of that resolve-and-invoke step and remains public for exactly that.
//! Production `GestureBinding` delivery does NOT call it: a `Listener` and a
//! nested `MouseRegion` must fire in hit-test order relative to each other
//! (one per-entry loop over the leaf-first hit path), so the binding instead
//! resolves and invokes
//! pointer targets and mouse-hover regions together in one per-entry walk
//! (`InteractionDispatchHandle::dispatch_hover_interleaved`,
//! `routing/interaction_lane.rs`) — calling `dispatch_hover` as its own
//! separate full pass would deliver every ordinary pointer target before
//! every region regardless of which is actually the hit path's leaf. Both
//! paths apply the identical gate (a buttons-empty `Move`) and read the same
//! lane state; they exist because Rust's ownership boundary makes "resolve
//! once, deliver in one interleaved order" and "a small function that just
//! does hover" different call shapes, not because the underlying contract
//! differs.

use crate::containment::keep_first;
use std::{cell::RefCell, num::NonZeroU64, rc::Rc};

use flui_foundation::{IdMint, ShortSort as _, geometry::Offset};
use rustc_hash::FxHashMap;
use smallvec::SmallVec;

pub use super::interaction_lane::{
    MouseEnterCallback, MouseExitCallback, MouseHoverCallback, MouseRegionTarget,
};
use super::{HitRevision, HitTestResult, OwnerLatch};
use crate::containment::{FirstPanic, caught};
use crate::{
    events::{Cursor, CursorIcon, PointerEvent, PointerKind, PointerSource},
    ids::{InputSurface, RegionId},
    pointer::interaction_lane::MouseRegionCell,
};

/// Device ID type (re-exported from events).
pub use crate::events::DeviceId;

/// What the window shows where no region asks for a cursor: the system's
/// arrow.
const ARROW: Cursor = Cursor::Icon(CursorIcon::Default);

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
enum SourceKey {
    KnownDevice(DeviceId),
    FallbackContact(crate::ids::PointerId),
}

impl SourceKey {
    fn from_pointer(pointer: &PointerSource) -> Self {
        pointer
            .device
            .map_or(Self::FallbackContact(pointer.id), Self::KnownDevice)
    }
}

/// Hover state is per source on each surface: a device hovering an embedded
/// surface and the window around it holds two independent region sets.
type TrackedSource = (InputSurface, SourceKey);

/// A region as one surface knows it: two surfaces' trees may reuse a render
/// id for different regions.
type SurfaceRegion = (InputSurface, RegionId);

/// The regions a source hovers, most specific first. Hover paths are short,
/// so membership is a linear scan of inline storage.
type RegionOrder = SmallVec<[RegionId; 8]>;

/// The number of one admission: what a probe or a publication names the state it was taken from
/// by, so that newer work is told from it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Observation(u64);

impl Observation {
    /// Counts one further and answers the new number.
    fn next(&mut self) -> Self {
        self.0 = self.0.wrapping_add(1);
        *self
    }
}

/// One ambient probe: the source, its metadata and position, and the
/// observation its result may commit against.
type Probe = (TrackedSource, PointerSource, Offset<f64>, Observation);

/// Annotations a transition no longer needs, retired after its callbacks.
type Retired = SmallVec<[ResolvedMouseTrackerAnnotation; 2]>;

/// How a pointer move participates in the mouse-region protocol.
///
/// Both variants refresh enter/exit/cursor state from a fresh hit test.
/// Neither invokes `MouseRegion::on_hover` — see
/// [`MouseTracker::dispatch_hover`] for that, which does not take a `kind`
/// because it derives the hover/contact distinction from the event itself
/// (an empty-buttons `Move`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[expect(
    clippy::exhaustive_enums,
    reason = "motion is with or without a pressed contact"
)]
pub enum PointerMotionKind {
    /// Motion without an active Down sequence.
    Hover,
    /// Motion inside an active Down-to-Up sequence.
    Contact,
}

/// Owner-local annotation for a mouse-sensitive render region.
///
/// Carries the region's render identity and weak lane target; the executable
/// callbacks stay in the interaction lane and are resolved while the owner lane
/// is active.
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct MouseTrackerAnnotation {
    /// Unique render-region ID for diffing previous and current hover state.
    pub region_id: RegionId,
    /// Owner-local callback target for this region.
    pub target: MouseRegionTarget,
}

impl std::fmt::Debug for MouseTrackerAnnotation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MouseTrackerAnnotation")
            .field("region_id", &self.region_id)
            .field("target", &self.target)
            .finish_non_exhaustive()
    }
}

impl MouseTrackerAnnotation {
    /// Creates a data-only annotation for `region_id`.
    #[must_use]
    pub const fn new(region_id: RegionId, target: MouseRegionTarget) -> Self {
        Self { region_id, target }
    }
}

struct ResolvedMouseTrackerAnnotation {
    /// The lane target the cell was resolved for.
    target: MouseRegionTarget,
    cell: Option<Rc<MouseRegionCell>>,
    /// The region owner's terminal latch, carried into every callback snapshot.
    latch: OwnerLatch,
}

impl ResolvedMouseTrackerAnnotation {
    /// Whether `other` resolved the same registration: replacing one with the
    /// other changes nothing, so the stored one stays.
    fn is_same(&self, other: &Self) -> bool {
        self.target == other.target
            && match (&self.cell, &other.cell) {
                (Some(own), Some(other)) => Rc::ptr_eq(own, other),
                _ => false,
            }
    }

    fn on_enter(&self) -> Option<Latched<MouseEnterCallback>> {
        self.cell
            .as_ref()?
            .snapshot()
            .on_enter
            .map(|callback| (callback, self.latch.clone()))
    }

    fn on_exit(&self) -> Option<Latched<MouseExitCallback>> {
        self.cell
            .as_ref()?
            .snapshot()
            .on_exit
            .map(|callback| (callback, self.latch.clone()))
    }

    fn on_hover(&self) -> Option<Latched<MouseHoverCallback>> {
        self.cell
            .as_ref()?
            .snapshot()
            .on_hover
            .map(|callback| (callback, self.latch.clone()))
    }

    fn retire_for_close(mut self, failure: &mut crate::close::ClosePanic) {
        if let Some(cell) = self.cell.take() {
            MouseRegionCell::retire(cell, failure);
        }
        failure.retire(self);
    }
}

impl Drop for ResolvedMouseTrackerAnnotation {
    fn drop(&mut self) {
        if let Some(cell) = self.cell.take() {
            let mut failure = crate::close::ClosePanic::new();
            MouseRegionCell::retire(cell, &mut failure);
            failure.finish();
        }
    }
}

/// A callback snapshot and the terminal latch of the owner that registered it.
type Latched<C> = (C, OwnerLatch);

/// State for a single mouse device.
#[derive(Debug, Clone)]
struct DeviceState {
    /// Authority retained by ambient probes across their reentrant hit-test call.
    observation: Observation,
    /// Latest source metadata for callbacks.
    pointer: PointerSource,
    /// Last known position.
    last_position: Offset<f64>,
    /// Hit-test order of regions currently under this device.
    active_order: RegionOrder,
    /// The cursor the regions under this device ask for.
    current_cursor: Cursor,
    /// Whether the device's pointer is inside the hosting window. Cleared by
    /// the window-leave sweep, restored by any subsequent motion — while
    /// false, ambient re-hit-testing (`refresh_devices`) must skip the
    /// device, or the frame requested right after a sweep would re-enter the
    /// regions at the stale last-known position and undo the sweep.
    inside_window: bool,
}

impl DeviceState {
    fn new(pointer: PointerSource, position: Offset<f64>, observation: Observation) -> Self {
        Self {
            observation,
            pointer,
            last_position: position,
            active_order: RegionOrder::new(),
            current_cursor: ARROW,
            inside_window: true,
        }
    }
}

/// Owner-local mouse tracker.
///
/// The tracker is intentionally `!Send + !Sync` under ADR-0027: it invokes
/// owner-plane callbacks and stores `Rc` handles into the interaction lane.
#[derive(Clone)]
pub struct MouseTracker {
    inner: Rc<RefCell<MouseTrackerInner>>,
}

impl std::fmt::Debug for MouseTracker {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MouseTracker").finish_non_exhaustive()
    }
}

/// Callback for cursor changes with the source's actual contact and optional
/// hardware identity: the cursor the window is to show now, an icon, an image
/// or none, as the hovered region asked for it.
pub type CursorChangeCallback = Rc<CursorChange>;

/// What a [`CursorChangeCallback`] calls: the source whose motion moved the
/// cursor, and the cursor the window is to show.
pub type CursorChange = dyn Fn(PointerSource, &Cursor) + 'static;

struct CursorPublication {
    observation: Observation,
    published: Cursor,
    pending: bool,
    in_flight: SmallVec<[CursorFlight; 1]>,
}

impl Default for CursorPublication {
    fn default() -> Self {
        Self {
            observation: Observation(0),
            published: ARROW,
            pending: false,
            in_flight: SmallVec::new(),
        }
    }
}

struct CursorFlight {
    observation: Observation,
    callback: std::rc::Weak<CursorChange>,
    cursor: Cursor,
}

impl CursorPublication {
    fn observe(&mut self, cursor: &Cursor) -> Observation {
        // A newer publication, so that a callback of the one before settles nothing of it.
        self.pending |= self.published != *cursor;
        self.observation.next()
    }
}

#[derive(Default)]
enum CursorOwner {
    #[default]
    Unobserved,
    Physical(InputSurface, PointerSource),
    Removed(PointerSource),
}

impl CursorOwner {
    fn physical_source(&self) -> Option<TrackedSource> {
        match self {
            Self::Physical(surface, pointer) => Some((*surface, SourceKey::from_pointer(pointer))),
            _ => None,
        }
    }
}

/// What one source's hover transition owes its callbacks.
struct Transition {
    enter_callbacks: SmallVec<[Latched<MouseEnterCallback>; 4]>,
    exit_callbacks: SmallVec<[Latched<MouseExitCallback>; 4]>,
    retired: Retired,
}

struct MouseTrackerInner {
    closed: bool,
    close_mode: crate::close::CloseTombstone,
    /// State for each reported hardware device or fallback contact, per surface.
    devices: FxHashMap<TrackedSource, DeviceState>,
    /// Last resolved annotations by surface and region.
    ///
    /// Entries stay here until their exit callback has been collected: the
    /// previous map is replaced only after it has been diffed against the
    /// fresh one.
    annotations: FxHashMap<SurfaceRegion, ResolvedMouseTrackerAnnotation>,
    /// Whether any mouse is connected.
    mouse_connected: bool,
    /// Callback for cursor changes.
    cursor_change_callback: Option<CursorChangeCallback>,
    cursor_publication: CursorPublication,
    cursor_owner: CursorOwner,
    /// The cursor a drag shows whatever is hovered, with the token of the
    /// [`CursorOverride`] that set it.
    cursor_override: Option<(NonZeroU64, CursorIcon)>,
    /// Issues override tokens; once exhausted, overrides are inert.
    override_tokens: IdMint<NonZeroU64>,
    /// The revision the last refresh hit-tested every device under, while the hover it
    /// committed still stands for every device: `None` once a source moves, a device
    /// appears, an annotation is registered or dropped, or a refresh's hit test fails. See
    /// [`MouseTracker::refresh_devices`].
    refreshed_at: Option<HitRevision>,
    /// Whether hover unfroze since the last ambient refresh and still owes a
    /// frame pass even if no pointer moved further.
    refresh_pending: bool,
    /// Numbers the admissions of every device, a returning one included.
    observations: Observation,
}

impl MouseTrackerInner {
    /// What the window shows for `resolved`, the hovered regions' cursor: an
    /// override wins while it is held.
    fn shown(&self, resolved: &Cursor) -> Cursor {
        self.cursor_override
            .map_or_else(|| resolved.clone(), |(_, icon)| Cursor::Icon(icon))
    }

    /// The cursor the hovered regions ask for, for the source that last moved.
    fn resolved(&self) -> &Cursor {
        self.cursor_owner
            .physical_source()
            .and_then(|source| self.devices.get(&source))
            .map_or(&ARROW, |state| &state.current_cursor)
    }

    /// Whether any source on `surface` hovers `region`.
    fn is_held(&self, (surface, region): SurfaceRegion) -> bool {
        self.devices
            .iter()
            .any(|((on, _), state)| *on == surface && state.active_order.contains(&region))
    }

    /// Commit `resolved` as what `source` hovers now: annotations it newly
    /// meets are stored (an unchanged registration keeps its stored one), the
    /// regions it entered and left are diffed against its previous order, and
    /// the regions no source hovers any more are released.
    fn commit_hover(
        &mut self,
        source: TrackedSource,
        resolved: ResolvedHitAnnotations,
        cursor: Cursor,
    ) -> Transition {
        let surface = source.0;
        let mut retired = Retired::new();
        let mut order = RegionOrder::new();
        for (region, fresh) in resolved {
            order.push(region);
            match self.annotations.get(&(surface, region)) {
                // The stored annotation names the same cell: dropping the
                // fresh clone releases a reference count and runs no code.
                Some(stored) if stored.is_same(&fresh) => drop(fresh),
                _ => {
                    if let Some(previous) = self.annotations.insert((surface, region), fresh) {
                        retired.push(previous);
                    }
                }
            }
        }
        let state = self
            .devices
            .get_mut(&source)
            .expect("BUG: a hover commit names a tracked source");
        if state.active_order.as_slice() == order.as_slice() {
            state.current_cursor = cursor;
            return Transition {
                enter_callbacks: SmallVec::new(),
                exit_callbacks: SmallVec::new(),
                retired,
            };
        }
        let entered: RegionOrder = order
            .iter()
            .rev()
            .filter(|region| !state.active_order.contains(region))
            .copied()
            .collect();
        let exited: RegionOrder = state
            .active_order
            .iter()
            .filter(|region| !order.contains(region))
            .copied()
            .collect();
        state.active_order = order;
        state.current_cursor = cursor;

        let enter_callbacks = entered
            .iter()
            .filter_map(|region| {
                self.annotations
                    .get(&(surface, *region))
                    .and_then(ResolvedMouseTrackerAnnotation::on_enter)
            })
            .collect();
        let exit_callbacks = exited
            .iter()
            .filter_map(|region| {
                self.annotations
                    .get(&(surface, *region))
                    .and_then(ResolvedMouseTrackerAnnotation::on_exit)
            })
            .collect();
        for region in exited {
            if !self.is_held((surface, region))
                && let Some(annotation) = self.annotations.remove(&(surface, region))
            {
                retired.push(annotation);
            }
        }
        Transition {
            enter_callbacks,
            exit_callbacks,
            retired,
        }
    }

    /// The exits `state` owes the regions it hovers on `surface`, most
    /// specific first.
    fn exits_of(
        &self,
        surface: InputSurface,
        state: &DeviceState,
    ) -> SmallVec<[Latched<MouseExitCallback>; 4]> {
        state
            .active_order
            .iter()
            .filter_map(|region| {
                self.annotations
                    .get(&(surface, *region))
                    .and_then(ResolvedMouseTrackerAnnotation::on_exit)
            })
            .collect()
    }

    /// Release every annotation no tracked source hovers.
    fn take_unheld(&mut self) -> Retired {
        let mut unheld: SmallVec<[SurfaceRegion; 4]> = self
            .annotations
            .keys()
            .copied()
            .filter(|key| !self.is_held(*key))
            .collect();
        unheld.sort_short();
        unheld
            .into_iter()
            .filter_map(|key| self.annotations.remove(&key))
            .collect()
    }

    /// Hand the cursor back to the arrow when `source` owned it.
    fn release_cursor_of(&mut self, source: TrackedSource) {
        if self.cursor_owner.physical_source() == Some(source)
            && let CursorOwner::Physical(_, pointer) = self.cursor_owner
        {
            self.cursor_owner = CursorOwner::Removed(pointer);
            self.cursor_publication.pending |= self.cursor_publication.published != ARROW;
        }
    }

    /// Forget the sources `leaving` selects, building the exits each owes, then
    /// release the regions no remaining source hovers. Exits and releases run
    /// after the caller drops the borrow, exits first.
    fn remove_sources(
        &mut self,
        tracker: &Rc<RefCell<Self>>,
        leaving: impl Fn(&TrackedSource) -> bool,
    ) -> (SmallVec<[DeviceWork; 1]>, Retired) {
        let mut keys: SmallVec<[TrackedSource; 2]> = self
            .devices
            .keys()
            .copied()
            .filter(|key| leaving(key))
            .collect();
        keys.sort_short();
        let mut works: SmallVec<[DeviceWork; 1]> = SmallVec::new();
        for key in keys {
            let state = self
                .devices
                .remove(&key)
                .expect("BUG: a collected source is tracked");
            self.release_cursor_of(key);
            if state.active_order.is_empty() {
                continue;
            }
            let exit_callbacks = self.exits_of(key.0, &state);
            works.push(DeviceWork::exits(
                tracker,
                state.pointer,
                state.last_position,
                exit_callbacks,
            ));
        }
        self.mouse_connected = self
            .devices
            .values()
            .any(|state| state.pointer.kind == PointerKind::Mouse);
        (works, self.take_unheld())
    }
}

/// A [`MouseTracker`] reached without keeping it alive.
#[derive(Clone)]
pub(crate) struct WeakMouseTracker(std::rc::Weak<RefCell<MouseTrackerInner>>);

impl WeakMouseTracker {
    /// The tracker, while it lives.
    pub(crate) fn upgrade(&self) -> Option<MouseTracker> {
        self.0.upgrade().map(|inner| MouseTracker { inner })
    }
}

/// A cursor shown on the window whatever is hovered, while it is held: what a
/// drag shows as it moves (ADR-0211). Dropping it gives the window back to the
/// hovered regions.
///
/// One override is in force at a time; a newer one replaces an older one,
/// which then changes nothing when it is set or dropped.
pub(crate) struct CursorOverride {
    tracker: std::rc::Weak<RefCell<MouseTrackerInner>>,
    /// `None` when the tracker had no token left to issue: the override
    /// shows nothing and clears nothing.
    token: Option<NonZeroU64>,
    pointer: PointerSource,
}

impl CursorOverride {
    /// Show `cursor` instead if this override is still the one in force;
    /// returns `false` once another override superseded or cleared it.
    pub(crate) fn set(&self, cursor: CursorIcon) -> bool {
        let Some(tracker) = self.tracker.upgrade() else {
            return false;
        };
        {
            let mut inner = tracker.borrow_mut();
            match &mut inner.cursor_override {
                Some((token, shown)) if Some(*token) == self.token => *shown = cursor,
                _ => return false,
            }
        }
        publish_shown(&tracker, self.pointer);
        true
    }

    /// Whether this override's token is still the active override on its tracker.
    pub(crate) fn is_current(&self) -> bool {
        let Some(tracker) = self.tracker.upgrade() else {
            return false;
        };
        tracker
            .borrow()
            .cursor_override
            .is_some_and(|(token, _)| Some(token) == self.token)
    }

    /// Clear this override if it is still the one in force and restore the
    /// window cursor. Idempotent: a later release or drop changes nothing.
    pub(crate) fn release(&self) {
        let Some(tracker) = self.tracker.upgrade() else {
            return;
        };
        let panicking = std::thread::panicking();
        {
            let mut inner = tracker.borrow_mut();
            if inner
                .cursor_override
                .is_none_or(|(token, _)| Some(token) != self.token)
            {
                return;
            }
            inner.cursor_override = None;
            if panicking {
                let shown = inner.shown(inner.resolved());
                if inner.cursor_publication.published != shown {
                    inner.cursor_publication.pending = true;
                    if matches!(inner.cursor_owner, CursorOwner::Unobserved) {
                        inner.cursor_owner = CursorOwner::Removed(self.pointer);
                    }
                }
            }
        }
        if !panicking {
            publish_shown(&tracker, self.pointer);
        }
    }
}

impl Drop for CursorOverride {
    fn drop(&mut self) {
        self.release();
    }
}

/// Publish what the window should show now, through the cursor callback, as a
/// device's motion does.
fn publish_shown(tracker: &Rc<RefCell<MouseTrackerInner>>, pointer: PointerSource) {
    let work = {
        let mut inner = tracker.borrow_mut();
        if inner.closed {
            return;
        }
        let shown = inner.shown(inner.resolved());
        DeviceWork::cursor(
            tracker,
            pointer,
            inner.cursor_publication.observe(&shown),
            shown,
        )
    };
    let mut failure = crate::close::ClosePanic::new();
    work.invoke(&mut failure);
    failure.finish();
}

impl MouseTracker {
    /// Creates a new owner-local mouse tracker.
    pub fn new() -> Self {
        Self {
            inner: Rc::new(RefCell::new(MouseTrackerInner {
                closed: false,
                close_mode: crate::close::CloseTombstone::default(),
                devices: FxHashMap::default(),
                annotations: FxHashMap::default(),
                mouse_connected: false,
                cursor_change_callback: None,
                cursor_publication: CursorPublication::default(),
                cursor_owner: CursorOwner::Unobserved,
                cursor_override: None,
                override_tokens: IdMint::new(),
                refreshed_at: None,
                refresh_pending: false,
                observations: Observation(0),
            })),
        }
    }

    /// Show `cursor` on the window whatever is hovered, until the returned
    /// override is dropped; `pointer` is the source the publication names.
    /// A newer override replaces this one.
    pub(crate) fn override_cursor(
        &self,
        pointer: PointerSource,
        cursor: CursorIcon,
    ) -> CursorOverride {
        let token = {
            let mut inner = self.inner.borrow_mut();
            let token = inner.override_tokens.next().ok();
            if let Some(token) = token
                && !inner.closed
            {
                inner.cursor_override = Some((token, cursor));
            }
            token
        };
        // Construct the guard before `publish_shown` so a panicking cursor
        // callback rolls back `cursor_override` on unwind instead of leaking it.
        let guard = CursorOverride {
            tracker: Rc::downgrade(&self.inner),
            token,
            pointer,
        };
        publish_shown(&self.inner, pointer);
        guard
    }

    /// A handle that reaches this tracker without keeping it alive.
    pub(crate) fn downgrade(&self) -> WeakMouseTracker {
        WeakMouseTracker(Rc::downgrade(&self.inner))
    }

    /// Registers a mouse region annotation on the window.
    ///
    /// Production normally resolves annotations from hit-test results. This
    /// method exists for lower-level tests and embedders that manually manage
    /// annotations; it succeeds only while the matching interaction lane is
    /// active.
    pub fn register_annotation(&self, annotation: MouseTrackerAnnotation) {
        if self.inner.borrow().closed {
            return;
        }
        let region_id = annotation.region_id;
        if let Some(resolved) = resolve_annotation(&annotation) {
            let outgoing = {
                let mut inner = self.inner.borrow_mut();
                inner.refreshed_at = None;
                inner
                    .annotations
                    .insert((InputSurface::Window, region_id), resolved)
            };
            let mut failure = crate::close::ClosePanic::new();
            failure.retire(outgoing);
            failure.finish();
        }
    }

    /// Unregisters a mouse region annotation, on every surface, and removes it
    /// from active device state.
    pub fn unregister_annotation(&self, region_id: RegionId) {
        let outgoing: Retired = {
            let mut inner = self.inner.borrow_mut();
            // A region dropped from a device's order while still on its hit path is entered
            // again by the next refresh, whatever revision that refresh is told.
            inner.refreshed_at = None;
            for state in inner.devices.values_mut() {
                state.active_order.retain(|id| *id != region_id);
            }
            let mut keys: SmallVec<[SurfaceRegion; 2]> = inner
                .annotations
                .keys()
                .copied()
                .filter(|(_, region)| *region == region_id)
                .collect();
            keys.sort_short();
            keys.into_iter()
                .filter_map(|key| inner.annotations.remove(&key))
                .collect()
        };
        let mut failure = crate::close::ClosePanic::new();
        for annotation in outgoing {
            failure.retire(annotation);
        }
        failure.finish();
    }

    /// Removes a pointing device and all hover state associated with it, on
    /// every surface: each region it hovered hears its exit, and the cursor
    /// it owned goes back to the arrow.
    pub fn remove_device(&self, device_id: DeviceId) {
        let removed = SourceKey::KnownDevice(device_id);
        self.remove_sources(|(_, source)| *source == removed);
    }

    /// The source `pointer` left `surface`: a pen lifted out of range, a
    /// mouse's own `Leave`. It exits every region it hovered there and is
    /// forgotten; leaving the window leaves every surface embedded in it, and no popup of it.
    pub(crate) fn dispatch_source_left(&self, surface: InputSurface, pointer: &PointerSource) {
        let source = SourceKey::from_pointer(pointer);
        self.remove_sources(|(on, key)| {
            *key == source
                && (*on == surface || (surface == InputSurface::Window && on.is_left_with_window()))
        });
    }

    /// Every source on `surface` leaves it: each exits every region it
    /// hovered there and is forgotten, as [`dispatch_source_left`](Self::dispatch_source_left)
    /// forgets one. An embedded surface that stops showing the subtree its
    /// sources hovered ends their hover this way; the refresh after a frame
    /// then probes none of them, and their next motion enters afresh.
    pub(crate) fn dispatch_surface_left(&self, surface: InputSurface) {
        self.remove_sources(|(on, _)| *on == surface);
    }

    fn remove_sources(&self, leaving: impl Fn(&TrackedSource) -> bool) {
        let (works, retired) = {
            let mut inner = self.inner.borrow_mut();
            if inner.closed {
                return;
            }
            inner.remove_sources(&self.inner, leaving)
        };
        self.finish_departure(works, retired);
    }

    /// Deliver a departure's exits, then release the regions it left
    /// unheld, then publish the arrow if the cursor's owner left.
    fn finish_departure(&self, works: SmallVec<[DeviceWork; 1]>, retired: Retired) {
        let mut failure = crate::close::ClosePanic::new();
        for work in works {
            work.invoke(&mut failure);
        }
        for annotation in retired {
            failure.retire(annotation);
        }
        if let Some(work) = self.fallback_cursor_work() {
            work.invoke(&mut failure);
        }
        failure.finish();
    }

    fn fallback_cursor_work(&self) -> Option<DeviceWork> {
        let mut inner = self.inner.borrow_mut();
        let CursorOwner::Removed(pointer) = inner.cursor_owner else {
            return None;
        };
        if inner.closed || !inner.cursor_publication.pending {
            return None;
        }
        let shown = inner.shown(&ARROW);
        Some(DeviceWork::cursor(
            &self.inner,
            pointer,
            inner.cursor_publication.observe(&shown),
            shown,
        ))
    }

    /// Fires exit callbacks for every region every device currently hovers but on a popup,
    /// clears that hover state, and resets the cursor — the cursor has left
    /// the window, so nothing in it is hovered any more.
    ///
    /// The window-leave signal is not a pointer remove event, so it calls this
    /// directly. Without it, a widget hovered at the moment the cursor
    /// crosses the window edge keeps its hover visuals forever and
    /// `MouseRegion::on_exit` never fires.
    ///
    /// Device registrations survive (the pointer will come back); only the
    /// hover/cursor state is swept, and the regions it held are released.
    /// Calling with nothing hovered is a no-op. Per-callback panics are
    /// isolated exactly like a motion update's: the first is resumed after
    /// every callback ran.
    pub fn dispatch_window_left(&self) {
        let (sweeps, retired) = {
            let mut inner = self.inner.borrow_mut();
            if inner.closed {
                return;
            }
            let inner = &mut *inner;
            if let CursorOwner::Physical(surface, pointer) = inner.cursor_owner
                && surface.is_left_with_window()
            {
                inner.cursor_owner = CursorOwner::Removed(pointer);
                inner.cursor_publication.pending |= inner.cursor_publication.published != ARROW;
            }
            let mut sweeps: SmallVec<[DeviceWork; 1]> = SmallVec::new();
            let mut keys: SmallVec<[TrackedSource; 2]> = inner
                .devices
                .keys()
                .copied()
                .filter(|(surface, _)| surface.is_left_with_window())
                .collect();
            keys.sort_short();
            for key in keys {
                let state = inner
                    .devices
                    .get(&key)
                    .expect("BUG: a collected source is tracked");
                let exit_callbacks = inner.exits_of(key.0, state);
                let observation = inner.observations.next();
                let state = inner
                    .devices
                    .get_mut(&key)
                    .expect("BUG: a collected source is tracked");
                state.observation = observation;
                state.inside_window = false;
                if state.active_order.is_empty() && state.current_cursor == ARROW {
                    continue;
                }
                let (pointer, position) = (state.pointer, state.last_position);
                state.active_order.clear();
                state.current_cursor = ARROW;
                sweeps.push(DeviceWork::exits(
                    &self.inner,
                    pointer,
                    position,
                    exit_callbacks,
                ));
            }
            // Every region no device on a popup hovers is released.
            (sweeps, inner.take_unheld())
        };
        // Every device is swept even if an earlier device's callback
        // panics — the first panic resumes only after the loop, the same
        // all-callbacks-run-first posture `DeviceWork::invoke` has within
        // one device.
        self.finish_departure(sweeps, retired);
    }

    /// Updates tracking state from one freshly hit-tested pointer move over
    /// the window.
    pub fn update_with_motion(
        &self,
        event: &PointerEvent,
        kind: PointerMotionKind,
        hit_test_result: &HitTestResult,
    ) {
        self.update_with_motion_on(InputSurface::Window, event, kind, hit_test_result);
    }

    /// Record where a move took its source while hover is frozen, or waits for the next frame, without
    /// entering, exiting or changing the cursor: the first refresh after the
    /// freeze ([`refresh_devices`](Self::refresh_devices) on the next
    /// frame, or the next move) hit-tests the position the source reached.
    pub(crate) fn follow_frozen_on(&self, surface: InputSurface, event: &PointerEvent) {
        let PointerEvent::Move(update) = event else {
            return;
        };
        let pointer = update.pointer;
        if !matches!(pointer.kind, PointerKind::Mouse | PointerKind::Pen { .. }) {
            return;
        }
        let point = update.current().position.get();
        let position = Offset::new(point.x, point.y);
        let mut inner = self.inner.borrow_mut();
        if inner.closed {
            return;
        }
        if pointer.kind == PointerKind::Mouse {
            inner.mouse_connected = true;
        }
        // The position this records was never hit-tested: the next refresh must run.
        inner.refreshed_at = None;
        let observation = inner.observations.next();
        let state = inner
            .devices
            .entry((surface, SourceKey::from_pointer(&pointer)))
            .or_insert_with(|| DeviceState::new(pointer, position, observation));
        state.pointer = pointer;
        state.last_position = position;
        state.inside_window = true;
        state.observation = observation;
        inner.cursor_owner = CursorOwner::Physical(surface, pointer);
    }

    /// Updates the hover state `surface` holds for the move's source.
    pub(crate) fn update_with_motion_on(
        &self,
        surface: InputSurface,
        event: &PointerEvent,
        kind: PointerMotionKind,
        hit_test_result: &HitTestResult,
    ) {
        if Self::tracks(event) {
            self.apply_motion_on(surface, event, kind, Self::resolve_motion(hit_test_result));
        }
    }

    /// Whether `event` is a move of a source whose enter, exit and cursor
    /// this tracker follows: a mouse or a pen.
    pub(crate) fn tracks(event: &PointerEvent) -> bool {
        matches!(event, PointerEvent::Move(update)
            if matches!(update.pointer.kind, PointerKind::Mouse | PointerKind::Pen { .. }))
    }

    /// What a hit path means to hover, resolved while the path is borrowed,
    /// so the caller can hand the path on before [`apply_motion_on`](Self::apply_motion_on)
    /// runs any callback. Resolution runs no user code.
    pub(crate) fn resolve_motion(hit_test_result: &HitTestResult) -> HoverResolution {
        let pending = HoverResolution {
            annotations: ResolvedHitAnnotations::new(),
            cursor: ARROW,
            awaits_frame: hit_test_result.awaits_frame(),
        };
        if pending.awaits_frame {
            return pending;
        }
        HoverResolution {
            annotations: resolve_hit_test_annotations(hit_test_result),
            cursor: hit_test_result.resolve_cursor(),
            awaits_frame: false,
        }
    }

    /// Updates the hover state `surface` holds for the move's source from a
    /// path [`resolve_motion`](Self::resolve_motion) resolved.
    pub(crate) fn apply_motion_on(
        &self,
        surface: InputSurface,
        event: &PointerEvent,
        kind: PointerMotionKind,
        resolution: HoverResolution,
    ) {
        let PointerEvent::Move(update) = event else {
            return;
        };
        let pointer = update.pointer;
        let closed_rejection = {
            let inner = self.inner.borrow();
            if inner.closed {
                Some(inner.close_mode.mode())
            } else {
                None
            }
        };
        if let Some(mode) = closed_rejection {
            let mut failure = crate::close::ClosePanic::for_rejection(mode);
            for (_, annotation) in resolution.annotations {
                annotation.retire_for_close(&mut failure);
            }
            failure.finish();
            return;
        }
        if !matches!(pointer.kind, PointerKind::Mouse | PointerKind::Pen { .. }) {
            let mut failure = crate::close::ClosePanic::new();
            for (_, annotation) in resolution.annotations {
                annotation.retire_for_close(&mut failure);
            }
            failure.finish();
            return;
        }
        if resolution.awaits_frame {
            self.follow_frozen_on(surface, event);
            let mut failure = crate::close::ClosePanic::new();
            for (_, annotation) in resolution.annotations {
                annotation.retire_for_close(&mut failure);
            }
            failure.finish();
            return;
        }
        let device_id = (surface, SourceKey::from_pointer(&pointer));
        let point = update.current().position.get();
        let position = Offset::new(point.x, point.y);
        tracing::trace!(
            ?device_id,
            ?kind,
            "mouse tracker updating enter/exit/cursor state"
        );
        let HoverResolution {
            annotations,
            cursor: new_cursor,
            ..
        } = resolution;

        let work = {
            let mut inner = self.inner.borrow_mut();
            // A tracing subscriber above may have closed the tracker.
            if inner.closed {
                let mode = inner.close_mode.mode();
                drop(inner);
                let mut failure = crate::close::ClosePanic::for_rejection(mode);
                for (_, annotation) in annotations {
                    annotation.retire_for_close(&mut failure);
                }
                failure.finish();
                return;
            }
            if pointer.kind == PointerKind::Mouse {
                inner.mouse_connected = true;
            }
            // The move's own hit test may have read a tree the next frame no longer holds, or
            // none at all while a frame held it: the next refresh runs.
            inner.refreshed_at = None;
            let observation = inner.observations.next();
            let state = inner
                .devices
                .entry(device_id)
                .or_insert_with(|| DeviceState::new(pointer, position, observation));
            state.observation = observation;
            state.pointer = pointer;
            state.inside_window = true;
            state.last_position = position;
            let shown = inner.shown(&new_cursor);
            let transition = inner.commit_hover(device_id, annotations, new_cursor);
            inner.cursor_owner = CursorOwner::Physical(surface, pointer);
            DeviceWork {
                tracker: Rc::clone(&self.inner),
                pointer,
                position,
                enter_callbacks: transition.enter_callbacks,
                exit_callbacks: transition.exit_callbacks,
                cursor_observation: Some(inner.cursor_publication.observe(&shown)),
                new_cursor: shown,
                retired_annotations: transition.retired,
            }
        };

        let mut failure = crate::close::ClosePanic::new();
        work.invoke(&mut failure);
        failure.finish();
    }

    /// Invokes `MouseRegion::on_hover` for every region under a hover-shaped
    /// pointer move, with no device-kind gate.
    ///
    /// `on_hover` fires for any hover-shaped move reaching a hit-test target,
    /// regardless of device kind, whereas enter/exit are gated to
    /// mouse/stylus only. [`update_with_motion`](Self::update_with_motion)
    /// keeps that gate for enter/exit; this method carries the ungated hover
    /// half of the contract, called from the ordinary coalesced-move
    /// dispatch path rather than the enter/exit device-state machine.
    ///
    /// A non-`Move` event, or a `Move` with any button held (a contact drag,
    /// not a hover), is a no-op.
    ///
    /// Per-target panics are isolated the same way the render tree isolates
    /// resolved pointer-route dispatch: the first is returned for the caller
    /// to resume after its own mandatory cleanup, later ones are discarded.
    #[must_use = "a captured hover-callback panic must be resumed after dispatch cleanup"]
    pub fn dispatch_hover(
        &self,
        event: &PointerEvent,
        hit_test_result: &HitTestResult,
    ) -> FirstPanic {
        let PointerEvent::Move(update) = event else {
            return FirstPanic::new();
        };
        if !update.buttons.is_empty() {
            return FirstPanic::new();
        }
        let pointer = update.pointer;
        let point = update.current().position.get();
        let position = Offset::new(point.x, point.y);

        let resolved = resolve_hit_test_annotations(hit_test_result);
        let hover_callbacks: SmallVec<[Latched<MouseHoverCallback>; 4]> = resolved
            .iter()
            .filter_map(|(_, annotation)| annotation.on_hover())
            .collect();

        let mut first_panic = FirstPanic::new();
        for (callback, latch) in hover_callbacks {
            // An earlier callback may have closed this region's owner.
            if !latch.is_closed() {
                let delivered = caught(|| callback(pointer, position));
                keep_first(&mut first_panic, delivered, "mouse hover callback");
            }
            let cleanup = caught(|| drop(callback));
            keep_first(&mut first_panic, cleanup, "mouse hover snapshot cleanup");
        }
        for (_, mut annotation) in resolved {
            if let Some(cell) = annotation.cell.take() {
                MouseRegionCell::retire_with_first_panic(cell, &mut first_panic);
            }
        }
        first_panic
    }

    /// Re-runs hit testing for every tracked mouse device at its last known
    /// position and emits enter / exit / cursor-change callbacks for any
    /// region transitions.
    ///
    /// Hover callbacks are intentionally not emitted here because no pointer
    /// motion occurred; only structural enter/exit/cursor changes are valid.
    ///
    /// `hit_test_fn` answers for a device on the given surface, at a position
    /// in that surface's coordinates, of the given kind (an expanded hit area
    /// follows its minimum target): the window's tree for
    /// [`InputSurface::Window`], the tree an embedded surface shows for its
    /// devices. Every surface's devices inside the window are refreshed.
    ///
    /// `revision` is the [`HitRevision`] of what `hit_test_fn` reads. When the last refresh ran
    /// under the same revision, no source moved, appeared or saw its annotations change since,
    /// and no cursor publication is owed for a cursor a device owns, every device's hover already
    /// answers what a hit test would, and none is hit-tested again. `None` names a state no
    /// revision promises anything about (a track still moving, a tree that could not be read),
    /// and every device is hit-tested.
    pub fn refresh_devices<F>(&self, revision: Option<HitRevision>, hit_test_fn: F)
    where
        F: Fn(InputSurface, Offset<f64>, crate::events::PointerKind) -> HitTestResult,
    {
        let device_positions: SmallVec<[Probe; 2]> = {
            let mut inner = self.inner.borrow_mut();
            if inner.closed {
                let mode = inner.close_mode.mode();
                drop(inner);
                let mut failure = crate::close::ClosePanic::for_rejection(mode);
                failure.retire(hit_test_fn);
                failure.finish();
                return;
            }
            // A publication a callback failed or deferred is paid, for a cursor a device owns,
            // by observing that device's cursor again, which only a probe does. A removed
            // owner's debt is paid without a probe, and an unobserved one's waits for a move.
            inner.refresh_pending = false;
            let cursor_owed = inner.cursor_publication.pending
                && inner.cursor_change_callback.is_some()
                && inner.cursor_owner.physical_source().is_some();
            if revision.is_some() && inner.refreshed_at == revision && !cursor_owed {
                SmallVec::new()
            } else {
                // Recorded before the hit tests: a move their callbacks admit clears it.
                inner.refreshed_at = revision;
                let mut probes: SmallVec<[Probe; 2]> = inner
                    .devices
                    .iter()
                    // A device swept by a window-leave is not re-hit-tested at its
                    // stale in-window position: that would re-enter the regions the
                    // sweep just exited. Its next real motion re-primes it.
                    .filter(|(_, state)| state.inside_window)
                    .map(|(id, state)| {
                        let observation = state.observation;
                        (*id, state.pointer, state.last_position, observation)
                    })
                    .collect();
                probes.sort_short_by_key(|(id, _, _, _)| *id);
                probes
            }
        };

        let is_current = |device_id, observation: Observation| {
            let inner = self.inner.borrow();
            !inner.closed
                && inner
                    .devices
                    .get(&device_id)
                    .is_some_and(|state| state.inside_window && state.observation == observation)
        };

        let mut failure = crate::close::ClosePanic::new();
        for (device_id, pointer, position, observation) in device_positions {
            if !is_current(device_id, observation) {
                continue;
            }
            let Some(resolution) = failure
                .invoke(|| Self::resolve_motion(&hit_test_fn(device_id.0, position, pointer.kind)))
            else {
                // This device's hover was not refreshed: the next refresh runs again.
                self.inner.borrow_mut().refreshed_at = None;
                continue;
            };

            // User hit testing may admit newer work, even for the same source
            // at the same position. Only the captured admission can commit.
            if !is_current(device_id, observation) {
                for (_, annotation) in resolution.annotations {
                    annotation.retire_for_close(&mut failure);
                }
                continue;
            }

            if resolution.awaits_frame {
                // Entered and exited by the refresh of that frame.
                self.inner.borrow_mut().refreshed_at = None;
                for (_, annotation) in resolution.annotations {
                    annotation.retire_for_close(&mut failure);
                }
                continue;
            }

            let work = {
                let mut inner = self.inner.borrow_mut();
                let observation = inner.observations.next();
                inner
                    .devices
                    .get_mut(&device_id)
                    .expect("BUG: refresh checked the device before borrowing the tracker")
                    .observation = observation;
                let shown = inner.shown(&resolution.cursor);
                let transition =
                    inner.commit_hover(device_id, resolution.annotations, resolution.cursor);
                let cursor_observation = (inner.cursor_owner.physical_source() == Some(device_id))
                    .then(|| inner.cursor_publication.observe(&shown));
                DeviceWork {
                    tracker: Rc::clone(&self.inner),
                    pointer,
                    position,
                    enter_callbacks: transition.enter_callbacks,
                    exit_callbacks: transition.exit_callbacks,
                    cursor_observation,
                    new_cursor: shown,
                    retired_annotations: transition.retired,
                }
            };
            // Finish the committed transition before a later device's user
            // hit test can publish newer physical work for this source.
            work.invoke(&mut failure);
        }
        if let Some(work) = self.fallback_cursor_work() {
            work.invoke(&mut failure);
        }
        failure.retire(hit_test_fn);
        failure.finish();
    }

    /// Make the next [`refresh_devices`](Self::refresh_devices) hit-test every device whatever
    /// revision it is told: the last refresh committed an answer that was not whole, a
    /// render object that panicked during its hit test left out, or a tree that was busy.
    pub fn forget_refresh(&self) {
        self.inner.borrow_mut().refreshed_at = None;
    }

    /// Record that hover unfroze and owes a refresh on the next frame.
    pub(crate) fn note_hover_unfrozen(&self) {
        let mut inner = self.inner.borrow_mut();
        if !inner.closed {
            inner.refresh_pending = true;
        }
    }

    /// Whether hover unfroze since the last [`refresh_devices`](Self::refresh_devices) pass.
    #[must_use]
    pub fn has_pending_refresh(&self) -> bool {
        let inner = self.inner.borrow();
        !inner.closed && inner.refresh_pending
    }

    /// Gets the last known window position for reported hardware, excluding fallback contacts.
    #[must_use]
    pub fn device_position(&self, device_id: DeviceId) -> Option<Offset<f64>> {
        self.inner
            .borrow()
            .devices
            .get(&(InputSurface::Window, SourceKey::KnownDevice(device_id)))
            .map(|state| state.last_position)
    }

    /// Gets the last known window position for this hardware or fallback contact.
    #[must_use]
    pub fn source_position(&self, pointer: &PointerSource) -> Option<Offset<f64>> {
        self.source_position_on(InputSurface::Window, pointer)
    }

    /// The last position this source hovered on `surface`.
    pub(crate) fn source_position_on(
        &self,
        surface: InputSurface,
        pointer: &PointerSource,
    ) -> Option<Offset<f64>> {
        self.inner
            .borrow()
            .devices
            .get(&(surface, SourceKey::from_pointer(pointer)))
            .map(|state| state.last_position)
    }

    /// The window regions a device hovers, in hit-test order (the innermost first).
    #[must_use]
    pub fn device_active_regions(&self, device_id: DeviceId) -> Vec<RegionId> {
        self.inner
            .borrow()
            .devices
            .get(&(InputSurface::Window, SourceKey::KnownDevice(device_id)))
            .map_or_default(|state| state.active_order.to_vec())
    }

    /// The cursor the window regions under a device ask for; the arrow where
    /// none asks.
    #[must_use]
    pub fn device_cursor(&self, device_id: DeviceId) -> Cursor {
        self.inner
            .borrow()
            .devices
            .get(&(InputSurface::Window, SourceKey::KnownDevice(device_id)))
            .map_or(ARROW, |state| state.current_cursor.clone())
    }

    /// Sets the callback for cursor changes.
    pub fn set_cursor_change_callback(&self, callback: CursorChangeCallback) {
        let (outgoing, mode) = {
            let mut inner = self.inner.borrow_mut();
            let mode = inner.close_mode.mode();
            let outgoing = if inner.closed {
                Some(callback)
            } else {
                inner.cursor_publication.pending = true;
                inner.cursor_change_callback.replace(callback)
            };
            (outgoing, mode)
        };
        let mut failure = crate::close::ClosePanic::for_rejection(mode);
        failure.retire(outgoing);
        failure.finish();
    }

    /// Clears the cursor change callback.
    pub fn clear_cursor_change_callback(&self) {
        let (outgoing, mode) = {
            let mut inner = self.inner.borrow_mut();
            (inner.cursor_change_callback.take(), inner.close_mode.mode())
        };
        let mut failure = crate::close::ClosePanic::for_rejection(mode);
        failure.retire(outgoing);
        failure.finish();
    }

    pub(crate) fn close_tombstone(&self) -> crate::close::CloseTombstone {
        self.inner.borrow().close_mode.clone()
    }

    pub(crate) fn close_with_mode(&self, mode: crate::close::CloseMode) {
        let (callback, annotations, terminal) = {
            let mut inner = self.inner.borrow_mut();
            let terminal = inner.close_mode.clone();
            // Commit the terminal mode before any callback ownership retires.
            if mode == crate::close::CloseMode::PreservingFailure || std::thread::panicking() {
                terminal.preserve();
            }
            inner.closed = true;
            inner.refresh_pending = false;
            inner.devices.clear();
            inner.mouse_connected = false;
            (
                inner.cursor_change_callback.take(),
                std::mem::take(&mut inner.annotations),
                terminal,
            )
        };
        let mut failure = crate::close::ClosePanic::for_close(mode, terminal);
        failure.retire(callback);
        let mut annotations: Vec<_> = annotations.into_iter().collect();
        annotations.sort_short_by_key(|(key, _)| *key);
        for (_, annotation) in annotations {
            failure.retire(annotation);
        }
        failure.finish();
    }
}

impl Default for MouseTracker {
    fn default() -> Self {
        Self::new()
    }
}

/// The regions on a hit path, most specific first, each resolved once.
type ResolvedHitAnnotations = SmallVec<[(RegionId, ResolvedMouseTrackerAnnotation); 8]>;

/// A hit path resolved for hover: its regions and the cursor it asks for.
pub(crate) struct HoverResolution {
    annotations: ResolvedHitAnnotations,
    cursor: Cursor,
    /// Whether the next frame alone tells what is under the source ([`HitTestResult::await_frame`]).
    awaits_frame: bool,
}

fn resolve_hit_test_annotations(result: &HitTestResult) -> ResolvedHitAnnotations {
    let mut resolved = ResolvedHitAnnotations::new();
    for entry in result.iter() {
        let Some(annotation) = entry.mouse_tracker_annotation() else {
            continue;
        };
        if resolved
            .iter()
            .any(|(region, _)| *region == annotation.region_id)
        {
            continue;
        }
        if let Some(fresh) = resolve_annotation(annotation) {
            resolved.push((annotation.region_id, fresh));
        }
    }
    resolved
}

fn resolve_annotation(
    annotation: &MouseTrackerAnnotation,
) -> Option<ResolvedMouseTrackerAnnotation> {
    match annotation.target.resolve() {
        Ok((cell, latch)) => Some(ResolvedMouseTrackerAnnotation {
            target: annotation.target.clone(),
            cell: Some(cell),
            latch,
        }),
        Err(error) => {
            tracing::debug!(
                ?error,
                "mouse tracker skipped an annotation whose owner-local target could not be resolved"
            );
            None
        }
    }
}

struct DeviceWork {
    /// The tracker whose cursor callback this batch snapshotted.
    tracker: Rc<RefCell<MouseTrackerInner>>,
    pointer: PointerSource,
    position: Offset<f64>,
    enter_callbacks: SmallVec<[Latched<MouseEnterCallback>; 4]>,
    exit_callbacks: SmallVec<[Latched<MouseExitCallback>; 4]>,
    cursor_observation: Option<Observation>,
    new_cursor: Cursor,
    /// Replaced and departed annotations whose captures retire after dispatch.
    retired_annotations: Retired,
}

impl DeviceWork {
    /// A batch that only publishes `shown` as the window's cursor.
    fn cursor(
        tracker: &Rc<RefCell<MouseTrackerInner>>,
        pointer: PointerSource,
        observation: Observation,
        shown: Cursor,
    ) -> Self {
        Self {
            tracker: Rc::clone(tracker),
            pointer,
            position: Offset::ZERO,
            enter_callbacks: SmallVec::new(),
            exit_callbacks: SmallVec::new(),
            cursor_observation: Some(observation),
            new_cursor: shown,
            retired_annotations: Retired::new(),
        }
    }

    /// A batch that only delivers a departing source's exits.
    fn exits(
        tracker: &Rc<RefCell<MouseTrackerInner>>,
        pointer: PointerSource,
        position: Offset<f64>,
        exit_callbacks: SmallVec<[Latched<MouseExitCallback>; 4]>,
    ) -> Self {
        Self {
            tracker: Rc::clone(tracker),
            pointer,
            position,
            enter_callbacks: SmallVec::new(),
            exit_callbacks,
            cursor_observation: None,
            new_cursor: ARROW,
            retired_annotations: Retired::new(),
        }
    }

    /// Run the batch. A callback may close its presentation reentrantly, so
    /// each snapshot is rechecked against its owner's latch (and the cursor
    /// callback against this tracker) right before it runs, and destroyed
    /// under the batch's containment afterwards (ADR-0281 §3).
    fn invoke(self, failure: &mut crate::close::ClosePanic) {
        for (callback, latch) in self.exit_callbacks {
            if !latch.is_closed() {
                failure.invoke(|| {
                    callback(self.pointer, self.position);
                });
            }
            failure.retire(callback);
        }
        for (callback, latch) in self.enter_callbacks {
            if !latch.is_closed() {
                failure.invoke(|| {
                    callback(self.pointer, self.position);
                });
            }
            failure.retire(callback);
        }
        if let Some(observation) = self.cursor_observation {
            let callback = {
                let mut inner = self.tracker.borrow_mut();
                if !inner.closed
                    && inner.cursor_publication.pending
                    && inner.cursor_publication.observation == observation
                {
                    let callback = inner.cursor_change_callback.clone();
                    if let Some(callback) = &callback {
                        let identity = Rc::downgrade(callback);
                        if inner.cursor_publication.in_flight.iter().any(|flight| {
                            flight.cursor == self.new_cursor
                                && std::rc::Weak::ptr_eq(&flight.callback, &identity)
                        }) {
                            // Same-hook, same-state recursion cannot complete the
                            // in-flight publication. Its latest debt stays pending.
                            None
                        } else {
                            inner.cursor_publication.in_flight.push(CursorFlight {
                                observation,
                                callback: identity,
                                cursor: self.new_cursor.clone(),
                            });
                            Some(Rc::clone(callback))
                        }
                    } else {
                        None
                    }
                } else {
                    None
                }
            };
            if let Some(callback) = callback {
                let delivered = failure.invoke(|| callback(self.pointer, &self.new_cursor));
                {
                    // A cursor this releases holds only pixels: no code runs
                    // under the borrow as it goes.
                    let mut inner = self.tracker.borrow_mut();
                    if let Some(index) = inner
                        .cursor_publication
                        .in_flight
                        .iter()
                        .position(|flight| flight.observation == observation)
                    {
                        inner.cursor_publication.in_flight.remove(index);
                    }
                    if inner.cursor_publication.observation == observation {
                        if delivered.is_some() {
                            inner.cursor_publication.published = self.new_cursor.clone();
                            if inner
                                .cursor_change_callback
                                .as_ref()
                                .is_some_and(|current| Rc::ptr_eq(current, &callback))
                            {
                                inner.cursor_publication.pending = false;
                            }
                        } else {
                            inner.cursor_publication.pending = true;
                        }
                    }
                }
                failure.retire(callback);
            }
        }
        for annotation in self.retired_annotations {
            failure.retire(annotation);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::panic;

    use flui_foundation::RenderId;
    use flui_foundation::geometry::Offset;

    use super::*;
    use crate::{
        events::{PointerKind, make_move_event},
        pointer::{HitTestEntry, HitTestResult, InteractionLane, MouseRegionCallbacks},
    };

    #[test]
    fn mouse_callback_panic_continues_later_callbacks_then_resumes_first_panic() {
        let lane = InteractionLane::try_new().expect("lane");
        let handle = lane.dispatch_handle();
        let tracker = MouseTracker::new();
        let later_exit = Rc::new(Cell::new(0));

        let (panicking_target, later_target) = lane.enter(|| {
            let panicking_target = handle
                .register_mouse_region(MouseRegionCallbacks {
                    on_exit: Some(Rc::new(|_device, _position| panic!("first exit panic"))),
                    ..MouseRegionCallbacks::default()
                })
                .expect("register panicking region");
            let later_counter = Rc::clone(&later_exit);
            let later_target = handle
                .register_mouse_region(MouseRegionCallbacks {
                    on_exit: Some(Rc::new(move |_device, _position| {
                        later_counter.set(later_counter.get() + 1);
                        // A second, later failure.
                        panic!("later exit panic");
                    })),
                    ..MouseRegionCallbacks::default()
                })
                .expect("register later region");
            (panicking_target, later_target)
        });

        let position = Offset::new(10.0, 10.0);
        let event = make_move_event(position, PointerKind::Mouse).expect("finite fixture position");
        let first_id = RenderId::new(1);
        let second_id = RenderId::new(2);
        let mut inside = HitTestResult::new();
        inside.add(
            HitTestEntry::new(first_id)
                .mouse_annotation(MouseTrackerAnnotation::new(first_id, panicking_target)),
        );
        inside.add(
            HitTestEntry::new(second_id)
                .mouse_annotation(MouseTrackerAnnotation::new(second_id, later_target)),
        );
        lane.enter(|| {
            tracker.update_with_motion(&event, PointerMotionKind::Hover, &inside);
        });

        let outside = HitTestResult::new();
        let panic = flui_foundation::panic::catch(|| {
            lane.enter(|| {
                tracker.update_with_motion(&event, PointerMotionKind::Hover, &outside);
            });
        });

        let payload = panic.expect_err("the first mouse callback panic must resume");
        assert_eq!(
            payload.payload().downcast_ref::<&str>(),
            Some(&"first exit panic"),
            "a later payload cannot replace the first failure"
        );
        assert_eq!(
            later_exit.get(),
            1,
            "a later mouse callback must still run before the first panic resumes"
        );
    }

    #[test]
    fn override_cursor_rolls_back_when_cursor_callback_panics() {
        let tracker = MouseTracker::new();
        let fail = Rc::new(Cell::new(true));
        let seen = Rc::new(RefCell::new(Vec::new()));
        let fail_cb = Rc::clone(&fail);
        let seen_cb = Rc::clone(&seen);
        tracker.set_cursor_change_callback(Rc::new(move |_pointer, cursor| {
            seen_cb.borrow_mut().push(cursor.clone());
            assert!(!fail_cb.get(), "cursor callback failure");
        }));

        let pointer = PointerSource::new(
            crate::ids::PointerId::try_from(1).expect("nonzero pointer"),
            PointerKind::Mouse,
        );
        let panicked = flui_foundation::panic::catch(|| {
            let _override = tracker.override_cursor(pointer, CursorIcon::Grabbing);
        });
        assert!(
            panicked.is_err(),
            "panicking cursor callback must propagate from override_cursor"
        );
        assert!(
            tracker.inner.borrow().cursor_override.is_none(),
            "cursor_override must be rolled back on unwind instead of leaking"
        );

        fail.set(false);
        let guard = tracker.override_cursor(pointer, CursorIcon::Pointer);
        assert!(tracker.inner.borrow().cursor_override.is_some());
        drop(guard);
        assert!(tracker.inner.borrow().cursor_override.is_none());
    }

    #[test]
    fn cursor_override_drop_during_unwind_marks_pending_debt_for_next_refresh() {
        let lane = InteractionLane::try_new().expect("lane");
        let handle = lane.dispatch_handle();
        let tracker = MouseTracker::new();
        let seen = Rc::new(RefCell::new(Vec::new()));
        let seen_cb = Rc::clone(&seen);
        tracker.set_cursor_change_callback(Rc::new(move |_pointer, cursor| {
            seen_cb.borrow_mut().push(cursor.clone());
        }));

        let target = lane.enter(|| {
            handle
                .register_mouse_region(MouseRegionCallbacks::default())
                .expect("region")
        });
        let mut hit = HitTestResult::new();
        hit.add(
            HitTestEntry::new(RenderId::new(1))
                .mouse_annotation(MouseTrackerAnnotation::new(RenderId::new(1), target))
                .cursor(Cursor::Icon(CursorIcon::Pointer)),
        );
        let pointer = PointerSource::new(
            crate::ids::PointerId::try_from(1).expect("nonzero pointer"),
            PointerKind::Mouse,
        )
        .with_device(crate::ids::DeviceId::try_from(1).expect("device"));
        let hover = PointerEvent::Move(flui_platform::input::pointer::PointerMove::new(
            pointer,
            flui_platform::input::pointer::PointerButtons::NONE,
            flui_platform::input::pointer::PointerSample::new(
                flui_platform::EventTime::from_nanos(1_000_000),
                flui_platform::input::pointer::PointerPosition::try_new(
                    flui_foundation::geometry::Point::new(10.0, 10.0),
                )
                .expect("finite"),
            ),
        ));
        let rev1 = HitRevision::new(1);

        lane.enter(|| {
            tracker.update_with_motion(&hover, PointerMotionKind::Hover, &hit);
            tracker.refresh_devices(Some(rev1), |_, _, _| hit.clone());
        });
        assert_eq!(
            seen.borrow().last(),
            Some(&Cursor::Icon(CursorIcon::Pointer))
        );

        let panicked = flui_foundation::panic::catch(|| {
            let _override = tracker.override_cursor(pointer, CursorIcon::Grabbing);
            panic!("drag callback failed");
        });
        assert!(panicked.is_err());
        assert_eq!(
            seen.borrow().last(),
            Some(&Cursor::Icon(CursorIcon::Grabbing)),
            "precondition: Grabbing was published before unwind"
        );

        lane.enter(|| {
            tracker.refresh_devices(Some(rev1), |_, _, _| hit.clone());
        });
        assert_eq!(
            seen.borrow().last(),
            Some(&Cursor::Icon(CursorIcon::Pointer)),
            "next refresh at same revision must restore hovered cursor after unwind dropped CursorOverride"
        );

        // Unobserved cursor owner: override published Grabbing before any mouse hovered,
        // unwound across `CursorOverride::drop`, and next refresh must still reset to Default.
        let tracker_unobserved = MouseTracker::new();
        let seen_unobserved = Rc::new(RefCell::new(Vec::new()));
        let seen_u_cb = Rc::clone(&seen_unobserved);
        tracker_unobserved.set_cursor_change_callback(Rc::new(move |_pointer, cursor| {
            seen_u_cb.borrow_mut().push(cursor.clone());
        }));
        let panicked = flui_foundation::panic::catch(|| {
            let _override = tracker_unobserved.override_cursor(pointer, CursorIcon::Grabbing);
            panic!("unobserved drag callback failed");
        });
        assert!(panicked.is_err());
        assert_eq!(
            seen_unobserved.borrow().last(),
            Some(&Cursor::Icon(CursorIcon::Grabbing))
        );
        tracker_unobserved.refresh_devices(Some(rev1), |_, _, _| HitTestResult::new());
        assert_eq!(
            seen_unobserved.borrow().last(),
            Some(&Cursor::Icon(CursorIcon::Default)),
            "next refresh must restore Default cursor when CursorOverride unwound under Unobserved owner"
        );
    }

    #[test]
    fn follow_frozen_on_advances_observation_so_refresh_skips_stale_position() {
        let lane = InteractionLane::try_new().expect("lane");
        let handle = lane.dispatch_handle();
        let tracker = Rc::new(MouseTracker::new());
        let entered = Rc::new(Cell::new(0_u32));
        let entered_cb = Rc::clone(&entered);
        let target = lane.enter(|| {
            handle
                .register_mouse_region(MouseRegionCallbacks {
                    on_enter: Some(Rc::new(move |_, _| {
                        entered_cb.set(entered_cb.get() + 1);
                    })),
                    on_exit: None,
                    on_hover: None,
                })
                .expect("region")
        });
        let mut hit = HitTestResult::new();
        hit.add(
            HitTestEntry::new(RenderId::new(1))
                .mouse_annotation(MouseTrackerAnnotation::new(RenderId::new(1), target)),
        );
        let pointer = PointerSource::new(
            crate::ids::PointerId::try_from(1).expect("nonzero pointer"),
            PointerKind::Mouse,
        )
        .with_device(crate::ids::DeviceId::try_from(1).expect("device"));
        let hover_at = |x: f64| {
            PointerEvent::Move(flui_platform::input::pointer::PointerMove::new(
                pointer,
                flui_platform::input::pointer::PointerButtons::NONE,
                flui_platform::input::pointer::PointerSample::new(
                    flui_platform::EventTime::from_nanos(1_000_000),
                    flui_platform::input::pointer::PointerPosition::try_new(
                        flui_foundation::geometry::Point::new(x, 10.0),
                    )
                    .expect("finite"),
                ),
            ))
        };

        lane.enter(|| {
            tracker.update_with_motion(
                &hover_at(10.0),
                PointerMotionKind::Hover,
                &HitTestResult::new(),
            );
            let moved_frozen = hover_at(90.0);
            let tracker_cb = Rc::clone(&tracker);
            let hit_cb = hit.clone();
            tracker.refresh_devices(None, move |_surface, _pos, _kind| {
                tracker_cb.follow_frozen_on(InputSurface::Window, &moved_frozen);
                hit_cb.clone()
            });
        });
        assert_eq!(
            entered.get(),
            0,
            "refresh_devices must not commit stale hit result after follow_frozen_on moved device"
        );
    }

    #[test]
    fn apply_motion_on_during_preserving_close_discards_two_panicking_callbacks() {
        struct DropBomb(&'static str);
        impl Drop for DropBomb {
            fn drop(&mut self) {
                panic!("{}", self.0);
            }
        }
        struct ReenterApplyMotion {
            tracker: Rc<MouseTracker>,
            event: PointerEvent,
            resolution: RefCell<Option<HoverResolution>>,
            completed: Rc<Cell<bool>>,
        }
        impl Drop for ReenterApplyMotion {
            fn drop(&mut self) {
                if let Some(resolution) = self.resolution.borrow_mut().take() {
                    self.tracker.apply_motion_on(
                        InputSurface::Window,
                        &self.event,
                        PointerMotionKind::Hover,
                        resolution,
                    );
                }
                self.completed.set(true);
            }
        }

        let lane = InteractionLane::try_new().expect("lane");
        let handle = lane.dispatch_handle();
        let tracker = Rc::new(MouseTracker::new());
        let pointer = PointerSource::new(
            crate::ids::PointerId::try_from(1).expect("nonzero pointer"),
            PointerKind::Mouse,
        )
        .with_device(crate::ids::DeviceId::try_from(1).expect("device"));
        let hover = PointerEvent::Move(flui_platform::input::pointer::PointerMove::new(
            pointer,
            flui_platform::input::pointer::PointerButtons::NONE,
            flui_platform::input::pointer::PointerSample::new(
                flui_platform::EventTime::from_nanos(1_000_000),
                flui_platform::input::pointer::PointerPosition::try_new(
                    flui_foundation::geometry::Point::new(10.0, 10.0),
                )
                .expect("finite"),
            ),
        ));

        // Resolve while live, then unregister so `resolution` owns the sole `Rc<MouseRegionCell>`.
        let resolution = lane.enter(|| {
            let enter_bomb = DropBomb("apply-motion-enter-drop");
            let exit_bomb = DropBomb("apply-motion-exit-drop");
            let target = handle
                .register_mouse_region(MouseRegionCallbacks {
                    on_enter: Some(Rc::new(move |_, _| {
                        let _ = &enter_bomb;
                    })),
                    on_exit: Some(Rc::new(move |_, _| {
                        let _ = &exit_bomb;
                    })),
                    on_hover: None,
                })
                .expect("region");
            let mut hit = HitTestResult::new();
            hit.add(HitTestEntry::new(RenderId::new(1)).mouse_annotation(
                MouseTrackerAnnotation::new(RenderId::new(1), target.clone()),
            ));
            let res = MouseTracker::resolve_motion(&hit);
            handle.unregister_mouse_region(target).expect("unregister");
            res
        });

        let completed = Rc::new(Cell::new(false));
        let guard = ReenterApplyMotion {
            tracker: Rc::clone(&tracker),
            event: hover,
            resolution: RefCell::new(Some(resolution)),
            completed: Rc::clone(&completed),
        };
        tracker.set_cursor_change_callback(Rc::new(move |_, _| {
            let _ = &guard;
        }));
        tracker.close_with_mode(crate::close::CloseMode::PreservingFailure);
        assert!(
            completed.get(),
            "apply_motion_on during active PreservingFailure close must discard both callback drops without aborting"
        );
    }

    #[test]
    fn resolve_motion_short_circuits_annotation_and_cursor_resolution_while_awaiting_frame() {
        use crate::events::CursorIcon;
        use crate::pointer::interaction_lane::{InteractionLane, MouseRegionCallbacks};
        use crate::pointer::{HitTestEntry, RenderId};

        let lane = InteractionLane::try_new().expect("lane");
        let handle = lane.dispatch_handle();
        lane.enter(|| {
            let target = handle
                .register_mouse_region(MouseRegionCallbacks::default())
                .expect("region");
            let mut hit = HitTestResult::new();
            hit.add(
                HitTestEntry::new(RenderId::new(1))
                    .cursor(CursorIcon::Pointer)
                    .mouse_annotation(MouseTrackerAnnotation::new(RenderId::new(1), target)),
            );
            hit.await_frame();

            let resolution = MouseTracker::resolve_motion(&hit);
            assert!(resolution.awaits_frame);
            assert!(resolution.annotations.is_empty());
            assert_eq!(resolution.cursor, ARROW);
        });
    }
}
