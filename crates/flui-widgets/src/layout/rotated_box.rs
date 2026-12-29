//! [`RotatedBox`] — rotates its child by a whole number of quarter turns.

use flui_foundation::CreationSite;
use flui_objects::RenderRotatedBox;
use flui_rendering::protocol::BoxProtocol;
use flui_view::{Child, ConfiguredView, IntoView, RenderObjectContext, impl_render_view};

/// Rotates its child by a whole number of clockwise 90° turns.
///
/// Unlike [`Transform`](super::Transform), `RotatedBox` accounts for the
/// rotation during layout: odd turn counts (1, 3, −1, …) swap the width and
/// height axes so the child is laid out in a rotated coordinate frame.  The
/// parent sees the swapped dimensions.
///
/// Backed by [`RenderRotatedBox`].
#[derive(Clone, Debug)]
pub struct RotatedBox {
    /// Number of clockwise 90° rotations.  Negative values rotate
    /// counter-clockwise.  Any integer is accepted; the angle is reduced modulo
    /// 4 when constructing the paint matrix.
    quarter_turns: i32,
    child: Child,
    site: CreationSite,
}

impl RotatedBox {
    /// Creates the widget with the given clockwise quarter-turn count.
    #[track_caller]
    pub fn new(quarter_turns: i32) -> Self {
        Self {
            quarter_turns,
            child: Child::empty(),
            site: CreationSite::here(),
        }
    }

    /// Sets the child view.
    #[must_use]
    pub fn child(mut self, child: impl IntoView) -> Self {
        self.child = Child::some(child.into_view());
        self
    }
}

impl ConfiguredView for RotatedBox {
    type Protocol = BoxProtocol;
    type Render = RenderRotatedBox;

    fn configure(
        &self,
        _ctx: &RenderObjectContext<'_>,
        _shown: Option<&RenderRotatedBox>,
    ) -> RenderRotatedBox {
        RenderRotatedBox::new(self.quarter_turns)
    }

    flui_view::single_child_view_children!();
}

impl_render_view!(RotatedBox, site = site);
