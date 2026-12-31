//! The tiles a path's fill (ADR-0512) and its stroke (ADR-0520) are drawn as.
//!
//! A fill is the area its contours wind around. [`TileBinner`] lays a grid of
//! square tiles over the contours, once for a path and a scale octave, in
//! *tile space*: the path's own coordinates times a power of two, chosen so a
//! device pixel is between half a tile unit and one along the axis of the
//! path it reaches furthest. A tile no contour comes
//! near is whole: inside the fill it is part of a plain rectangle, outside it
//! is nothing. A tile a contour passes carries the pieces of the contours in
//! its *reach*, the tile grown by [`REACH`] on every side, and the winding of
//! its reach's top left corner. The fragment stage adds up, for a pixel, the
//! area each piece leaves to its right (`pathPieceArea` in the shader): the share of the
//! pixel's box the fill covers, at one sample. The box lies along the path's
//! axes: it is the pixel but under a turn or a lean (ADR-0512 §2).
//!
//! Nothing here depends on where the path is drawn. A translation, a rotation
//! and a scale inside the octave move the tiles as they stand, so a path that
//! slides, turns or zooms is binned once.
//!
//! # Why a reach, and what stands for the contour beside it
//!
//! A pixel's box lies anywhere over the tiles, so the box of a pixel whose
//! centre is in a tile may stick out of it by half a pixel: the reach holds
//! every piece such a box can meet. A piece of a contour to the left of the
//! reach still winds around the pixels in it. The contours are closed, so
//! what they add up to along the reach's left side changes only where a
//! contour crosses that side: the corner's winding stands for the contours
//! above the crossing, and an upright piece on the left side, from the
//! crossing down to the bottom, for the change below it.

pub(crate) mod contours;
pub(crate) mod pages;
pub(crate) mod stroke;

use bytemuck::{Pod, Zeroable};
use glam::{DVec2, dvec2};

pub(crate) use contours::{DrawnLean, TileScale};

/// The side of a tile, in tile units.
pub(crate) const TILE: f64 = 4.0;

/// How far a tile's reach runs past the tile, in tile units: half the widest
/// pixel box ([`MAX_HALF_BOX`]) and room for what interpolating a position
/// rounds off.
pub(crate) const REACH: f64 = 0.5 + 1.0 / 64.0;

/// Half the widest box a pixel is given, in tile units. A device pixel is at
/// most a tile unit wide along either axis of the path
/// ([`TileScale`]), so half its box is at most this.
pub(crate) const MAX_HALF_BOX: f32 = 0.5;

/// The most cells a grid may have. A path past it is not drawn as tiles.
const MAX_CELLS: usize = 1 << 20;

/// The most pieces one tile may list: what its vertices can count.
const MAX_TILE_SEGMENTS: usize = u16::MAX as usize;

/// The farthest a point may lie from the origin, in tile units: an `f32`
/// still tells sixteenths of a unit apart there.
const FARTHEST: f64 = (1 << 20) as f64;

/// A width below which a piece counts as upright in [`segment_area`], in
/// pixel boxes: narrower, and the quotient of two rounded differences says
/// less than the piece's middle does.
#[cfg(test)]
const UPRIGHT: f32 = 1e-3;

/// A straight piece of a closed contour in tile space, in the direction the
/// contour runs.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct TileEdge {
    pub(crate) from: DVec2,
    pub(crate) to: DVec2,
}

/// A piece of a contour inside a tile's reach, from the reach's top left
/// corner: one texel of the segment sheet.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Pod, Zeroable)]
pub(crate) struct TileSegment {
    pub(crate) from: [f32; 2],
    pub(crate) to: [f32; 2],
}

/// The bits of [`TileVertex::pieces`] that say where a tile's pieces start
/// in the sheet of its page.
#[cfg(test)]
const FIRST_BITS: u32 = (1 << 28) - 1;

/// Set in [`TileVertex::pieces`] at the two right corners of a tile.
const RIGHT: u32 = 1 << 28;

/// Set in [`TileVertex::pieces`] at the two bottom corners of a tile.
const BOTTOM: u32 = 1 << 29;

/// Set in [`TileVertex::pieces`] where the path fills by the even-odd rule.
const EVEN_ODD: u32 = 1 << 30;

/// Set in [`TileVertex::pieces`] where the paint asks for no anti-aliasing: a pixel is whole or
/// empty, as the point at its centre is inside the path or not.
const HARD: u32 = 1 << 31;

/// A corner of a tile or of a filled stretch of whole cells.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Pod, Zeroable)]
pub(crate) struct TileVertex {
    /// In tile space.
    pub(crate) position: [f32; 2],
    /// Where the tile's pieces start in its low 28 bits, which corner of the
    /// tile this is in [`RIGHT`] and [`BOTTOM`], the fill rule and the edge in
    /// [`EVEN_ODD`] and [`HARD`].
    pieces: u32,
    /// The number of pieces in the low half, the winding of the reach's top
    /// left corner in the high half. No pieces: the fill covers the triangle.
    count_and_winding: u32,
}

const _: () = assert!(size_of::<TileSegment>() == 16);
const _: () = assert!(size_of::<TileVertex>() == 16);

impl TileVertex {
    /// A corner of a tile with pieces: `right` and `down` say which.
    fn of_tile(
        position: DVec2,
        (right, down): (bool, bool),
        pieces: std::ops::Range<u32>,
        winding: i16,
        even_odd: bool,
    ) -> Self {
        let flags = if right { RIGHT } else { 0 }
            | if down { BOTTOM } else { 0 }
            | if even_odd { EVEN_ODD } else { 0 };
        Self {
            position: [position.x as f32, position.y as f32],
            pieces: pieces.start | flags,
            count_and_winding: (pieces.end - pieces.start)
                | (u32::from(winding.cast_unsigned()) << 16),
        }
    }

    /// A corner of a stretch the fill covers whole.
    fn filled(position: DVec2) -> Self {
        Self {
            position: [position.x as f32, position.y as f32],
            pieces: 0,
            count_and_winding: 0,
        }
    }

    /// Where the pieces of the vertex's tile start.
    #[cfg(test)]
    pub(crate) fn first(self) -> u32 {
        self.pieces & FIRST_BITS
    }

    /// The number of pieces the vertex's tile lists.
    pub(crate) fn count(self) -> u32 {
        self.count_and_winding & 0xffff
    }

    /// The winding of the top left corner of the reach of the vertex's tile.
    #[cfg(test)]
    pub(crate) fn winding(self) -> i32 {
        self.count_and_winding.cast_signed() >> 16
    }

    /// The vertex from the top left corner of its tile's reach, as
    /// `pathCornerInReach` of `include/path_coverage.wgsl` works it out.
    #[cfg(test)]
    pub(crate) fn in_reach(self) -> [f32; 2] {
        let side = |bit: u32| {
            REACH as f32
                + if self.pieces & bit != 0 {
                    TILE as f32
                } else {
                    0.0
                }
        };
        [side(RIGHT), side(BOTTOM)]
    }

    /// The vertex once its path's pieces start at `start` in a sheet.
    pub(crate) fn placed(mut self, start: u32) -> Self {
        if self.count() != 0 {
            self.pieces += start;
        }
        self
    }

    /// The layout of vertex slot 0 of the tile pipeline. Locations 1 to 3
    /// are the instance's
    /// ([`ResidentMeshDraw`](crate::record::command_ir::ResidentMeshDraw)).
    pub(crate) const fn layout() -> wgpu::VertexBufferLayout<'static> {
        const ATTRIBUTES: [wgpu::VertexAttribute; 2] =
            wgpu::vertex_attr_array![0 => Float32x2, 4 => Uint32x2];
        wgpu::VertexBufferLayout {
            array_stride: size_of::<Self>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &ATTRIBUTES,
        }
    }
}

/// Why a path is not drawn as tiles.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TileRefusal {
    /// A point is not finite or lies past [`FARTHEST`].
    OutOfRange,
    /// The grid would pass [`MAX_CELLS`].
    TooManyCells,
    /// A tile would list more pieces, or a corner wind more often, than a
    /// vertex can say.
    TooDense,
    /// The fill lists more than the largest sheet of [`pages`] holds.
    TooManyPieces,
    /// The fill covers nothing.
    Empty,
}

/// The tiles of one path at one scale octave.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct PathTiles {
    pub(crate) vertices: Vec<TileVertex>,
    pub(crate) indices: Vec<u32>,
    pub(crate) segments: Vec<TileSegment>,
    /// The box the fill colours a pixel in, `[left, top, right, bottom]` in
    /// tile space: the box of its contours, grown by half the widest pixel
    /// box.
    pub(crate) bounds: [f32; 4],
    /// The box of the contours in the path's own space, as many units to one of the path as
    /// tile space has, `[left, top, right, bottom]`: that of [`Self::bounds`] but for half the
    /// widest pixel box, where tile space does not lean.
    pub(crate) contour: [f64; 4],
}

impl PathTiles {
    fn clear(&mut self) {
        self.vertices.clear();
        self.indices.clear();
        self.segments.clear();
        self.bounds = [0.0; 4];
        self.contour = [0.0; 4];
    }

    /// Has every pixel whole or empty.
    pub(crate) fn harden(&mut self) {
        for vertex in &mut self.vertices {
            vertex.pieces |= HARD;
        }
    }

    /// Whether the fill covers nothing.
    pub(crate) fn is_empty(&self) -> bool {
        self.indices.is_empty()
    }
}

/// Makes the tiles of fills and strokes, in room it keeps from one to the next.
#[derive(Debug, Default)]
pub(crate) struct PathTiler {
    binner: TileBinner,
    edges: Vec<TileEdge>,
    tiles: PathTiles,
    strokes: stroke::StrokeOutliner,
}

impl PathTiler {
    /// The tiles of `path`'s fill laid out from `anchor` in the tile space of
    /// `scale`, good until the next call.
    pub(crate) fn tiles(
        &mut self,
        path: &flui_painting::paint::Path,
        scale: TileScale,
        anchor: DVec2,
    ) -> Result<&mut PathTiles, TileRefusal> {
        contours::lay_out(path, scale, anchor, &mut self.edges)?;
        let even_odd = path.fill_type() == flui_painting::paint::PathFillType::EvenOdd;
        self.cut(even_odd, scale)
    }

    /// The tiles of `path` stroked by `stroke`, as [`Self::tiles`] of a fill.
    pub(crate) fn stroke_tiles(
        &mut self,
        path: &flui_painting::paint::Path,
        stroke: stroke::Stroke<'_>,
        scale: TileScale,
        anchor: DVec2,
    ) -> Result<&mut PathTiles, TileRefusal> {
        let outline = self.strokes.outline(path, stroke, scale, anchor)?;
        contours::lay_out_commands(
            outline.iter().copied(),
            |point| scale.leaned(dvec2(point.x, point.y)),
            scale,
            &mut self.edges,
        )?;
        self.cut(false, scale)
    }

    /// What the last cut that was not refused made.
    pub(crate) const fn last(&mut self) -> &mut PathTiles {
        &mut self.tiles
    }

    /// What outlines the strokes.
    pub(crate) const fn strokes(&mut self) -> &mut stroke::StrokeOutliner {
        &mut self.strokes
    }

    fn cut(&mut self, even_odd: bool, scale: TileScale) -> Result<&mut PathTiles, TileRefusal> {
        self.binner.bin(&self.edges, even_odd, &mut self.tiles)?;
        if self.tiles.is_empty() {
            return Err(TileRefusal::Empty);
        }
        self.tiles.contour = if scale.is_upright() {
            let grown = f64::from(MAX_HALF_BOX);
            let [left, top, right, bottom] = self.tiles.bounds.map(f64::from);
            [left + grown, top + grown, right - grown, bottom - grown]
        } else {
            let (mut low, mut high) = (DVec2::INFINITY, DVec2::NEG_INFINITY);
            // The contours are closed, so each point starts an edge.
            for edge in &self.edges {
                let at = scale.before_it_leans(edge.from);
                (low, high) = (low.min(at), high.max(at));
            }
            [low.x, low.y, high.x, high.y]
        };
        Ok(&mut self.tiles)
    }
}

/// Whether a fill covers a point its contours wind around `winding` times.
fn fills(winding: i32, even_odd: bool) -> bool {
    if even_odd {
        winding & 1 != 0
    } else {
        winding != 0
    }
}

/// Cuts contours into tiles. Kept from path to path, so a warm frame bins in
/// memory it holds.
#[derive(Debug, Default)]
pub(crate) struct TileBinner {
    /// A cell's share of its row's winding, then the winding of its reach's
    /// top left corner.
    winding: Vec<i32>,
    /// The number of pieces of each cell, then where its pieces end.
    ends: Vec<u32>,
    /// The pieces in the order the edges gave them, each with its cell.
    listed: Vec<(u32, TileSegment)>,
    /// The runs of cells the fill covers whole, row after row: first column
    /// and the column past the last.
    runs: Vec<(usize, usize)>,
    /// Where each row starts among `runs`, and where the last ends.
    row_runs: Vec<usize>,
    /// The columns of the corners a run keeps on one side.
    side: Vec<usize>,
    cols: usize,
    rows: usize,
    origin: DVec2,
}

/// The left side of the reach of column `col`, from the grid's origin. The
/// top side of a row's reach is the same number.
fn reach_start(col: usize) -> f64 {
    col as f64 * TILE - REACH
}

/// The right side of the reach of column `col`, from the grid's origin.
fn reach_end(col: usize) -> f64 {
    (col + 1) as f64 * TILE + REACH
}

/// The cells from the one a coordinate `low` may still reach to the one
/// `high` may, clamped to `count` cells; empty when `count` is zero.
fn reached(low: f64, high: f64, count: usize) -> std::ops::Range<usize> {
    let first = (((low - REACH) / TILE).floor() - 1.0).max(0.0) as usize;
    let last = (((high + REACH) / TILE).floor() + 1.0).max(0.0) as usize;
    first.min(count)..last.saturating_add(1).min(count)
}

impl TileBinner {
    /// Bins `edges`, the closed contours of a fill in tile space, into `tiles`.
    ///
    /// A refusal leaves `tiles` empty.
    pub(crate) fn bin(
        &mut self,
        edges: &[TileEdge],
        even_odd: bool,
        tiles: &mut PathTiles,
    ) -> Result<(), TileRefusal> {
        tiles.clear();
        let (mut low, mut high) = (DVec2::INFINITY, DVec2::NEG_INFINITY);
        for edge in edges {
            for point in [edge.from, edge.to] {
                // A NaN fails the comparison too.
                if !point.abs().cmple(DVec2::splat(FARTHEST)).all() {
                    return Err(TileRefusal::OutOfRange);
                }
                low = low.min(point);
                high = high.max(point);
            }
        }
        if !(low.x < high.x && low.y < high.y) {
            return Ok(());
        }
        let grown = f64::from(MAX_HALF_BOX);
        tiles.bounds =
            [low.x - grown, low.y - grown, high.x + grown, high.y + grown].map(|side| side as f32);
        self.origin = ((low - REACH) / TILE).floor() * TILE;
        let extent = ((high + REACH - self.origin) / TILE).ceil().max(DVec2::ONE);
        // At most 2^17 each, by `FARTHEST`.
        (self.cols, self.rows) = (extent.x as usize, extent.y as usize);
        let cells = self.cols * self.rows;
        if cells > MAX_CELLS {
            return Err(TileRefusal::TooManyCells);
        }
        self.winding.clear();
        self.winding.resize(cells, 0);
        self.ends.clear();
        self.ends.resize(cells, 0);
        self.listed.clear();
        // A fill that lists more is refused, so the listing stops there: the
        // edges of one path may cross the cells of its grid 2^38 times.
        for edge in edges {
            self.list(edge.from - self.origin, edge.to - self.origin);
            if self.listed.len() > pages::LARGEST_SHEET {
                return Err(TileRefusal::TooManyPieces);
            }
        }
        self.sort_into(tiles)?;
        self.emit(even_odd, tiles)
    }

    fn push(&mut self, cell: usize, corner: DVec2, from: DVec2, to: DVec2) {
        let (from, to) = (from - corner, to - corner);
        self.ends[cell] += 1;
        self.listed.push((
            cell as u32,
            TileSegment {
                from: [from.x as f32, from.y as f32],
                to: [to.x as f32, to.y as f32],
            },
        ));
    }

    /// Lists the edge from `a` to `b` in every tile whose reach it enters,
    /// and counts it for the corners of the rows whose top it crosses.
    fn list(&mut self, a: DVec2, b: DVec2) {
        // What an edge adds to the winding of a point to its right. A level
        // edge adds nothing and crosses no top, but it does cross a side.
        let step = if b.y < a.y { 1 } else { -1 };
        let (x_low, x_high) = (a.x.min(b.x), a.x.max(b.x));
        // Asked only where the edge crosses a top or a bottom, so it is not
        // level.
        let x_at = |y: f64| (a.x + (y - a.y) * (b.x - a.x) / (b.y - a.y)).clamp(x_low, x_high);
        for row in reached(a.y.min(b.y), a.y.max(b.y), self.rows) {
            let (top, bottom) = (reach_start(row), reach_end(row));
            let (a_above, b_above) = (a.y <= top, b.y <= top);
            if (a_above && b_above) || (a.y >= bottom && b.y >= bottom) {
                continue;
            }
            // The part of the edge between the row's top and bottom.
            let within = |point: DVec2, above: bool| {
                if above {
                    dvec2(x_at(top), top)
                } else if point.y > bottom {
                    dvec2(x_at(bottom), bottom)
                } else {
                    point
                }
            };
            let (a, b) = (within(a, a_above), within(b, b_above));
            if a_above != b_above {
                // The corners at or to the right of the crossing: a reach's
                // left side at the crossing has it to its left, as the
                // columns below read it.
                let crossing = if a_above { a.x } else { b.x };
                let mut col = ((crossing + REACH) / TILE).ceil().max(0.0) as usize;
                while col > 0 && reach_start(col - 1) >= crossing {
                    col -= 1;
                }
                while col < self.cols && reach_start(col) < crossing {
                    col += 1;
                }
                if col < self.cols {
                    self.winding[row * self.cols + col] += step;
                }
            }
            for col in reached(a.x.min(b.x), a.x.max(b.x), self.cols) {
                let (left, right) = (reach_start(col), reach_end(col));
                let (a_left, b_left) = (a.x <= left, b.x <= left);
                if (a_left && b_left) || (a.x >= right && b.x >= right) {
                    continue;
                }
                let (y_low, y_high) = (a.y.min(b.y), a.y.max(b.y));
                // Asked only where the part crosses a side, so it is not
                // upright.
                let y_at =
                    |x: f64| (a.y + (x - a.x) * (b.y - a.y) / (b.x - a.x)).clamp(y_low, y_high);
                let within = |point: DVec2, to_left: bool| {
                    if to_left {
                        dvec2(left, y_at(left))
                    } else if point.x > right {
                        dvec2(right, y_at(right))
                    } else {
                        point
                    }
                };
                let (from, to) = (within(a, a_left), within(b, b_left));
                let cell = row * self.cols + col;
                let corner = dvec2(left, top);
                if a_left != b_left {
                    // Below the crossing the contour is no longer to the left
                    // of the reach, or is from there on.
                    let crossing = dvec2(left, y_at(left));
                    let foot = dvec2(left, bottom);
                    if crossing.y < bottom {
                        if b.x > a.x {
                            self.push(cell, corner, foot, crossing);
                        } else {
                            self.push(cell, corner, crossing, foot);
                        }
                    }
                }
                if from.y != to.y {
                    self.push(cell, corner, from, to);
                }
            }
        }
    }

    /// Adds the corners' windings up along each row and puts the pieces of
    /// each cell together.
    fn sort_into(&mut self, tiles: &mut PathTiles) -> Result<(), TileRefusal> {
        for row in self.winding.chunks_exact_mut(self.cols.max(1)) {
            let mut winding = 0_i32;
            for cell in row {
                winding += *cell;
                *cell = winding;
            }
        }
        let mut end = 0_u32;
        for count in &mut self.ends {
            if *count as usize > MAX_TILE_SEGMENTS {
                return Err(TileRefusal::TooDense);
            }
            end += *count;
            *count = end;
        }
        tiles
            .segments
            .resize(self.listed.len(), TileSegment::default());
        // From the last to the first, each cell's end moves down to its start.
        for &(cell, segment) in self.listed.iter().rev() {
            let end = &mut self.ends[cell as usize];
            *end -= 1;
            tiles.segments[*end as usize] = segment;
        }
        Ok(())
    }

    /// The pieces of `cell`, as a range of the path's.
    fn pieces(&self, cell: usize) -> std::ops::Range<u32> {
        let end = self
            .ends
            .get(cell + 1)
            .copied()
            .unwrap_or(self.listed.len() as u32);
        self.ends[cell]..end
    }

    /// The corner of the grid at `col` and `row`, in tile space. Every tile
    /// that meets there is given this value, so their sides are one line to
    /// the rasteriser.
    fn corner(&self, col: usize, row: usize) -> DVec2 {
        self.origin + dvec2(col as f64, row as f64) * TILE
    }

    /// Writes the vertices of the tiles with pieces and of the cells the fill
    /// covers whole.
    fn emit(&mut self, even_odd: bool, tiles: &mut PathTiles) -> Result<(), TileRefusal> {
        self.runs.clear();
        self.row_runs.clear();
        for row in 0..self.rows {
            self.row_runs.push(self.runs.len());
            let mut run: Option<usize> = None;
            for col in 0..self.cols {
                let cell = row * self.cols + col;
                let pieces = self.pieces(cell);
                if pieces.is_empty() && fills(self.winding[cell], even_odd) {
                    run.get_or_insert(col);
                    continue;
                }
                if let Some(first) = run.take() {
                    self.runs.push((first, col));
                }
                if pieces.is_empty() {
                    continue;
                }
                let winding =
                    i16::try_from(self.winding[cell]).map_err(|_| TileRefusal::TooDense)?;
                let base = tiles.vertices.len() as u32;
                for (right, down) in [(0, 0), (1, 0), (1, 1), (0, 1)] {
                    tiles.vertices.push(TileVertex::of_tile(
                        self.corner(col + right, row + down),
                        (right == 1, down == 1),
                        pieces.clone(),
                        winding,
                        even_odd,
                    ));
                }
                tiles
                    .indices
                    .extend([0, 1, 2, 0, 2, 3].map(|corner| base + corner));
            }
            if let Some(first) = run {
                self.runs.push((first, self.cols));
            }
        }
        self.row_runs.push(self.runs.len());
        for row in 0..self.rows {
            for at in self.row_runs[row]..self.row_runs[row + 1] {
                let above = if row == 0 {
                    0..0
                } else {
                    self.row_runs[row - 1]..self.row_runs[row]
                };
                let below = self.row_runs[row + 1]
                    ..self
                        .row_runs
                        .get(row + 2)
                        .copied()
                        .unwrap_or(self.runs.len());
                self.whole(row, self.runs[at], above, below, tiles);
            }
        }
        Ok(())
    }

    /// The grid corners a run of whole cells keeps on the side it shares with
    /// the runs of the next row, `beside`: all of them but those inside a
    /// stretch where a run there lies against it. Along such a stretch the
    /// two runs meet in one line from its start to its end, which is a side
    /// of a triangle of each.
    fn kept(&mut self, run: (usize, usize), beside: std::ops::Range<usize>) {
        self.side.clear();
        let mut from = run.0;
        for other in &self.runs[beside] {
            let (start, end) = (run.0.max(other.0), run.1.min(other.1));
            if start < end {
                self.side.extend(from..=start);
                from = end;
            }
        }
        self.side.extend(from..=run.1);
    }

    /// The triangles of a run of cells the fill covers whole, in `row`: a fan
    /// from its middle to every corner it keeps on its sides. Each side of a
    /// neighbouring tile is then a side of one triangle here, so no pixel
    /// centre falls between two lines that should be one, however the tiles
    /// are turned.
    fn whole(
        &mut self,
        row: usize,
        run: (usize, usize),
        above: std::ops::Range<usize>,
        below: std::ops::Range<usize>,
        tiles: &mut PathTiles,
    ) {
        let filled = TileVertex::filled;
        let base = tiles.vertices.len();
        self.kept(run, above);
        for &col in &self.side {
            tiles.vertices.push(filled(self.corner(col, row)));
        }
        self.kept(run, below);
        for &col in self.side.iter().rev() {
            tiles.vertices.push(filled(self.corner(col, row + 1)));
        }
        let around = (tiles.vertices.len() - base) as u32;
        let base = base as u32;
        if around == 4 {
            tiles
                .indices
                .extend([0, 1, 2, 0, 2, 3].map(|corner| base + corner));
            return;
        }
        let middle = self
            .corner(run.0, row)
            .midpoint(self.corner(run.1, row + 1));
        tiles.vertices.push(filled(middle));
        for corner in 0..around {
            tiles
                .indices
                .extend([base + around, base + corner, base + (corner + 1) % around]);
        }
    }
}

/// The share of a pixel's box that lies to the right of `segment` between
/// the heights of its ends, positive for a piece that runs upwards.
///
/// `at` is the pixel's centre and `half` half its box, both as the segment
/// is: in tile units, from the top left corner of the tile's reach.
/// `pathPieceArea` of `include/path_coverage.wgsl` is this function, operation for
/// operation.
#[cfg(test)]
#[expect(
    clippy::manual_midpoint,
    reason = "the operations of the shader, one for one"
)]
pub(crate) fn segment_area(segment: TileSegment, at: [f32; 2], half: [f32; 2]) -> f32 {
    // The box becomes the unit square.
    let unit = |point: [f32; 2]| {
        [
            (point[0] - (at[0] - half[0])) * (0.5 / half[0]),
            (point[1] - (at[1] - half[1])) * (0.5 / half[1]),
        ]
    };
    let (from, to) = (unit(segment.from), unit(segment.to));
    let (y0, y1) = (from[1].clamp(0.0, 1.0), to[1].clamp(0.0, 1.0));
    let rise = to[1] - from[1];
    // A level piece has no height, whatever stands in for its rise.
    let run = if rise == 0.0 { 1.0 } else { rise };
    let x0 = from[0] + (y0 - from[1]) / run * (to[0] - from[0]);
    let x1 = from[0] + (y1 - from[1]) / run * (to[0] - from[0]);
    let (low, high) = (x0.min(x1), x0.max(x1));
    let width = high - low;
    // The mean over the piece of how much of the square's width lies to its
    // right: 1 to the left of the square, 0 to its right. The part beside
    // the square is a difference of two numbers that may be far from it,
    // which is exact where they are near each other.
    let right_of = if width < UPRIGHT {
        (1.0 - 0.5 * (low + high)).clamp(0.0, 1.0)
    } else {
        let beside = high.min(0.0) - low.min(0.0);
        let (c0, c1) = (low.clamp(0.0, 1.0), high.clamp(0.0, 1.0));
        let across = (c1 - c0) - 0.5 * (c1 * c1 - c0 * c0);
        (beside + across) / width
    };
    (y0 - y1) * right_of
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A generator of the same numbers on every run.
    struct Numbers(u64);

    impl Numbers {
        fn next(&mut self) -> f64 {
            // SplitMix64.
            self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
            let mut z = self.0;
            z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
            ((z ^ (z >> 31)) >> 11) as f64 / (1_u64 << 53) as f64
        }

        fn between(&mut self, low: f64, high: f64) -> f64 {
            low + (high - low) * self.next()
        }
    }

    fn closed(points: &[DVec2]) -> Vec<TileEdge> {
        (0..points.len())
            .map(|at| TileEdge {
                from: points[at],
                to: points[(at + 1) % points.len()],
            })
            .collect()
    }

    /// Contours of random corners, some on the lines of the grid and of the
    /// reaches, where a count is easiest to get wrong.
    fn random_contours(numbers: &mut Numbers, size: f64) -> Vec<TileEdge> {
        let mut edges = Vec::new();
        for _ in 0..=(numbers.next() * 3.0) as usize {
            let corners = 3 + (numbers.next() * 9.0) as usize;
            let points: Vec<DVec2> = (0..corners)
                .map(|_| {
                    let mut point = dvec2(numbers.between(0.0, size), numbers.between(0.0, size));
                    let snap = numbers.next();
                    if snap < 0.2 {
                        point = (point / TILE).round() * TILE;
                    } else if snap < 0.3 {
                        point = (point / TILE).round() * TILE - REACH;
                    } else if snap < 0.4 {
                        point = point.round();
                    }
                    point
                })
                .collect();
            edges.extend(closed(&points));
        }
        edges
    }

    /// What every edge adds up to for a pixel, with no tiles: the integral of
    /// the winding over the pixel's box.
    fn whole_path_area(edges: &[TileEdge], at: DVec2, half: f32) -> f32 {
        edges
            .iter()
            .map(|edge| {
                let from = edge.from - at;
                let to = edge.to - at;
                segment_area(
                    TileSegment {
                        from: [from.x as f32, from.y as f32],
                        to: [to.x as f32, to.y as f32],
                    },
                    [0.0, 0.0],
                    [half, half],
                )
            })
            .sum()
    }

    /// The triangle of `tiles` that holds `at`, as its three vertices.
    fn triangles_at(tiles: &PathTiles, at: DVec2) -> Vec<[TileVertex; 3]> {
        tiles
            .indices
            .as_chunks::<3>()
            .0
            .iter()
            .map(|triangle| triangle.map(|index| tiles.vertices[index as usize]))
            .filter(|triangle| {
                let [a, b, c] = triangle
                    .map(|vertex| dvec2(vertex.position[0].into(), vertex.position[1].into()));
                // Each side is a top or left side of one of the two
                // triangles it parts, as a rasteriser decides it.
                let inside = |from: DVec2, to: DVec2| {
                    let side = (to - from).perp_dot(at - from);
                    let run = to - from;
                    side > 0.0 || (side == 0.0 && (run.y < 0.0 || (run.y == 0.0 && run.x > 0.0)))
                };
                inside(a, b) && inside(b, c) && inside(c, a)
            })
            .collect()
    }

    /// The area `tiles` gives the pixel at `at`, before the fill rule.
    fn tiled_area(tiles: &PathTiles, at: DVec2, half: f32) -> Option<f32> {
        let found = triangles_at(tiles, at);
        assert!(found.len() <= 1, "{} triangles hold {at}", found.len());
        let [a, b, c] = *found.first()?;
        if a.count() == 0 {
            return None;
        }
        assert_eq!(
            (a.first(), a.count_and_winding),
            (b.first(), b.count_and_winding)
        );
        assert_eq!(
            (a.first(), a.count_and_winding),
            (c.first(), c.count_and_winding)
        );
        // The position in the reach, as the rasteriser interpolates it.
        let corner = dvec2(a.position[0].into(), a.position[1].into())
            - dvec2(a.in_reach()[0].into(), a.in_reach()[1].into());
        let in_reach = at - corner;
        let pieces = &tiles.segments[a.first() as usize..(a.first() + a.count()) as usize];
        Some(pieces.iter().fold(a.winding() as f32, |area, &segment| {
            area + segment_area(
                segment,
                [in_reach.x as f32, in_reach.y as f32],
                [half, half],
            )
        }))
    }

    /// What the shader of path tiles gives its constant `name`.
    fn shader_constant(name: &str) -> String {
        crate::shaders::PATH_TILES
            .folded
            .wgsl()
            .lines()
            .find_map(|line| {
                let (declared, value) = line.strip_prefix("const ")?.split_once(" = ")?;
                (declared.split(':').next() == Some(name))
                    .then(|| value.trim_end_matches(';').to_owned())
            })
            .unwrap_or_else(|| panic!("the shader of path tiles declares no constant `{name}`"))
    }

    /// The shader reads what the binner wrote: the side of a tile and its
    /// reach, the box of a pixel, the bits of a vertex and the width of a
    /// sheet are the same numbers in both.
    #[test]
    fn the_shader_and_the_binner_hold_the_same_constants() {
        let float = |name| shader_constant(name).parse::<f64>().expect("a number");
        let bits = |name| {
            let constant = shader_constant(name);
            let value = constant.trim_end_matches('u');
            match value.strip_prefix("0x") {
                Some(hex) => u32::from_str_radix(hex, 16),
                None => value.parse(),
            }
            .expect("an unsigned number")
        };
        assert_eq!(float("PATH_TILE"), TILE);
        assert_eq!(float("PATH_REACH"), REACH);
        assert_eq!(float("PATH_MAX_HALF_BOX"), f64::from(MAX_HALF_BOX));
        assert_eq!(float("PATH_UPRIGHT") as f32, UPRIGHT);
        assert_eq!(bits("PATH_FIRST_BITS"), FIRST_BITS);
        assert_eq!(1 << bits("PATH_RIGHT_SHIFT"), RIGHT);
        assert_eq!(1 << bits("PATH_BOTTOM_SHIFT"), BOTTOM);
        assert_eq!(bits("PATH_EVEN_ODD"), EVEN_ODD);
        assert_eq!(bits("PATH_HARD"), HARD);
        assert_eq!(
            1 << bits("PATH_SHEET_WIDTH_SHIFT"),
            crate::record::gpu_pages::SHEET_WIDTH
        );
        assert_eq!(
            bits("PATH_SHEET_WIDTH_MASK"),
            crate::record::gpu_pages::SHEET_WIDTH - 1
        );
    }
    #[test]
    fn a_tile_adds_up_to_what_every_edge_of_the_path_does() {
        let mut numbers = Numbers(7);
        let mut binner = TileBinner::default();
        let mut tiles = PathTiles::default();
        let mut compared = 0;
        for _ in 0..300 {
            let size = numbers.between(20.0, 150.0);
            let edges = random_contours(&mut numbers, size);
            binner.bin(&edges, false, &mut tiles).unwrap();
            for _ in 0..400 {
                let mut at = dvec2(
                    numbers.between(-2.0, size + 2.0),
                    numbers.between(-2.0, size + 2.0),
                );
                if numbers.next() < 0.3 {
                    at = at.floor() + 0.5;
                }
                let half = numbers.between(0.25, 0.5) as f32;
                let direct = whole_path_area(&edges, at, half);
                if let Some(area) = tiled_area(&tiles, at, half) {
                    compared += 1;
                    assert!(
                        (area - direct).abs() < 2e-3,
                        "a tile says {area} at {at} where the path says {direct}: {edges:?}"
                    );
                } else {
                    // No triangle, or one the fill covers whole.
                    let whole = !triangles_at(&tiles, at).is_empty();
                    let expected = if whole { 1.0 } else { 0.0 };
                    assert!(
                        (direct.abs().min(1.0) - expected).abs() < 2e-3,
                        "the path says {direct} at {at}, covered whole: {whole}: {edges:?}"
                    );
                }
            }
        }
        assert!(
            compared > 10_000,
            "only {compared} pixels lay in a tile with pieces"
        );
    }

    #[test]
    fn an_even_odd_fill_is_whole_where_the_winding_is_odd() {
        let mut numbers = Numbers(11);
        let mut binner = TileBinner::default();
        let mut tiles = PathTiles::default();
        for _ in 0..100 {
            let size = numbers.between(40.0, 150.0);
            let edges = random_contours(&mut numbers, size);
            binner.bin(&edges, true, &mut tiles).unwrap();
            for _ in 0..200 {
                let at = dvec2(numbers.between(0.0, size), numbers.between(0.0, size));
                let direct = whole_path_area(&edges, at, 0.5);
                let odd = (direct - 2.0 * (0.5 * direct).round()).abs();
                if tiled_area(&tiles, at, 0.5).is_none() {
                    let whole = !triangles_at(&tiles, at).is_empty();
                    let expected = if whole { 1.0 } else { 0.0 };
                    assert!(
                        (odd - expected).abs() < 2e-3,
                        "{odd} at {at}, whole: {whole}"
                    );
                }
            }
        }
    }

    /// The winding of `at` by a ray to the left, counted edge by edge.
    fn winding_at(edges: &[TileEdge], at: DVec2) -> i32 {
        edges
            .iter()
            .map(|edge| {
                let (a, b) = (edge.from, edge.to);
                if (a.y <= at.y) == (b.y <= at.y) {
                    return 0;
                }
                let x = a.x + (at.y - a.y) * (b.x - a.x) / (b.y - a.y);
                if x >= at.x {
                    0
                } else if b.y < a.y {
                    1
                } else {
                    -1
                }
            })
            .sum()
    }

    #[test]
    fn the_area_of_a_pixel_is_the_mean_winding_of_its_points() {
        let mut numbers = Numbers(3);
        for _ in 0..40 {
            let edges = random_contours(&mut numbers, 24.0);
            for _ in 0..10 {
                let at = dvec2(numbers.between(0.0, 24.0), numbers.between(0.0, 24.0));
                let half = 0.5;
                const SIDE: usize = 64;
                let mut sum = 0_i64;
                for row in 0..SIDE {
                    for col in 0..SIDE {
                        let offset = (dvec2(col as f64, row as f64) + 0.5) / SIDE as f64 - 0.5;
                        sum += i64::from(winding_at(&edges, at + offset * 2.0 * half));
                    }
                }
                let sampled = sum as f32 / (SIDE * SIDE) as f32;
                let direct = whole_path_area(&edges, at, half as f32);
                // An edge parts at most a row and a column of samples from
                // where the integral puts them.
                let slack = edges.len() as f32 * 2.0 / SIDE as f32;
                assert!(
                    (sampled - direct).abs() < slack,
                    "{direct} by area and {sampled} by {SIDE}x{SIDE} samples at {at}: {edges:?}"
                );
            }
        }
    }

    #[test]
    fn a_rectangle_on_whole_pixels_has_no_part_pixel() {
        let rect = closed(&[
            dvec2(3.0, 5.0),
            dvec2(40.0, 5.0),
            dvec2(40.0, 37.0),
            dvec2(3.0, 37.0),
        ]);
        let mut tiles = PathTiles::default();
        TileBinner::default().bin(&rect, false, &mut tiles).unwrap();
        for row in 0..45 {
            for col in 0..45 {
                let at = dvec2(f64::from(col) + 0.5, f64::from(row) + 0.5);
                let inside = (3..40).contains(&col) && (5..37).contains(&row);
                let covered = match tiled_area(&tiles, at, 0.5) {
                    Some(area) => area.abs().min(1.0),
                    None if triangles_at(&tiles, at).is_empty() => 0.0,
                    None => 1.0,
                };
                assert_eq!(covered, if inside { 1.0 } else { 0.0 }, "at {at}");
            }
        }
    }

    #[test]
    fn every_filled_point_lies_in_one_triangle_and_no_corner_lies_on_a_side() {
        let mut numbers = Numbers(5);
        let mut binner = TileBinner::default();
        let mut tiles = PathTiles::default();
        for round in 0..60 {
            // Large shapes, so rectangles of whole tiles of many forms.
            let size = numbers.between(100.0, 400.0);
            let edges = random_contours(&mut numbers, size);
            binner.bin(&edges, round % 2 == 0, &mut tiles).unwrap();
            let position =
                |vertex: &TileVertex| dvec2(vertex.position[0].into(), vertex.position[1].into());
            // A corner strictly inside a side of a triangle is a T-junction.
            let corners: Vec<DVec2> = tiles.vertices.iter().map(position).collect();
            let mut unique = corners.clone();
            unique.sort_by(|a, b| a.x.total_cmp(&b.x).then(a.y.total_cmp(&b.y)));
            unique.dedup();
            for triangle in tiles.indices.as_chunks::<3>().0 {
                let [a, b, c] = triangle.map(|index| corners[index as usize]);
                assert!((b - a).perp_dot(c - a) != 0.0, "a triangle without area");
                for (from, to) in [(a, b), (b, c), (c, a)] {
                    // Sides run along the grid or from a rectangle's middle.
                    if from.x != to.x && from.y != to.y {
                        continue;
                    }
                    for &corner in &unique {
                        let along = (to - from).dot(corner - from);
                        let on_line = (to - from).perp_dot(corner - from) == 0.0;
                        assert!(
                            !(on_line && along > 0.0 && along < (to - from).length_squared()),
                            "the corner {corner} lies on the side from {from} to {to}"
                        );
                    }
                }
            }
            for _ in 0..300 {
                let at = dvec2(numbers.between(0.0, size), numbers.between(0.0, size));
                assert!(
                    triangles_at(&tiles, at).len() <= 1,
                    "two triangles hold {at}"
                );
            }
        }
    }

    /// A contour that names a point twice lists no piece for the edge between
    /// the two: it covers nothing, and a texel for it is read by every pixel
    /// of its tile.
    #[test]
    fn an_edge_of_no_length_lists_no_piece() {
        let corners = [
            dvec2(3.25, 5.5),
            dvec2(40.0, 5.5),
            dvec2(40.0, 37.0),
            dvec2(3.25, 37.0),
        ];
        let doubled: Vec<DVec2> = corners.iter().flat_map(|&at| [at, at]).collect();
        let mut plain = PathTiles::default();
        TileBinner::default()
            .bin(&closed(&corners), false, &mut plain)
            .unwrap();
        let mut repeated = PathTiles::default();
        TileBinner::default()
            .bin(&closed(&doubled), false, &mut repeated)
            .unwrap();
        assert_ne!(plain.segments, Vec::new());
        assert_eq!(repeated, plain);
    }

    #[test]
    fn a_path_no_tile_can_hold_is_refused() {
        let mut binner = TileBinner::default();
        let mut tiles = PathTiles::default();
        let far = closed(&[dvec2(0.0, 0.0), dvec2(f64::NAN, 4.0), dvec2(4.0, 4.0)]);
        assert_eq!(
            binner.bin(&far, false, &mut tiles),
            Err(TileRefusal::OutOfRange)
        );
        let past = closed(&[dvec2(0.0, 0.0), dvec2(FARTHEST * 2.0, 4.0), dvec2(4.0, 4.0)]);
        assert_eq!(
            binner.bin(&past, false, &mut tiles),
            Err(TileRefusal::OutOfRange)
        );
        let wide = closed(&[
            dvec2(0.0, 0.0),
            dvec2(10_000.0, 0.0),
            dvec2(10_000.0, 10_000.0),
        ]);
        assert_eq!(
            binner.bin(&wide, false, &mut tiles),
            Err(TileRefusal::TooManyCells)
        );
        assert!(tiles.is_empty());
        // A contour of many edges in a small box: the listing stops at what a
        // sheet holds, and one edge more.
        let dense: Vec<DVec2> = (0..200_000)
            .map(|step| dvec2(f64::from(step % 2) * 8.0, f64::from(step) * 3e-5))
            .collect();
        assert_eq!(
            binner.bin(&closed(&dense), false, &mut tiles),
            Err(TileRefusal::TooManyPieces)
        );
        assert!(
            binner.listed.len() <= pages::LARGEST_SHEET + 8,
            "{} pieces were listed",
            binner.listed.len()
        );
        // A contour that runs through one tile of a large fill more often
        // than a vertex counts.
        let mut corner = closed(&[dvec2(0.0, 0.0), dvec2(600.0, 0.0), dvec2(0.0, 600.0)]);
        let folds: Vec<DVec2> = (0..70_000)
            .map(|step| {
                dvec2(
                    1.0 + f64::from(step % 2) * 2.0,
                    1.0 + f64::from(step) * 1e-5,
                )
            })
            .collect();
        corner.extend(closed(&folds));
        assert_eq!(
            binner.bin(&corner, false, &mut tiles),
            Err(TileRefusal::TooDense)
        );
        // A line encloses nothing.
        let line = closed(&[dvec2(0.0, 0.0), dvec2(9.0, 0.0)]);
        assert_eq!(binner.bin(&line, false, &mut tiles), Ok(()));
        assert!(tiles.is_empty());
    }
}
