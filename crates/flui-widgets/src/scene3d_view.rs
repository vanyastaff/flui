//! [`Scene3dView`]: paints a [`Scene3d`], reports which mesh a tap lands on, and shows live
//! children on its meshes (ADR-0436 §2, §3; ADR-0438).

use std::rc::Rc;

use flui_foundation::geometry::{Point, Size};
use flui_foundation::{CreationSite, ValueKey};
use flui_objects::{RenderScene3dView, SurfaceBinding};
use flui_painting::scene3d::{Scene3d, SceneHit};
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
/// [`surface`](Self::surface) shows a live child on one instance, and a scene takes one for each of
/// its instances: a button there presses and a field there edits. The children stand in one 3D
/// space, so the faces of a cube or the cards of a carousel cover and cross each other by depth,
/// and a tap enters the child of the nearest one that is hit there.
#[derive(Clone, StatelessView)]
pub struct Scene3dView {
    scene: Scene3d,
    on_pick: Option<ValueCallback<SceneHit>>,
    surfaces: Vec<(SurfaceBinding, BoxedView)>,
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
            surfaces: Vec::new(),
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
    /// and a tap on the instance enters it at the point that shows there. The child stands where the mesh
    /// shows it for a drag, for `RenderGeometry::to_window` and for assistive technology, and
    /// one on a face turned away is not read out. That is exact on a flat mesh: a child of a curved
    /// mesh, or of one of several faces, takes the box around the mesh, and a drag goes on in the
    /// plane it pressed on (`docs/gaps.md`).
    ///
    /// Each call adds a child, and one for an instance that has a child replaces it. The state of
    /// a child without a key belongs to its instance: a rebuild that adds or leaves out other
    /// surfaces keeps it, though not one that gives or takes away [`on_pick`](Self::on_pick). A child
    /// with a key keeps its state as it moves to another instance.
    ///
    /// A tap where `child` is not hit, as an empty part of a `Stack` is not, goes on to the mesh
    /// behind. Under a `size` that is not finite or has no area the instance keeps its own texture.
    #[must_use]
    pub fn surface(mut self, instance: usize, size: Size, child: impl IntoView) -> Self {
        let child = child.into_view().boxed();
        let child = if View::key(&child).is_some() {
            child
        } else {
            InstanceChild {
                instance: ValueKey::new(instance),
                child,
            }
            .boxed()
        };
        let surface = (SurfaceBinding::new(instance, size), child);
        match self
            .surfaces
            .iter_mut()
            .find(|(binding, _)| binding.instance == instance)
        {
            Some(taken) => *taken = surface,
            None => self.surfaces.push(surface),
        }
        self
    }

    fn raw(&self) -> RawScene3dView {
        RawScene3dView {
            scene: self.scene.clone(),
            bindings: self.surfaces.iter().map(|(binding, _)| *binding).collect(),
            children: self
                .surfaces
                .iter()
                .map(|(_, child)| child.clone())
                .collect(),
        }
    }
}

impl std::fmt::Debug for Scene3dView {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let bindings: Vec<_> = self.surfaces.iter().map(|(binding, _)| binding).collect();
        f.debug_struct("Scene3dView")
            .field("scene", &self.scene)
            .field("on_pick", &self.on_pick.is_some())
            .field("surfaces", &bindings)
            .finish_non_exhaustive()
    }
}

impl StatelessView for Scene3dView {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        let Some(on_pick) = self.on_pick.clone() else {
            return self.raw().boxed();
        };
        let raw = self.raw();
        // The pick raycasts in the viewport the render object paints: both size it from the
        // same constraints by `RenderScene3dView::size_for`.
        LayoutBuilder::new(move |_ctx, constraints| {
            let size = RenderScene3dView::size_for(&constraints);
            let (scene, bindings) = (raw.scene.clone(), Rc::clone(&raw.bindings));
            let on_pick = on_pick.clone();
            GestureDetector::new()
                .on_tap_up(move |ctx, details| {
                    let at = Point::new(details.local_position.dx, details.local_position.dy);
                    let hit = RenderScene3dView::pick(&scene, &bindings, at, size);
                    if let Some(hit) = hit {
                        on_pick(ctx, hit);
                    }
                })
                .child(raw.clone())
                .boxed()
        })
        .boxed()
    }
}

/// A child without a key of its own, keyed by the instance that shows it.
#[derive(Clone, StatelessView)]
struct InstanceChild {
    #[view(key)]
    instance: ValueKey<usize>,
    child: BoxedView,
}

impl StatelessView for InstanceChild {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        self.child.clone()
    }
}

/// The render view a [`Scene3dView`] builds: the child at an index is shown as the binding at that
/// index says.
#[derive(Clone, Debug)]
struct RawScene3dView {
    scene: Scene3d,
    bindings: Rc<[SurfaceBinding]>,
    children: Rc<[BoxedView]>,
}

impl RenderView for RawScene3dView {
    type Protocol = BoxProtocol;
    type RenderObject = RenderScene3dView;

    fn create_render_object(&self, _ctx: &flui_view::RenderObjectContext<'_>) -> RenderScene3dView {
        RenderScene3dView::new(self.scene.clone()).surfaces(&self.bindings)
    }

    fn update_render_object(
        &self,
        _ctx: &flui_view::RenderObjectContext<'_>,
        render: &mut RenderScene3dView,
    ) -> flui_rendering::RenderUpdateImpact {
        render.set_scene(self.scene.clone()) | render.set_surfaces(&self.bindings)
    }

    fn has_children(&self) -> bool {
        !self.children.is_empty()
    }

    fn visit_child_views(&self, visitor: &mut dyn FnMut(&BoxedView)) {
        self.children.iter().for_each(visitor);
    }
}

impl_render_view!(RawScene3dView);
