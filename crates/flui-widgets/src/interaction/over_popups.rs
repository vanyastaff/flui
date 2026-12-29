//! [`OverPopups`]: shows its child over the popups of its window too.

use flui_foundation::CreationSite;
use flui_objects::RenderOverPopups;
use flui_rendering::protocol::BoxProtocol;
use flui_view::{Child, ConfiguredView, IntoView, RenderObjectContext, impl_render_view};

/// Shows its child where it stands and over the page of each popup of the window it crosses: a
/// popup's surface lies over the window, which alone would show the child under it.
#[derive(Clone, Debug)]
pub(crate) struct OverPopups {
    child: Child,
    site: CreationSite,
}

impl OverPopups {
    #[track_caller]
    pub(crate) fn new(child: impl IntoView) -> Self {
        Self {
            child: Child::some(child.into_view()),
            site: CreationSite::here(),
        }
    }
}

impl ConfiguredView for OverPopups {
    type Protocol = BoxProtocol;
    type Render = RenderOverPopups;

    fn configure(
        &self,
        _ctx: &RenderObjectContext<'_>,
        _shown: Option<&RenderOverPopups>,
    ) -> RenderOverPopups {
        RenderOverPopups
    }

    flui_view::single_child_view_children!();
}

impl_render_view!(OverPopups, site = site);
