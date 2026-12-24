//! [`RenderScene3dView`]: paints a [`Scene3d`] over its box, is hit only where a mesh is, and
//! shows its child on a mesh (ADR-0436 §2, §3; ADR-0438).

use flui_foundation::Single;
use flui_foundation::geometry::{Offset, Point, Rect, Size};
use flui_foundation::inspect::{Fields, Inspect};
use flui_painting::scene3d::{LayerSurface, MeshSurfaceId, Scene3d, SceneHit};
use flui_rendering::{
    RenderUpdateImpact,
    constraints::BoxConstraints,
    context::{BoxHitTestContext, BoxLayoutContext, PaintContext},
    parent_data::BoxParentData,
    traits::RenderBox,
};

/// Which instance of the scene shows the view's child, and the logical size the child is laid
/// out at: the child's surface spans the instance's UVs, so a hit at `uv` lands at
/// `uv * size` in the child.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct SurfaceBinding {
    /// The index of the instance in the scene's instances.
    pub instance: usize,
    /// The child's logical size.
    pub size: Size,
}

impl SurfaceBinding {
    /// The child, laid out at `size`, shown by the instance at `instance`.
    #[must_use]
    pub const fn new(instance: usize, size: Size) -> Self {
        Self { instance, size }
    }
}

/// Paints a [`Scene3d`] over its whole box, its camera's viewport being that box, and its
/// child as the base colour texture of one instance.
///
/// The box takes the largest size the constraints allow (the smallest on an unbounded axis): a
/// scene has no intrinsic size. A position hits the box only where [`Scene3d::raycast`] meets a
/// mesh through it, so a pointer over the scene's empty background reaches what lies behind.
///
/// With a [`SurfaceBinding`], the child is laid out tight at the binding's size and painted
/// into a mesh surface (`PaintContext::with_mesh_surface`) that the bound instance's material
/// samples, so it keeps its state, focus and composited layers. A hit on that instance enters
/// the child at `uv * size`; the walk pushes the translation that takes the hit's point of the
/// box to that point of the child, which is exact for the point itself: a drag that started on
/// the surface keeps the mapping of its down point as it moves across the mesh. Without a
/// binding the child is laid out at zero size and neither painted nor hit.
#[derive(Debug)]
pub struct RenderScene3dView {
    scene: Scene3d,
    binding: Option<SurfaceBinding>,
    /// The surface the child is painted into, minted with the render object so that the layer
    /// it pushes and the material it binds name one surface.
    surface: MeshSurfaceId,
    /// `scene` with the bound instance's texture naming `surface`: the scene painted and hit
    /// while a child is laid out on it.
    painted: Scene3d,
    has_child: bool,
}

impl RenderScene3dView {
    /// Paints `scene`.
    pub fn new(scene: Scene3d) -> Self {
        Self {
            painted: scene.clone(),
            scene,
            binding: None,
            surface: MeshSurfaceId::mint(),
            has_child: false,
        }
    }

    /// Shows the child on the instance `binding` names.
    #[must_use]
    pub fn binding(mut self, binding: SurfaceBinding) -> Self {
        self.binding = Some(binding);
        self.painted = self.bound_scene();
        self
    }

    /// The scene painted, as given, without the child's surface.
    pub fn scene(&self) -> &Scene3d {
        &self.scene
    }

    /// Paints another scene. Paint-only: an equal scene changes nothing.
    pub fn set_scene(&mut self, scene: Scene3d) -> RenderUpdateImpact {
        if self.scene == scene {
            return RenderUpdateImpact::NONE;
        }
        self.scene = scene;
        self.painted = self.bound_scene();
        RenderUpdateImpact::PAINT
    }

    /// Shows the child on another instance, or at another size. A new size lays the child out
    /// again; a new instance only repaints.
    pub fn set_surface_binding(&mut self, binding: Option<SurfaceBinding>) -> RenderUpdateImpact {
        if self.binding == binding {
            return RenderUpdateImpact::NONE;
        }
        let resized = self.binding.map(|b| b.size) != binding.map(|b| b.size);
        self.binding = binding;
        self.painted = self.bound_scene();
        if resized {
            RenderUpdateImpact::LAYOUT
        } else {
            RenderUpdateImpact::PAINT
        }
    }

    fn bound_scene(&self) -> Scene3d {
        match self.binding {
            Some(binding) => self.scene.clone().with_layer_surface(
                binding.instance,
                LayerSurface::new(self.surface, binding.size),
            ),
            None => self.scene.clone(),
        }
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

    /// The binding whose child is laid out and painted: none without a child.
    fn live_binding(&self) -> Option<SurfaceBinding> {
        self.binding.filter(|_| self.has_child)
    }

    /// The scene painted and hit: the bound one while a child is laid out on it, the scene as
    /// given otherwise, so a binding with no child leaves the instance's own texture.
    fn shown_scene(&self) -> &Scene3d {
        if self.live_binding().is_some() {
            &self.painted
        } else {
            &self.scene
        }
    }
}

impl Inspect for RenderScene3dView {
    fn kind(&self) -> &'static str {
        "RenderScene3dView"
    }

    fn inspect(&self, out: &mut Fields<'_>) {
        out.field("instances", &self.scene.instances().len());
        if let Some(binding) = self.binding {
            out.field("surface_instance", &binding.instance);
            out.field("surface_size", &binding.size)
                .unit(flui_foundation::inspect::Unit::LogicalPx);
        }
    }
}

impl RenderBox for RenderScene3dView {
    type Arity = Single;
    type ParentData = BoxParentData;

    /// `hit_test` misses outside the size before anything else, and the type
    /// has no hit-test transform or expanded hit area (ADR-0440).
    const HIT_TEST_STAYS_IN_SIZE: bool = true;

    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Single, BoxParentData>,
    ) -> flui_rendering::RenderResult<Size> {
        let size = Self::size_for(ctx.constraints());
        self.has_child = ctx.child_count() > 0;
        if self.has_child {
            let surface = self.binding.map_or(Size::ZERO, |binding| binding.size);
            ctx.layout_child(0, BoxConstraints::tight(surface))?;
        }
        Ok(size)
    }

    fn compute_dry_layout(
        &self,
        constraints: BoxConstraints,
        _ctx: &mut flui_rendering::context::BoxDryLayoutContext<'_>,
    ) -> flui_rendering::RenderResult<Size> {
        Ok(Self::size_for(&constraints))
    }

    fn paint(&self, ctx: &mut PaintContext<'_, Single>) {
        let size = ctx.size();
        // The surface is recorded before the scene that samples it, in paint order.
        if let Some(binding) = self.live_binding() {
            ctx.with_mesh_surface(
                self.surface,
                binding.size,
                PaintContext::<Single>::paint_child,
            );
        }
        ctx.canvas().draw_scene3d(
            Rect::from_origin_size(Point::ZERO, size),
            self.shown_scene().clone(),
        );
    }

    fn hit_test(&self, ctx: &mut BoxHitTestContext<'_, Single, BoxParentData>) -> bool {
        if !ctx.is_within_own_size() {
            return false;
        }
        let position = ctx.offset();
        let Some(hit) = Self::pick(
            self.shown_scene(),
            Point::new(position.dx, position.dy),
            ctx.own_size(),
        ) else {
            return false;
        };
        if let Some(binding) = self.live_binding()
            && binding.instance == hit.instance_index
            && let Some(at) = hit.surface_2d_point
        {
            // The child is entered where the hit lands on its surface: a forward offset of the
            // box's point minus the child's makes the child's position `at`, and the entry's
            // inverse maps the pointer there.
            ctx.hit_test_child_at_offset(0, Offset::new(position.dx - at.x, position.dy - at.y));
        }
        true
    }
}
