//! [`RenderScene3dView`]: paints a [`Scene3d`] over its box, is hit only where a mesh is, and
//! shows its children on meshes (ADR-0436 §2, §3; ADR-0438).

use flui_foundation::Variable;
use flui_foundation::geometry::{Matrix4, Offset, Point, Rect, Size};
use flui_foundation::inspect::{Fields, Inspect};
use flui_painting::scene3d::{LayerSurface, MeshSurfaceId, Scene3d, SceneHit, TextureWrap};
use flui_rendering::{
    RenderUpdateImpact,
    constraints::BoxConstraints,
    context::{BoxHitTestContext, BoxLayoutContext, PaintContext},
    parent_data::BoxParentData,
    traits::RenderBox,
};

/// How far from the point of the surface hit the map of a hit may take the pointer, in the child's
/// logical pixels: more is another point.
const HALF_A_PIXEL: f64 = 0.5;

/// Which instance of the scene shows a child of the view, and the logical size the child is laid
/// out at: the child's surface spans the instance's UVs, so a hit at `uv` lands at
/// `uv * size` in the child.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct SurfaceBinding {
    /// The index of the instance in the scene's instances.
    pub instance: usize,
    /// The child's logical size. The instance keeps its own texture under one that is not finite or
    /// has no area, and the child is not shown.
    pub size: Size,
}

impl SurfaceBinding {
    /// The child, laid out at `size`, shown by the instance at `instance`.
    #[must_use]
    pub const fn new(instance: usize, size: Size) -> Self {
        Self { instance, size }
    }

    /// Whether a surface of this size has a texel: an engine draws no scene that names one of a
    /// size that is not finite or has no area.
    fn covers_area(&self) -> bool {
        let side = |side: f64| side.is_finite() && side > 0.0;
        side(self.size.width) && side(self.size.height)
    }

    /// `scene` with the bound instance showing the surface `id`.
    fn onto(&self, scene: Scene3d, id: MeshSurfaceId) -> Scene3d {
        scene.with_layer_surface(self.instance, LayerSurface::new(id, self.size))
    }
}

/// A binding and the surface its child is painted into, minted here so that the layer the view
/// pushes and the material it binds name one surface.
#[derive(Clone, Copy, Debug)]
struct ChildSurface {
    binding: SurfaceBinding,
    id: MeshSurfaceId,
}

/// Paints a [`Scene3d`] over its whole box, its camera's viewport being that box, and each of its
/// children as the base colour texture of one instance.
///
/// The box takes the largest size the constraints allow (the smallest on an unbounded axis): a
/// scene has no intrinsic size. A position hits the box only where [`Scene3d::raycast`] meets a
/// mesh through it, so a pointer over the scene's empty background reaches what lies behind.
///
/// The child at an index belongs to the [`SurfaceBinding`] at that index. It is laid out tight at
/// the binding's size and painted into a mesh surface (`PaintContext::with_mesh_surface`) that
/// the bound instance's material samples, so it keeps its state, focus and composited layers. The
/// scene's depth decides which surface is seen where two overlap or cross, and a pointer meets the
/// meshes nearest first: it enters the child of a bound instance
/// at `uv * size`, and goes on to the mesh behind where that child is not hit, so what shows through
/// a child is what takes the pointer. The walk pushes the map of the plane the hit is in
/// ([`Scene3d::surface_transform_at`]), so a drag that started on the surface follows the pointer over
/// that face; over a curved mesh it goes on in the plane it started in. A child without a
/// binding is laid out at zero size and neither painted nor hit, and of two bindings that name
/// one instance the later is shown.
#[derive(Debug)]
pub struct RenderScene3dView {
    scene: Scene3d,
    surfaces: Vec<ChildSurface>,
    /// `scene` with the texture of each instance a laid out child is bound to naming that
    /// child's surface: the scene painted and hit.
    shown: Scene3d,
    child_count: usize,
}

impl RenderScene3dView {
    /// Paints `scene`.
    pub fn new(scene: Scene3d) -> Self {
        Self {
            shown: scene.clone(),
            scene,
            surfaces: Vec::new(),
            child_count: 0,
        }
    }

    /// Shows the child at each index of `bindings` on the instance the binding there names.
    #[must_use]
    pub fn surfaces(mut self, bindings: &[SurfaceBinding]) -> Self {
        self.bind(bindings);
        self
    }

    /// The scene painted, as given, without the children's surfaces.
    pub fn scene(&self) -> &Scene3d {
        &self.scene
    }

    /// Paints another scene, and tells semantics where the children are shown now. An equal scene
    /// changes nothing.
    pub fn set_scene(&mut self, scene: Scene3d) -> RenderUpdateImpact {
        if self.scene == scene {
            return RenderUpdateImpact::NONE;
        }
        self.scene = scene;
        self.show();
        if self.surfaces.is_empty() {
            RenderUpdateImpact::PAINT
        } else {
            RenderUpdateImpact::PAINT | RenderUpdateImpact::SEMANTICS
        }
    }

    /// Shows the children on other instances, or at other sizes. A new size lays the children
    /// out again; a new instance repaints and tells semantics where the child is shown.
    pub fn set_surfaces(&mut self, bindings: &[SurfaceBinding]) -> RenderUpdateImpact {
        if self.bindings().eq(bindings.iter().copied()) {
            return RenderUpdateImpact::NONE;
        }
        let resized = !self
            .bindings()
            .map(|binding| binding.size)
            .eq(bindings.iter().map(|binding| binding.size));
        self.bind(bindings);
        if resized {
            RenderUpdateImpact::LAYOUT | RenderUpdateImpact::SEMANTICS
        } else {
            RenderUpdateImpact::PAINT | RenderUpdateImpact::SEMANTICS
        }
    }

    fn bindings(&self) -> impl Iterator<Item = SurfaceBinding> + '_ {
        self.surfaces.iter().map(|surface| surface.binding)
    }

    /// Takes `bindings`, a child that stays at its index keeping its surface.
    fn bind(&mut self, bindings: &[SurfaceBinding]) {
        self.surfaces.truncate(bindings.len());
        for (index, &binding) in bindings.iter().enumerate() {
            match self.surfaces.get_mut(index) {
                Some(surface) => surface.binding = binding,
                None => self.surfaces.push(ChildSurface {
                    binding,
                    id: MeshSurfaceId::mint(),
                }),
            }
        }
        self.show();
    }

    /// The surfaces drawn, with their children's indices: a binding with no child, or whose size
    /// covers no area, leaves its instance's own texture.
    fn live_surfaces(&self) -> impl Iterator<Item = (usize, &ChildSurface)> {
        self.surfaces
            .iter()
            .take(self.child_count)
            .enumerate()
            .filter(|(_, surface)| surface.binding.covers_area())
    }

    /// The binding of the child at `child` where its instance shows it, and not that of another
    /// child bound to it later.
    fn shown_binding(&self, child: usize) -> Option<SurfaceBinding> {
        let (_, surface) = self.live_surfaces().find(|(index, _)| *index == child)?;
        let binding = surface.binding;
        let later = (self.live_surfaces())
            .any(|(index, other)| index > child && other.binding.instance == binding.instance);
        (!later).then_some(binding)
    }

    /// Restates the scene shown from the scene given and the live surfaces.
    fn show(&mut self) {
        self.shown = self
            .live_surfaces()
            .fold(self.scene.clone(), |scene, (_, surface)| {
                surface.binding.onto(scene, surface.id)
            });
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

    /// The nearest mesh of `scene` under `position` (the box's local logical pixels) in a box of
    /// `size`, or `None` over the empty background. On an instance of `bindings` the hit's
    /// `surface_2d_point` is in the logical pixels of the child bound there.
    pub fn pick(
        scene: &Scene3d,
        bindings: &[SurfaceBinding],
        position: Point,
        size: Size,
    ) -> Option<SceneHit> {
        let mut hit = scene.raycast(position, Rect::from_origin_size(Point::ZERO, size))?;
        let binding = bindings
            .iter()
            .rfind(|binding| binding.instance == hit.instance_index && binding.covers_area());
        if let Some(binding) = binding {
            let material = &scene.instances()[hit.instance_index].material;
            let [along_u, along_v] = material.wrap.unwrap_or([TextureWrap::Clamp; 2]);
            hit.surface_2d_point = Some(Point::new(
                along_u.part_at(f64::from(hit.uv[0])) * binding.size.width,
                along_v.part_at(f64::from(hit.uv[1])) * binding.size.height,
            ));
        }
        Some(hit)
    }
}

impl Inspect for RenderScene3dView {
    fn kind(&self) -> &'static str {
        "RenderScene3dView"
    }

    fn inspect(&self, out: &mut Fields<'_>) {
        out.field("instances", &self.scene.instances().len());
        if !self.surfaces.is_empty() {
            let (instances, sizes): (Vec<_>, Vec<_>) = self
                .bindings()
                .map(|binding| (binding.instance, binding.size))
                .unzip();
            out.field("surface_instances", &instances);
            out.field("surface_sizes", &sizes)
                .unit(flui_foundation::inspect::Unit::LogicalPx);
        }
    }
}

impl RenderBox for RenderScene3dView {
    type Arity = Variable;
    type ParentData = BoxParentData;

    /// `hit_test` misses outside the size before anything else, and the type
    /// has no hit-test transform or expanded hit area (ADR-0440).
    const HIT_TEST_STAYS_IN_SIZE: bool = true;

    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Variable, BoxParentData>,
    ) -> flui_rendering::RenderResult<Size> {
        let size = Self::size_for(ctx.constraints());
        if self.child_count != ctx.child_count() {
            self.child_count = ctx.child_count();
            self.show();
        }
        for index in 0..self.child_count {
            let surface = self
                .surfaces
                .get(index)
                .filter(|surface| surface.binding.covers_area())
                .map_or(Size::ZERO, |surface| surface.binding.size);
            ctx.layout_child(index, BoxConstraints::tight(surface))?;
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

    fn paint(&self, ctx: &mut PaintContext<'_, Variable>) {
        let size = ctx.size();
        // The surfaces are recorded before the scene that samples them, in paint order.
        for (index, surface) in self.live_surfaces() {
            let SurfaceBinding {
                instance,
                size: own,
            } = surface.binding;
            let zoom = self.shown.surface_zoom(instance, own, size);
            ctx.with_mesh_surface(surface.id, own, zoom, |ctx| {
                ctx.paint_child(index);
            });
        }
        ctx.canvas().draw_scene3d(
            Rect::from_origin_size(Point::ZERO, size),
            self.shown.clone(),
        );
    }

    /// Where the child is drawn: on the plane of its mesh, or in the box around a mesh that no plane
    /// holds. A child no mesh shows stays at its flat layout.
    fn apply_paint_transform(
        &self,
        child: usize,
        child_offset: Offset,
        size: Size,
        transform: &mut Matrix4,
    ) {
        let placed = self.shown_binding(child).and_then(|binding| {
            let viewport = Rect::from_origin_size(Point::ZERO, size);
            (self.shown).surface_transform(binding.instance, binding.size, viewport)
        });
        if let Some(placed) = placed {
            *transform *= placed;
        }
        *transform *= Matrix4::translation(child_offset.dx, child_offset.dy, 0.0);
    }

    /// A child on a mesh turned away from the camera, or beside the view, is not there for
    /// assistive technology, as it is not there to be seen; one behind another mesh is.
    fn visits_child_for_semantics(&self, child: usize, size: Size) -> bool {
        !size.is_empty()
            && self.shown_binding(child).is_some_and(|binding| {
                self.shown
                    .may_show(binding.instance, size.width / size.height)
            })
    }

    /// The view's box, which the scene is drawn in: a mesh may reach past it.
    fn describe_approximate_paint_clip(&self, _child: usize, size: Size) -> Option<Rect> {
        Some(Rect::from_origin_size(Point::ZERO, size))
    }

    fn hit_test(&self, ctx: &mut BoxHitTestContext<'_, Variable, BoxParentData>) -> bool {
        if !ctx.is_within_own_size() {
            return false;
        }
        let position = ctx.offset();
        let viewport = Rect::from_origin_size(Point::ZERO, ctx.own_size());
        let hits = (self.shown).raycast_all(Point::new(position.dx, position.dy), viewport);
        for hit in &hits {
            let child = self
                .live_surfaces()
                .filter(|(_, surface)| surface.binding.instance == hit.instance_index)
                .last();
            // A mesh without a child covers what is behind it.
            let (Some((child, surface)), Some(at)) = (child, hit.surface_2d_point) else {
                break;
            };
            // The child is entered where the hit lands on its surface, through the plane of the
            // triangle hit, so a drag goes on over the surface as the finger does over the mesh. An
            // offset takes the point hit alone where that plane does not: a triangle has none that
            // its texture coordinates do not span, and past the edge of the surface the mesh shows
            // the edge. One that is not hit there lets the pointer through to the mesh behind, as a
            // child of a stack does.
            let transform = (self.shown)
                .surface_transform_at(hit, surface.binding.size, viewport)
                .filter(|transform| {
                    // Read as the entry reads it for each event, so the press is not refused there.
                    let entered = (transform.try_inverse())
                        .and_then(|inverse| inverse.unproject_to_plane(position.dx, position.dy));
                    entered.is_some_and(|(x, y)| {
                        (x - at.x).abs() < HALF_A_PIXEL && (y - at.y).abs() < HALF_A_PIXEL
                    })
                })
                .unwrap_or_else(|| {
                    Matrix4::translation(position.dx - at.x, position.dy - at.y, 0.0)
                });
            if ctx.with_transform(transform, |ctx| {
                ctx.hit_test_child(child, Offset::new(at.x, at.y))
            }) {
                break;
            }
        }
        !hits.is_empty()
    }
}
