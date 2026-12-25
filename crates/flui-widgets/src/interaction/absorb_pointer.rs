//! [`AbsorbPointer`] — absorbs pointer events, stopping its subtree from being
//! hit while preventing widgets behind it from being hit too.

use flui_foundation::CreationSite;
use flui_objects::RenderAbsorbPointer;
use flui_rendering::protocol::BoxProtocol;
use flui_view::{Child, ConfiguredView, IntoView, RenderObjectContext, impl_render_view};

/// Absorbs pointer events: its subtree is not hit-tested, *and* (unlike
/// [`IgnorePointer`](crate::IgnorePointer)) it stops events from reaching
/// widgets visually behind it.
///
/// `absorbing` defaults to `true`.
#[derive(Clone, Debug)]
pub struct AbsorbPointer {
    absorbing: bool,
    child: Child,
    site: CreationSite,
}

impl Default for AbsorbPointer {
    #[track_caller]
    fn default() -> Self {
        Self {
            absorbing: true,
            child: Child::empty(),
            site: CreationSite::here(),
        }
    }
}

impl AbsorbPointer {
    /// Create an `AbsorbPointer` that absorbs pointer events (`absorbing = true`).
    #[track_caller]
    pub fn new() -> Self {
        Self::default()
    }

    /// Set whether pointer events are absorbed.
    #[must_use]
    pub fn absorbing(mut self, absorbing: bool) -> Self {
        self.absorbing = absorbing;
        self
    }

    /// Set the child.
    #[must_use]
    pub fn child(mut self, child: impl IntoView) -> Self {
        self.child = Child::some(child.into_view());
        self
    }
}

impl ConfiguredView for AbsorbPointer {
    type Protocol = BoxProtocol;
    type Render = RenderAbsorbPointer;

    fn configure(
        &self,
        _ctx: &RenderObjectContext<'_>,
        _shown: Option<&RenderAbsorbPointer>,
    ) -> RenderAbsorbPointer {
        RenderAbsorbPointer::new(self.absorbing)
    }

    flui_view::single_child_view_children!();
}

impl_render_view!(AbsorbPointer, site = site);
