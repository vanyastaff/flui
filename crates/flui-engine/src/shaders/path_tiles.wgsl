// A path's fill drawn as tiles (ADR-0512).
//
// Vertex slot 0 holds the 16-byte `TileVertex` corners of the path's tiles in
// tile space, the path's own space times a power of two. Vertex slot 1 holds
// the 40-byte `ResidentMeshDraw` stepped per instance: the transform from
// tile space to device pixels and a straight colour.
//
// A tile no contour passes has no pieces and is covered whole. Any other adds
// up, for the pixel, the area each of its pieces leaves to its right in the
// pixel's box: the exact share of the box the fill covers, at one sample.
// `record::path_tiles::segment_area` is the same sum on the CPU, and
// `a_tile_adds_up_to_what_every_edge_of_the_path_does` holds it against the
// whole path.

struct Viewport {
    size: vec2<f32>,
    root_origin: vec2<f32>,
}

@group(0) @binding(0)
var<uniform> viewport: Viewport;

@group(1) @binding(0)
var<uniform> clip: ClipShape;

// One texel a piece: `from` in `xy`, `to` in `zw`, in tile units from the top
// left corner of its tile's reach. Piece `i` of a page is the texel
// `(i % SHEET_WIDTH, i / SHEET_WIDTH)` of the page's sheet.
@group(3) @binding(0)
var segment_sheet: texture_2d<f32>;

const SHEET_WIDTH_SHIFT: u32 = 10u;
const SHEET_WIDTH_MASK: u32 = 1023u;

// The side of a tile and how far its reach runs past it, in tile units
// (`TILE`, `REACH`).
const TILE: f32 = 4.0;
const REACH: f32 = 0.515625;

// Half the widest box a pixel is given, in tile units (`MAX_HALF_BOX`): a
// tile's reach holds every piece such a box can meet.
const MAX_HALF_BOX: f32 = 0.5;

// A width below which a piece counts as upright, in pixel boxes (`UPRIGHT`).
const UPRIGHT: f32 = 1e-3;

// The parts of `VertexInput.pieces.x` (`FIRST_BITS`, `RIGHT`, `BOTTOM`,
// `EVEN_ODD`).
const FIRST_BITS: u32 = 0x0fffffffu;
const RIGHT_SHIFT: u32 = 28u;
const BOTTOM_SHIFT: u32 = 29u;
const EVEN_ODD: u32 = 0x40000000u;

struct VertexInput {
    @location(0) position: vec2<f32>,
    // Where the tile's pieces start in the sheet, which corner of the tile
    // this is and the fill rule; the tile's piece count in the low half and
    // the winding of its reach's corner in the high half.
    @location(4) pieces: vec2<u32>,
}

struct InstanceInput {
    @location(1) affine_xy: vec4<f32>,
    @location(2) affine_t: vec2<f32>,
    @location(3) color: vec4<f32>,
}

struct VertexOutput {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) color: vec4<f32>,
    @location(1) world_pos: vec2<f32>,
    @location(2) in_reach: vec2<f32>,
    @location(3) @interpolate(flat) half_box: vec2<f32>,
    // As `VertexInput.pieces`. The corners of a tile differ only in the
    // corner bits, which the fragment stage does not read.
    @location(4) @interpolate(flat) pieces: vec2<u32>,
}

fn vertexStage(input: VertexInput, instance: InstanceInput) -> VertexOutput {
    var output: VertexOutput;

    let a = instance.affine_xy;
    let world = vec2<f32>(
        a.x * input.position.x + a.z * input.position.y + instance.affine_t.x,
        a.y * input.position.x + a.w * input.position.y + instance.affine_t.y,
    );

    let clip_x = ((world.x - viewport.root_origin.x) / viewport.size.x) * 2.0 - 1.0;
    let clip_y = 1.0 - ((world.y - viewport.root_origin.y) / viewport.size.y) * 2.0;

    // How far a device pixel reaches along the tiles' x and y: the rows of
    // the transform's inverse.
    let det = abs(a.x * a.w - a.z * a.y);
    let reach = vec2<f32>(length(a.wz), length(a.yx)) / det;

    let corner = vec2<f32>(
        f32((input.pieces.x >> RIGHT_SHIFT) & 1u),
        f32((input.pieces.x >> BOTTOM_SHIFT) & 1u),
    );

    output.clip_position = vec4<f32>(clip_x, clip_y, 0.0, 1.0);
    output.color = instance.color;
    output.world_pos = world;
    output.in_reach = vec2<f32>(REACH) + TILE * corner;
    output.half_box = min(0.5 * reach, vec2<f32>(MAX_HALF_BOX));
    output.pieces = input.pieces;

    return output;
}

// The share of the unit square to the right of the piece from `start` to `end`
// between the heights of its ends, positive for a piece that runs upwards.
fn segmentArea(start: vec2<f32>, end: vec2<f32>) -> f32 {
    let y0 = saturate(start.y);
    let y1 = saturate(end.y);
    let rise = end.y - start.y;
    // A level piece has no height, whatever stands in for its rise.
    let run = select(rise, 1.0, rise == 0.0);
    let x0 = start.x + (y0 - start.y) / run * (end.x - start.x);
    let x1 = start.x + (y1 - start.y) / run * (end.x - start.x);
    let low = min(x0, x1);
    let high = max(x0, x1);
    let width = high - low;
    // The mean over the piece of how much of the square's width lies to its
    // right: 1 to the left of the square, 0 to its right.
    let beside = min(high, 0.0) - min(low, 0.0);
    let c0 = saturate(low);
    let c1 = saturate(high);
    let across = (c1 - c0) - 0.5 * (c1 * c1 - c0 * c0);
    let slanted = (beside + across) / max(width, UPRIGHT);
    let upright = saturate(1.0 - 0.5 * (low + high));
    return (y0 - y1) * select(slanted, upright, width < UPRIGHT);
}

fn shadeFragment(input: VertexOutput) -> ShadedFragment {
    var shaded: ShadedFragment;
    shaded.color = input.color;
    let clipped = clipAlpha(input.clip_position.xy, input.world_pos, clip);

    let count = input.pieces.y & 0xffffu;
    var covered = 1.0;
    if count != 0u {
        // In a pass at four samples a tile also draws a pixel of which it
        // covers a sample and not the centre, up to 0.4 of a pixel outside
        // it, whose box runs past the reach, where no piece is listed. That
        // pixel is given the box of the nearest point of the tile, so a part
        // of it no piece is listed for is not counted as outside the fill;
        // beside a contour the two boxes differ, by up to a fifth of the
        // pixel once resolved (ADR-0512 §4). The tile
        // that holds the centre gives its own samples the pixel's box.
        let at = clamp(input.in_reach, vec2<f32>(REACH), vec2<f32>(REACH + TILE));
        // The pixel's box becomes the unit square.
        let corner = at - input.half_box;
        let scale = 0.5 / input.half_box;
        let first = input.pieces.x & FIRST_BITS;
        var area = f32(i32(input.pieces.y) >> 16u);
        for (var piece = first; piece < first + count; piece++) {
            let texel = vec2<u32>(piece & SHEET_WIDTH_MASK, piece >> SHEET_WIDTH_SHIFT);
            let segment = textureLoad(segment_sheet, texel, 0);
            area += segmentArea((segment.xy - corner) * scale, (segment.zw - corner) * scale);
        }
        let even_odd = (input.pieces.x & EVEN_ODD) != 0u;
        covered = select(
            min(abs(area), 1.0),
            abs(area - 2.0 * round(0.5 * area)),
            even_odd,
        );
    }
    shaded.coverage = clipped * covered;
    return shaded;
}

@vertex
fn vs_main(input: VertexInput, instance: InstanceInput) -> VertexOutput {
    return vertexStage(input, instance);
}
