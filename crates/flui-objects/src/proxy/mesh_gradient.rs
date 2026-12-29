//! [`RenderMeshGradient`]: paints a [`MeshGradient`] behind its child.

use flui_foundation::Arity;
use flui_foundation::geometry::Rect;
use flui_foundation::inspect::{Fields, Inspect};
use flui_interaction::pointer::HitTestBehavior;
use flui_painting::Canvas;
use flui_painting::paint::Paint;
use flui_painting::styling::{Color, MeshGradient};
use flui_rendering::context::PaintContext;
use flui_rendering::layout::{Hit, Hooks, Render, RenderConfig, Through};

use crate::decoration_paint::decorated;

/// A render object that fills its box with a [`MeshGradient`] behind its child, and shows none of it
/// past the box.
#[derive(Debug, RenderConfig)]
pub struct RenderMeshGradient {
    #[affects(paint)]
    mesh: MeshGradient,
}

impl RenderMeshGradient {
    /// Paints `mesh` behind the child.
    #[must_use]
    pub const fn new(mesh: MeshGradient) -> Self {
        Self { mesh }
    }

    /// The gradient painted.
    #[must_use]
    pub const fn mesh(&self) -> &MeshGradient {
        &self.mesh
    }
}

impl Inspect for RenderMeshGradient {
    fn kind(&self) -> &'static str {
        "RenderMeshGradient"
    }

    fn inspect(&self, out: &mut Fields<'_>) {
        out.field("columns", &self.mesh.columns());
        out.field("rows", &self.mesh.rows());
    }
}

impl Render for RenderMeshGradient {
    type Children = Through;

    const HOOKS: Hooks<Self> = Hooks::<Self>::NONE
        .paint(|shown, ctx| {
            let mesh = &shown.node.mesh;
            let bounds = mesh.bounds();
            let stays = bounds.left() >= 0.0
                && bounds.top() >= 0.0
                && bounds.right() <= 1.0
                && bounds.bottom() <= 1.0;
            paint_mesh(ctx, mesh, decorated(shown.size), !stays);
            ctx.paint_child();
        })
        .hit(|_| Hit::behind_child(HitTestBehavior::Opaque));
}

/// Fills `rect` with `mesh`, cut at it if `cuts`.
pub(super) fn paint_mesh<A: Arity>(
    ctx: &mut PaintContext<'_, A>,
    mesh: &MeshGradient,
    rect: Rect<f64>,
    cuts: bool,
) {
    ctx.draw_within(rect, |canvas: &mut Canvas| {
        let paint = Paint::fill(Color::WHITE);
        if cuts {
            canvas.with_clip_rect(rect, |canvas| {
                canvas.draw_mesh_gradient(mesh, rect, &paint);
            });
        } else {
            canvas.draw_mesh_gradient(mesh, rect, &paint);
        }
    });
}
