//! Areas that lie on the GPU, cut into triangles where they are made.

use std::ops::Range;

use flui_foundation::geometry::Rect;

use super::line_mesh::{LineMesh, LineMeshBuilder};

mod ears;
mod part;

use ears::{Ears, twice_the_area};
use part::Part;

/// Areas made once, on any thread, and drawn by
/// [`Canvas::draw_area_mesh`](crate::Canvas::draw_area_mesh) in a colour given at each draw.
///
/// An area is cut into triangles as it is added, so the thread that draws cuts nothing: the
/// renderer uploads the points and the triangles at their first draw and keeps them between frames,
/// under any transform and in any colour. It lets go of a mesh that nothing holds or that was not drawn
/// for some seconds.
///
/// ```
/// use flui_painting::{AreaMesh, Canvas, styling::Color};
///
/// let mut areas = AreaMesh::builder();
/// let lake = [[0.0, 0.0], [90.0, 10.0], [70.0, 80.0], [5.0, 60.0]];
/// let island = [[30.0, 30.0], [50.0, 30.0], [40.0, 45.0]];
/// areas.area(&[&lake[..], &island])?;
/// let mesh = areas.finish();
/// Canvas::new().draw_area_mesh(&mesh, Color::rgb(0x9C, 0xC4, 0xE4));
/// # Ok::<(), flui_painting::AreaMeshError>(())
/// ```
///
/// A clone is the same mesh; two meshes are equal where they are one mesh, whatever they hold.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AreaMesh(LineMesh);

impl AreaMesh {
    /// Collects the areas of a mesh.
    #[must_use]
    pub fn builder() -> AreaMeshBuilder {
        AreaMeshBuilder::default()
    }

    /// The rings of the areas, a mesh of its own to draw their borders by, which holds the
    /// [triangles](LineMesh::triangles) between them.
    #[must_use]
    pub const fn outline(&self) -> &LineMesh {
        &self.0
    }

    /// The box of the areas; empty for a mesh of none.
    #[must_use]
    pub fn bounds(&self) -> Rect<f64> {
        self.0.bounds()
    }

    /// Whether the mesh has no area.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// The bytes it takes in memory, and once more on the GPU while it is drawn.
    #[must_use]
    pub fn size_bytes(&self) -> usize {
        self.0.size_bytes()
    }
}

/// Why an area is not in an [`AreaMesh`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum AreaMeshError {
    /// A coordinate is not a number or stands past [`LineMesh::REACH`].
    #[error(
        "a point of an area is not a number or stands past {}",
        LineMesh::REACH
    )]
    PointOutOfReach,
    /// With it the mesh would take more than [`LineMesh::MAX_POINTS`] points.
    #[error("the areas of a mesh take more than {} points", LineMesh::MAX_POINTS)]
    TooManyPoints,
    /// It takes too long to cut, or those before it took the time there is for a mesh.
    #[error("an area takes too long to cut into triangles")]
    TooTangled,
}

/// Collects the areas of an [`AreaMesh`].
#[derive(Debug)]
pub struct AreaMeshBuilder {
    rings: LineMeshBuilder,
    triangles: Vec<u32>,
    ears: Ears,
    /// How many are left of [`Self::STEPS`].
    steps: u32,
    /// What the areas are cut to.
    part: Option<Part>,
    /// The points of the area being added, ring after ring, and where each ring is among them.
    points: Vec<[f32; 2]>,
    ranges: Vec<Range<usize>>,
    /// Where each of the points is in the mesh.
    places: Vec<u32>,
    room: Vec<[f32; 2]>,
}

impl Default for AreaMeshBuilder {
    fn default() -> Self {
        Self {
            rings: LineMeshBuilder::default(),
            triangles: Vec::new(),
            ears: Ears::default(),
            steps: Self::STEPS,
            part: None,
            points: Vec::new(),
            ranges: Vec::new(),
            places: Vec::new(),
            room: Vec::new(),
        }
    }
}

impl AreaMeshBuilder {
    /// The steps all areas of a mesh may be cut in. The 126 000 points of the land of a tile of
    /// a map take a sixth of them; a comb of 2^16 long teeth would take ten times as many, half a
    /// second.
    const STEPS: u32 = 1 << 23;

    /// The most of them one area takes: a little more than a sea with five hundred rocks does, and
    /// ten times the most tangled area of ten such tiles.
    const STEPS_OF_ONE: u32 = Self::STEPS / 4;

    /// Cuts the areas added from here on to `part`, for a picture of many meshes side by side, as the
    /// tiles of a map are. What lies past it is not in the mesh, and an area that goes on in the next
    /// one has no edge between them: along a side of `part` no line is in the
    /// [outline](AreaMesh::outline). Past it no pixel is coloured whose middle is further than half a
    /// pixel away.
    #[must_use = "the builder returns the updated builder"]
    pub fn within(mut self, part: Rect<f64>) -> Self {
        self.part = Some(Part::new(part));
        self
    }

    /// Adds the area inside the first of `rings` and outside the others, the holes in it. A ring goes
    /// back to its first point, which may stand at its end as well, and goes round either way. One that
    /// has no area adds nothing, and a hole without one cuts nothing: a flat ring, and one that crosses
    /// itself into two halves of one size, whose areas cancel.
    ///
    /// A hole lies in the outer ring and beside the others. One that begins outside is left out; one
    /// that crosses another ring, and a ring that crosses itself, is filled in some way near the place,
    /// as data of maps has them.
    ///
    /// # Errors
    ///
    /// [`AreaMeshError`], each kind for its reason. The area is not in the mesh then, and what was added
    /// before it is.
    pub fn area<R: AsRef<[[f32; 2]]>>(&mut self, rings: &[R]) -> Result<(), AreaMeshError> {
        self.collect(rings)?;
        if self.ranges.is_empty() {
            return Ok(());
        }
        // A mark before each ring and one after the last, a copy of a point before it and two after;
        // of a ring that is cut a mark in place of each side.
        let taken = self.points.len() + self.ranges.len() * 5 + self.cut_sides();
        if self.rings.len() + taken > LineMesh::MAX_POINTS {
            return Err(AreaMeshError::TooManyPoints);
        }
        let cut = self.triangles.len();
        let rings = (self.ranges.iter()).map(|it| (it.start as u32, &self.points[it.clone()]));
        let given = self.steps.min(Self::STEPS_OF_ONE);
        let mut left = given;
        let done = self.ears.cut(rings, &mut left, &mut self.triangles);
        self.steps -= given - left;
        if done.is_err() {
            self.triangles.truncate(cut);
            return Err(AreaMeshError::TooTangled);
        }
        if self.triangles.len() > cut {
            (self.ranges).retain(|range| !self.ears.is_outside(range.start as u32));
            self.outline();
            for corner in &mut self.triangles[cut..] {
                *corner = self.places[*corner as usize];
            }
        }
        Ok(())
    }

    /// The mesh of the areas added, which leaves the builder with none.
    pub fn finish(&mut self) -> AreaMesh {
        self.steps = Self::STEPS;
        let triangles = std::mem::take(&mut self.triangles);
        AreaMesh(self.rings.finish_with(triangles))
    }

    /// How many sides of the area being added go along a side of [`Self::part`].
    fn cut_sides(&self) -> usize {
        let Some(part) = self.part else { return 0 };
        let rings = self.ranges.iter().map(|range| &self.points[range.clone()]);
        rings.map(|ring| sides_along(part, ring).count()).sum()
    }

    /// Puts the rings of the area into the mesh, and where each point went into [`Self::places`].
    fn outline(&mut self) {
        self.places.clear();
        for range in &self.ranges {
            let ring = &self.points[range.clone()];
            // Past those of a hole that was left out.
            self.places.resize(range.start, 0);
            let cut = self
                .part
                .and_then(|part| Some((part, sides_along(part, ring).next()?)));
            let Some((part, side)) = cut else {
                self.rings.ring(ring.iter().copied());
                // Two copies and a mark stand after the last.
                let first = self.rings.len() - ring.len() - 3;
                (self.places).extend((first..first + ring.len()).map(|at| at as u32));
                continue;
            };
            // It begins after a side that is left out, so that no line goes over its end.
            let next = |at: usize| (at + 1) % ring.len();
            let begins = next(side);
            self.places.resize(range.end, 0);
            let mut at = begins;
            loop {
                let is_last = part.has_side(ring[at], ring[next(at)]);
                self.places[range.start + at] = self.rings.piece(ring[at], is_last);
                at = next(at);
                if at == begins {
                    break;
                }
            }
        }
    }

    /// Puts those of `rings` that have an area into [`Self::points`] as [`LineMeshBuilder::ring`]
    /// has them: no point where the one before it stands, and the first not again at the end. Nothing
    /// where the outer one has none.
    fn collect<R: AsRef<[[f32; 2]]>>(&mut self, rings: &[R]) -> Result<(), AreaMeshError> {
        self.points.clear();
        self.ranges.clear();
        for (at, ring) in rings.iter().enumerate() {
            let first = self.points.len();
            for &point in ring.as_ref() {
                if !point.iter().all(|at| at.abs() <= LineMesh::REACH) {
                    self.ranges.clear();
                    return Err(AreaMeshError::PointOutOfReach);
                }
                self.points.push(point);
            }
            dedup_ring(&mut self.points, first);
            if let Some(part) = self.part {
                part.cut(&mut self.points, first, &mut self.room);
                // A corner of the box may be cut out twice.
                dedup_ring(&mut self.points, first);
            }
            let range = first..self.points.len();
            if range.len() >= 3 && twice_the_area(&self.points[range.clone()]) != 0.0 {
                self.ranges.push(range);
            } else if at == 0 {
                return Ok(());
            } else {
                self.points.truncate(first);
            }
        }
        Ok(())
    }
}

/// Which points of `ring` begin a side that goes along one of `part`.
fn sides_along(part: Part, ring: &[[f32; 2]]) -> impl Iterator<Item = usize> {
    let ends = ring.iter().zip(ring.iter().cycle().skip(1));
    (ends.enumerate())
        .filter(move |(_, (a, b))| part.has_side(**a, **b))
        .map(|(at, _)| at)
}

/// Leaves out of the ring in `points` from `first` on each point where the one before it stands.
fn dedup_ring(points: &mut Vec<[f32; 2]>, first: usize) {
    let mut kept = first;
    for at in first..points.len() {
        if kept == first || points[kept - 1] != points[at] {
            points[kept] = points[at];
            kept += 1;
        }
    }
    while kept > first + 1 && points[kept - 1] == points[first] {
        kept -= 1;
    }
    points.truncate(kept);
}
