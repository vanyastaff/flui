//! What the glyphs of a run are drawn in: a colour, or a gradient over the box of the text it
//! was set for (ADR-0509).

use std::sync::Arc;

use flui_painting::styling::Color;
use flui_painting::{GlyphFill, PlacedGradient};
use smallvec::SmallVec;

use super::route::{DeviceGrid, GlyphRoute};
use crate::record::batches::DrawBatcher;
use crate::record::batches::gradients::{
    GRADIENT_STOPS_PER_SEGMENT, PackedGeometry, packed_geometry,
};
use crate::record::command_ir::DrawSegment;
use crate::record::effects::glyph_gradient::{GLYPH_GRADIENT_KIND_SHIFT, GlyphGradient};
use crate::record::instancing::GlyphInstance;

/// What the glyphs of one run are drawn in.
#[derive(Clone, Copy)]
pub(super) struct RunFill {
    /// The colour a colour glyph that reads the text's foreground is kept with.
    pub(super) foreground: Color,
    /// The colour of its quads. Under a gradient it is what a colour glyph takes, its own
    /// colours and opacity as they are.
    pub(super) rgba: [f32; 4],
    gradient: Option<QuadGradient>,
}

/// A gradient under the quads of one run.
#[derive(Clone, Copy)]
struct QuadGradient {
    header: u32,
    space: QuadSpace,
}

/// Where the space the quads of a run are placed in lies in the box of its gradient: a place
/// of the box is `origin + scale × place`.
#[derive(Clone, Copy)]
struct QuadSpace {
    origin: [f64; 2],
    scale: f64,
}

impl RunFill {
    pub(super) fn color(color: Color) -> Self {
        Self {
            foreground: color,
            rgba: color.to_rgba_f32_array(),
            gradient: None,
        }
    }

    /// Whether its quads are drawn in a gradient.
    pub(super) fn is_gradient(&self) -> bool {
        self.gradient.is_some()
    }

    /// `quad`, not mapped by an affine yet, in the run's fill: it has the run's colour already.
    pub(super) fn fill(&self, quad: GlyphInstance) -> GlyphInstance {
        let Some(QuadGradient { header, space }) = self.gradient else {
            return quad;
        };
        let [x, y, ..] = quad.dst_rect;
        let place =
            |axis: usize, at: f32| f64::from(at).mul_add(space.scale, space.origin[axis]) as f32;
        quad.in_gradient(header, [place(0, x), place(1, y)])
    }
}

impl QuadSpace {
    /// The space of the quads a run of `font_size` has on `route`, in `gradient`'s box.
    fn of(route: &GlyphRoute, font_size: f32, gradient: &PlacedGradient) -> Self {
        let (scale, [x, y]) = match *route {
            // Device pixels.
            GlyphRoute::Grid(DeviceGrid {
                scale,
                whole,
                offset,
            }) => {
                let scale = f64::from(scale).recip();
                let from = |whole: f64, offset: f64| -(whole + offset) * scale;
                (scale, [from(whole.0, offset.0), from(whole.1, offset.1)])
            }
            // Texels of a canonical field.
            GlyphRoute::Field { .. } => (super::field_ratio(font_size).into(), [0.0; 2]),
        };
        let bounds = gradient.bounds();
        Self {
            origin: [x - bounds.left(), y - bounds.top()],
            scale,
        }
    }
}

/// The gradients one paragraph has among the stops of the segment it is recorded in.
#[derive(Default)]
pub(super) struct ParagraphGradients<'a> {
    held: SmallVec<[HeldGradient<'a>; 2]>,
}

struct HeldGradient<'a> {
    gradient: &'a Arc<PlacedGradient>,
    first_stop: usize,
    /// The bits of the scale its header has.
    scale: u32,
    header: u32,
}

/// How far back the gradients of a paragraph are looked through for the one a run is drawn in:
/// the runs of one lie together, and one that is not found is held again.
const LOOKED_THROUGH: usize = 8;

impl<'a> ParagraphGradients<'a> {
    /// What a run of `font_size` on `route` is drawn in, its fill `fill`; `None` where the
    /// segment has no room for its gradient's stops, which one just begun has for any.
    pub(super) fn run_fill(
        &mut self,
        segment: &mut DrawSegment,
        fill: &'a GlyphFill,
        route: &GlyphRoute,
        font_size: f32,
    ) -> Option<RunFill> {
        let gradient = match fill {
            GlyphFill::Color(color) => return Some(RunFill::color(*color)),
            GlyphFill::Gradient(gradient) => gradient,
        };
        let space = QuadSpace::of(route, font_size, gradient);
        let scale = space.scale as f32;
        let of_gradient = || {
            let looked_through = self.held.iter().rev().take(LOOKED_THROUGH);
            looked_through.filter(|held| Arc::ptr_eq(held.gradient, gradient))
        };
        let of_scale = of_gradient().find(|held| held.scale == scale.to_bits());
        let header = if let Some(held) = of_scale {
            held.header
        } else {
            let Ok(Some(packed)) = packed_geometry(gradient.shader(), gradient.bounds()) else {
                // The painting crate refuses a gradient this one cannot pack where it is placed.
                return Some(RunFill::color(gradient.flat()));
            };
            let first_stop = of_gradient().next().map(|held| held.first_stop);
            let held = hold(segment, gradient, &packed, first_stop, scale)?;
            let header = held.header;
            self.held.push(held);
            header
        };
        Some(RunFill {
            foreground: gradient.flat(),
            rgba: [0.0, 0.0, 0.0, 1.0],
            gradient: Some(QuadGradient { header, space }),
        })
    }
}

/// Adds the header of `gradient`, whose geometry is `packed`, for quads of `scale` to the
/// segment's stops, after its stops where `first_stop` does not say that they stand there.
/// `None` where they do not fit.
fn hold<'a>(
    segment: &mut DrawSegment,
    gradient: &'a Arc<PlacedGradient>,
    packed: &PackedGeometry,
    first_stop: Option<usize>,
    scale: f32,
) -> Option<HeldGradient<'a>> {
    let bounds = gradient.bounds();
    let stops = DrawBatcher::shader_to_gradient_stops(gradient.shader(), 1.0);
    let table = &mut segment.current_gradient_stops;
    let added = first_stop.map_or(stops.len(), |_| 0) + GlyphGradient::STOPS;
    if table.len() + added > GRADIENT_STOPS_PER_SEGMENT {
        return None;
    }
    let first_stop = first_stop.unwrap_or_else(|| {
        let first = table.len();
        table.extend_from_slice(&mut segment.budget, &stops);
        first
    });
    let header = table.len();
    let entry = GlyphGradient {
        scale,
        box_size: [bounds.width() as f32, bounds.height() as f32],
        flags: (packed.flags | (packed.kind << GLYPH_GRADIENT_KIND_SHIFT)) as f32,
        stop_count: stops.len() as f32,
        stops_back: (header - first_stop) as f32,
        padding: [0.0; 2],
        geometry: packed.geometry,
        focal: packed.focal,
    };
    table.extend_from_slice(&mut segment.budget, &entry.into_stops());
    Some(HeldGradient {
        gradient,
        first_stop,
        scale: scale.to_bits(),
        header: header as u32,
    })
}
