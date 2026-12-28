//! Tap regions (ADR-0424): which regions a contact's down was inside, decided once by the
//! gesture binding from the hit path of the down.
//!
//! A region is a registration in the presentation's [`TapRegionRegistry`] and a
//! [`TapRegionCell`] that answers for it. Its render object marks every hit entry it
//! puts on a path with a [`TapRegionMember`] carrying the region's [`TapRegionId`]; a
//! scope marks its entry with a [`TapRegionScopeMark`]. At a down the binding reads those
//! marks from the path the hit test returned ([`DownHit`]), asks each registered region
//! whether it is live, and records the members that hear the contact and the side of the
//! down each was on. Every later event of the contact goes to those members with those
//! sides: a [`TapRegionEvent`] whose phase is `Down`, then one `Up` or one `Cancel`, and a
//! `Tap` after an `Up` that stayed inside its hit slop and that no other arena member held.
//! An accessibility activation reaches the same members through
//! [`TapRegionRegistry::tell_activation`], from the presentation's door (ADR-0424 §6).
//!
//! The registry stores an identity and a `Weak` to the cell per region, and nothing else:
//! the group, the consume flag and the callbacks are read from the cell when a record is
//! built and when an event is told, so a rebuilt region answers with its latest build.

use std::{
    cell::RefCell,
    num::NonZeroU64,
    rc::{Rc, Weak},
};

use flui_foundation::panic::FirstPanic;
use flui_foundation::{IdExhausted, IdMint};
use smallvec::SmallVec;

use super::{HitMetadata, HitTestResult, RenderId};
use crate::events::{PointerButtons, PointerKind};

/// The identity of one contact or one activation as the regions hear it: one value from its
/// `Down` to its terminal, never the value of another (ADR-0424 §1). Minted by the
/// registry; a down whose id cannot be minted reaches no region.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TapContactId(NonZeroU64);

impl TapContactId {
    /// The raw value, for diagnostics only.
    #[must_use]
    pub const fn get(self) -> u64 {
        self.0.get()
    }
}

/// The identity of one region's registration, minted by its registry. The region's render
/// object carries it in its hit metadata ([`TapRegionMember`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TapRegionId(NonZeroU64);

impl TapRegionId {
    /// The raw value, for diagnostics only.
    #[must_use]
    pub const fn get(self) -> u64 {
        self.0.get()
    }
}

/// A set of regions that answer as one: a down inside any member of a group is inside every
/// member. Minted by [`TapRegionRegistry::mint_group`] and owned by the state that minted
/// it, an opener and its menu, a field and its overlays (ADR-0424 §2, §5).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TapRegionGroup(NonZeroU64);

impl TapRegionGroup {
    /// The raw value, for diagnostics only.
    #[must_use]
    pub const fn get(self) -> u64 {
        self.0.get()
    }
}

/// The phase of a contact or an activation a region hears (ADR-0424 §1).
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TapPhase {
    /// The contact went down. Told after the route's targets heard the down and before the
    /// arena closes for the contact.
    Down,
    /// The contact was released. Told after the motion the route was still owed and before
    /// the route's dispatch of the up and the arena's sweep.
    Up,
    /// The contact ended any other way: a platform cancel, a second down on the pointer, a
    /// lost capture, a lifecycle pause, a closing presentation.
    Cancel,
    /// Follows an `Up` whose contact never travelled past the hit slop of its pointer kind
    /// and that no other arena member held on its down, whoever won the contact.
    Tap,
}

/// Where a contact came from.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TapOrigin {
    /// A pointer contact of this kind.
    Pointer(PointerKind),
    /// An accessibility activation (ADR-0424 §6).
    Semantics,
}

/// Which side of a region the down of a contact was on.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TapSide {
    /// The region, or a member of its group, was on the down's hit path.
    Inside,
    /// Neither the region nor a member of its group was on the path.
    Outside,
}

/// What a region hears of one contact (ADR-0424 §1).
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TapRegionEvent {
    /// The phase.
    pub phase: TapPhase,
    /// The contact or activation the event belongs to: one value from its `Down` to its
    /// terminal.
    pub contact: TapContactId,
    /// The buttons pressed at the `Down`, the same set in every phase.
    pub buttons: PointerButtons,
    /// Where the contact came from.
    pub origin: TapOrigin,
    /// The press of the contact, as its host names it; `None` where none did.
    pub press: Option<flui_foundation::PressId>,
}

impl TapRegionEvent {
    /// An event of `phase` for `contact`, of no press.
    #[must_use]
    pub const fn new(
        phase: TapPhase,
        contact: TapContactId,
        buttons: PointerButtons,
        origin: TapOrigin,
    ) -> Self {
        Self {
            phase,
            contact,
            buttons,
            origin,
            press: None,
        }
    }
}

/// The hit metadata of a region's render object: the id of the registration it belongs to.
/// A region is on a path when an entry carries it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TapRegionMember {
    id: TapRegionId,
}

impl TapRegionMember {
    /// The mark of region `id`.
    #[must_use]
    pub const fn new(id: TapRegionId) -> Self {
        Self { id }
    }

    /// The region it marks.
    #[must_use]
    pub const fn id(self) -> TapRegionId {
        self.id
    }
}

/// The hit metadata of a tap region scope's render object. A down whose path passes a scope
/// does not reach the regions the last paint drew under it (ADR-0424 §2, §3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TapRegionScopeMark;

/// What the registry asks of a registered region. The cell of `TapRegion`'s state is the one
/// production implementation.
///
/// Every method is called with the registry free, so a callback may register or remove a
/// region. `deliver` is user code and runs under containment.
pub trait TapRegionCell {
    /// The region's group now.
    fn group(&self) -> TapRegionGroup;
    /// Whether a contact whose down is outside the region is held (ADR-0424 §4).
    fn consumes_outside(&self) -> bool;
    /// The region's render object, `None` while it is detached.
    fn render_id(&self) -> Option<RenderId>;
    /// Whether the window shows the region and none of `scopes` hides it. `false` while its
    /// render object is detached, and when the tree cannot be read.
    fn is_live(&self, scopes: &[RenderId]) -> bool;
    /// Tells the region of `event`, which was on `side` of it.
    fn deliver(&self, event: &TapRegionEvent, side: TapSide);
}

/// One registered region: its identity and the cell that answers for it.
struct RegistryEntry {
    id: TapRegionId,
    cell: Weak<dyn TapRegionCell>,
}

/// The regions of one presentation, owned by its gesture binding (ADR-0424 §2).
///
/// Borrowed only to copy identities in or out, never across a call into a cell.
pub struct TapRegionRegistry {
    entries: RefCell<Vec<RegistryEntry>>,
    regions: IdMint<NonZeroU64>,
    groups: IdMint<NonZeroU64>,
    contacts: IdMint<NonZeroU64>,
}

impl std::fmt::Debug for TapRegionRegistry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TapRegionRegistry")
            .field("regions", &self.entries.borrow().len())
            .finish_non_exhaustive()
    }
}

impl TapRegionRegistry {
    /// An empty registry. A presentation's comes from its binding
    /// ([`GestureBinding::tap_regions`](crate::binding::GestureBinding::tap_regions)); one made
    /// here is bound to no binding, and its regions hear nothing.
    #[must_use]
    pub fn new() -> Rc<Self> {
        Rc::new(Self {
            entries: RefCell::new(Vec::new()),
            regions: IdMint::new(),
            groups: IdMint::new(),
            contacts: IdMint::new(),
        })
    }

    /// Registers the region `cell` answers for. The registration removes it when dropped.
    ///
    /// # Errors
    ///
    /// [`IdExhausted`] once every region identity was issued.
    pub fn register(
        self: &Rc<Self>,
        cell: Weak<dyn TapRegionCell>,
    ) -> Result<TapRegionRegistration, IdExhausted> {
        let id = TapRegionId(self.regions.next()?);
        self.entries.borrow_mut().push(RegistryEntry { id, cell });
        Ok(TapRegionRegistration {
            id,
            registry: Rc::downgrade(self),
        })
    }

    /// A group no other state holds.
    ///
    /// # Errors
    ///
    /// [`IdExhausted`] once every group identity was issued.
    pub fn mint_group(&self) -> Result<TapRegionGroup, IdExhausted> {
        self.groups.next().map(TapRegionGroup)
    }

    /// Whether no region is registered: a down then builds no record and allocates nothing.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.borrow().is_empty()
    }

    /// The number of registered regions.
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.borrow().len()
    }

    /// The registered regions, newest registration first, copied out so that no borrow
    /// crosses a call into a cell.
    pub(crate) fn snapshot(&self) -> SmallVec<[(TapRegionId, Weak<dyn TapRegionCell>); 4]> {
        self.entries
            .borrow()
            .iter()
            .rev()
            .map(|entry| (entry.id, Weak::clone(&entry.cell)))
            .collect()
    }

    /// A fresh contact identity.
    pub(crate) fn mint_contact(&self) -> Result<TapContactId, IdExhausted> {
        self.contacts.next().map(TapContactId)
    }

    /// Tells the live regions the three phases of an accessibility activation, `Down`, `Up`
    /// and `Tap` with [`TapOrigin::Semantics`] and one [`TapContactId`], each phase to every
    /// member before the next, and answers the first panic of their callbacks (ADR-0424 §6).
    ///
    /// `scopes` are the tap region scopes on the render ancestry of the activated render
    /// object, which hide the regions the last paint drew under them. `is_inside` answers
    /// whether a region's render object is that object, above it, or below it. A region is
    /// inside when it or a member of its group is inside. No region stops the activation:
    /// a consume flag is a hold in a pointer's arena, and an activation has none.
    ///
    /// Every cell is called with the registry free; a callback that panics is held, and the
    /// members after it are still told.
    #[must_use = "the first panic of the regions' callbacks resumes once the action ran"]
    pub fn tell_activation(
        &self,
        buttons: PointerButtons,
        scopes: &[RenderId],
        is_inside: &dyn Fn(RenderId) -> bool,
    ) -> FirstPanic {
        let mut first = FirstPanic::new();
        if self.is_empty() {
            return first;
        }
        let members = first
            .contain(|| self.classify_activation(scopes, is_inside))
            .unwrap_or_default();
        if members.is_empty() {
            return first;
        }
        let Ok(contact) = self.mint_contact() else {
            tracing::warn!("tap region contact identities are exhausted; no region hears it");
            return first;
        };
        for phase in [TapPhase::Down, TapPhase::Up, TapPhase::Tap] {
            let event = TapRegionEvent::new(phase, contact, buttons, TapOrigin::Semantics);
            for (cell, side) in &members {
                // A member whose state is gone, unmounted by an earlier callback, is skipped.
                if let Some(cell) = cell.upgrade() {
                    let _: Option<()> = first.contain(|| cell.deliver(&event, *side));
                    let _: Option<()> = first.contain(|| drop(cell));
                }
            }
        }
        first
    }

    /// The live regions of an activation, newest registration first, each with its side.
    fn classify_activation(
        &self,
        scopes: &[RenderId],
        is_inside: &dyn Fn(RenderId) -> bool,
    ) -> SmallVec<[(Weak<dyn TapRegionCell>, TapSide); 4]> {
        // A cell, its group, and whether its render object is the target, above it or below it.
        type Candidate = (Rc<dyn TapRegionCell>, TapRegionGroup, bool);
        let regions: SmallVec<[Candidate; 4]> = self
            .snapshot()
            .into_iter()
            .filter_map(|(_, cell)| {
                let cell = cell.upgrade()?;
                if !cell.is_live(scopes) {
                    return None;
                }
                let group = cell.group();
                let inside = cell.render_id().is_some_and(is_inside);
                Some((cell, group, inside))
            })
            .collect();
        let inside_groups: SmallVec<[TapRegionGroup; 4]> = regions
            .iter()
            .filter(|(_, _, inside)| *inside)
            .map(|(_, group, _)| *group)
            .collect();
        regions
            .into_iter()
            .map(|(cell, group, inside)| {
                let side = if inside || inside_groups.contains(&group) {
                    TapSide::Inside
                } else {
                    TapSide::Outside
                };
                (Rc::downgrade(&cell), side)
            })
            .collect()
    }

    fn remove(&self, id: TapRegionId) {
        let removed = {
            let mut entries = self.entries.borrow_mut();
            entries
                .iter()
                .position(|entry| entry.id == id)
                .map(|at| entries.remove(at))
        };
        // The entry's `Weak` drops with the borrow released.
        drop(removed);
    }
}

/// A region's registration, held by its state for its life. Dropping it removes the region.
#[must_use = "dropping the registration removes the region at once"]
pub struct TapRegionRegistration {
    id: TapRegionId,
    registry: Weak<TapRegionRegistry>,
}

impl std::fmt::Debug for TapRegionRegistration {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TapRegionRegistration")
            .field("id", &self.id)
            .finish_non_exhaustive()
    }
}

impl TapRegionRegistration {
    /// The region's identity, which its render object carries in a [`TapRegionMember`].
    #[must_use]
    pub const fn id(&self) -> TapRegionId {
        self.id
    }
}

impl Drop for TapRegionRegistration {
    fn drop(&mut self) {
        if let Some(registry) = self.registry.upgrade() {
            registry.remove(self.id);
        }
    }
}

/// What the closure of
/// [`GestureBinding::dispatch_pointer_on`](crate::binding::GestureBinding::dispatch_pointer_on)
/// answers for a position (ADR-0424 §3). Only a down's answer is read for regions; every
/// other event takes its path.
#[non_exhaustive]
pub enum DownHit {
    /// The tree could not be read: its layout is withdrawn or a frame phase holds it. A down
    /// answered so reaches no region.
    Unanswered,
    /// The path of a contact a scroll feeds (ADR-0251 §2). It is a press on nothing, inside a
    /// region or outside it, so no region hears of it and none takes a hold on it.
    ScrollFed(HitTestResult),
    /// The tree was walked.
    Answered {
        /// The hit path, leaf first.
        path: HitTestResult,
        /// For an embedded surface: the render ancestors of its root that carry metadata,
        /// nearest first. Empty for the window.
        enclosing: SmallVec<[(RenderId, HitMetadata); 2]>,
        /// A hit-test hook panicked, so a subtree is missing from `path`: no region is
        /// answered outside and no hold is taken.
        cut: bool,
    },
}

impl DownHit {
    /// The answer of a walk that read the whole window: `path`, nothing enclosing, nothing
    /// cut.
    #[must_use]
    pub fn answered(path: HitTestResult) -> Self {
        Self::Answered {
            path,
            enclosing: SmallVec::new(),
            cut: false,
        }
    }

    /// The path, empty for an unanswered walk, retiring any enclosing metadata
    /// entries individually into `first`.
    pub(crate) fn into_path_retiring(self, first: &mut FirstPanic) -> HitTestResult {
        match self {
            Self::Unanswered => HitTestResult::new(),
            Self::ScrollFed(path) => path,
            Self::Answered {
                path, enclosing, ..
            } => {
                Self::retire_enclosing_metadata(enclosing, first);
                path
            }
        }
    }

    /// Retire each enclosing hit-metadata entry individually under `first` so two
    /// panicking payloads never double-panic abort.
    pub(crate) fn retire_enclosing_metadata(
        enclosing: SmallVec<[(RenderId, HitMetadata); 2]>,
        first: &mut FirstPanic,
    ) {
        for (_, metadata) in enclosing {
            let _: Option<()> = first.contain(|| drop(metadata));
        }
    }
}

impl From<HitTestResult> for DownHit {
    fn from(path: HitTestResult) -> Self {
        Self::answered(path)
    }
}

impl std::fmt::Debug for DownHit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unanswered => f.write_str("Unanswered"),
            Self::ScrollFed(path) => f.debug_tuple("ScrollFed").field(&path.len()).finish(),
            Self::Answered {
                path,
                enclosing,
                cut,
            } => f
                .debug_struct("Answered")
                .field("path", &path.len())
                .field("enclosing", &enclosing.len())
                .field("cut", cut)
                .finish(),
        }
    }
}
