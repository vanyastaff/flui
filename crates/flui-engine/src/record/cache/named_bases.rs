//! The numbers a chunk's instances name, counted from where the chunk begins.
//!
//! An instance holds the place of its first gradient stop, and an index the vertex it stands for,
//! as positions in the segment's arenas. A recording keeps them counted from its own first stop
//! and its own first vertex, so a splice adds where it lands.

use super::capture::SegmentMark;
use crate::record::command_ir::{ResidentMeshDraw, ShaderFill};
use crate::record::instancing::{
    LinearGradientInstance, PlacedGlyphInstance, RadialGradientInstance, SweepGradientInstance,
};

/// Where a chunk's stops, vertices and mesh indices begin in the segment, as the `u32` that
/// instances and indices carry.
#[derive(Clone, Copy)]
pub(super) struct NamedBases {
    stops: u32,
    pub(super) vertices: u32,
    pub(super) mesh_vertices: u32,
    mesh_indices: u32,
    pub(super) textured_vertices: u32,
    textured_indices: u32,
}

impl NamedBases {
    /// The bases at `mark`; `None` where one is past what an index holds.
    pub(super) fn of(mark: &SegmentMark) -> Option<Self> {
        let named = |place: usize| u32::try_from(place).ok();
        Some(Self {
            stops: named(mark.stops)?,
            vertices: named(mark.vertices)?,
            mesh_vertices: named(mark.mesh_vertices)?,
            mesh_indices: named(mark.mesh_indices)?,
            textured_vertices: named(mark.textured_mesh_vertices)?,
            textured_indices: named(mark.textured_mesh_indices)?,
        })
    }

    /// `instances` with their stops counted from the chunk's first; `None` where one names a stop
    /// before it.
    pub(super) fn stop_readers<T: ReadsStops>(&self, instances: &[T]) -> Option<Vec<T>> {
        rebased(instances, |instance| instance.with_stops_from(self.stops))
    }

    /// `fills` with their stops and their meshes counted from the chunk's first; `None` where one
    /// names a stop or an index before it.
    pub(super) fn shader_fills(&self, fills: &[ShaderFill]) -> Option<Vec<ShaderFill>> {
        rebased(fills, |fill| {
            Some(ShaderFill {
                paint: (fill.paint).with_first_stop(|first| first.checked_sub(self.stops))?,
                geometry: (fill.geometry)
                    .rebased([self.mesh_indices, self.textured_indices], u32::checked_sub)?,
                ..fill.clone()
            })
        })
    }
}

/// `indices` counted from the vertex at `base`; `None` where one names a vertex before it.
pub(super) fn indices_from(indices: &[u32], base: u32) -> Option<Vec<u32>> {
    rebased(indices, |index| index.checked_sub(base))
}

/// An instance that names stops of its segment's table.
pub(super) trait ReadsStops: Copy {
    /// The instance with its stops counted from the one at `base`; `None` for stops before it.
    fn with_stops_from(self, base: u32) -> Option<Self>;
}

impl ReadsStops for LinearGradientInstance {
    fn with_stops_from(self, base: u32) -> Option<Self> {
        Some(self.with_stop_offset(self.stop_offset.checked_sub(base)?))
    }
}

impl ReadsStops for RadialGradientInstance {
    fn with_stops_from(self, base: u32) -> Option<Self> {
        Some(self.with_stop_offset(self.stop_offset.checked_sub(base)?))
    }
}

impl ReadsStops for SweepGradientInstance {
    fn with_stops_from(self, base: u32) -> Option<Self> {
        Some(self.with_stop_offset(self.stop_offset.checked_sub(base)?))
    }
}

impl ReadsStops for PlacedGlyphInstance {
    fn with_stops_from(self, base: u32) -> Option<Self> {
        Self::with_stops_from(self, base)
    }
}

impl ReadsStops for ResidentMeshDraw {
    fn with_stops_from(self, base: u32) -> Option<Self> {
        Self::with_stops_from(self, base)
    }
}

/// Each of `items` through `rebase`, in a vector of exactly their number, as `AddedElements::capture`
/// makes one. `None` when one does not rebase.
fn rebased<T, U>(items: &[T], rebase: impl Fn(&T) -> Option<U>) -> Option<Vec<U>> {
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        out.push(rebase(item)?);
    }
    Some(out)
}
