//! The coverage of a clip mask, worked out here in tiles along its contours.
//!
//! A pixel of a mask holds the share of an 8 by 8 grid of samples that every
//! link of the clip lets through. The samples are one grid for all links, so
//! two links that meet in a pixel cut it as their overlap does and not as the
//! product of their shares.
//!
//! Most pixels lie clear of every contour, and one answer holds for all of
//! them that lie together. [`MaskTiles::resolve`] halves the mask until a cell
//! is wholly in, wholly out, or as small as a tile, and hands each half only
//! the edges that pass near it, so the work follows the length of the
//! contours and not the area they enclose. In a tile left on a contour an
//! edge parts each row of 32 samples at one place, and a row is one word: the
//! edge takes a division and an addition a row.
//!
//! A point is in where the contours wind around it, counted along a ray to its
//! right. An edge beside a cell on that side is met by every ray at its
//! height, whatever its slope, so a run of them is the height it starts at and
//! the one it ends at: a constant where it spans the cell, one upright edge
//! where it does not.

use std::ops::Range;

use glam::{DVec2, dvec2};

use crate::{
    error::{Error, Result},
    record::{
        clip_chain::ClipOp,
        clip_contour::{ClipContour, ClipContours, ContourEdge},
    },
};

/// The side of a tile that holds a coverage of its own a pixel. Every tile
/// starts at a multiple of it, so a pixel finds its place in a tile from its
/// position alone.
pub(crate) const TILE: u32 = 4;

/// The samples of a pixel across, and down.
const GRID: u32 = 8;

/// The samples of a tile across, and down: a row of them is one word.
const ROW: usize = (TILE * GRID) as usize;

/// How far the outer samples of a pixel lie inside it.
const INSET: f64 = 0.5 / GRID as f64;

/// The work of an edge in a tile on a contour, against 1 for one looked at
/// beside a cell.
const TILE_EDGE_WORK: usize = 32;

/// The most edges held at once, 128 MiB of them: a cell keeps the edges near
/// it while its halves are worked out, so many edges in one tile are held once
/// for every halving on the way to it.
const HELD_EDGES: usize = 1 << 22;

/// A rectangle of a mask and the coverage of its pixels. A pixel under no
/// tile is not covered.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub(crate) struct MaskTile {
    /// Its top left and bottom right corners: in pixels of the mask, and in the clip space of the texture
    /// where it is [`placed`](Self::placed) to be drawn.
    pub(crate) ends: [f32; 4],
    /// The coverage of a pixel `x` right and `y` down of a multiple of
    /// [`TILE`], as byte `x` of word `y`.
    pub(crate) coverage: [u32; 4],
}

const _: () = assert!(size_of::<MaskTile>() == 32);

impl MaskTile {
    /// The tile as it is drawn in a texture of `extent` texels that holds its mask from `at` on, a
    /// multiple of [`TILE`] both ways.
    pub(crate) fn placed(self, at: [u32; 2], extent: (u32, u32)) -> Self {
        let to_clip = 2.0 / dvec2(f64::from(extent.0), f64::from(extent.1));
        let place = |x: f32, y: f32| {
            let place = dvec2(f64::from(x), f64::from(y)) + dvec2(at[0].into(), at[1].into());
            let place = (place * to_clip - 1.0).as_vec2();
            [place.x, -place.y]
        };
        let [left, top, right, bottom] = self.ends;
        let ([left, top], [right, bottom]) = (place(left, top), place(right, bottom));
        Self {
            ends: [left, top, right, bottom],
            ..self
        }
    }

    pub(crate) const fn layout() -> wgpu::VertexBufferLayout<'static> {
        const ATTRIBUTES: &[wgpu::VertexAttribute] =
            &wgpu::vertex_attr_array![0 => Float32x4, 1 => Uint32x4];
        wgpu::VertexBufferLayout {
            array_stride: size_of::<Self>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: ATTRIBUTES,
        }
    }
}

/// The tiles of one mask, and the scratch they are found with. Reused from
/// mask to mask, so a warm frame allocates nothing.
#[derive(Debug, Default)]
pub(crate) struct MaskTiles {
    tiles: Vec<MaskTile>,
    /// Pixels in tiles covered whole.
    whole: usize,
    work: usize,
    /// The links that part the cells from the mask down to the one being cut.
    parting: Vec<Parting>,
    /// The edges those links name, those of the mask as a whole aside.
    edges: Vec<ContourEdge>,
}

/// A link whose contours part the pixels of a cell.
#[derive(Clone, Debug)]
struct Parting {
    link: usize,
    /// How often the edges left out of `edges` wind around every sample.
    winding: i32,
    /// Of the clip for a link of the mask as a whole, which stand first in
    /// [`MaskTiles::parting`], and of [`MaskTiles::edges`] for the others.
    edges: Range<usize>,
}

impl MaskTiles {
    /// Works out the mask of `extent` pixels, no more than 2^16 across, that
    /// `clip` leaves. Refuses more than `most` work, that of `clip` included,
    /// as soon as it is reached.
    pub(crate) fn resolve(
        &mut self,
        clip: &ClipContours,
        extent: (u32, u32),
        most: usize,
    ) -> Result<()> {
        self.clear();
        self.work = clip.work();
        self.parting.extend(
            clip.links()
                .iter()
                .enumerate()
                .map(|(link, contour)| Parting {
                    link,
                    winding: 0,
                    edges: contour.edges.clone(),
                }),
        );
        let links = 0..self.parting.len();
        Cutter {
            clip,
            most,
            out: self,
        }
        .cut(
            Cell {
                left: 0,
                top: 0,
                width: extent.0,
                height: extent.1,
            },
            links,
        )
    }

    /// No tile: a mask that covers nothing.
    pub(crate) fn clear(&mut self) {
        self.tiles.clear();
        self.whole = 0;
        self.work = 0;
        self.parting.clear();
        self.edges.clear();
    }

    pub(crate) fn tiles(&self) -> &[MaskTile] {
        &self.tiles
    }

    /// The work it took to find the tiles, that of the contours included.
    pub(crate) fn work(&self) -> usize {
        self.work
    }

    /// Whether each of the mask's `pixels` is covered whole.
    pub(crate) fn cover(&self, pixels: usize) -> bool {
        self.whole == pixels
    }

    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn capacity(&self) -> usize {
        self.tiles.capacity() + self.parting.capacity() + self.edges.capacity()
    }

    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn reserve(&mut self, tiles: usize) {
        self.tiles.reserve(tiles);
    }
}

/// Pixels of the mask, never empty.
#[derive(Clone, Copy)]
struct Cell {
    left: u32,
    top: u32,
    width: u32,
    height: u32,
}

impl Cell {
    /// The two halves across the longer side, which is longer than a tile, cut
    /// where a tile starts.
    fn halves(self) -> (Self, Self) {
        let half = |side: u32| (side / 2).next_multiple_of(TILE);
        if self.width >= self.height {
            let width = half(self.width);
            (
                Self { width, ..self },
                Self {
                    left: self.left + width,
                    width: self.width - width,
                    ..self
                },
            )
        } else {
            let height = half(self.height);
            (
                Self { height, ..self },
                Self {
                    top: self.top + height,
                    height: self.height - height,
                    ..self
                },
            )
        }
    }

    fn corner(self) -> DVec2 {
        dvec2(f64::from(self.left), f64::from(self.top))
    }

    fn size(self) -> DVec2 {
        dvec2(f64::from(self.width), f64::from(self.height))
    }

    /// The box of its samples.
    fn samples(self) -> SampleBox {
        SampleBox {
            low: self.corner() + INSET,
            high: self.corner() + self.size() - INSET,
        }
    }
}

/// The box from the first sample of a cell to its last.
#[derive(Clone, Copy)]
struct SampleBox {
    low: DVec2,
    high: DVec2,
}

/// Where an edge passes a box, for rays cast to the right of its points.
enum Passes {
    /// Above, below or to the left: no ray meets it.
    Clear,
    /// To the right: every ray at its height meets it.
    Beside,
    /// Through the box.
    Through,
}

impl SampleBox {
    fn passes(self, edge: ContourEdge) -> Passes {
        let ContourEdge { from, to } = edge;
        let (first, last) = (from.min(to), from.max(to));
        if last.y < self.low.y || first.y > self.high.y || last.x < self.low.x {
            return Passes::Clear;
        }
        if first.x > self.high.x {
            return Passes::Beside;
        }
        let run = to - from;
        let centre = self.low.midpoint(self.high);
        let reach = self.high - centre;
        let side = run.perp_dot(centre - from);
        if side.abs() <= run.x.abs() * reach.y + run.y.abs() * reach.x {
            Passes::Through
        } else if (side > 0.0) == (run.y > 0.0) {
            Passes::Beside
        } else {
            Passes::Clear
        }
    }

    /// How often `edge`, beside the box, winds around the box's top row.
    fn winding_at_top(self, edge: ContourEdge) -> i32 {
        i32::from(edge.from.y <= self.low.y) - i32::from(edge.to.y <= self.low.y)
    }
}

/// The edges to the right of a cell, folded into where their runs start and
/// end.
struct Beside {
    samples: SampleBox,
    winding: i32,
    /// The heights the open run starts and ends at.
    run: Option<(f64, f64)>,
}

impl Beside {
    /// Adds `edge` to the open run, or ends that run and starts one.
    fn extend(&mut self, edge: ContourEdge, edges: &mut Vec<ContourEdge>) {
        match &mut self.run {
            Some((_, end)) if *end == edge.from.y => *end = edge.to.y,
            _ => {
                self.end(edges);
                self.run = Some((edge.from.y, edge.to.y));
            }
        }
    }

    /// Ends the open run: a ray meets it when its height lies between the two
    /// ends, which is every ray of the cell, none, or one upright edge.
    fn end(&mut self, edges: &mut Vec<ContourEdge>) {
        let Some((from, to)) = self.run.take() else {
            return;
        };
        // Which samples an end lies below: none, some or all.
        let past = |y: f64| u8::from(y > self.samples.low.y) + u8::from(y > self.samples.high.y);
        match (past(from), past(to)) {
            (0, 0) | (2, 2) => {}
            (0, 2) => self.winding += 1,
            (2, 0) => self.winding -= 1,
            _ if from == to => {}
            _ => {
                let x = self.samples.high.x + 1.0;
                edges.push(ContourEdge {
                    from: dvec2(x, from),
                    to: dvec2(x, to),
                });
            }
        }
    }
}

/// What a link lets through of a cell's samples.
enum Passed {
    All,
    None,
    /// Its contours part them.
    Some,
}

/// One mask being cut.
struct Cutter<'a> {
    clip: &'a ClipContours,
    /// The size of a pixel in the clip space of the mask.
    most: usize,
    out: &'a mut MaskTiles,
}

impl Cutter<'_> {
    /// Works out `cell`, which `links` part, of [`MaskTiles::parting`].
    fn cut(&mut self, cell: Cell, links: Range<usize>) -> Result<()> {
        let (parting, edges) = (self.out.parting.len(), self.out.edges.len());
        let result = self.decide(cell, links);
        self.out.parting.truncate(parting);
        self.out.edges.truncate(edges);
        result
    }

    fn decide(&mut self, cell: Cell, links: Range<usize>) -> Result<()> {
        let samples = cell.samples();
        let first = self.out.parting.len();
        for at in links {
            if matches!(self.part(samples, at)?, Passed::None) {
                return Ok(());
            }
        }
        let links = first..self.out.parting.len();
        if links.is_empty() {
            self.out.whole += cell.width as usize * cell.height as usize;
            self.push(cell, [u32::MAX; 4]);
            return Ok(());
        }
        if cell.width.max(cell.height) > TILE {
            let (one, other) = cell.halves();
            self.cut(one, links.clone())?;
            return self.cut(other, links);
        }
        let edges = self.out.parting[links.clone()]
            .iter()
            .map(|parting| parting.edges.len());
        self.charge(edges.sum::<usize>() * TILE_EDGE_WORK)?;
        let sums = self.sums(cell, &self.out.parting[links]);
        if sums != [0; 4] {
            self.push(cell, sums.map(coverage));
        }
        Ok(())
    }

    fn charge(&mut self, work: usize) -> Result<()> {
        self.out.work = self.out.work.saturating_add(work);
        if self.out.work > self.most {
            return Err(Error::PreparedResourceLimit {
                resource: "clip mask work",
                requested: self.out.work,
                limit: self.most,
            });
        }
        Ok(())
    }

    /// Refuses `more` edges beside those held for the cells above, before the
    /// memory for them is asked for.
    fn hold(&self, more: usize) -> Result<()> {
        let requested = self.out.edges.len() + more;
        if requested > HELD_EDGES {
            return Err(Error::PreparedResourceLimit {
                resource: "clip mask edges",
                requested,
                limit: HELD_EDGES,
            });
        }
        Ok(())
    }

    /// What the link of [`MaskTiles::parting`] at `at`, which parts a cell,
    /// lets through of `samples`, those of a cell in it. A link that parts
    /// them too is added there with the edges near them.
    fn part(&mut self, samples: SampleBox, at: usize) -> Result<Passed> {
        let Parting {
            link,
            winding,
            ref edges,
        } = self.out.parting[at];
        let edges = edges.clone();
        self.charge(edges.len())?;
        // Each edge that is kept, and each run that is folded into one, was one here.
        self.hold(edges.len())?;
        let whole = at < self.clip.links().len();
        let near = &mut self.out.edges;
        let first = near.len();
        let mut beside = Beside {
            samples,
            winding,
            run: None,
        };
        let mut parts = false;
        for at in edges {
            let edge = if whole {
                self.clip.edges()[at]
            } else {
                near[at]
            };
            match samples.passes(edge) {
                Passes::Clear => {}
                Passes::Beside => beside.extend(edge, near),
                Passes::Through => {
                    beside.end(near);
                    near.push(edge);
                    parts = true;
                }
            }
        }
        beside.end(near);
        if parts {
            let edges = first..near.len();
            self.out.parting.push(Parting {
                link,
                winding: beside.winding,
                edges,
            });
            return Ok(Passed::Some);
        }
        // No edge parts the samples, so the contours wind around all of them
        // as they do around the top ones.
        let winding = near[first..].iter().fold(beside.winding, |winding, edge| {
            winding + samples.winding_at_top(*edge)
        });
        near.truncate(first);
        Ok(if self.clip.links()[link].passes(winding) {
            Passed::All
        } else {
            Passed::None
        })
    }

    /// The samples each pixel of a tile on a contour has let through, a byte
    /// a pixel and a word a row of pixels.
    fn sums(&self, cell: Cell, links: &[Parting]) -> [u32; 4] {
        if let [parting] = links
            && let [edge] = self.out.edges[parting.edges.clone()]
        {
            return sums_beside_edge(
                cell,
                &self.clip.links()[parting.link],
                parting.winding,
                edge,
            );
        }
        let mut passed = [u32::MAX; ROW];
        for parting in links {
            let edges = &self.out.edges[parting.edges.clone()];
            let link = &self.clip.links()[parting.link];
            let turns = parting.winding.unsigned_abs() as usize + edges.len();
            let inside = if link.even_odd {
                wind_by_bits::<1>(cell, link.hard, parting.winding, edges)
            } else if turns < 1 << 3 {
                wind_by_bits::<3>(cell, link.hard, parting.winding, edges)
            } else {
                wind_by_columns(cell, link.hard, parting.winding, edges)
            };
            let turned = match link.op {
                ClipOp::Intersect => 0,
                ClipOp::Difference => u32::MAX,
            };
            for (passed, inside) in passed.iter_mut().zip(inside) {
                *passed &= inside ^ turned;
            }
        }
        let mut sums = [0; 4];
        for (sum, rows) in sums
            .iter_mut()
            .zip(passed.as_chunks::<{ GRID as usize }>().0)
        {
            for row in rows {
                let pairs = row - ((row >> 1) & 0x5555_5555);
                let nibbles = (pairs & 0x3333_3333) + ((pairs >> 2) & 0x3333_3333);
                *sum += (nibbles + (nibbles >> 4)) & 0x0f0f_0f0f;
            }
        }
        sums
    }

    fn push(&mut self, cell: Cell, coverage: [u32; 4]) {
        let (first, last) = (
            cell.corner().as_vec2(),
            (cell.corner() + cell.size()).as_vec2(),
        );
        self.out.tiles.push(MaskTile {
            ends: [first.x, first.y, last.x, last.y],
            coverage,
        });
    }
}

/// The coverage of four pixels, a byte each, that let `sum` of their 64
/// samples through.
fn coverage(sum: u32) -> u32 {
    // Two pixels at a time, so that no product runs into the next.
    let share = |two: u32| ((two * 255 + 0x0020_0020) >> 6) & 0x00ff_00ff;
    share(sum & 0x00ff_00ff) | share((sum >> 8) & 0x00ff_00ff) << 8
}

/// The rows of a tile's samples between the ends of an edge, and how many
/// samples of each lie left of it.
struct Crossings {
    rows: Range<usize>,
    /// Where the edge crosses the first of `rows`, in samples from the right
    /// end of a row, and how far left it moves a row.
    back: f64,
    step: f64,
    /// The samples of a row.
    across: f64,
    /// The samples a row and a column stand for: 1, or [`GRID`] where a pixel
    /// is asked at its centre alone.
    wide: u32,
}

impl Crossings {
    fn of(edge: ContourEdge, cell: Cell, hard: bool) -> Self {
        let wide = if hard { GRID } else { 1 };
        // From pixels to samples, the first at 0.
        let grid = f64::from(GRID / wide);
        let place = |at: DVec2| (at - cell.corner()) * grid - 0.5;
        // Downwards whichever way the contour runs, so that two contours that
        // share an edge part a row at one place.
        let (from, to) = if edge.winding() > 0 {
            (place(edge.from), place(edge.to))
        } else {
            (place(edge.to), place(edge.from))
        };
        let height = f64::from(cell.height * GRID / wide);
        let row = |y: f64| y.clamp(0.0, height).ceil() as usize;
        let rows = row(from.y)..row(to.y);
        // Unused where the edge is level, which passes no row.
        let step = (from.x - to.x) / (to.y - from.y);
        let across = f64::from(TILE * GRID / wide);
        Self {
            back: across - from.x + (rows.start as f64 - from.y) * step,
            rows,
            step,
            across,
            wide,
        }
    }
}

impl Iterator for Crossings {
    /// The rows of samples, and how many samples of each lie left of the edge.
    type Item = (Range<usize>, u32);

    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        let row = self.rows.next()?;
        let right = self.back.clamp(0.0, self.across) as u32;
        self.back += self.step;
        let wide = self.wide as usize;
        let left = ROW as u32 - right * self.wide;
        Some((row * wide..(row + 1) * wide, left))
    }
}

/// Of the first `n` samples of a row, how many each of its four pixels holds.
const HELD: [u32; ROW + 1] = {
    let mut held = [0; ROW + 1];
    let mut n = 1;
    while n <= ROW {
        held[n] = held[n - 1] + (1 << ((n as u32 - 1) / GRID * 8));
        n += 1;
    }
    held
};

/// The samples `link` lets through in each pixel of `cell`, where `edge` is
/// all of it that parts them.
fn sums_beside_edge(cell: Cell, link: &ClipContour, winding: i32, edge: ContourEdge) -> [u32; 4] {
    let direction = edge.winding();
    let right = link.passes(winding);
    let whole = HELD[ROW] * GRID;
    let mut sums = [if right { whole } else { 0 }; 4];
    if link.passes(winding + direction) != right {
        for (rows, left) in Crossings::of(edge, cell, link.hard) {
            let sum = &mut sums[rows.start / GRID as usize];
            let held = HELD[left as usize] * rows.len() as u32;
            if right {
                *sum -= held;
            } else {
                *sum += held;
            }
        }
    }
    sums
}

/// The samples of `cell` that `edges` do not wind around a multiple of
/// `2^PLANES` times, a word a row: each adds to or takes from 32 counters at
/// once, whose bit `n` is in plane `n`. For a few edges, or the even-odd rule.
fn wind_by_bits<const PLANES: usize>(
    cell: Cell,
    hard: bool,
    winding: i32,
    edges: &[ContourEdge],
) -> [u32; ROW] {
    let mut planes: [[u32; ROW]; PLANES] =
        std::array::from_fn(|n| [if winding >> n & 1 != 0 { u32::MAX } else { 0 }; ROW]);
    for edge in edges {
        let mut carry = [0; ROW];
        for (rows, left) in Crossings::of(*edge, cell, hard) {
            // The first `left` samples, which may be all of them.
            carry[rows].fill(((1_u64 << left) - 1) as u32);
        }
        // Counting down borrows where counting up carries.
        let down = if edge.winding() > 0 { 0 } else { u32::MAX };
        for plane in &mut planes {
            for (bits, carry) in plane.iter_mut().zip(&mut carry) {
                let held = *bits;
                *bits = held ^ *carry;
                *carry &= held ^ down;
            }
        }
    }
    let mut inside = [0; ROW];
    for plane in planes {
        for (inside, bits) in inside.iter_mut().zip(plane) {
            *inside |= bits;
        }
    }
    inside
}

/// The samples of `cell` that `edges` wind around, a word a row. An edge is
/// noted once a row, at the column it crosses, and the columns are summed at
/// the end from the right: for many edges, whose turns no few bits hold.
fn wind_by_columns(cell: Cell, hard: bool, winding: i32, edges: &[ContourEdge]) -> [u32; ROW] {
    let mut turns = [[0; ROW]; ROW + 1];
    for edge in edges {
        let direction = edge.winding();
        for (rows, left) in Crossings::of(*edge, cell, hard) {
            for turn in &mut turns[left as usize][rows] {
                *turn += direction;
            }
        }
    }
    let mut windings = [winding; ROW];
    let mut inside = [0; ROW];
    for (column, turns) in turns[1..].iter().enumerate().rev() {
        for ((inside, winding), turn) in inside.iter_mut().zip(&mut windings).zip(turns) {
            *winding += turn;
            *inside |= u32::from(*winding != 0) << column;
        }
    }
    inside
}
