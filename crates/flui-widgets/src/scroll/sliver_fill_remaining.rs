//! [`SliverFillRemaining`], [`SliverFillRemainingWithScrollable`], and
//! [`SliverFillRemainingAndOverscroll`] — slivers that fill the remaining
//! viewport space after preceding slivers.
//!
//! These map to the three `RenderSliverFillRemaining*` render objects. Each
//! combination of "has a scroll body" and "fill overscroll" is a distinct type
//! (illegal states unrepresentable) rather than a pair of bool flags:
//!
//! | Widget                                | Render object                             | Child |
//! |---------------------------------------|-------------------------------------------|-------|
//! | [`SliverFillRemaining`]               | `RenderSliverFillRemaining`               | non-scrollable box |
//! | [`SliverFillRemainingWithScrollable`] | `RenderSliverFillRemainingWithScrollable` | self-contained scroller |
//! | [`SliverFillRemainingAndOverscroll`]  | `RenderSliverFillRemainingAndOverscroll`  | non-scrollable box, also fills overscroll |

use flui_foundation::CreationSite;
use flui_objects::{
    RenderSliverFillRemaining, RenderSliverFillRemainingAndOverscroll,
    RenderSliverFillRemainingWithScrollable,
};
use flui_rendering::protocol::SliverProtocol;
use flui_view::{Child, IntoView, RenderView, impl_render_view};

// ============================================================================
// SliverFillRemaining
// ============================================================================

/// A sliver that sizes its **non-scrollable** box child to fill the remaining
/// main-axis space in the viewport after all preceding slivers.
///
/// When the child is intrinsically larger than the remaining space the sliver
/// expands to the child's max-intrinsic main-axis extent; the viewport then
/// becomes scrollable to expose the overflow.
///
/// For a child that is itself a scrollable widget (e.g.
/// [`SingleChildScrollView`], [`ListView`]) use
/// [`SliverFillRemainingWithScrollable`] instead.
///
/// [`SingleChildScrollView`]: crate::SingleChildScrollView
/// [`ListView`]: crate::ListView
#[derive(Clone, Debug)]
pub struct SliverFillRemaining {
    child: Child,
    site: CreationSite,
}

impl Default for SliverFillRemaining {
    #[track_caller]
    fn default() -> Self {
        Self::new()
    }
}

impl SliverFillRemaining {
    /// Create a fill-remaining sliver with no child yet.
    #[track_caller]
    pub fn new() -> Self {
        Self {
            child: Child::empty(),
            site: CreationSite::here(),
        }
    }

    /// Set the box child to fill remaining viewport space.
    #[must_use]
    pub fn child(mut self, child: impl IntoView) -> Self {
        self.child = Child::some(child.into_view());
        self
    }
}

impl RenderView for SliverFillRemaining {
    type Protocol = SliverProtocol;
    type RenderObject = RenderSliverFillRemaining;

    fn create_render_object(
        &self,
        _ctx: &flui_view::RenderObjectContext<'_>,
    ) -> Self::RenderObject {
        RenderSliverFillRemaining::new()
    }

    fn update_render_object(
        &self,
        _ctx: &flui_view::RenderObjectContext<'_>,
        _render_object: &mut Self::RenderObject,
    ) -> flui_rendering::RenderUpdateImpact {
        // No configurable fields on RenderSliverFillRemaining.
        flui_rendering::RenderUpdateImpact::NONE
    }

    flui_view::single_child_view_children!();
}

impl_render_view!(SliverFillRemaining, site = site);

// ============================================================================
// SliverFillRemainingWithScrollable
// ============================================================================

/// A sliver that sizes its child — which must be a **scrollable** widget — to
/// the remaining paint extent of the viewport.
///
/// Unlike [`SliverFillRemaining`], this variant sizes to the remaining *paint*
/// extent (not intrinsic extent) and does not expand when the child is larger;
/// it is meant to host a self-contained scroller (e.g. `ListView`,
/// `SingleChildScrollView`).
///
/// [`SingleChildScrollView`]: crate::SingleChildScrollView
/// [`ListView`]: crate::ListView
#[derive(Clone, Debug)]
pub struct SliverFillRemainingWithScrollable {
    child: Child,
    site: CreationSite,
}

impl Default for SliverFillRemainingWithScrollable {
    #[track_caller]
    fn default() -> Self {
        Self::new()
    }
}

impl SliverFillRemainingWithScrollable {
    /// Create a fill-remaining-with-scrollable sliver with no child yet.
    #[track_caller]
    pub fn new() -> Self {
        Self {
            child: Child::empty(),
            site: CreationSite::here(),
        }
    }

    /// Set the scrollable box child.
    #[must_use]
    pub fn child(mut self, child: impl IntoView) -> Self {
        self.child = Child::some(child.into_view());
        self
    }
}

impl RenderView for SliverFillRemainingWithScrollable {
    type Protocol = SliverProtocol;
    type RenderObject = RenderSliverFillRemainingWithScrollable;

    fn create_render_object(
        &self,
        _ctx: &flui_view::RenderObjectContext<'_>,
    ) -> Self::RenderObject {
        RenderSliverFillRemainingWithScrollable::new()
    }

    fn update_render_object(
        &self,
        _ctx: &flui_view::RenderObjectContext<'_>,
        _render_object: &mut Self::RenderObject,
    ) -> flui_rendering::RenderUpdateImpact {
        // No configurable fields on RenderSliverFillRemainingWithScrollable.
        flui_rendering::RenderUpdateImpact::NONE
    }

    flui_view::single_child_view_children!();
}

impl_render_view!(SliverFillRemainingWithScrollable, site = site);

// ============================================================================
// SliverFillRemainingAndOverscroll
// ============================================================================

/// A non-scrollable fill-remaining sliver that additionally grows into the
/// viewport's **overscroll** area (beyond the remaining paint extent), so the
/// child paints across the bounce/stretch region on platforms that overscroll.
///
/// Like [`SliverFillRemaining`] the child is a non-scrollable box; the
/// difference is the extra overscroll extent it also fills.
#[derive(Clone, Debug)]
pub struct SliverFillRemainingAndOverscroll {
    child: Child,
    site: CreationSite,
}

impl Default for SliverFillRemainingAndOverscroll {
    #[track_caller]
    fn default() -> Self {
        Self::new()
    }
}

impl SliverFillRemainingAndOverscroll {
    /// Create an overscroll-aware fill-remaining sliver with no child yet.
    #[track_caller]
    pub fn new() -> Self {
        Self {
            child: Child::empty(),
            site: CreationSite::here(),
        }
    }

    /// Set the box child to fill the remaining viewport space (plus overscroll).
    #[must_use]
    pub fn child(mut self, child: impl IntoView) -> Self {
        self.child = Child::some(child.into_view());
        self
    }
}

impl RenderView for SliverFillRemainingAndOverscroll {
    type Protocol = SliverProtocol;
    type RenderObject = RenderSliverFillRemainingAndOverscroll;

    fn create_render_object(
        &self,
        _ctx: &flui_view::RenderObjectContext<'_>,
    ) -> Self::RenderObject {
        RenderSliverFillRemainingAndOverscroll::new()
    }

    fn update_render_object(
        &self,
        _ctx: &flui_view::RenderObjectContext<'_>,
        _render_object: &mut Self::RenderObject,
    ) -> flui_rendering::RenderUpdateImpact {
        // No configurable fields on RenderSliverFillRemainingAndOverscroll.
        flui_rendering::RenderUpdateImpact::NONE
    }

    flui_view::single_child_view_children!();
}

impl_render_view!(SliverFillRemainingAndOverscroll, site = site);
