//! [`Overlay`] — an insertion-ordered stack of independently-managed layers.
//!
//! The first prerequisite for `Navigator`. [`Overlay`], [`OverlayEntry`],
//! [`OverlayEntryId`] and [`OverlayHandle`] are published from the crate root,
//! and so is the mutation surface: [`OverlayHandle::insert`]/[`rearrange`],
//! [`InsertPosition`], and the entry lifecycle
//! (`docs/adr/ADR-0076-public-overlay-mutation-api.md`).
//! `OverlayScope` and the `Theater`/`OverlayState`/`OverlayEntryView`
//! machinery stay `pub(crate)`.
//!
//! [`rearrange`]: OverlayHandle::rearrange
//!
//! The load-bearing contract, which the tests pin: **`entries` is ordered
//! bottom → top, and the last entry paints on top.** The build fills `children`
//! from the entries top-first and then reverses, and the theater's paint walks
//! first-onstage → last.
//!
//! # `opaque` / `maintain_state` / `skip_count`
//!
//! [`OverlayState::build`] walks the
//! entries **top-first**, keeps building until an [`opaque`] entry is reached, then
//! keep only the entries below it that set [`maintain_state`]. The kept-but-covered
//! entries end up as the *leading* children of the reversed list, so they are
//! exactly the first `skip_count` children — which [`RenderTheater`] does not lay
//! out, paint or hit-test.
//!
//! An entry below an opaque one **without** `maintain_state` is absent from the
//! view tree entirely: its state is disposed, and rebuilt fresh when it is
//! uncovered. Routes depend on this.
//!
//! # Modal entries
//!
//! A modal entry (a popup route's) hides every onstage entry below it from
//! semantics while leaving it laid out and painted: the page under a dialog
//! stays visible, and a screen reader reaches only the dialog. The count is the
//! plan's `semantics_blocked`, a prefix like `skip_count`, which
//! [`RenderTheater`] stops visiting for semantics. Toggling it changes no view
//! shape, so the covered entries keep their state.
//!
//! Two gaps, both recorded in the `entry` module: no ticker muting for the
//! covered entries, and no overlay sizing under unbounded constraints.
//!
//! [`opaque`]: OverlayEntry::set_opaque
//! [`maintain_state`]: OverlayEntry::set_maintain_state
//! [`RenderTheater`]: flui_objects::RenderTheater
//!
//! # Owner-thread state and re-entry
//!
//! [`OverlayHandle`] answers "how does something outside the tree mutate the
//! overlay?": an owned, `'static`, cloneable capability, not a `GlobalKey`
//! lookup. An entry's builder is an `Rc<dyn Fn>`, so the overlay and its
//! entries never leave the thread that built them: the shared state is
//! `RefCell`s behind an `Rc` (ADR-0323 §1). Mutation borrows the entry list,
//! changes it, releases it, and then schedules a rebuild through the
//! [`RebuildHandle`] the state published at `init_state`. No element-tree
//! borrow is held and no `GlobalKey` registry is consulted; `Navigator`
//! reaches its overlay the same way.
//!
//! No borrow of a cell is held across code this module does not own: an
//! entry's builder `Drop` (an entry leaving the list drops after the borrow
//! ends), a [`RebuildHandle`]'s `schedule` (run on a clone) or `Drop`, a
//! `tracing` event. Such code may call back into the overlay — insert,
//! remove, rearrange — and finds every cell free, so a re-entering call
//! cannot meet a `BorrowMutError`.
//!
//! [`RebuildHandle`]: flui_view::RebuildHandle

// The types (ADR-0076) and the mutation surface the navigator needs are public;
// the rest is reached by tests only and is built for them alone.

mod entry;
mod placement;
mod theater;

#[cfg(test)]
mod tests;

use std::cell::RefCell;
use std::fmt;
use std::rc::Rc;

pub use entry::{OverlayEntry, OverlayEntryId};
use flui_foundation::{CreationSite, RenderId, ViewKey};
use flui_objects::SubtreeAnchor;
use flui_view::element::ElementKind;
use flui_view::prelude::*;
use flui_view::{BoxedView, InheritedView, RebuildHandle, ValueKey, impl_inherited_view};
pub(crate) use placement::PopupRoom;
pub use placement::{AnchoredLayout, PlacementArea, PlacementMemory};

use self::theater::Theater;
use crate::anchored_box::AnchoredBox;
use crate::interaction::hidden_scope::HiddenScope;
use crate::tooltip::Tips;

/// Where [`OverlayHandle::insert`] places a new entry in the bottom → top list.
///
/// An enum, so "both above and below" is unrepresentable.
///
/// A reference entry the overlay does not hold (never inserted, or removed
/// since) falls back to [`Top`](Self::Top).
#[derive(Debug, Clone)]
#[expect(
    clippy::exhaustive_enums,
    reason = "an entry goes on top, above or below another"
)]
pub enum InsertPosition {
    /// Append — the new entry paints above every existing one. The default.
    Top,
    /// Directly above `.0`, i.e. at `index_of(entry) + 1`.
    Above(OverlayEntry),
    /// Directly below `.0`, i.e. at `index_of(entry)`.
    Below(OverlayEntry),
}

/// The entry list plus the capability to rebuild the mounted [`Overlay`].
///
/// Shared by `Rc` between the [`OverlayHandle`] the caller holds and the
/// `OverlayState` the framework owns. This is deliberate: mutation arrives from
/// outside the tree (from a `Navigator`'s route flush), so the list cannot
/// live behind `&mut OverlayState` — nothing can obtain one.
pub(crate) struct OverlayShared {
    /// Bottom → top. The last entry paints on top.
    ///
    /// Borrowed only while no code outside this module can run: an entry that
    /// leaves the list is moved out and dropped after the borrow ends, and a
    /// build reads a clone of the list. A re-entering builder `Drop` therefore
    /// always finds the cell free (see the module docs).
    entries: RefCell<Vec<OverlayEntry>>,

    /// `Some` only while the `Overlay` is mounted; published in `init_state` and
    /// cleared in `dispose` (never acquired in
    /// `build`). A handle for an unmounted overlay is the reason a stale
    /// [`OverlayHandle`] is inert rather than a panic.
    ///
    /// Borrowed only to read, clone, put or take the handle: `schedule` runs on
    /// a clone, and a replaced handle drops after the borrow ends.
    rebuild: RefCell<Option<RebuildHandle>>,

    /// Where the serving `Overlay`'s render node publishes its id: what an
    /// entry placed at a point given in another node's space (a context
    /// menu at a pointer) converts that point into.
    anchor: SubtreeAnchor,

    /// The serving `Overlay`'s pipeline cell, claimed and released with
    /// `rebuild` so floating placements can map window coordinates into the
    /// overlay's space during build.
    pipeline: RefCell<Option<flui_rendering::pipeline::PipelineCell>>,

    /// The `Overlay` elements mounted over this handle while another holds
    /// the slot, oldest first, each with its pipeline cell: the slot passes to
    /// the newest still mounted when the holder releases. A navigator whose
    /// old element, kept by a global key, is disposed after its new one
    /// mounted hands its overlay over this way. Bounded by the elements mounted
    /// over the handle: each leaves its entry when it is disposed.
    waiting: RefCell<Vec<Waiter>>,

    /// The tooltips of the views under this overlay: one shows at a time.
    tips: Tips,
}

/// An `Overlay` element waiting for a handle's rebuild slot, with the
/// pipeline cell it is mounted under.
struct Waiter {
    rebuild: RebuildHandle,
    pipeline: Option<flui_rendering::pipeline::PipelineCell>,
}

impl Drop for OverlayShared {
    fn drop(&mut self) {
        let entries =
            crate::support::retirement::RetiredValues(std::mem::take(self.entries.get_mut()));
        let rebuild = crate::support::retirement::Terminal::new(self.rebuild.get_mut().take());
        let pipeline = self.pipeline.get_mut().take();
        drop(entries);
        drop(rebuild);
        drop(pipeline);
    }
}

impl OverlayShared {
    /// Schedule the mounted overlay to rebuild. No-op when unmounted.
    pub(crate) fn schedule_rebuild(&self) {
        // Scheduled on a clone, so the slot is free if scheduling calls back.
        let handle = self.rebuild.borrow().clone();
        if let Some(handle) = handle {
            handle.schedule(flui_view::RebuildReason::StateChange);
        }
    }

    /// Retain the entries matching `keep`. Used by [`OverlayEntry::remove`].
    ///
    /// The entries that leave are moved out under the borrow and dropped after
    /// it, so a builder `Drop` they run may mutate this list.
    pub(crate) fn retain_entries(&self, keep: impl FnMut(&OverlayEntry) -> bool) {
        let removed = {
            let mut list = self.entries.borrow_mut();
            let (kept, removed): (Vec<OverlayEntry>, Vec<OverlayEntry>) =
                std::mem::take(&mut *list).into_iter().partition(keep);
            *list = kept;
            removed
        };
        drop(crate::support::retirement::RetiredValues(removed));
    }

    /// Take the rebuild slot for the mounted `Overlay` element `handle` names.
    ///
    /// One handle serves one mounted `Overlay`: if another live element already
    /// holds the slot, the caller builds nothing and waits, and the slot
    /// passes to the newest waiter when the holder releases. Re-claiming by the
    /// element that holds it is a no-op success.
    fn claim_rebuild(
        &self,
        handle: &RebuildHandle,
        pipeline: Option<&flui_rendering::pipeline::PipelineCell>,
    ) {
        // Decided under the borrow; replaced handles drop after it ends.
        let claim = {
            let mut slot = self.rebuild.borrow_mut();
            match slot.as_ref().filter(|held| held.is_active()) {
                Some(held) if held.element_id() != handle.element_id() => Err(held.element_id()),
                _ => Ok(slot.replace(handle.clone())),
            }
        };
        match claim {
            Ok(previous) => {
                let prev_pipeline =
                    std::mem::replace(&mut *self.pipeline.borrow_mut(), pipeline.cloned());
                drop(prev_pipeline);
                drop(previous);
            }
            Err(holder) => {
                let replaced = {
                    let mut waiting = self.waiting.borrow_mut();
                    let replaced = waiting
                        .iter()
                        .position(|waiter| waiter.rebuild.element_id() == handle.element_id())
                        .map(|index| waiting.remove(index));
                    waiting.push(Waiter {
                        rebuild: handle.clone(),
                        pipeline: pipeline.cloned(),
                    });
                    replaced
                };
                drop(replaced);
                // Logged once the wait is recorded: a subscriber is user code.
                tracing::debug!(
                    holder = ?holder,
                    waiting = ?handle.element_id(),
                    "an OverlayHandle is mounted by another Overlay; this one builds nothing \
                     until that one leaves"
                );
            }
        }
    }

    /// Whether the `Overlay` element `element` holds the rebuild slot.
    fn is_served_by(&self, element: Option<flui_foundation::ElementId>) -> bool {
        self.rebuild
            .borrow()
            .as_ref()
            .is_some_and(|held| held.element_id() == element)
    }

    /// Give the rebuild slot back, but only if `element` holds it, and pass it
    /// to the newest waiting `Overlay` that is still mounted, which then
    /// rebuilds. A waiting element that leaves withdraws its wait.
    fn release_rebuild(&self, element: Option<flui_foundation::ElementId>) {
        let serving = self.is_served_by(element);
        let (successor, dropped) = {
            let mut waiting = self.waiting.borrow_mut();
            let mut dropped: smallvec::SmallVec<[Waiter; 2]> = smallvec::SmallVec::new();
            if let Some(index) = waiting
                .iter()
                .position(|waiter| waiter.rebuild.element_id() == element)
            {
                dropped.push(waiting.remove(index));
            }
            let mut successor = None;
            if serving {
                while let Some(waiter) = waiting.pop() {
                    if waiter.rebuild.is_active() {
                        successor = Some(waiter);
                        break;
                    }
                    dropped.push(waiter);
                }
            }
            (successor, dropped)
        };
        drop(dropped);
        if !serving {
            return;
        }
        let (next, next_pipeline) = match successor {
            Some(Waiter { rebuild, pipeline }) => (Some(rebuild), pipeline),
            None => (None, None),
        };
        let released = std::mem::replace(&mut *self.rebuild.borrow_mut(), next.clone());
        let released_pipeline = std::mem::replace(&mut *self.pipeline.borrow_mut(), next_pipeline);
        // Dropped and scheduled once every borrow has ended.
        drop(released_pipeline);
        drop(released);
        if let Some(next) = next {
            next.schedule(flui_view::RebuildReason::StateChange);
        }
    }

    /// The entries of `candidates` this overlay may take: not owned by another
    /// live overlay, not already in this list, and not repeated within
    /// `candidates` (the first occurrence wins). None of the refusals panics
    /// (PANIC-POLICY: this is caller error); the caller logs them once its
    /// mutation is committed, since a `tracing` subscriber is code this module
    /// does not own and must not run between the check and the commit.
    fn admissible(
        self: &Rc<Self>,
        candidates: &[OverlayEntry],
        held_ok: bool,
    ) -> (Vec<OverlayEntry>, Refusals) {
        // Nothing below runs code this module does not own: an upgraded
        // `owner` is never the last strong handle, since one outside it made
        // the upgrade succeed.
        let list = self.entries.borrow();
        let mut accepted: Vec<OverlayEntry> = Vec::with_capacity(candidates.len());
        let mut refusals = Refusals(Vec::new());
        for entry in candidates {
            let refusal = if entry
                .attached_overlay()
                .is_some_and(|owner| !Rc::ptr_eq(&owner, self))
            {
                Some(Refusal::OtherOverlay)
            } else if accepted.iter().any(|seen| seen.is_same(entry)) {
                Some(Refusal::Repeated)
            } else if !held_ok && list.iter().any(|held| held.is_same(entry)) {
                Some(Refusal::AlreadyHeld)
            } else {
                None
            };
            match refusal {
                Some(refusal) => refusals.0.push((entry.id(), refusal)),
                None => accepted.push(entry.clone()),
            }
        }
        (accepted, refusals)
    }
}

/// Why [`OverlayShared::admissible`] refused an entry.
#[derive(Debug, Clone, Copy)]
enum Refusal {
    OtherOverlay,
    Repeated,
    AlreadyHeld,
}

/// The entries one insertion refused, logged by [`log`](Self::log) once the
/// insertion is committed and no cell is borrowed.
#[derive(Debug)]
#[must_use = "a refusal is reported by `log`"]
struct Refusals(Vec<(OverlayEntryId, Refusal)>);

impl Refusals {
    fn log(self) {
        for (entry, refusal) in self.0 {
            let entry = entry.get();
            match refusal {
                Refusal::OtherOverlay => tracing::error!(
                    entry,
                    "OverlayEntry belongs to another overlay; remove it there first"
                ),
                Refusal::Repeated => {
                    tracing::error!(entry, "OverlayEntry passed twice in one call");
                }
                Refusal::AlreadyHeld => {
                    tracing::error!(entry, "OverlayEntry is already in this overlay");
                }
            }
        }
    }
}

/// An owned, `'static` capability to mutate an [`Overlay`]'s entry list.
///
/// Create one with [`OverlayHandle::new`], hand a clone to [`Overlay::new`],
/// and keep one: every clone names the same overlay (ADR-0076).
///
/// The entry list lives here, not in the mounted view, so mutation is legal at
/// any time:
///
/// - **before mount**, the first build reads whatever the list holds;
/// - **while mounted**, each mutation schedules the overlay to rebuild;
/// - **after unmount**, the list still changes but nothing rebuilds. The
///   change takes effect if an [`Overlay`] mounts with this handle again.
///
/// `Navigator` holds one purely to call `rearrange`. A `GlobalKey` lookup would
/// not merely be unnecessary but hazardous here: resolving it from inside a
/// tree-borrow callback would nest the `WidgetsBinding` registry lock inside
/// the lock already held for the ancestor walk.
#[derive(Clone)]
pub struct OverlayHandle {
    shared: Rc<OverlayShared>,
}

impl OverlayHandle {
    /// A handle to an empty entry list that no [`Overlay`] has mounted yet.
    ///
    /// Insert entries now or later, then build `Overlay::new(handle.clone())`.
    #[must_use]
    pub fn new() -> Self {
        Self {
            shared: Rc::new(OverlayShared {
                entries: RefCell::new(Vec::new()),
                rebuild: RefCell::new(None),
                anchor: SubtreeAnchor::new(),
                pipeline: RefCell::new(None),
                waiting: RefCell::new(Vec::new()),
                tips: Tips::default(),
            }),
        }
    }

    /// The tooltips that show in this overlay.
    pub(crate) fn tips(&self) -> &Tips {
        &self.shared.tips
    }

    /// The render node of the [`Overlay`] serving this handle, whose space
    /// its entries are laid out in; `None` while none is mounted.
    pub(crate) fn render_id(&self) -> Option<RenderId> {
        self.shared.anchor.get()
    }

    /// The pipeline cell of the [`Overlay`] serving this handle; `None` while
    /// unmounted or mounted without a pipeline.
    pub(crate) fn pipeline_owner(&self) -> Option<flui_rendering::pipeline::PipelineCell> {
        self.shared.pipeline.borrow().clone()
    }

    /// Whether the [`Overlay`] this handle names is mounted right now, i.e. its
    /// state is alive. Not the same as [`OverlayEntry::is_attached`], which
    /// asks whether one *entry* is in this handle's list.
    ///
    /// `false` before the first mount and after the overlay is disposed; while it
    /// is `false`, mutations change the list without rebuilding anything.
    #[must_use]
    pub fn is_mounted(&self) -> bool {
        self.shared
            .rebuild
            .borrow()
            .as_ref()
            .is_some_and(RebuildHandle::is_active)
    }

    /// The entries, bottom → top. Read by `crate::__test_access::OverlayProbe`,
    /// which is how this crate's integration tests inspect the list.
    #[cfg(any(test, feature = "testing"))]
    pub(crate) fn ids_bottom_to_top(&self) -> Vec<OverlayEntryId> {
        self.shared
            .entries
            .borrow()
            .iter()
            .map(OverlayEntry::id)
            .collect()
    }

    pub(crate) fn len(&self) -> usize {
        self.shared.entries.borrow().len()
    }

    /// Whether two handles name the same overlay. Identity, not structural
    /// equality — mirrors [`OverlayEntry::is_same`]. Used by [`OverlayScope`]'s
    /// [`InheritedView::update_should_notify`] so a rebuild that hands down
    /// the *same* handle again does not churn dependents.
    pub(crate) fn is_same(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.shared, &other.shared)
    }

    /// Insert `entry` at `position` and, if the overlay is mounted, schedule it
    /// to rebuild with the new layer.
    ///
    /// Call it from outside a build (an event handler, a post-frame callback, a
    /// `Navigator` flush): the entry is built on the overlay's next frame.
    ///
    /// On an unmounted overlay (before the first mount, or after dispose) the
    /// entry still joins the list and [`is_attached`](OverlayEntry::is_attached)
    /// turns `true`, but nothing rebuilds until an [`Overlay`] mounts with this
    /// handle.
    ///
    /// An entry can be in one overlay, once. Inserting an entry another
    /// overlay holds, or one this overlay already holds, is refused: logged
    /// with `tracing::error!`, the list unchanged ([`remove`](OverlayEntry::remove)
    /// it from its overlay first).
    pub fn insert(&self, entry: &OverlayEntry, position: &InsertPosition) {
        self.insert_all(std::slice::from_ref(entry), position);
    }

    /// Insert `entries` as a contiguous group at `position`, preserving their
    /// relative order, and schedule a rebuild. An empty slice does nothing.
    pub(crate) fn insert_all(&self, entries: &[OverlayEntry], position: &InsertPosition) {
        let (entries, refusals) = self.shared.admissible(entries, false);
        if entries.is_empty() {
            refusals.log();
            return;
        }
        for entry in &entries {
            entry.attach(&self.shared);
        }
        {
            let mut list = self.shared.entries.borrow_mut();
            let index = insertion_index(&list, position);
            list.splice(index..index, entries);
        }
        refusals.log();
        self.shared.schedule_rebuild();
    }

    /// Reorder the overlay to `new_entries`, then place any entry **not**
    /// mentioned on top of them, preserving that group's relative order.
    ///
    /// This is the only form `Navigator` uses, where `new_entries` names every
    /// entry anyway. Entries in `new_entries` that the overlay does not hold are
    /// inserted.
    ///
    /// An empty `new_entries` does nothing, and a reorder to the order already in
    /// place costs **no rebuild**.
    ///
    /// **Deferred:** choosing where the unmentioned group goes (above or below).
    /// Nothing needs it yet; `Navigator` never asks.
    ///
    /// On an unmounted overlay the list is reordered but nothing rebuilds, as
    /// with [`insert`](Self::insert). Entries another overlay holds are
    /// refused, and an entry named twice counts once, as for `insert`.
    pub fn rearrange(&self, new_entries: &[OverlayEntry]) {
        // Entries another overlay holds are refused and repeats collapse to
        // their first occurrence, as for `insert`; this overlay's own are the
        // point of the call.
        let (new_entries, refusals) = self.shared.admissible(new_entries, true);
        if new_entries.is_empty() {
            refusals.log();
            return;
        }

        for entry in &new_entries {
            entry.attach(&self.shared);
        }

        let replaced = {
            let mut list = self.shared.entries.borrow_mut();

            if list.len() == new_entries.len()
                && list
                    .iter()
                    .zip(&new_entries)
                    .all(|(old, new)| old.is_same(new))
            {
                // Same order already: no mutation, no rebuild.
                None
            } else {
                // Entries the overlay holds that `new_entries` does not name,
                // in their existing relative order. They stay together as a
                // group and are left on top.
                let unmentioned: Vec<OverlayEntry> = list
                    .iter()
                    .filter(|held| !new_entries.iter().any(|new| new.is_same(held)))
                    .cloned()
                    .collect();

                let mut reordered = Vec::with_capacity(new_entries.len() + unmentioned.len());
                reordered.extend(new_entries.iter().cloned());
                reordered.extend(unmentioned);
                Some(std::mem::replace(&mut *list, reordered))
            }
        };
        refusals.log();
        let Some(replaced) = replaced else {
            return;
        };
        // The previous list's handles drop once the borrow has ended.
        drop(crate::support::retirement::RetiredValues(replaced));

        self.shared.schedule_rebuild();
    }
}

impl Default for OverlayHandle {
    #[track_caller]
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Debug for OverlayHandle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OverlayHandle")
            .field("entries", &self.len())
            .field("mounted", &self.is_mounted())
            .finish()
    }
}

/// The list index a new entry goes to for `position`.
///
/// An `Above`/`Below` naming an entry the overlay does not hold falls back to
/// `Top`: [`PANIC-POLICY`](../../../../docs/PANIC-POLICY.md) reserves panics for
/// framework invariants, not caller mistakes.
fn insertion_index(entries: &[OverlayEntry], position: &InsertPosition) -> usize {
    let find = |needle: &OverlayEntry| entries.iter().position(|held| held.is_same(needle));
    match position {
        InsertPosition::Top => entries.len(),
        InsertPosition::Below(below) => find(below).unwrap_or(entries.len()),
        InsertPosition::Above(above) => find(above).map_or(entries.len(), |index| index + 1),
    }
}

/// Which entries [`OverlayState::build`] puts in the tree, and how many of them
/// the [`Theater`] holds offstage.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct OnstagePlan {
    /// Indices into the entry list, bottom → top. A covered entry without
    /// `maintain_state` is absent.
    pub(crate) build: smallvec::SmallVec<[usize; 8]>,
    /// How many leading entries of `build` are covered by an opaque entry.
    pub(crate) skip_count: usize,
    /// How many leading entries of `build` sit below the topmost onstage modal
    /// entry, and so are hidden from semantics while still shown.
    pub(crate) semantics_blocked: usize,
}

/// The overlay build's onstage loop, as pure data.
///
/// Walks the entries top first, adding children until it passes an `opaque`
/// entry, then adding only the `maintain_state` ones below it. It reverses once at
/// the end, which is why the covered entries land at the front of the list and
/// `skip_count` counts a *prefix*.
pub(crate) fn onstage_plan(entries: &[OverlayEntry]) -> OnstagePlan {
    let mut build: smallvec::SmallVec<[usize; 8]> = smallvec::SmallVec::new();
    let mut onstage = true;
    let mut onstage_count = 0usize;

    for (index, entry) in entries.iter().enumerate().rev() {
        if onstage {
            onstage_count += 1;
            build.push(index);
            if entry.opaque() {
                onstage = false;
            }
        } else if entry.maintain_state() {
            // There is no per-subtree ticker gate to mute a covered entry's
            // animations. See `entry`'s module docs.
            build.push(index);
        }
    }

    let skip_count = build.len() - onstage_count;
    build.reverse();
    // Below the topmost onstage modal entry, everything is hidden from
    // semantics: a dialog's page stays visible but must not be reachable.
    let semantics_blocked = build
        .iter()
        .rposition(|&index| entries[index].modal())
        .map_or(0, |position| position.max(skip_count));
    OnstagePlan {
        build,
        skip_count,
        semantics_blocked,
    }
}

// ============================================================================
// THE OVERLAY VIEW
// ============================================================================

/// A stack of entries, each an independently-rebuildable layer.
///
/// The entry list lives in the [`OverlayHandle`] the caller supplies, so it
/// survives this view being rebuilt and can be mutated from outside the tree.
/// There is no initial-entries argument: insert into the handle before mounting
/// instead.
#[derive(Clone)]
pub struct Overlay {
    handle: OverlayHandle,
    site: CreationSite,
}

impl Overlay {
    /// An overlay that builds the entries in `handle`'s list, bottom → top.
    ///
    /// Keep a clone of `handle` to mutate the overlay later. Mounting publishes
    /// the rebuild capability into the handle, and disposing revokes it, so
    /// [`OverlayHandle::is_mounted`] follows this view's lifetime. The same
    /// handle may be mounted again later; the new state reads the list as it
    /// is then.
    ///
    /// **One handle, one mounted `Overlay`.** A second `Overlay` mounted with a
    /// handle another live `Overlay` already serves builds nothing until that
    /// one is disposed, and then takes the handle over and builds its entries
    /// in the same frame
    /// (a navigator's new element mounting before its old one, kept by a
    /// global key, leaves). Rebuilding this view with a *different* handle
    /// moves the mounted overlay onto that handle's list.
    #[must_use]
    #[track_caller]
    pub fn new(handle: OverlayHandle) -> Self {
        Self {
            handle,
            site: CreationSite::here(),
        }
    }

    /// The nearest ancestor [`Overlay`]'s handle, registering a dependency so
    /// this element rebuilds if a *different* overlay identity ever replaces
    /// the one found here; see [`maybe_of`](Self::maybe_of)'s doc for why.
    ///
    /// # Panics
    ///
    /// Panics if there is no `Overlay` ancestor. Use
    /// [`maybe_of`](Self::maybe_of) for a non-panicking variant.
    #[must_use]
    pub fn of(ctx: &dyn BuildContext) -> OverlayHandle {
        Self::maybe_of(ctx).expect(
            "Overlay::of called with no Overlay ancestor in the tree — wrap the \
             subtree in a Navigator (which mounts one) or an Overlay directly, \
             or use Overlay::maybe_of with a caller-chosen fallback",
        )
    }

    /// Look up the nearest ancestor [`Overlay`]'s handle, registering a
    /// dependency. Returns `None` if there is no `Overlay` ancestor.
    ///
    /// # Depend, not get
    ///
    /// Resolves via [`BuildContextExt::depend_on`], not the lookup-only `get`,
    /// deliberately: it is what makes `Overlay::maybe_of` re-fire from
    /// `did_change_dependencies` if a *different* overlay identity ever replaces
    /// the resolved one. That re-resolution is load-bearing: a
    /// `MultiDragHandle` is owner-local but holds no borrowed `BuildContext`, so
    /// the overlay has to be resolved and cached *ahead of time*, in a lifecycle
    /// hook, for a context-free gesture callback to read later (see
    /// `draggable.rs`'s `DraggableState`). `depend_on` is what keeps that cached
    /// value honest if the ancestor ever changes underneath it; `get`, resolved
    /// once and never re-checked, would silently go stale. This differs from
    /// `ScaffoldScope::maybe_of` (`flui-material`), which uses `get` because
    /// nothing there needs to survive past the immediate lookup into a
    /// context-free callback.
    ///
    /// Resolves an `OverlayScope` marker (crate-internal) mounted **per entry**
    /// (wrapping that entry's built child, not once per `Overlay`). A nested
    /// `Overlay`'s own entries therefore see the nearest enclosing overlay,
    /// falling out of the ordinary inherited-map nearest-wins shadowing with
    /// no extra code here.
    #[must_use]
    pub fn maybe_of(ctx: &dyn BuildContext) -> Option<OverlayHandle> {
        ctx.depend_on::<OverlayScope, _>(|scope| scope.data().clone())
    }
}

impl fmt::Debug for Overlay {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Overlay")
            .field("entries", &self.handle.len())
            .finish_non_exhaustive()
    }
}

impl View for Overlay {
    fn create_element(self: std::rc::Rc<Self>) -> ElementKind {
        ElementKind::stateful(self)
    }

    fn creation_site(&self) -> CreationSite {
        self.site
    }
}

impl StatefulView for Overlay {
    type State = OverlayState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        OverlayState {
            shared: crate::support::retirement::Terminal::new(Rc::clone(&self.handle.shared)),
            rebuild: ctx.rebuild_handle(),
            pipeline: ctx.pipeline_owner(),
        }
    }
}

/// Persistent state for [`Overlay`].
///
/// Holds the shared entry list. The list is `Rc`-shared rather than owned
/// outright because `ViewState::build` takes `&self` and no caller can ever
/// obtain `&mut OverlayState`.
///
/// `pub` only because [`StatefulView::State`] must be at least as visible as
/// [`Overlay`] itself — its field stays private, and nothing outside this
/// module constructs or names it.
pub struct OverlayState {
    shared: crate::support::retirement::Terminal<Rc<OverlayShared>>,
    /// This element's own rebuild capability, kept so the slot can move to a
    /// replacement handle (`did_update_view`) and be released only by its
    /// holder (`dispose`).
    rebuild: RebuildHandle,
    /// The pipeline cell this overlay is mounted under.
    pipeline: Option<flui_rendering::pipeline::PipelineCell>,
}

impl Drop for OverlayState {
    fn drop(&mut self) {
        // `rebuild` drops after this, once `shared` is gone.
        let shared = self.shared.withdraw();
        drop(shared);
    }
}

impl fmt::Debug for OverlayState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Read before the formatter runs: its writer is the caller's code.
        let entries = self.shared.entries.borrow().len();
        f.debug_struct("OverlayState")
            .field("entries", &entries)
            .finish_non_exhaustive()
    }
}

impl ViewState<Overlay> for OverlayState {
    /// Publish the rebuild capability so [`OverlayHandle`] mutations, which run
    /// outside any frame phase, can schedule this element. A claim refused
    /// because another element still serves the handle waits: that element's
    /// release hands the slot over (see `release_rebuild`).
    fn init_state(&mut self, _ctx: &dyn LifecycleContext) {
        self.shared
            .claim_rebuild(&self.rebuild, self.pipeline.as_ref());
    }

    /// A rebuild that hands this element a *different* handle moves the
    /// mounted overlay onto it: the old handle's slot is released (it reports
    /// unmounted from now on, or passes to a waiting element) and the new one
    /// is claimed, so `build` reads the new list and the new handle's
    /// mutations reach this element.
    fn did_update_view(&mut self, _old: &Overlay, new: &Overlay) {
        if Rc::ptr_eq(&self.shared, &new.handle.shared) {
            return;
        }
        self.shared.release_rebuild(self.rebuild.element_id());
        let previous = std::mem::replace(&mut *self.shared, Rc::clone(&new.handle.shared));
        self.shared
            .claim_rebuild(&self.rebuild, self.pipeline.as_ref());
        // The old handle's state may be released here, its entries with it,
        // once this state is consistent again.
        drop(previous);
    }

    /// Bottom → top: `entries[i]` paints below `entries[i + 1]`, because
    /// `Theater` paints its children in order.
    ///
    /// The loop runs **top-first** over the entries, so `children` comes
    /// out top→bottom and is reversed once at the end; `skip_count` therefore
    /// counts the covered `maintain_state` entries, which are the leading ones.
    fn build(&self, _view: &Overlay, _ctx: &dyn BuildContext) -> impl IntoView {
        if !self.shared.is_served_by(self.rebuild.element_id()) {
            // A second concurrent mount of one handle waits for the slot: see `claim_rebuild`.
            return Theater::new(Vec::new(), 0).boxed();
        }
        // Select only the entries `onstage_plan` includes and release the borrow
        // before constructing views, avoiding cloning covered non-maintained entries.
        let (selected, skip_count, semantics_blocked) = {
            let entries = self.shared.entries.borrow();
            let plan = onstage_plan(&entries);
            let selected: smallvec::SmallVec<[OverlayEntry; 8]> = plan
                .build
                .iter()
                .map(|&index| entries[index].clone())
                .collect();
            (selected, plan.skip_count, plan.semantics_blocked)
        };
        // The handle every entry's `OverlayScope` marker provides to
        // `Overlay::of`/`maybe_of` — the same `Rc` this `OverlayState` was
        // constructed from, so `OverlayHandle::is_same` matches it.
        let handle = OverlayHandle {
            shared: Rc::clone(&self.shared),
        };
        let children: Vec<BoxedView> = selected
            .into_iter()
            .enumerate()
            .map(|(index, entry)| {
                let entry = OverlayEntryView::new(entry, handle.clone()).boxed();
                HiddenScope::covered(index < skip_count, entry).boxed()
            })
            .collect();
        AnchoredBox::new(
            self.shared.anchor.clone(),
            Theater::new(children, skip_count).semantics_blocked(semantics_blocked),
        )
        .boxed()
    }

    /// Drop the rebuild capability: a waiting element takes it over, else
    /// every surviving [`OverlayHandle`] is inert. A wait this element left
    /// open is withdrawn.
    fn dispose(&mut self) {
        self.shared.release_rebuild(self.rebuild.element_id());
    }
}

// ============================================================================
// THE PER-ENTRY VIEW
// ============================================================================

/// The child the [`Overlay`] builds for each entry.
///
/// Stateful, because it is the thing `mark_needs_build` rebuilds on its own,
/// without touching the `Overlay`.
///
/// Keyed by [`OverlayEntryId`] so a `rearrange` reorder is a permutation the
/// keyed reconciler recognises, preserving each layer's subtree state. A plain
/// [`ValueKey`] is enough, because the moves are always among siblings of one
/// parent.
struct OverlayEntryView {
    entry: crate::support::retirement::Terminal<OverlayEntry>,
    /// The enclosing [`Overlay`]'s handle, provided to this entry's built
    /// child through an [`OverlayScope`] marker so `Overlay::of`/`maybe_of`
    /// can resolve it.
    overlay: crate::support::retirement::Terminal<OverlayHandle>,
    key: ValueKey<u64>,
}

impl Clone for OverlayEntryView {
    fn clone(&self) -> Self {
        Self::new(self.entry.clone(), self.overlay.clone())
    }
}

impl Drop for OverlayEntryView {
    fn drop(&mut self) {
        let entry = self.entry.withdraw();
        let overlay = self.overlay.withdraw();
        drop((entry, overlay));
    }
}

impl OverlayEntryView {
    fn new(entry: OverlayEntry, overlay: OverlayHandle) -> Self {
        let key = ValueKey::new(entry.id().get());
        Self {
            entry: crate::support::retirement::Terminal::new(entry),
            overlay: crate::support::retirement::Terminal::new(overlay),
            key,
        }
    }
}

impl View for OverlayEntryView {
    fn create_element(self: std::rc::Rc<Self>) -> ElementKind {
        ElementKind::stateful(self)
    }

    /// This `impl View` is written by hand because it writes its own
    /// `should_skip_rebuild`, a method `#[derive(StatefulView)]` writes too
    /// (ADR-0412); the key would otherwise be a `#[view(key)]` field.
    fn key(&self) -> Option<&dyn ViewKey> {
        Some(&self.key)
    }

    fn should_skip_rebuild(&self, previous: &Self) -> bool {
        self.entry.is_same(&previous.entry) && self.overlay.is_same(&previous.overlay)
    }

    fn uncompared(&self) -> Option<&'static str> {
        None
    }
}

impl StatefulView for OverlayEntryView {
    type State = OverlayEntryViewState;

    fn create_state(&self, _ctx: &dyn LifecycleContext) -> Self::State {
        OverlayEntryViewState {
            entry: self.entry.clone(),
            element: None,
        }
    }
}

/// Persistent state for one overlay layer.
pub(crate) struct OverlayEntryViewState {
    entry: OverlayEntry,
    /// This layer's element, so `dispose` revokes only its own publication.
    element: Option<flui_foundation::ElementId>,
}

impl ViewState<OverlayEntryView> for OverlayEntryViewState {
    /// Hand this element's rebuild capability to the entry, so
    /// [`OverlayEntry::mark_needs_build`] rebuilds this layer alone.
    fn init_state(&mut self, ctx: &dyn LifecycleContext) {
        let rebuild = ctx.rebuild_handle();
        self.element = rebuild.element_id();
        self.entry.publish_rebuild(rebuild);
    }

    /// Build from `view`, not `self`: the element may have been reconciled onto a
    /// fresh `OverlayEntryView`. Both name the same entry (the key guarantees it),
    /// but reading the current view is the contract.
    ///
    /// Wraps the entry's built child in an [`OverlayScope`] marker — the
    /// per-entry mount point `Overlay::of`/`maybe_of` resolve against
    /// (ADR-0076).
    fn build(&self, view: &OverlayEntryView, ctx: &dyn BuildContext) -> impl IntoView {
        OverlayScope::new(view.overlay.clone(), (view.entry.builder())(ctx))
    }

    /// The keyed reconciler must never hand this element a *different* entry: the
    /// `ValueKey<OverlayEntryId>` makes an entry's view matchable only against
    /// itself. If this fires, `OverlayEntryView::key` was lost and every layer's
    /// published `RebuildHandle` now points at the wrong element.
    fn did_update_view(&mut self, old: &OverlayEntryView, new: &OverlayEntryView) {
        debug_assert!(
            old.entry.is_same(&new.entry),
            "BUG: an OverlayEntryView element was reconciled onto a different \
             OverlayEntry — the ValueKey<OverlayEntryId> should have prevented this"
        );
    }

    /// Revoke the capability, so a `mark_needs_build` after unmount is inert,
    /// unless a newer view of the same entry (in another overlay) has already
    /// published its own.
    fn dispose(&mut self) {
        self.entry.clear_rebuild(self.element);
    }
}

// ============================================================================
// THE LOOKUP MARKER
// ============================================================================

/// Marks the nearest enclosing [`Overlay`] for `Overlay::of`/`maybe_of`
/// lookups. Mounted **per entry**, wrapping that entry's built child — never
/// once per `Overlay` — by [`OverlayEntryViewState::build`].
///
/// `OverlayScope` stays `pub(crate)`: nothing outside `overlay` ever names it
/// directly — [`Overlay::of`]/[`Overlay::maybe_of`] are the only door.
pub(crate) struct OverlayScope {
    handle: crate::support::retirement::Terminal<OverlayHandle>,
    child: crate::support::retirement::Terminal<BoxedView>,
}

impl Clone for OverlayScope {
    fn clone(&self) -> Self {
        Self {
            handle: crate::support::retirement::Terminal::new(self.handle.clone()),
            child: crate::support::retirement::Terminal::new(self.child.clone()),
        }
    }
}

impl Drop for OverlayScope {
    fn drop(&mut self) {
        let handle = self.handle.withdraw();
        let child = self.child.withdraw();
        drop((handle, child));
    }
}

impl OverlayScope {
    /// Wrap `child` in a scope that provides `handle` — the enclosing
    /// `Overlay`'s handle — to `Overlay::of`/`maybe_of` lookups in `child`'s
    /// subtree.
    fn new(handle: OverlayHandle, child: impl IntoView) -> Self {
        Self {
            handle: crate::support::retirement::Terminal::new(handle),
            child: crate::support::retirement::Terminal::new(BoxedView::new(child.into_view())),
        }
    }
}

impl fmt::Debug for OverlayScope {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OverlayScope").finish_non_exhaustive()
    }
}

impl InheritedView for OverlayScope {
    type Data = OverlayHandle;

    fn data(&self) -> &Self::Data {
        &self.handle
    }

    fn child(&self) -> &BoxedView {
        &self.child
    }

    /// An `OverlayEntryView` element is reconciled in place across ordinary
    /// rebuilds of the *same* mounted entry, and its `overlay` field never
    /// changes for that entry's lifetime — so in production this compares
    /// the same handle to itself and is always `false`. It is still handle
    /// **identity**, not structural/derived equality, because the contract
    /// this type exists to satisfy is `InheritedView`'s in general, not just
    /// the one call site that happens to exercise it today.
    fn update_should_notify(&self, old: &Self) -> bool {
        !self.handle.is_same(&old.handle)
    }
}

impl_inherited_view!(OverlayScope);
