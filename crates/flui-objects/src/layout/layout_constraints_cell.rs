//! [`LayoutConstraintsCell`] — the render-object → element channel of the
//! build-during-layout seam (ADR-0017).
//!
//! # What this is
//!
//! A one-slot mailbox shared (via `Rc`) between a build-during-layout render
//! object and the element that owns it. The render object *publishes* the
//! constraints it was laid out with; the element layer later *reads* them,
//! rebuilds, and *commits*.
//!
//! It exists because FLUI cannot rebuild a child **inside** `perform_layout`,
//! which would mutate the element and render trees mid-walk. The layout walk holds `&mut RenderTree` for its whole duration (the
//! `SubtreeArena`), and building while the pipeline write-lock is held would
//! self-deadlock when mounting render objects. Instead the render object records
//! what it saw, and `BuildOwner::service_layout_builders` services it
//! **between** layout passes, where neither hazard is live. See
//! [`ADR-0017`](../../../../docs/adr/ADR-0017-build-during-layout-callback-seam.md).
//!
//! # Edge-triggered, not level-triggered
//!
//! [`publish`](LayoutConstraintsCell::publish) raises `needs_build` **only when
//! the constraints differ from the last committed ones**. This is the skip
//! condition (`previous == constraints && !needs_build`), and it is what makes
//! "same constraints ⇒ no rebuild" a structural property of the seam rather than
//! something a test merely happens to observe. A level-triggered flag would
//! re-dirty the element on every layout pass and the fixpoint would never
//! converge.
//!
//! # Seam infrastructure
//!
//! This type is public so `flui-view` and `flui-objects` can share the same cell
//! without a dependency cycle. App code should use `LayoutBuilder`; the cell is
//! not exported from any prelude.

use flui_rendering::constraints::BoxConstraints;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

/// Interior state of a [`LayoutConstraintsCell`].
#[derive(Debug, Default, Clone, Copy, PartialEq)]
struct CellState {
    /// Constraints recorded by the most recent `perform_layout`.
    published: Option<BoxConstraints>,
    /// Constraints the element last *built* against.
    last_built: Option<BoxConstraints>,
    /// Edge-triggered: set when `published` diverges from `last_built`.
    needs_build: bool,
}

/// The registry-facing half of a build-during-layout mailbox.
///
/// The servicing loop (`BuildOwner::service_layout_builders`) needs to know
/// only three things about a cell: whether its owner must rebuild, whether it
/// has ever been laid out, and when to mark the published value as built. It
/// never reads the payload — the element does that, and the element is the one
/// place that knows the concrete cell type.
///
/// Keeping the payload off this trait is what lets a second kind of
/// build-during-layout node share the registry. `LayoutBuilder` publishes
/// `BoxConstraints`; a sliver persistent header would publish its shrink offset
/// and overlap flag. Both need identical servicing and nothing else in common.
pub trait BuildDuringLayoutCell: std::fmt::Debug + std::any::Any {
    /// Whether the owning element must rebuild before the next layout pass.
    fn needs_build(&self) -> bool;

    /// Whether anything has been published yet.
    ///
    /// `false` before the node's first layout. A scope with nothing published
    /// has no value to build against, so servicing skips it rather than
    /// building against a placeholder.
    fn has_published(&self) -> bool;

    /// Marks the published value as built, clearing `needs_build`.
    fn commit(&self);

    /// Connects or clears the registry flag raised when `needs_build` becomes `true`.
    fn set_dirty_notify(&self, _dirty: Option<Rc<Cell<bool>>>) {}
}

/// Shared constraints mailbox between a render object and its element.
///
/// Shared behind an `Rc` — the render object and the
/// `layout_builder_registry` entry hold the same cell.
///
/// Owner-thread only: the state is a plain [`Cell`], so publishing from
/// `perform_layout` takes no lock, and the type is `!Sync`.
#[derive(Debug, Default)]
pub struct LayoutConstraintsCell {
    state: Cell<CellState>,
    dirty_notify: RefCell<Option<Rc<Cell<bool>>>>,
}

impl LayoutConstraintsCell {
    /// Creates an empty cell: nothing published, nothing built, not dirty.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Records the constraints this node was just laid out with.
    ///
    /// Raises `needs_build` **iff** `constraints` differs from the last
    /// committed value — including the first-ever publish, where `last_built`
    /// is `None` and the builder has therefore never run.
    ///
    /// Called from `perform_layout`; must not allocate or rebuild.
    pub fn publish(&self, constraints: BoxConstraints) {
        let mut state = self.state.get();
        if state.last_built != Some(constraints) {
            state.needs_build = true;
        }
        state.published = Some(constraints);
        self.state.set(state);
        if state.needs_build
            && let Some(dirty) = self.dirty_notify.borrow().as_ref()
        {
            dirty.set(true);
        }
    }

    /// Whether the element must rebuild before the next layout pass.
    #[must_use]
    pub fn needs_build(&self) -> bool {
        self.state.get().needs_build
    }

    /// The most recently published constraints, or `None` before first layout.
    ///
    /// This is what a builder is handed — the *real* incoming constraints, never
    /// a placeholder.
    #[must_use]
    pub fn constraints(&self) -> Option<BoxConstraints> {
        self.state.get().published
    }

    /// Marks the published constraints as built, clearing `needs_build`.
    ///
    /// Called by `service_layout_builders` after `build_scope` has run the
    /// builder against [`constraints`](Self::constraints).
    pub fn commit(&self) {
        let mut state = self.state.get();
        state.last_built = state.published;
        state.needs_build = false;
        self.state.set(state);
    }
}

impl BuildDuringLayoutCell for LayoutConstraintsCell {
    fn needs_build(&self) -> bool {
        Self::needs_build(self)
    }

    fn has_published(&self) -> bool {
        Self::constraints(self).is_some()
    }

    fn commit(&self) {
        Self::commit(self);
    }

    fn set_dirty_notify(&self, dirty: Option<Rc<Cell<bool>>>) {
        *self.dirty_notify.borrow_mut() = dirty;
    }
}
