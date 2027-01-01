//! The texels of a distance field, from the segments of its outline.
//!
//! A texel holds, for each of its three channels, the distance to the nearest
//! segment that carries the channel, signed by the side of that segment it lies
//! on, and the distance to the nearest of all, signed by the outline.
//! Texels are worked out a [`TILE`] by [`TILE`] square at a time. The distance
//! to a segment changes between two points by at most the way from one to the
//! other, so the distances from the middle of a square bound those from each
//! of its texels, and what lies past that bound is left out for the whole
//! square at once ([`Outline::near`]). The few segments left, of the hundred a
//! letter has, are weighed for all texels of the square together, in arrays
//! the compiler keeps in vector registers.

use zeno::Point;

use super::{CHANNEL_B, CHANNEL_G, CHANNEL_R, FlatSegment, cells::take_specks_out};

/// The side of the square worked out at a time, in texels.
const TILE: usize = 4;

/// One value for each texel of a square, row after row.
type Lanes = [f32; TILE * TILE];

/// The way from the middle of a square to its farthest texel.
const TILE_RADIUS: f32 = (TILE - 1) as f32 / 2.0 * std::f32::consts::SQRT_2;

/// How far apart two distances still count as equal. The segment the texel
/// lies beside then wins over the one whose end it lies past.
const TIE: f32 = 1e-4;

/// Added to the bound of [`Outline::near`] for a chain of ties, each of which
/// may move the best distance up by [`TIE`].
const TIES: f32 = 1e-2;

/// Where a field lies and how its distances are encoded.
#[derive(Clone, Copy, Debug)]
pub(super) struct FieldBox {
    /// The left side of the first column.
    pub(super) left: i32,
    /// The top side of the first row; `y` runs up.
    pub(super) top: i32,
    pub(super) width: usize,
    pub(super) height: usize,
    /// One over the distance, in texels, between the encoded 0 and 1.
    pub(super) inv_range: f32,
    /// How far past the outline the shape reaches, in texels, corners round: every channel then
    /// holds the distance to that shape. The outline itself at 0.
    pub(super) halo: f32,
}

impl FieldBox {
    /// The middle of a column.
    fn x(&self, col: usize) -> f32 {
        self.left as f32 + (col as f32 + 0.5)
    }

    /// The middle of a row.
    fn y(&self, row: usize) -> f32 {
        self.top as f32 - (row as f32 + 0.5)
    }
}

/// The `Rgba8` texels of the field of `segments`, whose union ends at `edge`: the distances of the red,
/// green and blue channels, then the distance to the outline.
pub(super) fn field_texels(
    segments: &[FlatSegment],
    edge: &[FlatSegment],
    field: &FieldBox,
) -> Vec<u8> {
    let stride = field.width * 4;
    let mut data = vec![0u8; stride * field.height];
    let mut outline = Outline::new(edge);
    let mut signs = Vec::new();
    let mut delta = Vec::new();
    for (band, rows) in data.chunks_mut(stride * TILE).enumerate() {
        let first_row = band * TILE;
        signs.clear();
        for row in first_row..first_row + TILE {
            signs_of_row(segments, field, row, &mut signs, &mut delta);
        }
        for first_col in (0..field.width).step_by(TILE) {
            // A square may stick out of the field: its texels past the last
            // column or row are worked out with the rest and not written.
            let mut xs: Lanes = [0.0; _];
            let mut ys: Lanes = [0.0; _];
            for (lane, (x, y)) in xs.iter_mut().zip(&mut ys).enumerate() {
                *x = field.x(first_col + lane % TILE);
                *y = field.y(first_row + lane / TILE);
            }
            let cols = TILE.min(field.width - first_col);
            let mut inside: Lanes = [0.0; _];
            for (inside, signs) in inside
                .as_chunks_mut::<TILE>()
                .0
                .iter_mut()
                .zip(signs.chunks_exact(field.width))
            {
                inside[..cols].copy_from_slice(&signs[first_col..][..cols]);
            }
            let mut distances = outline.distances(&xs, &ys, &inside);
            if field.halo > 0.0 {
                let [.., plain] = distances;
                distances = [plain.map(|distance| distance + field.halo); 4];
            }
            let channels = distances.map(|distances| encode(&distances, field.inv_range));
            for (row, texels) in rows.chunks_exact_mut(stride).enumerate() {
                let texels = texels[first_col * 4..][..cols * 4].as_chunks_mut::<4>().0;
                for (col, texel) in texels.iter_mut().enumerate() {
                    *texel = channels.map(|channel| channel[row * TILE + col]);
                }
            }
        }
    }
    if field.halo == 0.0 {
        take_specks_out(data.as_chunks_mut::<4>().0, field.width, field.inv_range);
    }
    data
}

/// The distances of a square as bytes: the outline is at the middle, what is
/// inside, where a distance is positive, above it.
fn encode(distances: &Lanes, inv_range: f32) -> [u8; TILE * TILE] {
    /// From here on an `f32` has no bits for a fraction, and its low bits are
    /// the whole number past this one.
    const WHOLE: f32 = (1u32 << 23) as f32;
    std::array::from_fn(|lane| {
        let share = 0.5 + distances[lane] * inv_range;
        let value = share.clamp(0.0, 1.0) * 255.0;
        // `f32::round` and a cast, in steps every processor has for a vector.
        let even = (value + WHOLE) - WHOLE;
        let rounded = if value - even == 0.5 {
            even + 1.0
        } else {
            even
        };
        (rounded + WHOLE).to_bits() as u8
    })
}

/// Appends 1 for each texel of `row` the outline winds around, by the nonzero
/// rule, and -1 for the others.
///
/// Uses a difference-array reverse suffix sum (`O(S + W)`) instead of scanning
/// all columns per segment (`O(S * W)`), while preserving bit-exact IEEE-754
/// parity with `crossing > field.x(col)`.
fn signs_of_row(
    segments: &[FlatSegment],
    field: &FieldBox,
    row: usize,
    signs: &mut Vec<f32>,
    delta: &mut Vec<i32>,
) {
    let width = field.width;
    let start = signs.len();
    signs.resize(start + width, -1.0);
    if width == 0 {
        return;
    }
    delta.clear();
    delta.resize(width, 0);
    let y = field.y(row);
    let first_x = field.x(0);
    let last_x = field.x(width - 1);
    for segment in segments {
        let (y0, y1) = (segment.p0.y, segment.p1.y);
        if (y0 <= y) == (y1 <= y) {
            continue;
        }
        let along = (y - y0) / (y1 - y0);
        let crossing = segment.p0.x + along * (segment.p1.x - segment.p0.x);
        if crossing.is_nan() || crossing <= first_x {
            continue;
        }
        let end = if crossing > last_x {
            width
        } else {
            let mut end = ((crossing - first_x).ceil() as usize).min(width);
            while end > 0 && crossing <= field.x(end - 1) {
                end -= 1;
            }
            while end < width && crossing > field.x(end) {
                end += 1;
            }
            end
        };
        if end > 0 {
            delta[end - 1] += if y1 > y0 { 1 } else { -1 };
        }
    }
    let winding = &mut signs[start..];
    let mut acc = 0i32;
    for col in (0..width).rev() {
        acc += delta[col];
        winding[col] = if acc == 0 { -1.0 } else { 1.0 };
    }
}

/// The segments of an outline, a field in an array of its own, so that a
/// square measures its way to all of them in one pass.
struct Outline {
    x: Vec<f32>,
    y: Vec<f32>,
    dir_x: Vec<f32>,
    dir_y: Vec<f32>,
    len: Vec<f32>,
    rest: Vec<Rest>,
    /// What rounding may take from a distance between two points of the field.
    rounding: f32,
    /// The square of the way from the middle of the square at hand to each
    /// segment.
    way: Vec<f32>,
    /// The segments near the square at hand, in the order of the outline.
    near: Vec<u32>,
}

/// What only a segment near the square is asked.
#[derive(Clone, Copy)]
struct Rest {
    color: u8,
    /// Where along the segment its line stands for it on the side of its
    /// start: at 0 past a corner of the contour, nowhere elsewhere.
    before: f32,
    /// The same on the side of its end.
    after: f32,
}

/// The nearest segment of one channel so far, for each texel of a square.
struct Nearest {
    distance: Lanes,
    /// How far the way to the segment is from upright on it.
    lean: Lanes,
    /// The distance to the segment, or to its line past a corner; below zero
    /// on the empty side of it.
    shown: Lanes,
}

impl Nearest {
    const NONE: Self = Self {
        distance: [f32::INFINITY; _],
        lean: [1.0; _],
        shown: [f32::INFINITY; _],
    };

    fn weigh(&mut self, distance: &Lanes, lean: &Lanes, shown: &Lanes) {
        // Each texel first picks what decides, the distances or, tied, the
        // leans; one comparison then takes all three values. Written with a
        // branch, the compiler does this a texel at a time.
        let (mut new, mut best): (Lanes, Lanes) = ([0.0; _], [0.0; _]);
        for lane in 0..TILE * TILE {
            let tied = (distance[lane] - self.distance[lane]).abs() <= TIE;
            new[lane] = if tied { lean[lane] } else { distance[lane] };
            best[lane] = if tied {
                self.lean[lane]
            } else {
                self.distance[lane]
            };
        }
        for (held, offered) in [
            (&mut self.distance, distance),
            (&mut self.lean, lean),
            (&mut self.shown, shown),
        ] {
            let kept = *held;
            for lane in 0..TILE * TILE {
                held[lane] = if new[lane] < best[lane] {
                    offered[lane]
                } else {
                    kept[lane]
                };
            }
        }
    }
}

impl Outline {
    fn new(segments: &[FlatSegment]) -> Self {
        let farthest = segments.iter().fold(0.0f32, |farthest, segment| {
            let Point { x, y } = segment.p0;
            farthest.max(x.abs()).max(y.abs())
        });
        Self {
            x: segments.iter().map(|segment| segment.p0.x).collect(),
            y: segments.iter().map(|segment| segment.p0.y).collect(),
            dir_x: segments.iter().map(|segment| segment.dir.x).collect(),
            dir_y: segments.iter().map(|segment| segment.dir.y).collect(),
            len: segments.iter().map(|segment| segment.len).collect(),
            rest: segments
                .iter()
                .map(|segment| Rest {
                    color: segment.color,
                    before: if segment.extend_start {
                        0.0
                    } else {
                        f32::NEG_INFINITY
                    },
                    after: if segment.extend_end {
                        segment.len
                    } else {
                        f32::INFINITY
                    },
                })
                .collect(),
            rounding: farthest * f32::EPSILON * 16.0,
            way: Vec::with_capacity(segments.len()),
            near: Vec::with_capacity(segments.len()),
        }
    }

    /// Finds the segments that may be the nearest of a channel for a texel no
    /// farther than [`TILE_RADIUS`] from `(x, y)`.
    fn near(&mut self, x: f32, y: f32) {
        self.way.clear();
        let lines = self
            .x
            .iter()
            .zip(&self.y)
            .zip(&self.dir_x)
            .zip(&self.dir_y)
            .zip(&self.len);
        self.way
            .extend(lines.map(|((((x0, y0), dir_x), dir_y), len)| {
                let (dx, dy) = (x - x0, y - y0);
                let along = (dx * dir_x + dy * dir_y).max(0.0).min(*len);
                let (dx, dy) = (dx - dir_x * along, dy - dir_y * along);
                dx * dx + dy * dy
            }));
        // By the set of channels a segment carries, then by channel.
        let mut by_color = [f32::INFINITY; 8];
        for (way, rest) in self.way.iter().zip(&self.rest) {
            let nearest = &mut by_color[usize::from(rest.color)];
            *nearest = nearest.min(*way);
        }
        let nearest = CHANNELS.map(|channel| {
            let carry = (0u8..)
                .zip(by_color)
                .filter(|(color, _)| color & channel != 0);
            carry.fold(f32::INFINITY, |nearest, (_, way)| nearest.min(way))
        });
        // The nearest of a texel is at most a radius farther from the texel
        // than the nearest here, and here at most a radius farther than there.
        let spare = 2.0 * TILE_RADIUS + TIES + self.rounding;
        let bounds: [f32; 8] = std::array::from_fn(|color| {
            let carried = CHANNELS
                .iter()
                .zip(nearest)
                .filter(|(channel, _)| color & usize::from(**channel) != 0);
            let bound = carried.fold(0.0f32, |bound, (_, way)| bound.max(way.sqrt() + spare));
            bound * bound
        });
        self.near.clear();
        for (index, (way, rest)) in (0u32..).zip(self.way.iter().zip(&self.rest)) {
            if *way <= bounds[usize::from(rest.color)] {
                self.near.push(index);
            }
        }
    }

    /// The distances of the red, green and blue channels and the distance to
    /// the outline, for each texel of the square with these middles; `inside`
    /// is 1 for a texel inside the outline and -1 for the others.
    ///
    /// A channel has the sign of the side of its own segment, so that past a
    /// corner the channels disagree and their median turns as sharply as the
    /// outline does.
    #[expect(
        clippy::imprecise_flops,
        clippy::needless_bitwise_bool,
        reason = "`hypot` is a call and `||` a branch: with either the loop is done a texel at a time"
    )]
    fn distances(&mut self, xs: &Lanes, ys: &Lanes, inside: &Lanes) -> [Lanes; 4] {
        let last = TILE * TILE - 1;
        self.near(xs[0].midpoint(xs[last]), ys[0].midpoint(ys[last]));
        let mut channels = [Nearest::NONE; 3];
        let mut closest: Lanes = [f32::INFINITY; _];
        for &index in &self.near {
            let index = index as usize;
            let (x0, y0, len) = (self.x[index], self.y[index], self.len[index]);
            let (dir_x, dir_y) = (self.dir_x[index], self.dir_y[index]);
            let Rest {
                color,
                before,
                after,
            } = self.rest[index];
            let mut distance: Lanes = [0.0; _];
            let mut lean: Lanes = [0.0; _];
            let mut shown: Lanes = [0.0; _];
            for lane in 0..TILE * TILE {
                let (from_x, from_y) = (xs[lane] - x0, ys[lane] - y0);
                let along = from_x * dir_x + from_y * dir_y;
                let on = along.max(0.0).min(len);
                let dx = xs[lane] - (x0 + dir_x * on);
                let dy = ys[lane] - (y0 + dir_y * on);
                let way = (dx * dx + dy * dy).sqrt();
                distance[lane] = way;
                let leaning = ((dx * dir_x + dy * dir_y) / way).abs();
                lean[lane] = if way > 1e-6 { leaning } else { 0.0 };
                // Past a corner the line goes on, so the median of the two
                // channels that cross there keeps the corner sharp.
                let to_left = from_y * dir_x - from_x * dir_y;
                let past_corner = (along < before) | (along > after);
                let reach = if past_corner { to_left.abs() } else { way };
                shown[lane] = if to_left >= 0.0 { reach } else { -reach };
                closest[lane] = closest[lane].min(way);
            }
            for (nearest, channel) in channels.iter_mut().zip(CHANNELS) {
                if color & channel != 0 {
                    nearest.weigh(&distance, &lean, &shown);
                }
            }
        }
        let plain: Lanes = std::array::from_fn(|lane| inside[lane] * closest[lane]);
        let [red, green, blue] = channels.map(|nearest| {
            // No segment left may carry the channel.
            std::array::from_fn(|lane| {
                if nearest.distance[lane].is_finite() {
                    nearest.shown[lane]
                } else {
                    plain[lane]
                }
            })
        });
        [red, green, blue, plain]
    }
}

/// The channels in the order of a texel's bytes.
const CHANNELS: [u8; 3] = [CHANNEL_R, CHANNEL_G, CHANNEL_B];

#[cfg(test)]
mod tests {
    use proptest::prelude::*;
    use skrifa::outline::OutlinePen as _;

    use super::super::union::outline_of;
    use super::super::{
        CHORD_ERROR, FieldFineness, OutlineBuf, color_contour, field_of, flatten_colored_contour,
        parse_contours,
    };
    use super::*;

    /// The field as its definition says it: each texel weighs every segment.
    fn by_every_segment(segments: &[FlatSegment], field: &FieldBox) -> Vec<u8> {
        let outline = outline_of(segments);
        let mut data = Vec::new();
        for row in 0..field.height {
            for col in 0..field.width {
                data.push(texel_by_every_segment(
                    segments,
                    &outline,
                    field,
                    field.x(col),
                    field.y(row),
                ));
            }
        }
        take_specks_out(&mut data, field.width, field.inv_range);
        data.into_flattened()
    }

    fn texel_by_every_segment(
        segments: &[FlatSegment],
        outline: &[FlatSegment],
        field: &FieldBox,
        x: f32,
        y: f32,
    ) -> [u8; 4] {
        let mut winding = 0;
        let mut closest = f32::INFINITY;
        // Distance, lean, shown distance.
        let mut channels = [(f32::INFINITY, 1.0f32, f32::INFINITY); 3];
        for FlatSegment { p0, p1, .. } in segments {
            if (p0.y <= y && p1.y > y) || (p1.y <= y && p0.y > y) {
                let crossing = p0.x + (y - p0.y) / (p1.y - p0.y) * (p1.x - p0.x);
                if crossing > x {
                    winding += if p1.y > p0.y { 1 } else { -1 };
                }
            }
        }
        for segment in outline {
            let FlatSegment { p0, dir, len, .. } = *segment;
            let from = Point::new(x - p0.x, y - p0.y);
            let along = from.x * dir.x + from.y * dir.y;
            let on = along.clamp(0.0, len);
            let way = Point::new(x - (p0.x + dir.x * on), y - (p0.y + dir.y * on));
            let distance = way.length();
            closest = closest.min(distance);
            let lean = if distance > 1e-6 {
                ((way.x * dir.x + way.y * dir.y) / distance).abs()
            } else {
                0.0
            };
            let past_corner =
                (along < 0.0 && segment.extend_start) || (along > len && segment.extend_end);
            let to_left = from.y * dir.x - from.x * dir.y;
            let reach = if past_corner { to_left.abs() } else { distance };
            let shown = if to_left >= 0.0 { reach } else { -reach };
            for (best, channel) in channels.iter_mut().zip(CHANNELS) {
                let better = if (distance - best.0).abs() <= TIE {
                    lean < best.1
                } else {
                    distance < best.0
                };
                if segment.color & channel != 0 && better {
                    *best = (distance, lean, shown);
                }
            }
        }
        let sign = if winding == 0 { -1.0 } else { 1.0 };
        let plain = sign * closest;
        let [red, green, blue] =
            channels.map(|best| if best.0.is_finite() { best.2 } else { plain });
        [red, green, blue, plain].map(|distance| {
            ((0.5 + distance * field.inv_range).clamp(0.0, 1.0) * 255.0).round() as u8
        })
    }

    fn segments_of(outline: &OutlineBuf) -> Vec<FlatSegment> {
        let mut segments = Vec::new();
        let [mut left, mut bottom, mut right, mut top] = [0.0; 4];
        for mut contour in parse_contours(outline) {
            color_contour(&mut contour);
            let kept = flatten_colored_contour(
                &contour,
                CHORD_ERROR,
                &mut segments,
                &mut left,
                &mut bottom,
                &mut right,
                &mut top,
            );
            assert!(kept, "the outline has more segments than a field takes");
        }
        segments
    }

    /// Contours of lines, quadratic and cubic curves over a square of 40
    /// texels, which cross themselves and each other, `shift` away from the
    /// origin.
    fn outlines() -> impl Strategy<Value = OutlineBuf> {
        let point = || (0.0f32..40.0, 0.0f32..40.0);
        let piece = (0u8..3, [point(), point(), point()]);
        let contour = (point(), prop::collection::vec(piece, 1..7));
        let shift = prop::sample::select(vec![0.0f32, -3_000.25, 90_000.5]);
        (prop::collection::vec(contour, 1..4), shift).prop_map(|(contours, shift)| {
            let mut outline = OutlineBuf::default();
            for ((x, y), pieces) in contours {
                outline.move_to(x + shift, y + shift);
                for (kind, points) in pieces {
                    let [(ax, ay), (bx, by), (cx, cy)] =
                        points.map(|(x, y)| (x + shift, y + shift));
                    match kind {
                        0 => outline.line_to(ax, ay),
                        1 => outline.quad_to(ax, ay, bx, by),
                        _ => outline.curve_to(ax, ay, bx, by, cx, cy),
                    }
                }
                outline.close();
            }
            outline
        })
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(96))]

        /// Leaving the far segments out of a square changes no texel.
        #[test]
        fn a_square_answers_as_all_the_segments_do(outline in outlines()) {
            let field = field_of(&outline, FieldFineness::Once, 4.0, 0.0);
            let image = field.expect("the outline fits a field").image;
            let field = FieldBox {
                left: image.left(),
                top: image.top(),
                width: image.width() as usize,
                height: image.height() as usize,
                inv_range: 0.25,
                halo: 0.0,
            };
            let expected = by_every_segment(&segments_of(&outline), &field);
            prop_assert_eq!(image.data().len(), expected.len());
            for (texel, (got, expected)) in
                image.data().chunks(4).zip(expected.chunks(4)).enumerate()
            {
                let (col, row) = (texel % field.width, texel / field.width);
                prop_assert_eq!(got, expected, "column {}, row {}", col, row);
            }
        }
    }

    /// A distance is rounded to its byte as `f32::round` rounds, halves away
    /// from zero, whatever the steps it takes.
    #[test]
    fn a_distance_is_rounded_to_the_nearest_byte() {
        let mut even_halves = 0;
        for half in 0u8..255 {
            let share = (f32::from(half) + 0.5) / 255.0;
            for share in [share.next_down(), share, share.next_up()] {
                let distance = share - 0.5;
                let value = (0.5 + distance) * 255.0;
                even_halves += u32::from(value.fract() == 0.5 && half % 2 == 0);
                let [byte, ..] = encode(&[distance; _], 1.0);
                assert_eq!(byte, value.round() as u8, "{distance}");
            }
        }
        assert!(
            even_halves > 9,
            "{even_halves} halves round to an even byte"
        );
    }

    /// What makes a field fast: a square of a round letter weighs a few of
    /// its segments, not all.
    #[test]
    fn a_square_of_a_ring_weighs_few_of_its_segments() {
        let mut ring = OutlineBuf::default();
        for (radius, turn) in [(20.0f32, 1.0f32), (14.0, -1.0)] {
            let handle = radius * 0.552_284_8 * turn;
            ring.move_to(radius, 0.0);
            let side = radius * turn;
            ring.curve_to(radius, handle, handle * turn, side, 0.0, side);
            ring.curve_to(-handle * turn, side, -radius, handle, -radius, 0.0);
            ring.curve_to(-radius, -handle, -handle * turn, -side, 0.0, -side);
            ring.curve_to(handle * turn, -side, radius, -handle, radius, 0.0);
            ring.close();
        }
        let segments = segments_of(&ring);
        let mut outline = Outline::new(&segments);
        let (mut squares, mut weighed) = (0, 0);
        for row in (-24i16..24).step_by(TILE) {
            for col in (-24i16..24).step_by(TILE) {
                outline.near(f32::from(col) + 2.0, f32::from(row) + 2.0);
                squares += 1;
                weighed += outline.near.len();
            }
        }
        assert!(
            weighed * 5 < squares * segments.len(),
            "{weighed} segments weighed by {squares} squares of an outline of {}",
            segments.len(),
        );
    }
}
