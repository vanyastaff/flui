//! The live 2D surfaces of a scene's materials, each recorded once however many instances show it.

use std::sync::Arc;

use flui_foundation::geometry::{Matrix4, Rect};
use flui_painting::{
    DisplayList,
    scene3d::{MeshSurfaceId, Scene3d, SurfaceContent, SurfacePicture},
    styling::Color,
};
use rustc_hash::FxHashMap;
use smallvec::SmallVec;

use super::{SurfaceMap, max_surface_side};
use crate::{
    painter::FramePainter,
    record::spatial::{IsolatedSurface, SharedSurfaceKey, SpatialPayload},
};

/// The surfaces recorded so far for one scene.
#[derive(Default)]
struct LiveSurfaces {
    recorded: SmallVec<[IsolatedSurface; 2]>,
    /// The places in `recorded` of the pictures of one list, size and background.
    pictures: FxHashMap<SharedSurfaceKey, u16>,
    /// The places of the layer subtrees.
    layers: SmallVec<[(MeshSurfaceId, u16); 2]>,
    /// How many were recorded smaller than they ask, past the size limit.
    clamped: u32,
}

/// The payload of `scene`, its live surfaces recorded, and how many of them are smaller than they
/// ask.
pub(super) fn record_scene(
    painter: &mut FramePainter,
    scene: &Arc<Scene3d>,
    mut record_list: impl FnMut(&mut FramePainter, &DisplayList),
) -> (SpatialPayload, u32) {
    let mut surfaces = LiveSurfaces {
        pictures: std::mem::take(&mut painter.batcher.spatial_dedup),
        ..LiveSurfaces::default()
    };
    surfaces.pictures.clear();
    let instance_surfaces = (scene.instances().iter())
        .map(|instance| {
            let size = instance.material.surface_size;
            match instance.material.base_color_texture.as_ref()? {
                SurfaceContent::Picture { list, background } => {
                    surfaces.picture(painter, list, size, *background, &mut record_list)
                }
                SurfaceContent::Layer(surface) => surfaces.layer(painter, surface.id),
                _ => None,
            }
        })
        .collect::<SmallVec<_>>();
    surfaces.pictures.clear();
    painter.batcher.spatial_dedup = surfaces.pictures;
    let payload = SpatialPayload::Scene3d {
        scene: Arc::clone(scene),
        live_surfaces: surfaces.recorded,
        instance_surfaces,
    };
    (payload, surfaces.clamped)
}

impl LiveSurfaces {
    /// Where the next surface goes, `None` past the most an instance can name.
    fn next(&self) -> Option<u16> {
        u16::try_from(self.recorded.len()).ok()
    }

    /// The place of the picture of `list` at `size`.
    fn picture(
        &mut self,
        painter: &mut FramePainter,
        list: &SurfacePicture,
        size: (u32, u32),
        background: Color,
        record_list: &mut impl FnMut(&mut FramePainter, &DisplayList),
    ) -> Option<u16> {
        let (width, height) = (f64::from(size.0), f64::from(size.1));
        let key = SharedSurfaceKey {
            list: Arc::as_ptr(list.as_arc()) as usize,
            size: [width.to_bits(), height.to_bits()],
            background,
        };
        if let Some(&place) = self.pictures.get(&key) {
            return Some(place);
        }
        let place = self.next()?;
        // Past the size limit it is recorded smaller and magnified onto its mesh.
        let max_side = max_surface_side(painter);
        if size.0 > max_side || size.1 > max_side {
            self.clamped = self.clamped.saturating_add(1);
        }
        let texels = (size.0.clamp(1, max_side), size.1.clamp(1, max_side));
        let map = SurfaceMap {
            texels,
            content: Rect::from_xywh(0.0, 0.0, width, height),
            to_texels: Matrix4::scaling(
                f64::from(texels.0) / width,
                f64::from(texels.1) / height,
                1.0,
            ),
            is_resampled: false,
        };
        let recorded = painter.record_isolated_2d_surface(&map, background, None, |painter| {
            record_list(painter, list);
        });
        self.recorded.push(recorded);
        self.pictures.insert(key, place);
        Some(place)
    }

    /// The place of the layer subtree the walk recorded earlier in this frame (ADR-0438).
    fn layer(&mut self, painter: &mut FramePainter, id: MeshSurfaceId) -> Option<u16> {
        if let Some(&(_, place)) = self.layers.iter().find(|(other, _)| *other == id) {
            return Some(place);
        }
        let place = self.next();
        let recorded = painter.take_mesh_surface(id)?;
        let place = place?;
        self.recorded.push(recorded);
        self.layers.push((id, place));
        Some(place)
    }
}
