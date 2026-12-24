//! [`Offstage`] — lays out its child but gives it zero size and no paint.

use flui_foundation::CreationSite;
use flui_objects::RenderOffstage;
use flui_rendering::protocol::BoxProtocol;
use flui_view::{BoxedView, Child, IntoView, RenderView, ViewExt, impl_render_view};

use super::hidden_scope::HiddenScope;

/// Keeps its child in the tree (so its state persists) but, while `offstage`,
/// lays it out off-screen at zero size and does not paint or hit-test it.
/// A `Router` in a child kept offstage takes no Back (ADR-0443 §3).
///
/// The widget over `RenderOffstage`. `offstage` defaults to `true`. Toggle it to show/hide without losing the
/// child's state — cheaper than rebuilding when the child is expensive.
#[derive(Clone, Debug)]
pub struct Offstage {
    hides: bool,
    /// The child as given, wrapped into `child` with the current flag.
    content: Option<BoxedView>,
    /// `content` under a hidden scope that follows `offstage`.
    child: Child,
    site: CreationSite,
}

impl Default for Offstage {
    #[track_caller]
    fn default() -> Self {
        Self {
            hides: true,
            content: None,
            child: Child::empty(),
            site: CreationSite::here(),
        }
    }
}

impl Offstage {
    /// Create an `Offstage` that hides its child (`offstage = true`).
    #[track_caller]
    pub fn new() -> Self {
        Self::default()
    }

    /// Set whether the child is offstage (hidden, zero-size).
    #[must_use]
    pub fn offstage(mut self, offstage: bool) -> Self {
        self.hides = offstage;
        self.wrap();
        self
    }

    /// Set the child.
    #[must_use]
    pub fn child(mut self, child: impl IntoView) -> Self {
        self.content = Some(child.into_view().boxed());
        self.wrap();
        self
    }

    /// Restate `child` from `content` and `offstage`: the scope is always
    /// there, so toggling `offstage` keeps the child's state.
    fn wrap(&mut self) {
        self.child = self.content.clone().map_or_else(Child::empty, |content| {
            Child::some(HiddenScope::new(self.hides, content))
        });
    }
}

impl RenderView for Offstage {
    type Protocol = BoxProtocol;
    type RenderObject = RenderOffstage;

    fn create_render_object(
        &self,
        _ctx: &flui_view::RenderObjectContext<'_>,
    ) -> Self::RenderObject {
        RenderOffstage::new(self.hides)
    }

    fn update_render_object(
        &self,
        _ctx: &flui_view::RenderObjectContext<'_>,
        render_object: &mut Self::RenderObject,
    ) -> flui_rendering::RenderUpdateImpact {
        let mut impact = flui_rendering::RenderUpdateImpact::NONE;
        impact |= render_object.set_offstage(self.hides);
        impact
    }

    flui_view::single_child_view_children!();
}

impl_render_view!(Offstage, site = site);
