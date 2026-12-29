//! [`MeshGradientBox`]: paints a gradient over a grid of points behind its child.

use flui_foundation::CreationSite;
use flui_objects::RenderMeshGradient;
use flui_painting::styling::MeshGradient;
use flui_rendering::protocol::BoxProtocol;
use flui_view::{Child, ConfiguredView, IntoView, RenderObjectContext, impl_render_view};

/// Fills its bounds with a [`MeshGradient`] behind its child.
///
/// The gradient stretches over the box and is cut at its edges, wherever its points stand. The box
/// sizes to its child, or fills the incoming constraints when it has none. Where no patch of the
/// mesh reaches, what is under the box shows.
///
/// [`AnimatedMeshGradient`](crate::AnimatedMeshGradient) moves from one mesh to another of the same
/// grid with no frame from the tree, and [`AnimatedLerp`](crate::AnimatedLerp) builds from each mesh on the way:
///
/// ```
/// use flui_foundation::geometry::Point;
/// use flui_painting::styling::{Color, MeshGradient};
/// use flui_widgets::{AnimatedLerp, MeshGradientBox};
///
/// fn backdrop(lifted: bool) -> AnimatedLerp<MeshGradient> {
///     let [dusk, rose, sky] =
///         [Color::rgb(48, 25, 120), Color::rgb(240, 110, 150), Color::rgb(90, 180, 250)];
///     let mesh = MeshGradient::try_even(3, [dusk, rose, sky, sky, rose, dusk, dusk, rose, sky])
///         .expect("three rows of three colors");
///     let middle = if lifted { Point::new(0.3, 0.2) } else { Point::new(0.6, 0.7) };
///     AnimatedLerp::new(mesh.with_point_at(1, 1, middle), |mesh: &MeshGradient| {
///         MeshGradientBox::new(mesh.clone())
///     })
/// }
/// # let _ = backdrop(true);
/// ```
#[derive(Clone, Debug)]
pub struct MeshGradientBox {
    mesh: MeshGradient,
    child: Child,
    site: CreationSite,
}

impl MeshGradientBox {
    /// A box filled with `mesh`.
    #[track_caller]
    pub fn new(mesh: MeshGradient) -> Self {
        Self {
            mesh,
            child: Child::empty(),
            site: CreationSite::here(),
        }
    }

    /// Set the child painted over the gradient.
    #[must_use]
    pub fn child(mut self, child: impl IntoView) -> Self {
        self.child = Child::some(child.into_view());
        self
    }
}

impl ConfiguredView for MeshGradientBox {
    type Protocol = BoxProtocol;
    type Render = RenderMeshGradient;

    fn configure(
        &self,
        _ctx: &RenderObjectContext<'_>,
        _shown: Option<&RenderMeshGradient>,
    ) -> RenderMeshGradient {
        RenderMeshGradient::new(self.mesh.clone())
    }

    flui_view::single_child_view_children!();
}

impl_render_view!(MeshGradientBox, site = site);
