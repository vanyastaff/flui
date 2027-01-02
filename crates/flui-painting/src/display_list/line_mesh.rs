//! Polylines that lie on the GPU, and the width and the pattern they are drawn in.

use std::sync::{Arc, OnceLock};

use flui_foundation::geometry::Rect;

/// Polylines made once, on any thread, and drawn by
/// [`Canvas::draw_line_mesh`](crate::Canvas::draw_line_mesh) in a width and a colour given at each draw.
///
/// The renderer uploads the points at their first draw and keeps them between frames, so one that
/// draws a hundred thousand segments in another width or under another transform sends none of
/// them again. It lets go of a mesh that nothing holds or that was not drawn for some seconds. A
/// [`Path`](crate::paint::Path) is cut anew for each width.
///
/// Joins and ends are round. An end that the transform puts a million physical pixels off the screen
/// is placed to a few hundredths of a pixel, and one ten million off to half of one.
///
/// ```
/// use flui_painting::{Canvas, LineMesh, LineWidth, styling::Color};
///
/// let mesh = LineMesh::builder()
///     .line([[0.0, 0.0], [40.0, 10.0], [80.0, 0.0]])
///     .ring([[10.0, 20.0], [30.0, 20.0], [20.0, 40.0]])
///     .finish()?;
/// let mut canvas = Canvas::new();
/// canvas.draw_line_mesh(&mesh, LineWidth::Local(5.0), Color::BLACK);
/// canvas.draw_line_mesh(&mesh, LineWidth::Local(3.0), Color::WHITE);
/// # Ok::<(), flui_painting::LineMeshError>(())
/// ```
///
/// A clone is the same mesh; two meshes are equal where they are one
/// mesh, whatever their points.
#[derive(Clone)]
pub struct LineMesh(Arc<Lines>);

struct Lines {
    points: Box<[[f32; 2]]>,
    /// The triangles of the area the lines go around, of an [`AreaMesh`](super::AreaMesh) alone.
    triangles: Box<[u32]>,
    bounds: Rect<f64>,
    /// How far along its line each of the points is, and how long that line is; there once a pattern
    /// was asked for.
    lengths: OnceLock<Box<[[f32; 2]]>>,
}

impl LineMesh {
    /// What stands between two lines in [`Self::points`], and before the first and after the
    /// last one.
    pub const BREAK: [f32; 2] = [f32::MAX, 0.0];

    /// What stands in place of [`Self::BREAK`] before and after the points of a ring: the segment
    /// beside it is there for its neighbours to see, and is drawn by none.
    pub const RING_BREAK: [f32; 2] = [f32::MAX, 1.0];

    /// The coordinates past which no point may stand, on either side of zero.
    pub const REACH: f32 = 1e9;

    /// What a side of [`Self::bounds`] has at the least.
    const THINNEST: f64 = 1.0 / 1024.0;

    /// The most points a mesh may hold, breaks included.
    pub const MAX_POINTS: usize = 1 << 20;

    /// The mesh of `points` with their marks, whose box is `around`, and of `triangles` between them.
    fn new(points: Vec<[f32; 2]>, around: Option<[f32; 4]>, triangles: Vec<u32>) -> Self {
        let bounds = around.map_or(Rect::ZERO, |around| {
            let [left, top, right, bottom] = around.map(f64::from);
            Rect::from_ltrb(
                left,
                top,
                right.max(left + Self::THINNEST),
                bottom.max(top + Self::THINNEST),
            )
        });
        Self(Arc::new(Lines {
            points: points.into_boxed_slice(),
            triangles: triangles.into_boxed_slice(),
            bounds,
            lengths: OnceLock::new(),
        }))
    }

    /// Collects the lines of a mesh.
    #[must_use]
    pub fn builder() -> LineMeshBuilder {
        LineMeshBuilder::default()
    }

    /// The points as the renderer takes them: four in a row are the two ends of a segment, second
    /// and third, between the points before and after it. The segment is drawn where neither end
    /// is a break and neither neighbour a [`Self::RING_BREAK`].
    #[must_use]
    pub fn points(&self) -> &[[f32; 2]] {
        &self.0.points
    }

    /// Which of [`Self::points`] are the corners of the triangles that fill what the lines go around,
    /// three each: there are some where the mesh is the [outline](super::AreaMesh::outline) of an
    /// [`AreaMesh`](super::AreaMesh), and none for any other.
    #[must_use]
    pub fn triangles(&self) -> &[u32] {
        &self.0.triangles
    }

    /// The box of the points, without the width; empty for a mesh of no line, and for no other: the
    /// box around a flat line or a dot is a thousandth thick, so what reads a box without an area as
    /// nothing reads no line so.
    #[must_use]
    pub fn bounds(&self) -> Rect<f64> {
        self.0.bounds
    }

    /// Whether the mesh has no line.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.points.is_empty()
    }

    /// For each of [`Self::points`] how far along its line it stands, and how long that line is; zeros
    /// for a mark. A [`LinePattern`] is laid by them. They are measured at the first call, which may be on
    /// the thread that made the mesh, ahead of the first draw.
    #[must_use]
    pub fn lengths(&self) -> &[[f32; 2]] {
        self.0.lengths.get_or_init(|| {
            let is_mark = |point: &[f32; 2]| point[0] == f32::MAX;
            let mut lengths = Vec::with_capacity(self.0.points.len());
            for run in self.0.points.chunk_by(|a, b| !is_mark(a) && !is_mark(b)) {
                if is_mark(&run[0]) {
                    lengths.push([0.0; 2]);
                    continue;
                }
                let is_ring = (lengths.len().checked_sub(1))
                    .is_some_and(|before| self.0.points[before] == Self::RING_BREAK);
                measure(run, is_ring, &mut lengths);
            }
            lengths.into_boxed_slice()
        })
    }

    /// The bytes it takes in memory, and once more on the GPU while it is drawn: more once a pattern was
    /// drawn along it.
    #[must_use]
    pub fn size_bytes(&self) -> usize {
        let lengths = (self.0.lengths.get()).map_or(0, |lengths| size_of_val(&**lengths));
        size_of_val(&*self.0.points) + size_of_val(&*self.0.triangles) + lengths
    }

    /// Which mesh this is, among those that are held.
    #[must_use]
    pub fn address(&self) -> usize {
        Arc::as_ptr(&self.0).addr()
    }

    /// The mesh without a hold on it.
    #[must_use]
    pub fn downgrade(&self) -> WeakLineMesh {
        WeakLineMesh(Arc::downgrade(&self.0))
    }
}

/// Adds how far along their line the points of `run` stand, and how long the line is. A ring is measured
/// from its second entry, since the first is its last point, to the one before the last, which is where it
/// began.
fn measure(run: &[[f32; 2]], is_ring: bool, lengths: &mut Vec<[f32; 2]>) {
    let step = |pair: &[[f32; 2]]| {
        let [dx, dy] = [0, 1].map(|axis| f64::from(pair[1][axis]) - f64::from(pair[0][axis]));
        dx.hypot(dy)
    };
    let outside = usize::from(is_ring);
    let line = &run[outside..run.len() - outside];
    let long = line.windows(2).map(step).sum::<f64>();
    // Counted down before the first point of a ring, and past the length after its last.
    let mut at = if is_ring { -step(&run[..2]) } else { 0.0 };
    lengths.push([at as f32, long as f32]);
    for pair in run.windows(2) {
        at += step(pair);
        lengths.push([at as f32, long as f32]);
    }
}

impl std::fmt::Debug for LineMesh {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LineMesh")
            .field("points", &self.0.points.len())
            .field("bounds", &self.0.bounds)
            .finish_non_exhaustive()
    }
}

impl PartialEq for LineMesh {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for LineMesh {}

/// A [`LineMesh`] as a cache names it: it does not keep the points, and while it stands no other
/// mesh takes the [`address`](LineMesh::address) of the one it names.
#[derive(Clone)]
pub struct WeakLineMesh(std::sync::Weak<Lines>);

impl WeakLineMesh {
    /// Whether nothing holds the mesh any more.
    #[must_use]
    pub fn is_gone(&self) -> bool {
        self.0.strong_count() == 0
    }

    /// The mesh, while something holds it.
    #[must_use]
    pub fn upgrade(&self) -> Option<LineMesh> {
        self.0.upgrade().map(LineMesh)
    }
}

impl std::fmt::Debug for WeakLineMesh {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WeakLineMesh")
            .field("is_gone", &self.is_gone())
            .finish_non_exhaustive()
    }
}

/// Why a [`LineMesh`] was not made.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum LineMeshError {
    /// A coordinate is not a number or stands past [`LineMesh::REACH`].
    #[error(
        "a point of a line mesh is not a number or stands past {}",
        LineMesh::REACH
    )]
    PointOutOfReach,
    /// The lines take more than [`LineMesh::MAX_POINTS`] points.
    #[error("a line mesh takes more than {} points", LineMesh::MAX_POINTS)]
    TooManyPoints,
}

/// Collects the lines of a [`LineMesh`].
#[derive(Clone, Debug, Default)]
pub struct LineMeshBuilder {
    points: Vec<[f32; 2]>,
    /// Left, top, right and bottom of the points; none before the first.
    around: Option<[f32; 4]>,
    /// The first refusal, which [`Self::finish`] answers with.
    refused: Option<LineMeshError>,
}

impl LineMeshBuilder {
    /// Adds the line through `points`, with round ends. One point is a dot; none adds nothing.
    pub fn line(&mut self, points: impl IntoIterator<Item = [f32; 2]>) -> &mut Self {
        let Some((first, count)) = self.begin(LineMesh::BREAK, points) else {
            return self;
        };
        if count == 1 {
            self.points.push(self.points[first]);
        }
        self.points.push(LineMesh::BREAK);
        self
    }

    /// Adds the line through `points` and back to the first of them, which may stand at the end as
    /// well. Fewer than three points are a [`Self::line`].
    pub fn ring(&mut self, points: impl IntoIterator<Item = [f32; 2]>) -> &mut Self {
        let before = self.points.len();
        let Some((mut first, mut count)) = self.begin(LineMesh::RING_BREAK, points) else {
            return self;
        };
        if count > 1 && self.points[first] == self.points[first + count - 1] {
            self.points.truncate(first + count - 1);
            count -= 1;
        }
        if count < 3 {
            let open: smallvec::SmallVec<[[f32; 2]; 2]> = self.points[first..].into();
            self.points.truncate(before);
            return self.line(open);
        }
        // The last point stands before the first and the first two after the last, so that each
        // segment has both its neighbours beside it.
        self.points.insert(first, self.points[first + count - 1]);
        first += 1;
        self.points.extend_from_within(first..first + 2);
        self.points.push(LineMesh::RING_BREAK);
        self
    }

    /// Adds `point` to a line that is put together piece by piece, which ends with it where
    /// `is_last`, and answers where it is among the points. A line of one point is not drawn. The
    /// caller ends the last line, and asks for nothing else before.
    pub(super) fn piece(&mut self, point: [f32; 2], is_last: bool) -> u32 {
        if self.points.is_empty() || self.points.last() == Some(&LineMesh::RING_BREAK) {
            self.points.push(LineMesh::BREAK);
        }
        let at = self.points.len() as u32;
        self.points.push(point);
        self.reach(point);
        if is_last {
            self.points.push(LineMesh::BREAK);
        }
        at
    }

    /// Puts `point` into the box of the points.
    fn reach(&mut self, [x, y]: [f32; 2]) {
        let [left, top, right, bottom] = self.around.unwrap_or([x, y, x, y]);
        self.around = Some([left.min(x), top.min(y), right.max(x), bottom.max(y)]);
    }

    /// How many points there are, with the marks and copies between them.
    pub(super) const fn len(&self) -> usize {
        self.points.len()
    }

    /// The mesh of the lines added, none of them refused, and of `triangles` between their points,
    /// which leaves the builder with none.
    pub(super) fn finish_with(&mut self, triangles: Vec<u32>) -> LineMesh {
        let Self { points, around, .. } = std::mem::take(self);
        LineMesh::new(points, around, triangles)
    }

    /// The mesh of the lines added, which leaves the builder with none.
    ///
    /// # Errors
    ///
    /// The first point that is out of [`LineMesh::REACH`], or more than
    /// [`LineMesh::MAX_POINTS`] of them.
    pub fn finish(&mut self) -> Result<LineMesh, LineMeshError> {
        let Self {
            points,
            around,
            refused,
        } = std::mem::take(self);
        if let Some(refused) = refused {
            return Err(refused);
        }
        if points.len() > LineMesh::MAX_POINTS {
            return Err(LineMeshError::TooManyPoints);
        }
        Ok(LineMesh::new(points, around, Vec::new()))
    }

    /// Puts `points` after `mark`, each that stands where the one before it does left out, and
    /// answers where the first is and how many there are. `None` where there is none, or one was
    /// refused; nothing was added then, nor where the caller's iterator panics.
    fn begin(
        &mut self,
        mark: [f32; 2],
        points: impl IntoIterator<Item = [f32; 2]>,
    ) -> Option<(usize, usize)> {
        if self.refused.is_some() {
            return None;
        }
        let mut line_addition = LineAddition {
            before: self.points.len(),
            around: self.around,
            is_kept: false,
            lines: self,
        };
        let lines = &mut *line_addition.lines;
        if lines.points.last() != Some(&mark) {
            lines.points.push(mark);
        }
        let first = lines.points.len();
        for point in points {
            if lines.points.len() > LineMesh::MAX_POINTS {
                lines.refused = Some(LineMeshError::TooManyPoints);
            } else if !point.iter().all(|at| at.abs() <= LineMesh::REACH) {
                lines.refused = Some(LineMeshError::PointOutOfReach);
            }
            if lines.refused.is_some() {
                break;
            }
            // The mark before the first is no point of the plane.
            if lines.points.last() == Some(&point) {
                continue;
            }
            lines.points.push(point);
            lines.reach(point);
        }
        let count = lines.points.len() - first;
        line_addition.is_kept = count > 0 && line_addition.lines.refused.is_none();
        line_addition.is_kept.then_some((first, count))
    }
}

/// The points one line is adding. It takes them back as it drops, by a panic of the caller's
/// iterator too, unless they are kept.
struct LineAddition<'lines> {
    lines: &'lines mut LineMeshBuilder,
    before: usize,
    around: Option<[f32; 4]>,
    is_kept: bool,
}

impl Drop for LineAddition<'_> {
    fn drop(&mut self) {
        if !self.is_kept {
            self.lines.points.truncate(self.before);
            self.lines.around = self.around;
        }
    }
}

/// How wide [`Canvas::draw_line_mesh`](crate::Canvas::draw_line_mesh) draws its lines.
///
/// A line narrower than a physical pixel is drawn a pixel wide and as much fainter, so it fades as
/// it narrows, and one of no width or less is not drawn.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum LineWidth {
    /// In units of the canvas, so it scales with the drawing. A transform that stretches one axis
    /// more than the other scales it by the lesser of the two, whatever way a line goes.
    Local(f64),
    /// In physical pixels, whatever the transform; none under one that leaves the plane no area.
    Physical(f64),
    /// In physical pixels, by the scale the drawing is shown at.
    PhysicalByScale(WidthStops),
}

impl LineWidth {
    /// Lines this wide, drawn by `pattern`.
    #[must_use]
    pub const fn patterned(self, pattern: LinePattern) -> LineStroke {
        LineStroke {
            width: self,
            pattern: Some(pattern),
        }
    }

    /// The width in physical pixels where the drawing is shown at `scale`: of a transform that
    /// stretches one axis more than the other, the lesser of the two scales, so that no line is
    /// drawn past what [`Self::local_reach`] says of it.
    #[must_use]
    pub fn physical(&self, scale: f64) -> f64 {
        match self {
            Self::Local(width) => width * scale,
            Self::Physical(width) => *width,
            Self::PhysicalByScale(stops) => stops.at(scale),
        }
        .max(0.0)
    }

    /// How far past the lines they are drawn in units of the canvas.
    #[must_use]
    pub fn local_reach(&self) -> f64 {
        match self {
            Self::Local(width) => width.max(0.0) / 2.0,
            Self::Physical(_) | Self::PhysicalByScale(_) => 0.0,
        }
    }

    /// How far past the lines they are drawn in physical pixels, at any scale; of a width that is
    /// one of the screen at least the half pixel that a narrower line is drawn at.
    #[must_use]
    pub fn physical_reach(&self) -> f64 {
        match self {
            Self::Local(_) => 0.0,
            Self::Physical(width) => (width / 2.0).max(0.5),
            Self::PhysicalByScale(stops) => (stops.widest() / 2.0).max(0.5),
        }
    }

    /// Whether nothing is drawn in it, at any scale.
    pub(crate) fn is_none(&self) -> bool {
        match self {
            Self::Local(width) | Self::Physical(width) => *width <= 0.0,
            Self::PhysicalByScale(stops) => stops.widest() <= 0.0,
        }
    }

    pub(crate) fn is_finite(&self) -> bool {
        match self {
            Self::Local(width) | Self::Physical(width) => width.is_finite(),
            // Checked when they were made.
            Self::PhysicalByScale(_) => true,
        }
    }
}

/// Widths of a line by the scale it is shown at, for [`LineWidth::PhysicalByScale`]: a road of a map
/// that is a hair in a country and a band in a street.
///
/// Between two stops the width changes evenly with each doubling of the scale; past the first and the
/// last it stays as they have it.
#[derive(Clone, Debug, PartialEq)]
pub struct WidthStops(Arc<[(f64, f64)]>);

impl WidthStops {
    /// The widths `stops`, each a scale and the width in physical pixels there, by rising scale.
    ///
    /// # Errors
    ///
    /// There is no stop, or the first that is not one: its scale is not above that of the one before
    /// it and above zero, or its width is below zero, or either is not finite.
    pub fn try_new(stops: impl IntoIterator<Item = (f64, f64)>) -> Result<Self, WidthStopsError> {
        let stops: Arc<[(f64, f64)]> = stops.into_iter().collect();
        let mut below = 0.0;
        for (at, &(scale, width)) in stops.iter().enumerate() {
            if !(scale > below && scale.is_finite()) {
                return Err(WidthStopsError::ScaleOutOfOrder(at));
            }
            if !(width >= 0.0 && width.is_finite()) {
                return Err(WidthStopsError::NotAWidth(at));
            }
            below = scale;
        }
        if stops.is_empty() {
            return Err(WidthStopsError::NoStop);
        }
        Ok(Self(stops))
    }

    /// The width at `scale`.
    #[must_use]
    pub fn at(&self, scale: f64) -> f64 {
        let after = self.0.partition_point(|&(stop, _)| stop <= scale);
        let Some(&(from, narrow)) = after.checked_sub(1).and_then(|before| self.0.get(before))
        else {
            return self.0[0].1;
        };
        let Some(&(to, wide)) = self.0.get(after) else {
            return narrow;
        };
        narrow + (wide - narrow) * (scale / from).log2() / (to / from).log2()
    }

    /// The stops, by rising scale.
    pub(crate) fn stops(&self) -> &[(f64, f64)] {
        &self.0
    }

    fn widest(&self) -> f64 {
        self.0.iter().fold(0.0, |widest, stop| stop.1.max(widest))
    }
}

/// Why [`WidthStops`] were not made.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum WidthStopsError {
    /// There is no stop.
    #[error("no stop of a width by the scale")]
    NoStop,
    /// The scale of the stop with this index is not above the one before it, not above zero or not
    /// finite.
    #[error("the scale of stop {0} is not a number above that of the stop before it and zero")]
    ScaleOutOfOrder(usize),
    /// The width of the stop with this index is below zero or not finite.
    #[error("the width of stop {0} is not a number of pixels")]
    NotAWidth(usize),
}

/// How [`Canvas::draw_line_mesh`](crate::Canvas::draw_line_mesh) draws its lines: how wide, and whole or
/// by a pattern. A [`LineWidth`] alone is a whole line.
///
/// ```
/// use flui_painting::{Canvas, LineMesh, LinePattern, LineWidth, styling::Color};
///
/// let path = LineMesh::builder().line([[0.0, 0.0], [90.0, 0.0]]).finish()?;
/// let mut canvas = Canvas::new();
/// canvas.draw_line_mesh(
///     &path,
///     LineWidth::Physical(2.0).patterned(LinePattern::dashes(4.0, 2.0)?),
///     Color::BLACK,
/// );
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct LineStroke {
    /// How wide the lines are.
    pub width: LineWidth,
    /// What is drawn along them, or none for whole lines.
    pub pattern: Option<LinePattern>,
}

impl From<LineWidth> for LineStroke {
    fn from(width: LineWidth) -> Self {
        Self {
            width,
            pattern: None,
        }
    }
}

/// What is drawn again and again along a line in place of the whole of it.
///
/// Its lengths are in widths of the line, and one narrower than a physical pixel counts as a pixel wide.
/// They are lengths on the screen, so the drawing scaled up shows more of the pattern and not a longer
/// one; under a transform that stretches one axis more than the other they are those of the lesser scale.
///
/// A line holds a whole number of patterns, each longer or shorter than asked by as much as that takes. It
/// begins and ends in the middle of a dash, so the pieces of one cut in two, as at the edge of a tile, meet in a
/// whole dash, and a ring closes. A line shorter than half a pattern is a whole line of
/// dashes, or has no arrow.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LinePattern {
    every: f64,
    mark: LineMark,
}

/// What a [`LinePattern`] repeats.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub enum LineMark {
    /// A piece of the line this many widths long, cut square.
    Dash(f64),
    /// An arrow the way the line goes, as high as the line is wide and twice as long.
    Arrow,
    /// An arrow the other way.
    ArrowBack,
}

impl LinePattern {
    /// The least [`Self::every`] of arrows: they are 2 widths long, and a line that holds one is half of this at
    /// the least.
    pub const CLOSEST_ARROWS: f64 = 4.0;

    /// Pieces of the line `on` widths long, with `off` widths of nothing between them.
    ///
    /// # Errors
    ///
    /// Either is not a finite number above zero.
    pub fn dashes(on: f64, off: f64) -> Result<Self, LinePatternError> {
        let is_length = |length: f64| length > 0.0 && length.is_finite();
        if !is_length(on) || !is_length(off) || !(on + off).is_finite() {
            return Err(LinePatternError);
        }
        Ok(Self {
            every: on + off,
            mark: LineMark::Dash(on),
        })
    }

    /// Arrows the way the line goes, `every` so many widths, the first and the last half as far from the
    /// ends.
    ///
    /// # Errors
    ///
    /// They would stand closer than [`Self::CLOSEST_ARROWS`], or `every` is not finite.
    pub fn arrows(every: f64) -> Result<Self, LinePatternError> {
        if !(every >= Self::CLOSEST_ARROWS && every.is_finite()) {
            return Err(LinePatternError);
        }
        Ok(Self {
            every,
            mark: LineMark::Arrow,
        })
    }

    /// The pattern of a line that goes the other way: its arrows point back, and dashes are the same.
    #[must_use]
    pub const fn backwards(mut self) -> Self {
        self.mark = match self.mark {
            LineMark::Arrow => LineMark::ArrowBack,
            LineMark::ArrowBack => LineMark::Arrow,
            LineMark::Dash(on) => LineMark::Dash(on),
        };
        self
    }

    /// How many widths of the line there are from one mark to the next.
    #[must_use]
    pub const fn every(&self) -> f64 {
        self.every
    }

    /// What is repeated.
    #[must_use]
    pub const fn mark(&self) -> LineMark {
        self.mark
    }
}

/// Why a [`LinePattern`] was not made.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("a length of a line's pattern is not finite, not above zero, or too short for its arrows")]
#[non_exhaustive]
pub struct LinePatternError;

/// Lines and how [`DrawOp::LineMesh`](super::DrawOp::LineMesh) draws them.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct DrawnLines {
    /// The lines.
    pub mesh: LineMesh,
    /// How they are drawn.
    pub stroke: LineStroke,
}

impl DrawnLines {
    /// `mesh` drawn by `stroke`.
    #[must_use]
    pub fn new(mesh: LineMesh, stroke: impl Into<LineStroke>) -> Self {
        Self {
            mesh,
            stroke: stroke.into(),
        }
    }
}
