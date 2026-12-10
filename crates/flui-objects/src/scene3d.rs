//! [`RenderScene3dView`]: paints a [`Scene3d`] over its box and is hit only where a mesh is
//! (ADR-0436 §2).

use flui_foundation::Leaf;
use flui_foundation::geometry::{Point, Rect, Size};
use flui_foundation::inspect::{Fields, Inspect};
use flui_painting::scene3d::{Scene3d, SceneHit};
use flui_rendering::{
    RenderUpdateImpact,
    constraints::BoxConstraints,
    context::{BoxHitTestContext, BoxLayoutContext, PaintContext},
    parent_data::BoxParentData,
    traits::RenderBox,
};

/// Paints a [`Scene3d`] over its whole box, its camera's viewport being that box.
///
/// The box takes the largest size the constraints allow (the smallest on an unbounded axis): a
/// scene has no intrinsic size. A position hits the box only where [`Scene3d::raycast`] meets a
/// mesh through it, so a pointer over the scene's empty background reaches what lies behind.
#[derive(Debug, Clone)]
pub struct RenderScene3dView {
    scene: Scene3d,
}

impl RenderScene3dView {
    /// Paints `scene`.
    pub fn new(scene: Scene3d) -> Self {
        Self { scene }
    }

    /// The scene painted.
    pub fn scene(&self) -> &Scene3d {
        &self.scene
    }

    /// Paints another scene. Paint-only: an equal scene changes nothing.
    pub fn set_scene(&mut self, scene: Scene3d) -> RenderUpdateImpact {
        if self.scene == scene {
            return RenderUpdateImpact::NONE;
        }
        self.scene = scene;
        RenderUpdateImpact::PAINT
    }

    /// The size the box takes under `constraints`: the largest they allow, the smallest on an
    /// unbounded axis. The `Scene3dView` widget sizes the viewport its picks raycast in by it, so
    /// the pick and the paint read one viewport.
    pub fn size_for(constraints: &BoxConstraints) -> Size {
        let biggest = constraints.biggest();
        let smallest = constraints.smallest();
        Size::new(
            if biggest.width.is_finite() {
                biggest.width
            } else {
                smallest.width
            },
            if biggest.height.is_finite() {
                biggest.height
            } else {
                smallest.height
            },
        )
    }

    /// The nearest mesh under `position` (the box's local logical pixels) in a box of `size`, or
    /// `None` over the empty background.
    pub fn pick(scene: &Scene3d, position: Point, size: Size) -> Option<SceneHit> {
        scene.raycast(position, Rect::from_origin_size(Point::ZERO, size))
    }
}

impl Inspect for RenderScene3dView {
    fn kind(&self) -> &'static str {
        "RenderScene3dView"
    }

    fn inspect(&self, out: &mut Fields<'_>) {
        out.field("instances", &self.scene.instances().len());
    }
}

impl RenderBox for RenderScene3dView {
    type Arity = Leaf;
    type ParentData = BoxParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Leaf, BoxParentData>,
    ) -> flui_rendering::RenderResult<Size> {
        Ok(Self::size_for(ctx.constraints()))
    }

    fn compute_dry_layout(
        &self,
        constraints: BoxConstraints,
        _ctx: &mut flui_rendering::context::BoxDryLayoutContext<'_>,
    ) -> flui_rendering::RenderResult<Size> {
        Ok(Self::size_for(&constraints))
    }

    fn paint(&self, ctx: &mut PaintContext<'_, Leaf>) {
        let size = ctx.size();
        ctx.canvas().draw_scene3d(
            Rect::from_origin_size(Point::ZERO, size),
            self.scene.clone(),
        );
    }

    fn hit_test(&self, ctx: &mut BoxHitTestContext<'_, Leaf, BoxParentData>) -> bool {
        if !ctx.is_within_own_size() {
            return false;
        }
        let position = ctx.offset();
        Self::pick(
            &self.scene,
            Point::new(position.dx, position.dy),
            ctx.own_size(),
        )
        .is_some()
    }
}
