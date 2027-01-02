//! [`ChildManager`]: how the build owner serves an element that builds its children on demand.
//!
//! A lazy render object lays out, names the children it lacks and the region it keeps, and the
//! pipeline records the object's id. Between two layout passes
//! `BuildOwner::service_child_requests` goes through those ids, looks each one's manager up here
//! and calls [`ChildManager::service`]: the manager takes the demand from its object, evicts what
//! the region no longer holds and builds what the object wants.
//!
//! The service pass runs **inside the frame's layout↔build fixpoint**
//! (`BuildOwner::run_frame_with_layout_builders`, beside `service_layout_builders`): layout states
//! the demand, the manager builds it, the next pass lays the fresh children out, and the frame
//! paints them, in one frame and with no reentrant build. A manager reports whether it did work so
//! the loop knows to run another pass.
//!
//! # Why `dyn ChildManager`
//!
//! The registry maps a `RenderId` to a manager without knowing the render type, and it lives on
//! the build owner while the concrete type lives on the element. So the trait names no key: it
//! names a resident by its `ElementId`, and a position leaves and enters it as a [`LazySlot`], the
//! one type that holds every key.

use rustc_hash::FxHashMap;
use std::{cell::RefCell, rc::Rc};

use flui_foundation::{ElementId, RenderId};
use flui_rendering::lazy::LazySlot;
use flui_rendering::pipeline::PipelineCell;

use crate::{ElementOwner, tree::ElementTree};

/// Registry mapping a lazy render object's [`RenderId`] to its live [`ChildManager`].
///
/// Owned by [`BuildOwner`](crate::owner::BuildOwner) and borrowed by [`ElementOwner`].
///
/// Each manager is its own `Rc<RefCell<…>>` so a service pass can clone the
/// one it serves out of the registry and release the registry's borrow before
/// calling `service`: the service call may register or unregister managers (a
/// first build, an unmount) without a re-entrant borrow.
pub(crate) type ChildManagerRegistry = RefCell<FxHashMap<RenderId, Rc<RefCell<dyn ChildManager>>>>;

/// What a service pass does with the demand of the last layout.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ServicePass {
    /// Take it: evict what its region does not hold and build what it wants.
    Build,
    /// Evict by its region and leave the wanted keys for the next [`Self::Build`].
    EvictOnly,
}

/// What a service did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[must_use = "a host that did work is laid out again"]
pub(crate) enum ServiceResult {
    /// A child was built, evicted, moved or left to rebuild, the object recorded a key as
    /// declined, or the pinned keys changed: the host lays out again.
    Worked {
        /// Whether the service left keys unbuilt at its cap. Their host keeps its demand and is
        /// served again.
        unbuilt: bool,
    },
    /// The demand was read and nothing changed.
    Settled,
}

/// The host of one lazy render object's children, called by
/// [`BuildOwner::service_child_requests`] between two layout passes.
///
/// `SliverAdaptorManager` (in `sliver_adaptor.rs`) is the production implementor. The registry is
/// owner-local, so a manager needs no `Send` bound.
///
/// [`BuildOwner::service_child_requests`]: crate::owner::BuildOwner::service_child_requests
pub(crate) trait ChildManager {
    /// Serves the demand of the object's last layout, as `pass` says.
    ///
    /// # Panics
    ///
    /// Panics with a `BUG:` that names the render object when it cannot be lent, or is no object
    /// of this manager's type.
    fn service(
        &mut self,
        pass: ServicePass,
        tree: &mut ElementTree,
        owner: &mut ElementOwner<'_>,
        pipeline: &PipelineCell,
    ) -> ServiceResult;

    /// After a service that panicked: gives the keys it took and did not build back to the
    /// demand, and hands the object the keys it had declined. It runs no user code.
    fn restore_unserved(&mut self, pipeline: &PipelineCell);

    /// The host element, the parent of every child built here. `None` before
    /// its first build.
    fn host(&self) -> Option<ElementId>;

    /// Drop the bookkeeping for `child`, which a `GlobalKey` retake has just
    /// grafted onto another parent, or which failed and is about to leave the
    /// tree. The child is no longer this host's to evict or refresh;
    /// touching a grafted one would reach into the new parent's subtree.
    fn forget_child(&mut self, child: ElementId);

    /// The position of the resident `child`, or `None` when it is no resident.
    fn resident_slot(&self, child: ElementId) -> Option<LazySlot>;

    /// Records `child`, the error child mounted in the place of a resident that
    /// panicked while it rebuilt, at `slot`, which `forget_child` left vacant.
    fn seat_resident(&mut self, slot: LazySlot, child: ElementId);

    /// Appends the residents to `out`, ascending by position.
    fn extend_children(&self, out: &mut Vec<ElementId>);

    /// Clear admitted retiring ownership before any descendant lifecycle hook.
    fn retire_children(&mut self);
}
