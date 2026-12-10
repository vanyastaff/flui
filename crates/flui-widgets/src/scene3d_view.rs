//! [`Scene3dView`]: paints a [`Scene3d`] and reports which mesh a tap lands on (ADR-0436 §2).

use flui_foundation::CreationSite;
use flui_foundation::geometry::Point;
use flui_objects::RenderScene3dView;
use flui_painting::scene3d::{Scene3d, SceneHit};
use flui_rendering::protocol::BoxProtocol;
use flui_view::prelude::*;
use flui_view::{RenderView, impl_render_view};

use crate::support::{ValueCallback, value_callback};
use crate::{GestureDetector, LayoutBuilder};

/// Paints a [`Scene3d`] over its box, the camera's viewport being that box, and reports the mesh
/// a tap lands on to [`on_pick`](Self::on_pick).
///
/// The box takes the largest size its constraints allow (the smallest on an unbounded axis). A
/// pointer hits the view only where a mesh is ([`Scene3d::raycast`] through the pointer), so a
/// tap on the scene's empty background reaches what lies behind the view, as a tap beside a
/// shape does. The meshes are not assistive-technology nodes: an application that makes them
/// pickable describes the view with a `Semantics` of its own.
#[derive(Clone, StatelessView)]
pub struct Scene3dView {
    scene: Scene3d,
    on_pick: Option<ValueCallback<SceneHit>>,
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
            site: CreationSite::here(),
        }
    }

    /// Called when a tap lifts over a mesh, with the nearest mesh under the lift point: its
    /// instance index, the world point and normal, the UV. A tap that lifts over the empty
    /// background, or over a mesh after it pressed elsewhere, reports nothing here.
    #[must_use]
    pub fn on_pick<F, R>(mut self, callback: F) -> Self
    where
        F: Fn(&mut EventContext<'_>, SceneHit) -> R + 'static,
        R: EventOutcome,
    {
        self.on_pick = Some(value_callback(callback));
        self
    }
}

impl std::fmt::Debug for Scene3dView {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Scene3dView")
            .field("scene", &self.scene)
            .field("on_pick", &self.on_pick.is_some())
            .finish_non_exhaustive()
    }
}

impl StatelessView for Scene3dView {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        let raw = RawScene3dView {
            scene: self.scene.clone(),
        };
        let Some(on_pick) = self.on_pick.clone() else {
            return raw.boxed();
        };
        let scene = self.scene.clone();
        // The pick raycasts in the viewport the render object paints: both size it from the
        // same constraints by `RenderScene3dView::size_for`.
        LayoutBuilder::new(move |_ctx, constraints| {
            let size = RenderScene3dView::size_for(&constraints);
            let raw = RawScene3dView {
                scene: scene.clone(),
            };
            let scene = scene.clone();
            let on_pick = on_pick.clone();
            GestureDetector::new()
                .on_tap_up(move |ctx, details| {
                    let at = Point::new(details.local_position.dx, details.local_position.dy);
                    if let Some(hit) = RenderScene3dView::pick(&scene, at, size) {
                        on_pick(ctx, hit);
                    }
                })
                .child(raw)
                .boxed()
        })
        .boxed()
    }
}

/// The leaf a [`Scene3dView`] builds.
#[derive(Clone, Debug)]
struct RawScene3dView {
    scene: Scene3d,
}

impl RenderView for RawScene3dView {
    type Protocol = BoxProtocol;
    type RenderObject = RenderScene3dView;

    fn create_render_object(&self, _ctx: &flui_view::RenderObjectContext<'_>) -> RenderScene3dView {
        RenderScene3dView::new(self.scene.clone())
    }

    fn update_render_object(
        &self,
        _ctx: &flui_view::RenderObjectContext<'_>,
        render: &mut RenderScene3dView,
    ) -> flui_rendering::RenderUpdateImpact {
        render.set_scene(self.scene.clone())
    }

    fn has_children(&self) -> bool {
        false
    }

    fn visit_child_views(&self, _visitor: &mut dyn FnMut(&flui_view::BoxedView)) {}
}

impl_render_view!(RawScene3dView);
