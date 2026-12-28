//! The stops of a gradient in a segment's table: how many it holds, and how a mesh, a glyph or a
//! path names them. What a gradient's numbers must meet is in [`geometry`], and the draw of a
//! shape or a path in [`dispatch`].

use flui_foundation::geometry::Rect;
use flui_painting::paint::Shader;

use super::{
    super::{
        command_ir::{DrawSegment, MeshGradient, RecordError},
        effects::{
            gradient::pack_gradient_flags,
            gradient_header::{GRADIENT_KIND_SHIFT, GradientHeader},
        },
        ramps::{PackedRamp, StopEncoding},
    },
    RecordTarget,
};

mod dispatch;
mod geometry;
pub(super) use geometry::{PackedGeometry, packed_geometry};
pub(crate) use geometry::{gradient_rule, validate_gradient_payload};

// The fragment shaders binary-search stops in O(log N). Allow rich multi-stop
// LUT/Oklab ramps (up to 8 stop-texture rows per draw) while bounding abuse.
pub(crate) const MAX_GRADIENT_STOPS: usize = 4096;

/// The rows of the gradient stop texture every device can create: the
/// `max_texture_dimension_2d` floor of WebGL2 and GLES 3.0, below which wgpu
/// reports no device.
pub(crate) const GRADIENT_STOP_TABLE_ROWS: u32 = 2048;

/// The stops a segment's table holds in [`GRADIENT_STOP_TABLE_ROWS`] rows,
/// so its upload at replay fits every device (`gradient_stop_rows`).
pub(crate) const GRADIENT_STOPS_PER_SEGMENT: usize = GRADIENT_STOP_TABLE_ROWS as usize
    * crate::shaders::keys::GRADIENT_STOP_ROW_BYTES
    / std::mem::size_of::<crate::record::effects::GradientStop>();

/// Where the stops of a gradient stand among a segment's, and how its shaders read them.
#[derive(Clone, Copy)]
pub(super) struct PlacedRamp {
    first_stop: usize,
    count: u32,
    encoding: StopEncoding,
}

/// Where the header of a gradient and its stops stand among a segment's stops.
#[derive(Clone, Copy)]
pub(super) struct PlacedHeader {
    pub(super) ramp: PlacedRamp,
    pub(super) header: u32,
}

/// The stops a header names.
pub(super) enum HeaderRamp<'a> {
    /// They go before it.
    New(&'a PackedRamp),
    /// They stand in the table already.
    Placed(PlacedRamp),
}

/// Adds the header of the gradient of `ramp`, whose geometry in a box of `box_size` is
/// `packed`, to the segment's stops, for vertices placed in a space of which a unit goes
/// `scale` in that box. `None` where they do not fit, which they do in a segment just begun.
pub(super) fn place_header(
    segment: &mut DrawSegment,
    ramp: &HeaderRamp<'_>,
    packed: &PackedGeometry,
    box_size: [f32; 2],
    scale: f32,
) -> Option<PlacedHeader> {
    let table = &mut segment.current_gradient_stops;
    let added = match ramp {
        HeaderRamp::New(ramp) => ramp.len(),
        HeaderRamp::Placed(_) => 0,
    };
    if table.len() + added + GradientHeader::STOPS > GRADIENT_STOPS_PER_SEGMENT {
        return None;
    }
    let ramp = match *ramp {
        HeaderRamp::New(ramp) => {
            let first_stop = table.len();
            ramp.append_to(table, &mut segment.budget);
            PlacedRamp {
                first_stop,
                count: ramp.count(),
                encoding: ramp.encoding(),
            }
        }
        HeaderRamp::Placed(placed) => placed,
    };
    let header = table.len();
    let entry = GradientHeader {
        scale,
        box_size,
        flags: (pack_gradient_flags(packed.tile_mode, ramp.encoding)
            | ((packed.kind as u32) << GRADIENT_KIND_SHIFT)) as f32,
        stop_count: ramp.count as f32,
        stops_back: (header - ramp.first_stop) as f32,
        padding: [0.0; 2],
        geometry: packed.geometry,
        focal: packed.focal,
    };
    table.extend_from_slice(&mut segment.budget, &entry.into_stops());
    Some(PlacedHeader {
        ramp,
        header: header as u32,
    })
}

/// Whether `shader` has no more stops than a draw may and meets [`gradient_rule`]; the error is
/// `segment`'s where it does not.
fn admits_gradient(segment: &mut DrawSegment, shader: &Shader) -> bool {
    let stops = shader.ramp().map_or(0, |ramp| ramp.stops().len());
    if stops > MAX_GRADIENT_STOPS {
        segment.record_limit("gradient stops per draw", stops, MAX_GRADIENT_STOPS);
        return false;
    }
    if let Err(error) = gradient_rule(shader) {
        segment.budget.record_error(RecordError::Geometry(error));
        return false;
    }
    true
}

/// Adds the stops of `shader`, a gradient or a colour, to the open segment for a mesh of about
/// `pixels` pixels that reads it at points of `bounds`, or to the next segment where they do not
/// fit in this. `None`, and nothing is recorded, for a gradient that cannot be drawn, which the
/// segment is told.
pub(super) fn place_mesh_gradient(
    target: &mut RecordTarget<'_>,
    shader: &Shader,
    bounds: Rect<f64>,
    pixels: f64,
) -> Option<MeshGradient> {
    if !admits_gradient(target.segment, shader) {
        return None;
    }
    let packed = match packed_geometry(shader, bounds) {
        Ok(packed) => packed.unwrap_or(PackedGeometry::ONE_COLOR),
        Err(error) => {
            (target.segment.budget).record_error(RecordError::Geometry(error));
            return None;
        }
    };
    // The alpha of the paint scales the mesh as its colours leave it (`ShaderFill::opacity`).
    let ramp = (target.ramps).pack(shader, 1.0, pixels, &target.segment.budget)?;
    let held = target.segment.current_gradient_stops.len();
    if held + ramp.len() > GRADIENT_STOPS_PER_SEGMENT {
        target.seal();
    }
    let segment = &mut *target.segment;
    let first_stop = segment.current_gradient_stops.len() as u32;
    ramp.append_to(&mut segment.current_gradient_stops, &mut segment.budget);
    Some(MeshGradient {
        first_stop,
        stop_count: ramp.count(),
        flags: pack_gradient_flags(packed.tile_mode, ramp.encoding())
            | ((packed.kind as u32) << GRADIENT_KIND_SHIFT),
        box_size: [bounds.width() as f32, bounds.height() as f32],
        geometry: packed.geometry,
        focal: packed.focal,
    })
}

/// What a shader-painted primitive covers.
#[derive(Debug, Clone, Copy)]
pub(crate) enum ShaderGeometry<'a> {
    /// The instance's own rounded box over its bounds, with per-corner
    /// horizontal and vertical semi-axes `[tl, tr, br, bl]` (0.0 = sharp).
    /// Its SDF supplies the edge coverage.
    RoundedBox {
        radii_x: [f32; 4],
        radii_y: [f32; 4],
    },
    /// Triangles in the local space of the draw, inside its bounds, except
    /// a fragment program's fill past its box
    /// ([`DrawBatcher::fill_past_box`](super::DrawBatcher::fill_past_box)).
    /// The triangles are the coverage; the gradient is evaluated where they
    /// land.
    Mesh {
        positions: &'a [[f32; 2]],
        indices: &'a [u32],
    },
}

impl ShaderGeometry<'_> {
    /// A rounded box whose corners are circular with these per-corner radii.
    #[must_use]
    pub(crate) const fn circular(radii: [f32; 4]) -> Self {
        Self::RoundedBox {
            radii_x: radii,
            radii_y: radii,
        }
    }
}

#[cfg(test)]
mod tests;
