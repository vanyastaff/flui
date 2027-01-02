//! [`SliverConstraintsCell`]: the sliver half of the build-during-layout seam
//! (ADR-0017).
//!
//! Same mailbox shape as [`LayoutConstraintsCell`](super::LayoutConstraintsCell),
//! carrying the [`SliverConstraints`] a sliver layout builder was laid out with.
//! `RenderSliverLayoutBuilder` publishes them before it lays its child out, and
//! `BuildOwner::service_layout_builders` rebuilds the owning element between
//! layout passes. The registry services the cell through
//! [`BuildDuringLayoutCell`] alone; the payload stays here, where only the
//! sliver builder's element reads it.
//!
//! # What a rebuild is edge-triggered on
//!
//! A sliver's constraints carry its scroll offset and remaining extents, so
//! they change on every scroll step. A builder that only lays out by the space
//! the viewport gives it should not rebuild then (Flutter #168064), so the cell
//! compares the value its builder is built from, its [`SliverBuildInput`]:
//! [`SliverLayoutDimensions`], which a scroll does not change, or the whole
//! constraints. [`publish`](SliverConstraintsCell::publish) raises
//! `needs_build` only when that value differs from the one last committed.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use flui_rendering::constraints::{AxisDirection, GrowthDirection, SliverConstraints};

use super::BuildDuringLayoutCell;

/// The part of a sliver's constraints that changes only when the viewport is
/// resized or turned: what a builder that ignores the scroll position is built
/// from.
///
/// `PartialEq` is the edge-trigger's comparison for
/// [`SliverBuildInput::Dimensions`], so the derive is load-bearing.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SliverLayoutDimensions {
    /// The sliver's extent across the scroll axis, in logical pixels.
    pub cross_axis_extent: f64,
    /// The viewport's extent along the scroll axis, in logical pixels.
    pub viewport_main_axis_extent: f64,
    /// The direction scroll offsets grow in.
    pub axis_direction: AxisDirection,
    /// Whether the sliver's content grows along the axis direction or against it.
    pub growth_direction: GrowthDirection,
}

impl SliverLayoutDimensions {
    /// The dimensions `constraints` carry.
    #[must_use]
    pub const fn of(constraints: &SliverConstraints) -> Self {
        Self {
            cross_axis_extent: constraints.cross_axis_extent,
            viewport_main_axis_extent: constraints.viewport_main_axis_extent,
            axis_direction: constraints.axis_direction,
            growth_direction: constraints.growth_direction,
        }
    }
}

/// What a sliver layout builder is built from, and so what change of its
/// constraints rebuilds it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[expect(
    clippy::exhaustive_enums,
    reason = "a sliver layout builder is built from its dimensions or from its whole constraints"
)]
pub enum SliverBuildInput {
    /// [`SliverLayoutDimensions`]: rebuilt on a resize, not on a scroll.
    #[default]
    Dimensions,
    /// The whole [`SliverConstraints`]: rebuilt on every scroll step too.
    Constraints,
}

impl SliverBuildInput {
    /// Whether a builder built for `built` must build again for `published`.
    fn differs(self, built: &SliverConstraints, published: &SliverConstraints) -> bool {
        match self {
            Self::Dimensions => {
                SliverLayoutDimensions::of(built) != SliverLayoutDimensions::of(published)
            }
            Self::Constraints => built != published,
        }
    }
}

/// Interior state of a [`SliverConstraintsCell`].
#[derive(Debug, Default, Clone, Copy)]
struct CellState {
    /// What the builder is built from.
    input: SliverBuildInput,
    /// Constraints recorded by the most recent `perform_layout`.
    published: Option<SliverConstraints>,
    /// Constraints the element last built against.
    last_built: Option<SliverConstraints>,
    /// Edge-triggered: set when `published` differs from `last_built` in
    /// what `input` compares.
    needs_build: bool,
}

/// Shared constraints mailbox between a sliver layout builder's render object
/// and its element.
///
/// Owner-thread only: the state is a plain [`Cell`], so publishing from
/// `perform_layout` takes no lock, and the type is `!Sync`.
#[derive(Debug, Default)]
pub struct SliverConstraintsCell {
    state: Cell<CellState>,
    dirty_notify: RefCell<Option<Rc<Cell<bool>>>>,
}

impl SliverConstraintsCell {
    /// Creates an empty cell for a builder built from `input`: nothing
    /// published, nothing built, not dirty.
    #[must_use]
    pub fn new(input: SliverBuildInput) -> Self {
        Self {
            state: Cell::new(CellState {
                input,
                ..CellState::default()
            }),
            dirty_notify: RefCell::new(None),
        }
    }

    /// What the builder is built from.
    #[must_use]
    pub fn input(&self) -> SliverBuildInput {
        self.state.get().input
    }

    /// Sets what the builder is built from, for a widget rebuilt with the
    /// other constructor. The element's rebuild with the new builder runs in
    /// `service_layout_builders`, after this frame's layout has published, so
    /// this schedules nothing; the next [`publish`](Self::publish) compares by
    /// `input`.
    pub fn set_input(&self, input: SliverBuildInput) {
        let mut state = self.state.get();
        state.input = input;
        self.state.set(state);
    }

    /// Records the constraints this node was just laid out with.
    ///
    /// Raises `needs_build` iff what the input compares differs from the last
    /// committed constraints, the first publish included, where nothing has
    /// been built yet. A raised flag stays raised until
    /// [`commit`](Self::commit).
    ///
    /// Called from `perform_layout`; must not allocate or rebuild.
    pub fn publish(&self, constraints: SliverConstraints) {
        let mut state = self.state.get();
        let differs = state
            .last_built
            .is_none_or(|built| state.input.differs(&built, &constraints));
        if differs {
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

    /// The most recently published constraints, or `None` before the first
    /// layout.
    #[must_use]
    pub fn constraints(&self) -> Option<SliverConstraints> {
        self.state.get().published
    }

    /// The dimensions of the most recently published constraints, or `None`
    /// before the first layout.
    #[must_use]
    pub fn dimensions(&self) -> Option<SliverLayoutDimensions> {
        self.constraints()
            .map(|constraints| SliverLayoutDimensions::of(&constraints))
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

impl BuildDuringLayoutCell for SliverConstraintsCell {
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
