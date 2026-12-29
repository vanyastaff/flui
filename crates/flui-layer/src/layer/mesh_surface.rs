//! `MeshSurfaceLayer`: its subtree is a mesh material's surface, not part of its parent's
//! picture (ADR-0438).

use flui_foundation::geometry::Rect;
use flui_painting::scene3d::MeshSurfaceId;

/// Diverts its subtree into the offscreen a scene's mesh material samples.
///
/// The subtree draws nowhere in its parent's space: the engine records it into an offscreen
/// sized to [`bounds`](Self::bounds) at the device scale the layer stands under times its
/// [`zoom`](Self::zoom), and a
/// `Scene3d` drawn later in the same frame, whose material names [`id`](Self::id) through
/// `SurfaceContent::Layer`, samples that offscreen. A change anywhere inside can show
/// anywhere on the mesh, so what the subtree draws reaches the whole of
/// [`viewport`](Self::viewport), the box the scene is drawn over, and nothing outside it.
///
/// ```rust
/// use flui_foundation::geometry::Rect;
/// use flui_layer::{Layer, MeshSurfaceLayer};
/// use flui_painting::scene3d::MeshSurfaceId;
///
/// let id = MeshSurfaceId::mint();
/// let layer = MeshSurfaceLayer::new(
///     id,
///     Rect::from_xywh(0.0, 0.0, 200.0, 120.0),
///     Rect::from_xywh(0.0, 0.0, 400.0, 400.0),
/// );
/// assert_eq!(layer.id(), id);
/// assert_eq!(Layer::from(layer).kind_name(), "MeshSurface");
/// ```
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MeshSurfaceLayer {
    id: MeshSurfaceId,
    bounds: Rect<f64>,
    viewport: Rect<f64>,
    zoom: [f64; 2],
}

impl MeshSurfaceLayer {
    /// The subtree named `id`, laid out over `bounds` of the layer's space, shown on a mesh of
    /// a scene drawn over `viewport` of the same space.
    #[must_use]
    pub fn new(id: MeshSurfaceId, bounds: Rect<f64>, viewport: Rect<f64>) -> Self {
        Self {
            id,
            bounds,
            viewport,
            zoom: [1.0; 2],
        }
    }

    /// The same surface, its offscreen `zoom` times as large on each axis: what a mesh that shows it
    /// larger than it is laid out needs (`Scene3d::surface_zoom`, ADR-0568). One for a number that is
    /// not finite or not positive.
    #[must_use]
    pub fn with_zoom(mut self, zoom: [f64; 2]) -> Self {
        self.zoom = zoom.map(|zoom| {
            if zoom.is_finite() && zoom > 0.0 {
                zoom
            } else {
                1.0
            }
        });
        self
    }

    /// How many times the size of [`bounds`](Self::bounds) the offscreen is, on each axis.
    #[must_use]
    pub fn zoom(&self) -> [f64; 2] {
        self.zoom
    }

    /// The surface the subtree is recorded as, which a material names.
    #[must_use]
    pub fn id(&self) -> MeshSurfaceId {
        self.id
    }

    /// Where the subtree is laid out in the layer's space: the offscreen's extent, in logical
    /// pixels.
    #[must_use]
    pub fn bounds(&self) -> Rect<f64> {
        self.bounds
    }

    /// The box the scene showing the surface is drawn over, in the layer's space: every pixel
    /// a change of the subtree can reach.
    #[must_use]
    pub fn viewport(&self) -> Rect<f64> {
        self.viewport
    }
}
