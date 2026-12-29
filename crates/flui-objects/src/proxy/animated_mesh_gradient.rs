//! [`RenderAnimatedMeshGradient`]: paints the [`MeshGradient`] an animation holds behind its child.

use std::rc::Rc;

use flui_animation::Animation;
use flui_foundation::inspect::{Fields, Inspect};
use flui_interaction::pointer::HitTestBehavior;
use flui_layer::MeshTrack;
use flui_painting::styling::MeshGradient;
use flui_rendering::layout::{Hit, Hooks, Render, RenderConfig, Through, Tracked};

use super::mesh_gradient::paint_mesh;
use crate::decoration_paint::decorated;

/// A render object that fills its box with the [`MeshGradient`] an animation holds, behind its child,
/// and shows none of it past the box.
///
/// A new mesh paints again and lays nothing out. The whole motion can be stated at once with
/// [`with_track`](Self::with_track) (ADR-0439 §2): the raster side then draws it with no frame from
/// this tree. Once the track has settled the node paints the animation's mesh alone again.
///
/// The gradient that does not move is [`RenderMeshGradient`](super::RenderMeshGradient)'s.
#[derive(Debug, RenderConfig)]
pub struct RenderAnimatedMeshGradient {
    #[affects(paint)]
    mesh: Tracked<MeshGradient, MeshTrack>,
}

impl RenderAnimatedMeshGradient {
    /// Paints what `source` holds behind the child, and `shown` until the node is mounted.
    #[must_use]
    pub fn new(source: Rc<dyn Animation<MeshGradient>>, shown: MeshGradient) -> Self {
        Self {
            mesh: Tracked::showing(source, shown),
        }
    }

    /// The whole motion, drawn in place of the animation's mesh until it settles: a widget that
    /// states a track holds its animation at the mesh the track rests at.
    #[must_use]
    pub fn with_track(mut self, track: Option<MeshTrack>) -> Self {
        self.mesh = self.mesh.with_track(track);
        self
    }

    /// The mesh the animation holds, where a drawn track rests.
    #[must_use]
    pub const fn mesh(&self) -> &MeshGradient {
        self.mesh.value()
    }

    /// The track the node's layer carries: `None` without one, and once the raster side drew it
    /// settled.
    #[must_use]
    pub fn drawn_track(&self) -> Option<&MeshTrack> {
        self.mesh.track()
    }
}

impl Inspect for RenderAnimatedMeshGradient {
    fn kind(&self) -> &'static str {
        "RenderAnimatedMeshGradient"
    }

    fn inspect(&self, out: &mut Fields<'_>) {
        out.field("columns", &self.mesh().columns());
        out.field("rows", &self.mesh().rows());
    }
}

impl Render for RenderAnimatedMeshGradient {
    type Children = Through;

    const HOOKS: Hooks<Self> = Hooks::<Self>::NONE
        .paint(|shown, ctx| {
            let rect = decorated(shown.size);
            if let Some(track) = shown.node.drawn_track() {
                ctx.draw_moving_mesh(track.clone(), rect);
            } else {
                // Cut as the moving one is, whose mesh may go past: the edge of a turned box looks
                // the same as the motion begins and ends.
                paint_mesh(ctx, shown.node.mesh(), rect, true);
            }
            ctx.paint_child();
        })
        .hit(|_| Hit::behind_child(HitTestBehavior::Opaque));
}
