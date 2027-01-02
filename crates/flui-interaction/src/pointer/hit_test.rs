//! Hit testing infrastructure
//!
//! This module provides the base hit testing types:
//!
//! - **`HitTestResult`** - Base result with transform stack
//! - **`HitTestEntry`** - Single hit entry with transform

use smallvec::SmallVec;

use crate::containment::keep_first;
pub use flui_foundation::RenderId;
use flui_foundation::geometry::{Matrix4, Offset, Point};
use flui_platform::input::pointer::{
    ButtonChange, CancelReason, PanZoomEvent, PointerCancel, PointerMove, PointerPosition,
    PointerSample, ScrollDelta, ScrollEvent, ScrollUnit, SmartZoomEvent, SwipeOffset,
    TouchpadSwipeEvent, TouchpadSwipePhase,
};

use crate::{
    containment::{FirstPanic, caught},
    events::{Cursor, CursorIcon, PointerEvent},
    pointer::MouseTrackerAnnotation,
    pointer::interaction_lane::{
        PanZoomDispatch, PanZoomTarget, PointerTarget, ScrollTarget, SmartZoomDispatch,
        SmartZoomTarget,
    },
};

// ============================================================================
// EVENT PROPAGATION (claim walks only)
// ============================================================================

/// Claim-walk propagation control.
///
/// Ordinary pointer delivery has no propagation result: every hit target
/// receives its locally transformed event in leaf-first order (ADR-0027).
/// Only the two arbitrated walks carry a claiming result — the
/// pointer-signal / scroll resolver and the trackpad pan-zoom walk
/// (standing in for a scale gesture arena until FLUI has a scale
/// recognizer).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[expect(clippy::exhaustive_enums, reason = "a walk continues or stops")]
pub enum EventPropagation {
    /// Keep dispatching to the remaining entries on the walk.
    #[default]
    Continue,
    /// Claim the event; entries further out on the walk do not see it.
    Stop,
}

impl EventPropagation {
    /// Returns `true` if dispatch should stop at this entry.
    #[inline]
    pub(crate) const fn should_stop(self) -> bool {
        matches!(self, Self::Stop)
    }
}

/// An exact selected scroll consumer and its admitted global-to-local transform.
/// This holds weak lane identity only; unregistering a target does not retain its callbacks.
#[derive(Clone)]
pub(crate) struct ScrollRoute {
    target: ScrollTarget,
    transform: super::interaction_lane::LocalEventTransform,
}

impl ScrollRoute {
    pub(crate) fn dispatch(&self, event: &ScrollEvent, claimed: impl FnOnce()) -> bool {
        let local_event = match &self.transform {
            super::interaction_lane::LocalEventTransform::Global => *event,
            super::interaction_lane::LocalEventTransform::NonInvertible => return false,
            super::interaction_lane::LocalEventTransform::Offset(offset) => {
                let Some(local) = transform_scroll_event_offset(event, *offset) else {
                    return false;
                };
                local
            }
            super::interaction_lane::LocalEventTransform::Local(transform) => {
                let Some(local) = transform_scroll_event(event, transform) else {
                    return false;
                };
                local
            }
        };
        let handle = match self.target.lane_handle() {
            Ok(handle) => handle,
            Err(error) => {
                tracing::debug!(
                    ?error,
                    "scroll dispatch skipped without an active owner lane"
                );
                return false;
            }
        };
        match handle.invoke_scroll_target_with_claim(self.target.clone(), &local_event, claimed) {
            Ok(propagation) => propagation.should_stop(),
            Err(error) => {
                tracing::debug!(
                    ?error,
                    "scroll target unavailable during owner-lane dispatch"
                );
                false
            }
        }
    }
}

/// Selected native gesture consumer; preserves the true root-space event.
#[derive(Clone)]
pub(crate) struct PanZoomRoute {
    target: PanZoomTarget,
    transform: super::interaction_lane::LocalEventTransform,
}

impl PanZoomRoute {
    pub(crate) fn same_target(&self, other: &Self) -> bool {
        self.target == other.target
    }

    pub(crate) fn dispatch_admitted(
        &self,
        event: &PanZoomEvent,
        claimed: impl FnOnce(),
        admission: Option<super::PanZoomAdmissionAuthority<'_>>,
    ) -> bool {
        let local_event = match &self.transform {
            super::interaction_lane::LocalEventTransform::Global => *event,
            super::interaction_lane::LocalEventTransform::NonInvertible => return false,
            super::interaction_lane::LocalEventTransform::Offset(offset) => {
                let Some(local) = transform_pan_zoom_event_offset(event, *offset) else {
                    return false;
                };
                local
            }
            super::interaction_lane::LocalEventTransform::Local(transform) => {
                let Some(local) = transform_pan_zoom_event(event, transform) else {
                    return false;
                };
                local
            }
        };
        let handle = match self.target.lane_handle() {
            Ok(handle) => handle,
            Err(error) => {
                tracing::debug!(
                    ?error,
                    "pan-zoom dispatch skipped without an active owner lane"
                );
                return false;
            }
        };
        match handle.invoke_pan_zoom_target_with_claim(
            self.target.clone(),
            admission.map_or_else(
                || PanZoomDispatch::new(&local_event, event),
                |admission| PanZoomDispatch::admitted(&local_event, event, admission),
            ),
            claimed,
        ) {
            Ok(propagation) => propagation.should_stop(),
            Err(error) => {
                tracing::debug!(
                    ?error,
                    "pan-zoom target unavailable during owner-lane dispatch"
                );
                false
            }
        }
    }
}

// ============================================================================
// HIT TEST BEHAVIOR
// ============================================================================

/// How an element takes part in hit testing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, flui_foundation::inspect::Inspect)]
#[expect(
    clippy::exhaustive_enums,
    reason = "each hit test decides every behavior, and a `_` arm would miss or block a hit"
)]
pub enum HitTestBehavior {
    /// Receive events only if a child is hit.
    #[default]
    DeferToChild,
    /// Hit within bounds even with no child hit, and block targets visually
    /// behind from receiving the event.
    Opaque,
    /// Hit within bounds while still letting targets visually behind receive
    /// the event too.
    Translucent,
}

impl HitTestBehavior {
    /// Returns `true` if the element adds itself to the hit-test result even
    /// when no child was hit (`Opaque` and `Translucent`).
    #[inline]
    pub const fn registers_self(self) -> bool {
        matches!(self, Self::Opaque | Self::Translucent)
    }

    /// Returns `true` if a hit on this element prevents targets visually
    /// behind it from being hit (`Opaque` only).
    #[inline]
    pub const fn blocks_below(self) -> bool {
        matches!(self, Self::Opaque)
    }
}

// ============================================================================
// HIT TEST ENTRY (Base)
// ============================================================================

/// A hit target's mouse cursor contribution.
///
/// The first target along the leaf-first hit path that asks for a cursor
/// chooses what the window shows while the pointer is over it
/// ([`HitTestResult::resolve_cursor`]). A window that refuses an
/// application's image shows the arrow over a target that asks for one (the
/// presentation's fallback).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[expect(
    clippy::exhaustive_enums,
    reason = "a target defers or names a cursor, and the cursor kinds are Cursor's"
)]
pub enum CursorRequest {
    /// Let the next target in the hit path choose the cursor.
    #[default]
    Defer,
    /// Show this cursor: one of the system's icons (the default arrow
    /// included), an image of the application's, or none at all.
    Show(Cursor),
}

/// An opaque value a render object attaches to every hit that lands on it.
///
/// A searcher walking a hit path recovers it with
/// [`downcast_ref`](Self::downcast_ref) without knowing which render object
/// put it there. Owner-local: it may hold `Rc` state, and clones share one
/// value.
#[derive(Clone)]
pub struct HitMetadata(Payload);

#[derive(Clone)]
enum Payload {
    Shared(std::rc::Rc<dyn std::any::Any>),
    Constant(&'static dyn std::any::Any),
}

impl HitMetadata {
    /// Wraps `value` for attachment to hit-test entries.
    #[must_use]
    pub fn new(value: impl std::any::Any) -> Self {
        Self(Payload::Shared(std::rc::Rc::new(value)))
    }

    /// Attaches the constant `value`, which costs a hit no allocation: a mark that says something
    /// by its type alone.
    #[must_use]
    pub const fn constant(value: &'static impl std::any::Any) -> Self {
        Self(Payload::Constant(value))
    }

    /// The value as a `T`, or `None` when it holds another type.
    #[must_use]
    pub fn downcast_ref<T: std::any::Any>(&self) -> Option<&T> {
        self.value().downcast_ref::<T>()
    }

    /// Whether `self` and `other` are clones of one value, or the same constant.
    #[must_use]
    pub fn ptr_eq(&self, other: &Self) -> bool {
        let (own, other) = (self.value(), other.value());
        // Constants of no size may share an address.
        own.type_id() == other.type_id() && std::ptr::addr_eq(own, other)
    }

    fn value(&self) -> &dyn std::any::Any {
        match &self.0 {
            Payload::Shared(value) => &**value,
            Payload::Constant(value) => *value,
        }
    }
}

/// The hit-test payload of a box that accepts the click bringing an inactive window
/// forward (an `InputRegionKind::FirstClick` region the box reports). The gesture binding
/// admits a press marked first click only when its hit path carries one, so the press
/// reaches the box's subtree and not a widget painted over it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct FirstClickTarget;

impl std::fmt::Debug for HitMetadata {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // The value is `dyn Any` and has no `Debug` of its own.
        f.debug_struct("HitMetadata").finish_non_exhaustive()
    }
}

const ZERO_BITS: u64 = 0.0_f64.to_bits();
const ONE_BITS: u64 = 1.0_f64.to_bits();

fn bit_exact_2d_translation(matrix: &Matrix4) -> Option<Offset<f64>> {
    let m = &matrix.m;
    if m[0].to_bits() == ONE_BITS
        && m[1].to_bits() == ZERO_BITS
        && m[2].to_bits() == ZERO_BITS
        && m[3].to_bits() == ZERO_BITS
        && m[4].to_bits() == ZERO_BITS
        && m[5].to_bits() == ONE_BITS
        && m[6].to_bits() == ZERO_BITS
        && m[7].to_bits() == ZERO_BITS
        && m[8].to_bits() == ZERO_BITS
        && m[9].to_bits() == ZERO_BITS
        && m[10].to_bits() == ONE_BITS
        && m[11].to_bits() == ZERO_BITS
        && m[14].to_bits() == ZERO_BITS
        && m[15].to_bits() == ONE_BITS
    {
        Some(Offset::new(m[12], m[13]))
    } else {
        None
    }
}

/// Compact representation of a [`HitTestEntry`]'s composed global-to-local transform.
#[derive(Clone, Debug, Default)]
pub(crate) enum EntryTransform {
    #[default]
    None,
    Identity,
    Offset(Offset<f64>),
    Matrix(std::rc::Rc<Matrix4>),
}

const _: () = assert!(std::mem::size_of::<EntryTransform>() == 24);

impl EntryTransform {
    fn from_option(transform: Option<Matrix4>) -> Self {
        match transform {
            None => Self::None,
            Some(matrix) => match bit_exact_2d_translation(&matrix) {
                Some(offset)
                    if offset.dx.to_bits() == ZERO_BITS && offset.dy.to_bits() == ZERO_BITS =>
                {
                    Self::Identity
                }
                Some(offset) => Self::Offset(offset),
                None => Self::Matrix(std::rc::Rc::new(matrix)),
            },
        }
    }

    fn is_some(&self) -> bool {
        !matches!(self, Self::None)
    }

    pub(crate) fn to_matrix(&self) -> Option<Matrix4> {
        match self {
            Self::None => None,
            Self::Identity => Some(Matrix4::IDENTITY),
            Self::Offset(offset) => Some(Matrix4::translation(offset.dx, offset.dy, 0.0)),
            Self::Matrix(matrix) => Some(**matrix),
        }
    }
}

#[derive(Clone, Default)]
struct HitEntryExtras {
    metadata: Option<HitMetadata>,
    scroll_target: Option<ScrollTarget>,
    pan_zoom_target: Option<PanZoomTarget>,
    smart_zoom_target: Option<SmartZoomTarget>,
    mouse_annotation: Option<MouseTrackerAnnotation>,
}

/// Base hit test entry.
///
/// Executable pointer callbacks live in the owner-local interaction lane and
/// are addressed through the entry's [`PointerTarget`] identity, never stored
/// here. Rare claim targets, hover annotations, and opaque metadata live behind
/// `extras` so ordinary entries fit in `88` bytes instead of `320` bytes.
#[derive(Clone)]
pub struct HitTestEntry {
    /// Element/render ID.
    pub target: RenderId,

    /// Data-plane identity of this target's owner-local pointer handler.
    pub pointer_target: Option<PointerTarget>,

    /// Mouse cursor for this target.
    pub cursor: CursorRequest,

    /// How many entries this target's subtree put on the path, immediately before this
    /// entry (the path is leaf-first): the hits that landed inside it. Set by the render
    /// walk; `0` for a leaf and for an entry made by hand.
    pub subtree_entries: usize,

    /// Composed global-to-local transform for this entry's coordinate space,
    /// assembled by [`HitTestResult::add`] (see [`Self::transform`]).
    pub(crate) transform: EntryTransform,

    /// Rare scroll/pan-zoom/smart-zoom targets, hover annotation, and metadata.
    extras: Option<Box<HitEntryExtras>>,
}

// The Web and 32-bit Android have shorter pointers.
#[cfg(target_pointer_width = "64")]
const _: () = assert!(std::mem::size_of::<HitTestEntry>() == 88);

impl std::fmt::Debug for HitTestEntry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let extras = self.extras.as_deref();
        f.debug_struct("HitTestEntry")
            .field("target", &self.target)
            .field("has_transform", &self.transform.is_some())
            .field("has_pointer_target", &self.pointer_target.is_some())
            .field("cursor", &self.cursor)
            .field(
                "has_scroll_target",
                &extras.is_some_and(|e| e.scroll_target.is_some()),
            )
            .field(
                "has_pan_zoom_target",
                &extras.is_some_and(|e| e.pan_zoom_target.is_some()),
            )
            .field(
                "has_smart_zoom_target",
                &extras.is_some_and(|e| e.smart_zoom_target.is_some()),
            )
            .field(
                "has_mouse_annotation",
                &extras.is_some_and(|e| e.mouse_annotation.is_some()),
            )
            // Presence, not contents: the payload is `dyn Any` and has no
            // useful `Debug`. It is the flag that separates "no tag here" from
            // "tagged, but the downcast asked for another type" -- two states a
            // hit-test log otherwise cannot tell apart.
            .field(
                "has_metadata",
                &extras.is_some_and(|e| e.metadata.is_some()),
            )
            .finish_non_exhaustive()
    }
}

impl HitTestEntry {
    /// Creates a new entry with just a target.
    pub fn new(target: RenderId) -> Self {
        Self {
            target,
            pointer_target: None,
            cursor: CursorRequest::Defer,
            subtree_entries: 0,
            transform: EntryTransform::None,
            extras: None,
        }
    }

    fn extras_mut(&mut self) -> &mut HitEntryExtras {
        self.extras.get_or_insert_with(Box::default)
    }

    /// The composed global-to-local transform for this entry's coordinate
    /// space.
    ///
    /// Assembled by [`HitTestResult`] as the walk descends. The raw
    /// primitives [`HitTestResult::push_offset`] and
    /// [`HitTestResult::push_transform`] push whatever they are given
    /// VERBATIM -- they do not invert. It is the higher-level scope helpers
    /// [`HitTestResult::with_paint_offset`] and
    /// [`HitTestResult::with_paint_transform`] that push each level's OWN
    /// INVERSE, so `HitTestResult::last_transform` folds those inverses
    /// left-multiplied in descent order and the result already maps global
    /// to local -- no further inversion is needed at delivery.
    ///
    /// Set automatically when added to [`HitTestResult`].
    #[must_use]
    pub fn transform(&self) -> Option<Matrix4> {
        self.transform.to_matrix()
    }

    /// Replaces the composed global-to-local transform on a standalone entry.
    pub fn set_transform(&mut self, transform: Option<Matrix4>) {
        self.transform = EntryTransform::from_option(transform);
    }

    /// Builder: the number of entries this target's subtree put on the path just before
    /// it ([`subtree_entries`](Self::subtree_entries)).
    #[must_use]
    pub fn subtree_entries(mut self, count: usize) -> Self {
        self.subtree_entries = count;
        self
    }

    /// Builder: attach an opaque payload for searchers to find.
    ///
    /// After dispatch the framework destroys each entry's payload on its own,
    /// under containment, so a later entry's destructor cannot replace the
    /// first failure. A payload destructor that panics while the thread is
    /// already unwinding aborts, as in std (ADR-0281). Use
    /// [`HitTestEntry::take_metadata`] to move the payload out of an owned entry.
    #[must_use]
    pub fn metadata(mut self, payload: HitMetadata) -> Self {
        self.extras_mut().metadata = Some(payload);
        self
    }

    /// Moves the opaque payload out of this entry, leaving `None`.
    pub fn take_metadata(&mut self) -> Option<HitMetadata> {
        self.extras.as_mut()?.metadata.take()
    }

    /// The payload downcast to `T`, or `None` if absent or a different type.
    #[must_use]
    pub fn metadata_as<T: std::any::Any>(&self) -> Option<&T> {
        self.extras.as_ref()?.metadata.as_ref()?.downcast_ref::<T>()
    }

    pub(crate) fn hit_metadata(&self) -> Option<&HitMetadata> {
        self.extras.as_ref()?.metadata.as_ref()
    }

    /// Builder: show `cursor` over this target (an icon, an image or none).
    #[must_use]
    pub fn cursor(mut self, cursor: impl Into<Cursor>) -> Self {
        self.cursor = CursorRequest::Show(cursor.into());
        self
    }

    /// Builder: contribute an explicit cursor or defer to the next entry.
    #[must_use]
    pub fn cursor_request(mut self, cursor: CursorRequest) -> Self {
        self.cursor = cursor;
        self
    }

    /// Builder: set mouse-tracker annotation.
    #[must_use]
    pub fn mouse_annotation(mut self, annotation: MouseTrackerAnnotation) -> Self {
        self.extras_mut().mouse_annotation = Some(annotation);
        self
    }

    /// Mouse-tracker annotation contributed by this target, if any.
    #[must_use]
    pub fn mouse_tracker_annotation(&self) -> Option<&MouseTrackerAnnotation> {
        self.extras.as_ref()?.mouse_annotation.as_ref()
    }

    /// Builder: set the owner-local pointer target identity.
    #[must_use]
    pub fn pointer_target(mut self, target: PointerTarget) -> Self {
        self.pointer_target = Some(target);
        self
    }

    /// Builder: set the owner-local scroll target identity.
    #[must_use]
    pub fn scroll_target(mut self, target: ScrollTarget) -> Self {
        self.extras_mut().scroll_target = Some(target);
        self
    }

    pub(crate) fn scroll_target_ref(&self) -> Option<&ScrollTarget> {
        self.extras.as_ref()?.scroll_target.as_ref()
    }

    /// Builder: set the owner-local pan-zoom target identity.
    #[must_use]
    pub fn pan_zoom_target(mut self, target: PanZoomTarget) -> Self {
        self.extras_mut().pan_zoom_target = Some(target);
        self
    }

    pub(crate) fn pan_zoom_target_ref(&self) -> Option<&PanZoomTarget> {
        self.extras.as_ref()?.pan_zoom_target.as_ref()
    }

    /// Builder: set the owner-local smart zoom target identity.
    #[must_use]
    pub fn smart_zoom_target(mut self, target: SmartZoomTarget) -> Self {
        self.extras_mut().smart_zoom_target = Some(target);
        self
    }

    pub(crate) fn smart_zoom_target_ref(&self) -> Option<&SmartZoomTarget> {
        self.extras.as_ref()?.smart_zoom_target.as_ref()
    }
}

#[derive(Debug, Default)]
struct SpareMatrices {
    pool: Vec<std::rc::Rc<Matrix4>>,
    minted: usize,
}

impl Clone for SpareMatrices {
    fn clone(&self) -> Self {
        Self::default()
    }
}

impl SpareMatrices {
    const fn new() -> Self {
        Self {
            pool: Vec::new(),
            minted: 0,
        }
    }

    fn take_or_alloc(&mut self, matrix: Matrix4) -> std::rc::Rc<Matrix4> {
        if let Some(mut rc) = self.pool.pop()
            && let Some(slot) = std::rc::Rc::get_mut(&mut rc)
        {
            *slot = matrix;
            return rc;
        }
        self.minted += 1;
        if self.pool.capacity() < self.minted {
            self.pool.reserve(self.minted - self.pool.len());
        }
        std::rc::Rc::new(matrix)
    }

    fn classify(&mut self, matrix: Matrix4) -> EntryTransform {
        match bit_exact_2d_translation(&matrix) {
            Some(offset)
                if offset.dx.to_bits() == ZERO_BITS && offset.dy.to_bits() == ZERO_BITS =>
            {
                EntryTransform::Identity
            }
            Some(offset) => EntryTransform::Offset(offset),
            None => EntryTransform::Matrix(self.take_or_alloc(matrix)),
        }
    }

    fn reclaim_from(&mut self, path: &mut [HitTestEntry]) {
        for entry in path {
            if let EntryTransform::Matrix(rc) = std::mem::take(&mut entry.transform)
                && std::rc::Rc::strong_count(&rc) == 1
                && self.pool.len() < self.pool.capacity()
            {
                self.pool.push(rc);
            }
        }
    }
}

// ============================================================================
// HIT TEST RESULT (Base)
// ============================================================================

/// The hit targets under one position, leaf first, and the transform stack of the walk that
/// collects them.
///
/// [`HitPaths::path`] gives one whose storage is used again by the next.
#[derive(Debug, Clone, Default)]
pub struct HitTestResult {
    /// Path of hit entries (most specific first).
    path: Vec<HitTestEntry>,

    /// Global transform stack; empty is the identity.
    transforms: Vec<Matrix4>,

    /// Local transform parts (optimization - not globalized yet).
    local_transforms: Vec<TransformPart>,

    /// Local matrices referenced by `TransformPart::Matrix(index)`.
    local_matrices: Vec<Matrix4>,

    /// Reusable `Rc<Matrix4>` pool for non-offset entries across warm walks.
    spare_matrices: SpareMatrices,

    /// See [`Self::await_frame`].
    awaits_frame: bool,

    /// Where the storage goes when this result is dropped; `None` frees it.
    home: Option<HitPaths>,
}

/// The storage of finished hit paths, kept for the walks that follow.
///
/// A pointer over a deep tree makes a path or two for each event and each painted frame. A
/// presentation keeps one of these ([`GestureBinding::hit_paths`]), so a walk after the first few
/// allocates nothing. A path that is dropped gives its storage back, wherever it was queued or
/// delivered. Clones share the storage.
///
/// [`GestureBinding::hit_paths`]: crate::binding::GestureBinding::hit_paths
#[derive(Clone, Default)]
pub struct HitPaths {
    spare: std::rc::Rc<std::cell::RefCell<SmallVec<[HitPathStorage; HitPaths::KEPT]>>>,
}

/// The empty buffers of a [`HitTestResult`].
#[derive(Default)]
struct HitPathStorage {
    path: Vec<HitTestEntry>,
    transforms: Vec<Matrix4>,
    local_transforms: Vec<TransformPart>,
    local_matrices: Vec<Matrix4>,
    spare_matrices: SpareMatrices,
}

impl HitPaths {
    /// Paths alive at once in a frame: a queued hover move, the refresh of a resting pointer, and
    /// the wider walk of its hit slop.
    const KEPT: usize = 3;

    /// Most entries or transforms of a storage that is kept. One walk through a deeper tree does not hold its
    /// memory for the life of the presentation.
    const KEPT_ENTRIES: usize = 256;

    /// An empty path over kept storage, or over none yet.
    #[must_use]
    pub fn path(&self) -> HitTestResult {
        let HitPathStorage {
            path,
            transforms,
            local_transforms,
            local_matrices,
            spare_matrices,
        } = self.spare.borrow_mut().pop().unwrap_or_default();
        HitTestResult {
            path,
            transforms,
            local_transforms,
            local_matrices,
            spare_matrices,
            awaits_frame: false,
            home: Some(self.clone()),
        }
    }

    /// Keeps `storage`, already emptied, if there is room for it.
    fn keep(&self, storage: HitPathStorage) {
        let deepest = (storage.path.capacity())
            .max(storage.transforms.capacity())
            .max(storage.local_transforms.capacity())
            .max(storage.local_matrices.capacity())
            .max(storage.spare_matrices.pool.capacity());
        let mut spare = self.spare.borrow_mut();
        if spare.len() < Self::KEPT && (1..=Self::KEPT_ENTRIES).contains(&deepest) {
            spare.push(storage);
        }
    }
}

impl std::fmt::Debug for HitPaths {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HitPaths")
            .field("spare", &self.spare.borrow().len())
            .finish()
    }
}

/// Transform part for lazy globalization.
#[derive(Debug, Clone, Copy)]
enum TransformPart {
    Matrix(usize),
    Offset(Offset<f64>),
}

const _: () = assert!(std::mem::size_of::<TransformPart>() == 24);

impl TransformPart {
    /// Multiply this transform part with a matrix (left multiplication).
    fn multiply(self, matrices: &[Matrix4], rhs: Matrix4) -> Matrix4 {
        match self {
            TransformPart::Matrix(index) => matrices[index] * rhs,
            TransformPart::Offset(o) => {
                // Left multiply: Translation(o.dx, o.dy, 0) * rhs in-place across the 4
                // column-major columns (8 FMA operations instead of constructing a 128-byte
                // Matrix4 and performing a general 64-multiply 4x4 product).
                let mut out = rhs;
                for col in 0..4 {
                    let base = col * 4;
                    let w = out.m[base + 3];
                    out.m[base] += o.dx * w;
                    out.m[base + 1] += o.dy * w;
                }
                out
            }
        }
    }
}

impl Drop for HitTestResult {
    /// A path that is simply dropped, such as a replaced queued hover packet,
    /// still destroys its payloads one at a time: dropping the `Vec` would run
    /// a second failing payload destructor inside the first one's unwind and
    /// abort. The first failure propagates; while the thread is already
    /// unwinding it is discarded instead of starting a second panic.
    fn drop(&mut self) {
        let mut first = FirstPanic::new();
        self.retire_entries(&mut first);
        if let Some(home) = self.home.take() {
            // The entries go before the store is borrowed: dropping one runs code of its own.
            self.clear();
            home.keep(HitPathStorage {
                path: std::mem::take(&mut self.path),
                transforms: std::mem::take(&mut self.transforms),
                local_transforms: std::mem::take(&mut self.local_transforms),
                local_matrices: std::mem::take(&mut self.local_matrices),
                spare_matrices: std::mem::take(&mut self.spare_matrices),
            });
        }
        first.resume();
    }
}

/// Destroy each hit-test entry's metadata payload individually under
/// containment, keeping the first failure (ADR-0281 §3).
pub(crate) fn retire_hit_entries(entries: &mut [HitTestEntry], first: &mut FirstPanic) {
    for entry in entries {
        let Some(metadata) = entry.take_metadata() else {
            continue;
        };
        let retired = caught(|| drop(metadata));
        keep_first(first, retired, "hit-test metadata retirement");
    }
}

impl HitTestResult {
    /// Retire framework-owned entries individually after dispatch, outside any
    /// binding borrow. An opaque payload's destructor may reenter or fail.
    pub(crate) fn retire_metadata(mut self, first: &mut FirstPanic) {
        self.retire_entries(first);
    }

    /// Destroy each entry's payload on its own, under containment, keeping
    /// the first failure.
    fn retire_entries(&mut self, first: &mut FirstPanic) {
        retire_hit_entries(&mut self.path, first);
    }

    /// Creates an empty hit test result. It allocates nothing until an entry
    /// or a transform is added: an empty transform stack is the identity.
    pub const fn new() -> Self {
        Self {
            path: Vec::new(),
            transforms: Vec::new(),
            local_transforms: Vec::new(),
            local_matrices: Vec::new(),
            spare_matrices: SpareMatrices::new(),
            awaits_frame: false,
            home: None,
        }
    }

    /// An empty path beside this one, over the same [`HitPaths`] if this one came from one.
    #[must_use]
    pub fn sibling(&self) -> Self {
        self.home.as_ref().map_or_else(Self::new, HitPaths::path)
    }

    /// Wraps another result (shares the same path).
    pub fn wrap(other: &mut HitTestResult) -> &mut Self {
        other
    }

    /// Returns the path of hit entries.
    #[inline]
    pub fn path(&self) -> &[HitTestEntry] {
        &self.path
    }

    /// Consumes this result and moves its hit path out without cloning.
    #[inline]
    #[must_use]
    pub(crate) fn into_path(mut self) -> Vec<HitTestEntry> {
        std::mem::take(&mut self.path)
    }

    /// Returns mutable path.
    #[inline]
    pub fn path_mut(&mut self) -> &mut Vec<HitTestEntry> {
        &mut self.path
    }

    /// Globalizes all local transforms.
    fn globalize_transforms(&mut self) {
        if self.local_transforms.is_empty() {
            return;
        }

        let mut last = *self.transforms.last().unwrap_or(&Matrix4::identity());
        for part in &self.local_transforms {
            last = part.multiply(&self.local_matrices, last);
            self.transforms.push(last);
        }
        self.local_transforms.clear();
        self.local_matrices.clear();
    }

    /// Returns the current (last) transform.
    fn last_transform(&mut self) -> Matrix4 {
        self.globalize_transforms();
        *self.transforms.last().unwrap_or(&Matrix4::identity())
    }

    /// Adds an entry to the path.
    pub fn add(&mut self, mut entry: HitTestEntry) {
        entry.transform = if self.transforms.is_empty() && self.local_transforms.is_empty() {
            EntryTransform::Identity
        } else {
            let last = self.last_transform();
            self.spare_matrices.classify(last)
        };
        self.path.push(entry);
    }

    /// Pushes a transform matrix onto the stack, VERBATIM -- no inversion.
    ///
    /// This is the raw primitive: it pushes exactly the matrix it is given.
    /// [`HitTestEntry::transform`] is documented to be the
    /// stack accumulating the GLOBAL-TO-LOCAL mapping as the walk descends,
    /// so the CALLER is responsible for passing this method the inverse of
    /// whatever forward (paint-direction) transform the level represents.
    /// Prefer [`HitTestResult::with_paint_transform`], which computes and
    /// pushes that inverse for you and pops it automatically. Pushing the
    /// forward matrix here by mistake is exactly the composition-order bug
    /// `with_paint_offset`/`with_paint_transform` exist to prevent -- see
    /// their docs.
    pub fn push_transform(&mut self, transform: Matrix4) {
        let index = self.local_matrices.len();
        self.local_matrices.push(transform);
        self.local_transforms.push(TransformPart::Matrix(index));
    }

    /// Pushes an offset translation onto the stack, VERBATIM -- no negation.
    ///
    /// This is the raw primitive: `push_offset(o)` pushes `translate(+o)`
    /// exactly as given. Same caller-must-invert contract as
    /// [`HitTestResult::push_transform`] -- for a pure translation the
    /// inverse of "translate by `offset`" is "translate by `-offset`", so a
    /// caller composing a global-to-local stack must pass `-offset`, not
    /// `offset`. Prefer [`HitTestResult::with_paint_offset`], which negates
    /// and pops for you.
    pub fn push_offset(&mut self, offset: Offset<f64>) {
        self.local_transforms.push(TransformPart::Offset(offset));
    }

    /// Pops the last transform from the stack.
    pub fn pop_transform(&mut self) {
        match self.local_transforms.pop() {
            Some(TransformPart::Matrix(_)) => {
                let popped = self.local_matrices.pop();
                debug_assert!(popped.is_some());
            }
            Some(TransformPart::Offset(_)) => {}
            None => {
                self.transforms.pop();
            }
        }
    }

    /// Runs `f` with `offset` pushed onto the transform stack and
    /// pops the transform before returning, regardless of `f`'s
    /// return value.
    ///
    /// The push/pop pair is expressed as a scope via a closure.
    ///
    /// # Why the offset is negated
    ///
    /// This pushes `-offset`, not `offset`:
    /// the transform stack accumulates the GLOBAL-TO-LOCAL mapping as the
    /// walk descends, so each level must push its own inverse. For a pure
    /// translation the inverse of "translate by `offset`" is "translate by
    /// `-offset`". Pushing the forward (un-negated) offset here recorded a
    /// composed transform that was `inv(B)·inv(A)`'s mirror-image
    /// `inv(A)·inv(B)` for any chain mixing offsets with a non-commuting
    /// matrix transform (e.g. a scaled `Transform` ancestor) -- correct only
    /// when every part in the chain is a pure translation, where the two
    /// compositions coincide. See `crates/flui-widgets/tests/parity/
    /// pointer_local_position_test.rs` for the regression this fixes.
    ///
    /// # Why a closure and not a guard
    ///
    /// The pre-fix
    /// `paint_offset_scope -> TransformGuard<'_>` API held an
    /// exclusive `&'a mut HitTestResult` borrow for the guard's
    /// lifetime. Calls like
    /// `let _g = result.paint_offset_scope(off); result.add(entry);`
    /// did **not** compile -- the second mutating call was rejected
    /// because the guard still held the borrow. The closure-based
    /// shape sidesteps the borrow conflict: `f` receives
    /// `&mut Self` and can call any mutating method
    /// (`add`, `push_transform`, nested `with_paint_*`) freely
    /// inside the scope.
    ///
    /// # Panic semantics
    ///
    /// The entry transform depth is restored both on return and on unwind.
    /// A caller may catch a descendant's panic and continue the same hit walk
    /// without giving the next entry the failed descendant's coordinate space.
    /// Non-finite offsets return `None` without invoking the subtree.
    #[must_use = "None means the subtree was not visited"]
    pub fn with_paint_offset<F, R>(&mut self, offset: Offset<f64>, f: F) -> Option<R>
    where
        F: FnOnce(&mut Self) -> R,
    {
        if !offset.dx.is_finite() || !offset.dy.is_finite() {
            return None;
        }
        let depth = self.transforms.len() + self.local_transforms.len();
        self.push_offset(-offset);
        let guard = TransformGuard {
            result: self,
            depth,
        };
        Some(f(&mut *guard.result))
    }

    /// Runs `f` with the INVERSE of `transform` pushed onto the transform
    /// stack and pops it before returning.
    ///
    /// See [`with_paint_offset`](Self::with_paint_offset) for the negation
    /// rationale and the closure-vs-guard discussion; this is the
    /// matrix-typed sibling for
    /// callers that need a full 4x4 transform rather than a paint-offset --
    /// same caller-supplies-the-forward-matrix, callee-inverts-it contract.
    ///
    /// Returns `None` without invoking `f` or changing the transform stack if
    /// the computed inverse is not admitted by [`Matrix4::try_inverse`].
    /// Otherwise returns `Some(f(...))`. The inverse uses the full matrix,
    /// including perspective; this scope does not remove perspective terms.
    ///
    /// The entry transform depth is restored on return and unwind, just as for
    /// [`with_paint_offset`](Self::with_paint_offset).
    #[must_use = "None means the subtree was not visited"]
    pub fn with_paint_transform<F, R>(&mut self, transform: Matrix4, f: F) -> Option<R>
    where
        F: FnOnce(&mut Self) -> R,
    {
        let inverse = transform.try_inverse()?;
        Some(self.with_inverse_transform(inverse, f))
    }

    /// Runs `f` with `inverse` — a paint transform's inverse the caller has
    /// already computed — pushed verbatim, and pops it before returning.
    ///
    /// For a walk that inverts a level's transform once and needs the inverse
    /// itself too (to map the position into the child's space). Depth is
    /// restored on return and unwind, as for
    /// [`with_paint_transform`](Self::with_paint_transform).
    pub fn with_inverse_transform<F, R>(&mut self, inverse: Matrix4, f: F) -> R
    where
        F: FnOnce(&mut Self) -> R,
    {
        let depth = self.transforms.len() + self.local_transforms.len();
        self.push_transform(inverse);
        let guard = TransformGuard {
            result: self,
            depth,
        };
        f(&mut *guard.result)
    }

    /// Returns the number of entries.
    #[inline]
    pub fn len(&self) -> usize {
        self.path.len()
    }

    /// Returns true if empty.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.path.is_empty()
    }

    /// Returns an iterator over the entries.
    #[inline]
    pub fn iter(&self) -> impl Iterator<Item = &HitTestEntry> {
        self.path.iter()
    }

    /// Returns an iterator over entries with scroll targets.
    pub(crate) fn entries_with_scroll_targets(&self) -> impl Iterator<Item = &HitTestEntry> {
        self.path.iter().filter(|e| e.scroll_target_ref().is_some())
    }

    /// Returns an iterator over entries with pan-zoom targets.
    pub(crate) fn entries_with_pan_zoom_targets(&self) -> impl Iterator<Item = &HitTestEntry> {
        self.path
            .iter()
            .filter(|e| e.pan_zoom_target_ref().is_some())
    }

    /// Says that what is under the position is told only by the next frame: a node kept the hit, since
    /// the window shows its content elsewhere than it is laid out. Hover stays as it is until then.
    pub const fn await_frame(&mut self) {
        self.awaits_frame = true;
    }

    /// Whether the walk met a node that [awaits the next frame](Self::await_frame).
    #[must_use]
    pub const fn awaits_frame(&self) -> bool {
        self.awaits_frame
    }

    /// Clears all entries and transforms.
    pub fn clear(&mut self) {
        self.transforms.clear();
        self.local_transforms.clear();
        self.local_matrices.clear();
        let mut first = FirstPanic::new();
        self.retire_entries(&mut first);
        self.spare_matrices.reclaim_from(&mut self.path);
        self.path.clear();
        self.awaits_frame = false;
        first.resume();
    }

    /// Dispatches a pointer event to every entry, leaf-first, through the
    /// active owner lane.
    ///
    /// Resolves an ephemeral route over the path's pointer targets, invokes it
    /// synchronously with per-entry local transforms and per-target panic
    /// isolation, and releases the route before returning (or before resuming
    /// a captured panic). Delivery never stops early: ordinary pointer events
    /// have no propagation result.
    ///
    /// Must run on the owner thread inside an active interaction lane scope
    /// (a binding's `dispatch_pointer` / owner scope). Without one, entries
    /// carrying pointer targets cannot be delivered; the typed boundary error
    /// is traced and the event is dropped.
    pub fn dispatch(&self, event: &PointerEvent) {
        self.dispatch_capturing_panic(event).resume();
    }

    /// Dispatch an ephemeral pointer route while returning the first target
    /// panic to a binding that still has later transaction phases to run.
    pub(crate) fn dispatch_capturing_panic(&self, event: &PointerEvent) -> FirstPanic {
        let Some(first_target) = self.path.iter().find_map(|e| e.pointer_target.as_ref()) else {
            return FirstPanic::new();
        };
        let handle = match first_target.lane_handle() {
            Ok(handle) => handle,
            Err(error) => {
                tracing::error!(
                    ?error,
                    "pointer dispatch outside an active interaction lane; event not delivered"
                );
                return FirstPanic::new();
            }
        };
        handle.dispatch_ephemeral_pointer(&self.path, event)
    }

    /// Dispatch a pointer event to every ordinary pointer target AND every
    /// mouse-hover region on this path together, leaf-first, in a single
    /// per-entry pass — the interleaved counterpart to
    /// [`dispatch_capturing_panic`](Self::dispatch_capturing_panic), which
    /// only knows about ordinary pointer targets.
    ///
    /// A `Listener` and a nested `MouseRegion` sharing this path must fire in
    /// hit-test order relative to EACH OTHER (one per-entry loop over the
    /// leaf-first path); calling
    /// [`dispatch_capturing_panic`](Self::dispatch_capturing_panic) and
    /// [`MouseTracker::dispatch_hover`](super::mouse_tracker::MouseTracker::dispatch_hover)
    /// as two separate full passes always delivers every ordinary target
    /// before every region, regardless of which is actually the leaf.
    ///
    /// Used only by the coalesced ephemeral hover-move dispatch path (see
    /// [`InteractionDispatchHandle::dispatch_hover_interleaved`](super::interaction_lane::InteractionDispatchHandle::dispatch_hover_interleaved)
    /// for the resolve/invoke detail); every other event kind keeps
    /// dispatching through
    /// [`dispatch_capturing_panic`](Self::dispatch_capturing_panic)
    /// unchanged.
    pub(crate) fn dispatch_hover_interleaved_capturing_panic(
        &self,
        event: &PointerEvent,
    ) -> FirstPanic {
        let first_handle = self
            .path
            .iter()
            .find_map(|e| e.pointer_target.as_ref().map(PointerTarget::lane_handle))
            .or_else(|| {
                self.path.iter().find_map(|e| {
                    e.mouse_tracker_annotation()
                        .and_then(|a| a.target.lane_handle().ok().map(Ok))
                })
            });
        let Some(first_handle) = first_handle else {
            return FirstPanic::new();
        };
        let handle = match first_handle {
            Ok(handle) => handle,
            Err(error) => {
                tracing::error!(
                    ?error,
                    "hover-interleaved dispatch outside an active interaction lane; \
                     event not delivered"
                );
                return FirstPanic::new();
            }
        };
        handle.dispatch_hover_interleaved(&self.path, event)
    }

    /// Dispatches a scroll event to all entries.
    pub fn dispatch_scroll(&self, event: &ScrollEvent) -> bool {
        self.dispatch_scroll_with_claim(event, |_| {})
    }

    pub(crate) fn dispatch_scroll_with_claim(
        &self,
        event: &ScrollEvent,
        mut claimed: impl FnMut(ScrollRoute),
    ) -> bool {
        for entry in &self.path {
            if let Some(target) = entry.scroll_target_ref().cloned() {
                let route = ScrollRoute {
                    target,
                    transform: super::interaction_lane::LocalEventTransform::capture_entry(
                        &entry.transform,
                    ),
                };
                if route.dispatch(event, || claimed(route.clone())) {
                    return true;
                }
            }
        }
        false
    }

    /// Offers a smart zoom to the path's smart zoom targets, leaf-first,
    /// each in its own space, stopping at the first one that claims it: an
    /// image inside a zoomable page answers before the page.
    ///
    /// Returns `true` when a target claimed the event.
    pub fn dispatch_smart_zoom(&self, event: &SmartZoomEvent) -> bool {
        for entry in &self.path {
            let Some(target) = entry.smart_zoom_target_ref().cloned() else {
                continue;
            };
            let handle = match target.lane_handle() {
                Ok(handle) => handle,
                Err(error) => {
                    tracing::debug!(
                        ?error,
                        "smart zoom dispatch skipped without an active owner lane"
                    );
                    continue;
                }
            };
            let local = match entry.transform() {
                Some(transform) => {
                    if !transform.is_invertible() {
                        continue;
                    }
                    let Some(local) = transform_smart_zoom_event(event, &transform) else {
                        continue;
                    };
                    local
                }
                None => *event,
            };
            match handle.invoke_smart_zoom_target(target, SmartZoomDispatch::new(local, *event)) {
                Ok(propagation) if propagation.should_stop() => return true,
                Ok(_) => {}
                Err(error) => {
                    tracing::debug!(
                        ?error,
                        "smart zoom target unavailable during owner-lane dispatch"
                    );
                }
            }
        }
        false
    }

    pub(crate) fn dispatch_pan_zoom_admitted(
        &self,
        event: &PanZoomEvent,
        claimed: &dyn Fn(PanZoomRoute),
        staged: &dyn Fn(PanZoomRoute, super::PanZoomRetirement),
        terminal: Option<&dyn Fn(PanZoomRoute) -> bool>,
    ) -> bool {
        for entry in &self.path {
            if let Some(target) = entry.pan_zoom_target_ref().cloned() {
                let route = PanZoomRoute {
                    target,
                    transform: super::interaction_lane::LocalEventTransform::capture_entry(
                        &entry.transform,
                    ),
                };
                let stage = |retirement| staged(route.clone(), retirement);
                let claim = || claimed(route.clone());
                let current = || terminal.is_some_and(|current| current(route.clone()));
                if route.dispatch_admitted(
                    event,
                    claim,
                    Some(super::PanZoomAdmissionAuthority {
                        stage: &stage,
                        claim: &claim,
                        terminal: terminal.map(|_| &current as &dyn Fn() -> bool),
                    }),
                ) {
                    return true;
                }
            }
        }
        false
    }

    /// Resolves the active mouse cursor: the first cursor a target along the
    /// path asks for, or the default arrow when none asks.
    #[must_use]
    pub fn resolve_cursor(&self) -> Cursor {
        self.path
            .iter()
            .find_map(|entry| match &entry.cursor {
                CursorRequest::Show(cursor) => Some(cursor.clone()),
                CursorRequest::Defer => None,
            })
            .unwrap_or(Cursor::Icon(CursorIcon::Default))
    }
}

// ============================================================================
// TRANSFORM GUARD (RAII helper)
// ============================================================================

/// RAII guard for transform stack management.
///
/// Restores the preceding transform depth when dropped, including on unwind.
#[must_use = "TransformGuard must be held to maintain the transform"]
#[derive(Debug)]
pub struct TransformGuard<'a> {
    result: &'a mut HitTestResult,
    depth: usize,
}

impl<'a> TransformGuard<'a> {
    /// Creates a guard that removes the current top transform and any later
    /// pushes on drop. Create it immediately after pushing the scoped transform.
    pub fn new(result: &'a mut HitTestResult) -> Self {
        let depth = (result.transforms.len() + result.local_transforms.len()).saturating_sub(1);
        Self { result, depth }
    }
}

impl Drop for TransformGuard<'_> {
    fn drop(&mut self) {
        if self.result.transforms.len() > self.depth {
            self.result.transforms.truncate(self.depth);
            self.result.local_transforms.clear();
            self.result.local_matrices.clear();
        } else {
            let keep_local = self.depth - self.result.transforms.len();
            if let Some(first_matrix) =
                self.result.local_transforms[keep_local..]
                    .iter()
                    .find_map(|part| match *part {
                        TransformPart::Matrix(index) => Some(index),
                        TransformPart::Offset(_) => None,
                    })
            {
                self.result.local_matrices.truncate(first_matrix);
            }
            self.result.local_transforms.truncate(keep_local);
        }
    }
}

// ============================================================================
// HELPER FUNCTIONS
// ============================================================================

pub(crate) fn transform_pointer_event(
    event: &PointerEvent,
    transform: &Matrix4,
) -> Option<PointerEvent> {
    if let PointerEvent::Move(movement) = event {
        return transform_move_event(movement, transform).map(PointerEvent::Move);
    }
    let mut local = event.clone();
    match &mut local {
        PointerEvent::Down(event) => event.sample = transform_sample(event.sample, transform)?,
        PointerEvent::Up(event) => event.sample = transform_sample(event.sample, transform)?,
        PointerEvent::ButtonChange(ButtonChange::Pressed(event)) => {
            event.sample = transform_sample(event.sample, transform)?;
        }
        PointerEvent::ButtonChange(ButtonChange::Released(event)) => {
            event.sample = transform_sample(event.sample, transform)?;
        }
        PointerEvent::Scroll(event) => *event = transform_scroll_event(event, transform)?,
        PointerEvent::PanZoom(event) => *event = transform_pan_zoom_event(event, transform)?,
        PointerEvent::SmartZoom(event) => *event = transform_smart_zoom_event(event, transform)?,
        PointerEvent::TouchpadHold(event) => {
            event.position = transform_position(event.position, transform)?;
        }
        PointerEvent::TouchpadSwipe(event) => *event = transform_swipe_event(event, transform)?,
        PointerEvent::Enter(event) | PointerEvent::Leave(event) => {
            if let Some(position) = event.position {
                event.position = Some(transform_position(position, transform)?);
            }
        }
        // The resting point is localized; the delta is the device's motion,
        // which no transform of the content changes.
        PointerEvent::RawMotion(event) => {
            if let Some(position) = event.position {
                event.position = Some(transform_position(position, transform)?);
            }
        }
        // Cancel and device lifecycle carry no geometry; a variant added later
        // is delivered unlocalized until it is named above.
        _ => {}
    }
    Some(local)
}

/// Localize each source reading directly into the required owned histories.
fn transform_move_event(event: &PointerMove, transform: &Matrix4) -> Option<PointerMove> {
    event
        .try_map_positions(|position| transform_position(position, transform).ok_or(()))
        .ok()
}

/// An event in the space of the route entry that hears it. One is kept for all
/// the entries of a route, and for the route's next event: a move's histories
/// are localized into the buffers of the one before, so only the first
/// allocates them.
#[derive(Default)]
pub(crate) struct LocalEvent(Option<PointerEvent>);

impl LocalEvent {
    /// `event` through `transform`, a composed global-to-local transform.
    /// `None` when a position of it cannot be localized, but for an `Up`: it
    /// ends the contact wherever it lands, so an entry whose plane has no point
    /// there hears the contact cancelled and not left pressed.
    pub(crate) fn localize(
        &mut self,
        event: &PointerEvent,
        transform: &Matrix4,
    ) -> Option<&PointerEvent> {
        self.localize_with(
            event,
            |position| transform_position(position, transform),
            |event| transform_pointer_event(event, transform),
        )
    }

    /// Fast path of [`Self::localize`] for a pure finite 2D translation:
    /// translates every sample by `offset` in two `f64` additions instead of
    /// 4x4 projective unprojection.
    pub(crate) fn localize_offset(
        &mut self,
        event: &PointerEvent,
        offset: Offset<f64>,
    ) -> Option<&PointerEvent> {
        self.localize_with(
            event,
            |position| offset_position(position, offset),
            |event| transform_pointer_event_offset(event, offset),
        )
    }

    fn localize_with(
        &mut self,
        event: &PointerEvent,
        map_position: impl Fn(PointerPosition) -> Option<PointerPosition>,
        map_event: impl FnOnce(&PointerEvent) -> Option<PointerEvent>,
    ) -> Option<&PointerEvent> {
        if let (PointerEvent::Move(source), Some(PointerEvent::Move(local))) = (event, &mut self.0)
        {
            source
                .try_map_positions_into(local, |position| map_position(position).ok_or(()))
                .ok()?;
        } else {
            let local = map_event(event);
            self.0 = Some(match (local, event) {
                (Some(local), _) => local,
                (None, PointerEvent::Up(up)) => PointerEvent::Cancel(PointerCancel::new(
                    up.pointer,
                    up.sample.time,
                    CancelReason::InvalidInput,
                )),
                (None, _) => return None,
            });
        }
        self.0.as_ref()
    }
}

#[inline]
fn offset_position(position: PointerPosition, offset: Offset<f64>) -> Option<PointerPosition> {
    let point = position.get();
    PointerPosition::try_new(Point::new(point.x + offset.dx, point.y + offset.dy)).ok()
}

fn transform_sample_offset(
    mut sample: PointerSample,
    offset: Offset<f64>,
) -> Option<PointerSample> {
    sample.position = offset_position(sample.position, offset)?;
    Some(sample)
}

fn transform_pan_zoom_event_offset(
    event: &PanZoomEvent,
    offset: Offset<f64>,
) -> Option<PanZoomEvent> {
    let mut local = *event;
    local.position = offset_position(event.position, offset)?;
    Some(local)
}

fn transform_scroll_event_offset(event: &ScrollEvent, offset: Offset<f64>) -> Option<ScrollEvent> {
    let mut local = *event;
    local.position = offset_position(event.position, offset)?;
    if event.delta.unit() == ScrollUnit::Pixels {
        let focal = event.position.get();
        let end_x = focal.x + event.delta.x();
        let end_y = focal.y + event.delta.y();
        if !end_x.is_finite()
            || !end_y.is_finite()
            || !(end_x + offset.dx).is_finite()
            || !(end_y + offset.dy).is_finite()
        {
            return None;
        }
    }
    Some(local)
}

fn transform_pointer_event_offset(
    event: &PointerEvent,
    offset: Offset<f64>,
) -> Option<PointerEvent> {
    if let PointerEvent::Move(movement) = event {
        return movement
            .try_map_positions(|position| offset_position(position, offset).ok_or(()))
            .ok()
            .map(PointerEvent::Move);
    }
    let mut local = event.clone();
    match &mut local {
        PointerEvent::Down(event) => event.sample = transform_sample_offset(event.sample, offset)?,
        PointerEvent::Up(event) => event.sample = transform_sample_offset(event.sample, offset)?,
        PointerEvent::ButtonChange(ButtonChange::Pressed(event)) => {
            event.sample = transform_sample_offset(event.sample, offset)?;
        }
        PointerEvent::ButtonChange(ButtonChange::Released(event)) => {
            event.sample = transform_sample_offset(event.sample, offset)?;
        }
        PointerEvent::Scroll(event) => *event = transform_scroll_event_offset(event, offset)?,
        PointerEvent::PanZoom(event) => *event = transform_pan_zoom_event_offset(event, offset)?,
        PointerEvent::SmartZoom(event) => {
            event.position = offset_position(event.position, offset)?;
        }
        PointerEvent::TouchpadHold(event) => {
            event.position = offset_position(event.position, offset)?;
        }
        PointerEvent::TouchpadSwipe(event) => {
            let mut localized = *event;
            localized.position = offset_position(event.position, offset)?;
            if let TouchpadSwipePhase::Update(travel) = event.phase {
                let focal = event.position.get();
                let end_x = focal.x + travel.get().dx;
                let end_y = focal.y + travel.get().dy;
                if !end_x.is_finite()
                    || !end_y.is_finite()
                    || !(end_x + offset.dx).is_finite()
                    || !(end_y + offset.dy).is_finite()
                {
                    return None;
                }
            }
            *event = localized;
        }
        PointerEvent::Enter(event) | PointerEvent::Leave(event) => {
            if let Some(position) = event.position {
                event.position = Some(offset_position(position, offset)?);
            }
        }
        PointerEvent::RawMotion(event) => {
            if let Some(position) = event.position {
                event.position = Some(offset_position(position, offset)?);
            }
        }
        _ => {}
    }
    Some(local)
}

/// Refuse a local coordinate that cannot be represented by the checked vocabulary.
fn transform_position(position: PointerPosition, transform: &Matrix4) -> Option<PointerPosition> {
    let point = position.get();
    let local = localize_point(Offset::new(point.x, point.y), transform)?;
    PointerPosition::try_new(Point::new(local.dx, local.dy)).ok()
}

/// Where the root-space `global` meets an entry's own plane, through the
/// entry's composed global-to-local `transform`: the ray through the screen
/// point is intersected with local `z = 0`, so a perspective ancestor maps
/// correctly. `None` when it cannot (a parallel ray, a point behind the
/// camera, a non-finite result). Every delivery that localizes a root-space
/// point to a hit entry goes through here.
pub(crate) fn localize_point(global: Offset<f64>, transform: &Matrix4) -> Option<Offset<f64>> {
    let (x, y) = transform.unproject_to_plane(global.dx, global.dy)?;
    Some(Offset::new(x, y))
}

fn transform_sample(mut sample: PointerSample, transform: &Matrix4) -> Option<PointerSample> {
    sample.position = transform_position(sample.position, transform)?;
    Some(sample)
}

/// Localize the focal point; scale and rotation are dimensionless and stay
/// as the source reported them.
fn transform_pan_zoom_event(event: &PanZoomEvent, transform: &Matrix4) -> Option<PanZoomEvent> {
    let mut local = *event;
    local.position = transform_position(event.position, transform)?;
    Some(local)
}

/// Localize the point to zoom about.
fn transform_smart_zoom_event(
    event: &SmartZoomEvent,
    transform: &Matrix4,
) -> Option<SmartZoomEvent> {
    let mut local = *event;
    local.position = transform_position(event.position, transform)?;
    Some(local)
}

/// Localize where the pointer rests and the travel, a displacement from that point.
pub(crate) fn transform_swipe_event(
    event: &TouchpadSwipeEvent,
    transform: &Matrix4,
) -> Option<TouchpadSwipeEvent> {
    let mut local = *event;
    local.position = transform_position(event.position, transform)?;
    if let TouchpadSwipePhase::Update(travel) = event.phase {
        let travel = transform_delta(transform, event.position, travel.get())?;
        local.phase = TouchpadSwipePhase::Update(SwipeOffset::try_new(travel).ok()?);
    }
    Some(local)
}

fn transform_scroll_event(event: &ScrollEvent, transform: &Matrix4) -> Option<ScrollEvent> {
    let mut local = *event;
    local.position = transform_position(event.position, transform)?;
    // Only Pixels describes a geometric displacement. Line/Page counts are
    // resolved by the consuming scrollable against its own metrics; treating
    // them as screen endpoints would silently change that quantity.
    if event.delta.unit() == ScrollUnit::Pixels {
        let delta = transform_delta(
            transform,
            event.position,
            Offset::new(event.delta.x(), event.delta.y()),
        )?;
        local.delta = ScrollDelta::try_new(ScrollUnit::Pixels, delta.dx, delta.dy).ok()?;
    }
    Some(local)
}

/// A projective displacement is a chord between two admitted plane points,
/// not a vector transformed at an unrelated global origin.
fn transform_delta(
    transform: &Matrix4,
    focal: PointerPosition,
    delta: Offset<f64>,
) -> Option<Offset<f64>> {
    let focal = focal.get();
    let endpoint_x = focal.x + delta.dx;
    let endpoint_y = focal.y + delta.dy;
    if !endpoint_x.is_finite() || !endpoint_y.is_finite() {
        return None;
    }
    let (origin_x, origin_y) = transform.unproject_to_plane(focal.x, focal.y)?;
    let (x, y) = transform.unproject_to_plane(endpoint_x, endpoint_y)?;
    let local = Offset::new(x - origin_x, y - origin_y);
    (local.dx.is_finite() && local.dy.is_finite()).then_some(local)
}

// ============================================================================
// TESTS
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use crate::events::PointerKind;

    #[test]
    fn dispatch_reaches_every_target_leaf_first_without_stopping() {
        use std::cell::RefCell;
        use std::rc::Rc;

        use crate::pointer::InteractionLane;

        let lane = InteractionLane::try_new().expect("lane");
        let handle = lane.dispatch_handle();
        let order = Rc::new(RefCell::new(Vec::new()));
        lane.enter(|| {
            let leaf_order = Rc::clone(&order);
            let leaf = handle
                .register_pointer(move |_| leaf_order.borrow_mut().push("leaf"))
                .expect("register leaf");
            let root_order = Rc::clone(&order);
            let root = handle
                .register_pointer(move |_| root_order.borrow_mut().push("root"))
                .expect("register root");

            // Leaf-first path order: children push their entries before the
            // ancestor. No propagation result exists to stop delivery early.
            let mut result = HitTestResult::new();
            result.add(HitTestEntry::new(RenderId::new(1)).pointer_target(leaf));
            result.add(HitTestEntry::new(RenderId::new(2)).pointer_target(root));

            let event = crate::events::make_down_event(Offset::new(50.0, 50.0), PointerKind::Mouse)
                .expect("finite input");
            result.dispatch(&event);
        });
        assert_eq!(&*order.borrow(), &["leaf", "root"]);
    }

    #[test]
    fn offset_transform_part_matches_full_matrix_product_for_affine_and_projective_rhs() {
        let mut affine = Matrix4::rotation_z(0.37) * Matrix4::scaling(1.75, -0.8, 1.2);
        affine.m[12] = 42.5;
        affine.m[13] = -19.25;

        let mut projective = affine;
        projective.m[3] = 0.004;
        projective.m[7] = -0.0025;
        projective.m[11] = 0.01;
        projective.m[15] = 1.5;

        let offset = Offset::new(-18.75, 63.5);
        for rhs in [affine, projective] {
            let fast = TransformPart::Offset(offset).multiply(&[], rhs);
            let full = Matrix4::translation(offset.dx, offset.dy, 0.0) * rhs;
            for (a, b) in fast.m.iter().zip(full.m.iter()) {
                assert!(
                    (a - b).abs() <= 1e-12,
                    "TransformPart::Offset direct column multiply must match Matrix4::translation * rhs: {fast:?} vs {full:?}"
                );
            }
        }
    }

    #[test]
    fn into_path_moves_entries_without_cloning() {
        let mut result = HitTestResult::new();
        result.add(HitTestEntry::new(RenderId::new(11)));
        result.add(HitTestEntry::new(RenderId::new(22)));
        let ptr = result.path().as_ptr();
        let moved = result.into_path();
        assert_eq!(moved.len(), 2);
        assert_eq!(moved.as_ptr(), ptr);
    }
}
