//! [`Scene3dView`]: paints a [`Scene3d`], reports which mesh a tap lands on, and shows a live
//! child on a mesh (ADR-0436 §2, §3).

use flui_foundation::CreationSite;
use flui_foundation::geometry::{Point, Size};
use flui_objects::{RenderScene3dView, SurfaceBinding};
use flui_painting::scene3d::{LayerSurface, MeshSurfaceId, Scene3d, SceneHit};
use flui_rendering::protocol::BoxProtocol;
use flui_view::prelude::*;
use flui_view::{BoxedView, RenderView, impl_render_view};

use crate::{GestureDetector, LayoutBuilder};
use flui_view::handler::{ValueCallback, value_callback};

/// Paints a [`Scene3d`] over its box, the camera's viewport being that box, and reports the mesh
/// a tap lands on to [`on_pick`](Self::on_pick).
///
/// The box takes the largest size its constraints allow (the smallest on an unbounded axis). A
/// pointer hits the view only where a mesh is ([`Scene3d::raycast`] through the pointer), so a
/// tap on the scene's empty background reaches what lies behind the view, as a tap beside a
/// shape does. The meshes are not assistive-technology nodes: an application that makes them
/// pickable describes the view with a `Semantics` of its own.
///
/// [`surface`](Self::surface) shows a live child on one instance: a button there presses and a
/// field there edits, and a tap on the instance enters the child where the tap lands on it.
#[derive(Clone, StatelessView)]
pub struct Scene3dView {
    scene: Scene3d,
    on_pick: Option<ValueCallback<SceneHit>>,
    surface: Option<(SurfaceBinding, BoxedView)>,
    #[view(site)]
    site: CreationSite,
}

impl Scene3dView {
    /// Paints `scene`.
    #[track_caller]
    pub fn new(scene: Scene3d) -> Self {
        Self {
            scene,
            on_pick: None,
            surface: None,
            site: CreationSite::here(),
        }
    }

    /// Called when a tap lifts over a mesh, with the nearest mesh under the lift point: its
    /// instance index, the world point and normal, the UV. A tap that lifts over the empty
    /// background, or over a mesh after it pressed elsewhere, reports nothing here, and neither
    /// does one a gesture of the [`surface`](Self::surface) child wins.
    #[must_use]
    #[track_caller]
    pub fn on_pick<F, R>(mut self, callback: F) -> Self
    where
        F: Fn(&mut EventContext<'_>, SceneHit) -> R + 'static,
        R: EventOutcome,
    {
        self.on_pick = Some(value_callback(callback));
        self
    }

    /// Shows `child`, laid out at `size` logical pixels, as the base colour texture of the
    /// scene's instance at `instance`, across that mesh's UVs: the instance's material keeps
    /// its other factors, and its base colour multiplies the child's pixels. The child is a
    /// live subtree, rendered into the material's surface in the frame that draws the scene,
    /// and a tap on the instance at `uv` enters it at `uv * size`. A drag keeps the mapping of
    /// the point it pressed at as it moves across the mesh, and the child's own geometry
    /// (`RenderGeometry::to_window`, semantics bounds) is its flat layout at the view's origin,
    /// not where the mesh shows it (`docs/gaps.md`).
    #[must_use]
    pub fn surface(mut self, instance: usize, size: Size, child: impl IntoView) -> Self {
        self.surface = Some((
            SurfaceBinding::new(instance, size),
            child.into_view().boxed(),
        ));
        self
    }

    fn raw(&self) -> RawScene3dView {
        RawScene3dView {
            scene: self.scene.clone(),
            surface: self.surface.clone(),
        }
    }
}

impl std::fmt::Debug for Scene3dView {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Scene3dView")
            .field("scene", &self.scene)
            .field("on_pick", &self.on_pick.is_some())
            .field(
                "surface",
                &self.surface.as_ref().map(|(binding, _)| binding),
            )
            .finish_non_exhaustive()
    }
}

impl StatelessView for Scene3dView {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        let Some(on_pick) = self.on_pick.clone() else {
            return self.raw().boxed();
        };
        let view = self.clone();
        // The pick raycasts in the viewport the render object paints: both size it from the
        // same constraints by `RenderScene3dView::size_for`.
        LayoutBuilder::new(move |_ctx, constraints| {
            let size = RenderScene3dView::size_for(&constraints);
            let raw = view.raw();
            let scene = view.scene.clone();
            let binding = view.surface.as_ref().map(|(binding, _)| *binding);
            let on_pick = on_pick.clone();
            GestureDetector::new()
                .on_tap_up(move |ctx, details| {
                    let at = Point::new(details.local_position.dx, details.local_position.dy);
                    // The bound instance answers its surface point as the render object's
                    // raycast maps it; the surface's id plays no part in the raycast.
                    let hit = match binding {
                        Some(binding) => RenderScene3dView::pick(
                            &scene.clone().with_layer_surface(
                                binding.instance,
                                LayerSurface::new(MeshSurfaceId::mint(), binding.size),
                            ),
                            at,
                            size,
                        ),
                        None => RenderScene3dView::pick(&scene, at, size),
                    };
                    if let Some(hit) = hit {
                        on_pick(ctx, hit);
                    }
                })
                .child(raw)
                .boxed()
        })
        .boxed()
    }
}

/// The render view a [`Scene3dView`] builds.
#[derive(Clone, Debug)]
struct RawScene3dView {
    scene: Scene3d,
    surface: Option<(SurfaceBinding, BoxedView)>,
}

impl RenderView for RawScene3dView {
    type Protocol = BoxProtocol;
    type RenderObject = RenderScene3dView;

    fn create_render_object(&self, _ctx: &flui_view::RenderObjectContext<'_>) -> RenderScene3dView {
        let render = RenderScene3dView::new(self.scene.clone());
        match &self.surface {
            Some((binding, _)) => render.binding(*binding),
            None => render,
        }
    }

    fn update_render_object(
        &self,
        _ctx: &flui_view::RenderObjectContext<'_>,
        render: &mut RenderScene3dView,
    ) -> flui_rendering::RenderUpdateImpact {
        render.set_scene(self.scene.clone())
            | render.set_surface_binding(self.surface.as_ref().map(|(binding, _)| *binding))
    }

    fn has_children(&self) -> bool {
        self.surface.is_some()
    }

    fn visit_child_views(&self, visitor: &mut dyn FnMut(&BoxedView)) {
        if let Some((_, child)) = &self.surface {
            visitor(child);
        }
    }
}

impl_render_view!(RawScene3dView);
