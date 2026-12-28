// How much of a pixel the tiles of a path cover (ADR-0512): for the solid tiles and those in a
// gradient (`path_tiles.wgsl`), for a fill by an image or by a program (ADR-0555) and for the
// mask of a path shadow (ADR-0428 §2).
//
// A tile no contour passes has no pieces and is covered whole. Any other adds
// up, for the pixel, the area each of its pieces leaves to its right in the
// pixel's box: the exact share of the box the fill covers, at one sample.
// `record::path_tiles::segment_area` is the same sum on the CPU, and
// `a_tile_adds_up_to_what_every_edge_of_the_path_does` holds it against the
// whole path.
//
// Every name here begins with `path` or `PATH_`, since a fragment program may declare none of them.

// `path_sheet` holds one texel a piece: `from` in `xy`, `to` in `zw`, in tile units from the top
// left corner of its tile's reach. Piece `i` of a page is the texel
// `(i % SHEET_WIDTH, i / SHEET_WIDTH)` of the page's sheet.

const PATH_SHEET_WIDTH_SHIFT: u32 = 10u;
const PATH_SHEET_WIDTH_MASK: u32 = 1023u;

// The side of a tile and how far its reach runs past it, in tile units
// (`TILE`, `REACH`).
const PATH_TILE: f32 = 4.0;
const PATH_REACH: f32 = 0.515625;

// Half the widest box a pixel is given, in tile units (`MAX_HALF_BOX`): a
// tile's reach holds every piece such a box can meet.
const PATH_MAX_HALF_BOX: f32 = 0.5;

// A width below which a piece counts as upright, in pixel boxes (`UPRIGHT`).
const PATH_UPRIGHT: f32 = 1e-3;

// The parts of the first word of a vertex's pieces (`FIRST_BITS`, `RIGHT`, `BOTTOM`,
// `EVEN_ODD`, `HARD`).
const PATH_FIRST_BITS: u32 = 0x0fffffffu;
const PATH_RIGHT_SHIFT: u32 = 28u;
const PATH_BOTTOM_SHIFT: u32 = 29u;
const PATH_EVEN_ODD: u32 = 0x40000000u;
const PATH_HARD: u32 = 0x80000000u;

// How much narrower than the pixel's box the one a tile of whole pixels is asked at is: 1/64 of a
// pixel. It is wider than the 1/256 of a pixel a rasterizer places a tile's corners to, so the
// tiles along a side answer alike.
const PATH_POINT: f32 = 0.015625;

// Where that box stands from the pixel's centre, in halves of the box: its slope is irrational.
const PATH_TIE: vec2<f32> = vec2<f32>(2.0, 0.618034);

// Where the corner of a tile a vertex is lies in the tile's reach.
fn pathCornerInReach(pieces: vec2<u32>) -> vec2<f32> {
    let corner = vec2<f32>(
        f32((pieces.x >> PATH_RIGHT_SHIFT) & 1u),
        f32((pieces.x >> PATH_BOTTOM_SHIFT) & 1u),
    );
    return vec2<f32>(PATH_REACH) + PATH_TILE * corner;
}

// Half the box of a device pixel along the tiles' x and y, in tile units, under the linear
// part `[m00, m10, m01, m11]` of the transform from tile space to device pixels: the rows of
// its inverse. A tile of whole pixels is given a box small enough to stand for a point.
fn pathHalfBox(linear: vec4<f32>, pieces: vec2<u32>) -> vec2<f32> {
    let det = abs(linear.x * linear.w - linear.z * linear.y);
    let reach = vec2<f32>(length(linear.wz), length(linear.yx)) / det;
    let half_box = min(0.5 * reach, vec2<f32>(PATH_MAX_HALF_BOX));
    return select(half_box, half_box * PATH_POINT, (pieces.x & PATH_HARD) != 0u);
}

// The share of the unit square to the right of the piece from `start` to `end`
// between the heights of its ends, positive for a piece that runs upwards.
fn pathPieceArea(start: vec2<f32>, end: vec2<f32>) -> f32 {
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
    let slanted = (beside + across) / max(width, PATH_UPRIGHT);
    let upright = saturate(1.0 - 0.5 * (low + high));
    return (y0 - y1) * select(slanted, upright, width < PATH_UPRIGHT);
}

// The share of the pixel at `in_reach` of a tile that the path covers. `pieces` holds where the
// tile's pieces start and the fill rule, then their number in the low half and the winding of
// the reach's corner in the high half.
fn pathCoverage(in_reach: vec2<f32>, half_box: vec2<f32>, pieces: vec2<u32>) -> f32 {
    let count = pieces.y & 0xffffu;
    if (count == 0u) {
        return 1.0;
    }
    // In a pass at four samples a tile also draws a pixel of which it
    // covers a sample and not the centre, up to 0.4 of a pixel outside
    // it, whose box runs past the reach, where no piece is listed. That
    // pixel is given the box of the nearest point of the tile, so a part
    // of it no piece is listed for is not counted as outside the fill;
    // beside a contour the two boxes differ, by up to a fifth of the
    // pixel once resolved (ADR-0512 §4). The tile
    // that holds the centre gives its own samples the pixel's box.
    //
    // A tile of whole pixels answers for the point of such a pixel itself, which its reach holds.
    let is_hard = (pieces.x & PATH_HARD) != 0u;
    let nearest = clamp(in_reach, vec2<f32>(PATH_REACH), vec2<f32>(PATH_REACH + PATH_TILE));
    // The pixel's box becomes the unit square. A point's is right of the centre and a little below
    // it, on no line through two centres: of two fills that meet along such a line one has the
    // pixel, as a rasterizer breaks a tie.
    let point = in_reach + PATH_TIE * half_box;
    let corner = select(nearest - half_box, point - half_box, is_hard);
    let scale = 0.5 / half_box;
    let first = pieces.x & PATH_FIRST_BITS;
    var area = f32(i32(pieces.y) >> 16u);
    for (var piece = first; piece < first + count; piece++) {
        let texel = vec2<u32>(piece & PATH_SHEET_WIDTH_MASK, piece >> PATH_SHEET_WIDTH_SHIFT);
        let segment = textureLoad(path_sheet, texel, 0);
        area += pathPieceArea((segment.xy - corner) * scale, (segment.zw - corner) * scale);
    }
    let share = select(
        min(abs(area), 1.0),
        abs(area - 2.0 * round(0.5 * area)),
        (pieces.x & PATH_EVEN_ODD) != 0u,
    );
    return select(share, step(0.5, share), is_hard);
}
