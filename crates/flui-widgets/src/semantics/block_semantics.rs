//! `BlockSemantics`: hides the semantics of what was painted before its child.

use flui_foundation::CreationSite;
use flui_view::prelude::StatelessView;
use flui_view::{BoxedView, BuildContext, IntoView, ViewExt};

use super::Semantics;

/// Hides the semantics of every sibling painted before its child, up to the
/// nearest semantics boundary above it, while its child and the siblings after
/// it stay published.
///
/// A panel drawn over a page (a drawer, a sheet) can put it around itself so
/// that a screen reader does not reach the page under it: the earlier
/// siblings lose their nodes and their actions (ADR-0226). Layout, paint and
/// hit testing are unchanged; [`AbsorbPointer`](crate::AbsorbPointer) or a
/// modal barrier keeps pointers out.
///
/// The widget is [`Semantics::block_previous_siblings`] around the child, the
/// sibling barrier of `RenderSemanticsAnnotations`. Removing it, or turning
/// [`blocking`](Self::blocking) off, publishes the earlier siblings again as
/// the nodes they were, with the identities they had before.
#[derive(Clone, Debug, StatelessView)]
pub struct BlockSemantics {
    blocking: bool,
    child: Option<BoxedView>,
    #[view(site)]
    site: CreationSite,
}

impl Default for BlockSemantics {
    #[track_caller]
    fn default() -> Self {
        Self::new()
    }
}

impl BlockSemantics {
    /// A barrier that blocks: `blocking` defaults to `true`.
    #[must_use]
    #[track_caller]
    pub fn new() -> Self {
        Self {
            blocking: true,
            child: None,
            site: CreationSite::here(),
        }
    }

    /// Set whether the earlier siblings are hidden (default `true`).
    #[must_use]
    pub fn blocking(mut self, blocking: bool) -> Self {
        self.blocking = blocking;
        self
    }

    /// Set the child, which stays published.
    #[must_use]
    pub fn child(mut self, child: impl IntoView) -> Self {
        self.child = Some(child.into_view().boxed());
        self
    }
}

impl StatelessView for BlockSemantics {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        let barrier = Semantics::new().block_previous_siblings(self.blocking);
        match &self.child {
            Some(child) => barrier.child(child.clone()),
            None => barrier,
        }
    }
}
