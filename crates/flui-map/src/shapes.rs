//! What an application draws on a map: routes, areas and a great many dots.
//!
//! The form of a shape is made once and lies on the GPU ([`MapGeometry`]); how it is drawn is said anew as
//! often as the application likes ([`MapShape`]), and sends none of it again. They lie over the ground and
//! under the names (ADR-0632).

use std::any::Any;
use std::cell::{Cell, RefCell};
use std::fmt;
use std::ops::RangeInclusive;
use std::rc::Rc;
use std::sync::Arc;

use flui_sdk::foundation::{ChangeNotifier, Listenable};
use flui_sdk::geometry::Offset;
use flui_sdk::painting::styling::Color;
use flui_sdk::painting::{
    AreaMesh, AreaMeshError, Canvas, CustomPaintContext, CustomPainter, LineMesh, LineMeshError,
    LinePattern,
};

use crate::geo::{GeoPoint, World};
use crate::sheet::{Sheet, line_width};
use crate::style::ByZoom;

/// The side of the world in the numbers of a geometry: a place is told to a few centimetres from the first
/// one, and to a few metres on the other side of the earth.
const SIDE: f64 = (1_u32 << 24) as f64;
/// The zoom at which the world is as wide.
const OWN_ZOOM: f64 = 16.0;

/// Why a [`MapGeometry`] was not made.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum MapGeometryError {
    /// It has more points than one geometry may have: a million, and fewer where they are in many parts.
    #[error("a geometry of a map has too many points")]
    TooManyPoints,
    /// The border of an area crosses itself so often that it takes too long to fill.
    #[error("an area of a map takes too long to fill")]
    TooTangled,
}

impl From<LineMeshError> for MapGeometryError {
    fn from(_: LineMeshError) -> Self {
        // A place of the earth is within the reach of a mesh.
        Self::TooManyPoints
    }
}

impl From<AreaMeshError> for MapGeometryError {
    fn from(error: AreaMeshError) -> Self {
        match error {
            AreaMeshError::TooTangled => Self::TooTangled,
            _ => Self::TooManyPoints,
        }
    }
}

/// Lines, areas or dots at places of the earth, made once and drawn by a [`MapShape`].
///
/// It is made on any thread, and a long one better on a worker than in a build. The state of a widget holds
/// it: a clone is the same geometry, and one made anew is sent to the GPU anew.
///
/// Between two places a line goes straight on the map, the shorter way round the earth.
///
/// ```
/// use flui_map::{GeoPoint, MapGeometry};
///
/// let (lisbon, sintra) = (GeoPoint::try_new(38.71, -9.14)?, GeoPoint::try_new(38.80, -9.39)?);
/// let route = MapGeometry::line([lisbon, sintra])?;
/// # let _ = route;
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Clone, PartialEq)]
pub struct MapGeometry(Arc<Geometry>);

#[derive(PartialEq)]
struct Geometry {
    /// What the points are counted from.
    origin: World,
    form: Form,
}

#[derive(PartialEq)]
enum Form {
    Lines(LineMesh),
    Dots(LineMesh),
    Area(AreaMesh),
}

impl fmt::Debug for MapGeometry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MapGeometry")
            .field("points", &self.lines().points().len())
            .finish_non_exhaustive()
    }
}

/// Puts places beside one another in the numbers of a mesh.
#[derive(Default)]
struct Plane {
    origin: Option<World>,
}

impl Plane {
    /// `place` in the copy of the world nearest to that of `last`, and where it is from the first.
    fn put(&mut self, place: GeoPoint, last: &mut Option<World>) -> [f32; 2] {
        let place = World::from(place);
        let origin = *self.origin.get_or_insert(place);
        let place = place.beside(last.unwrap_or(origin).x);
        *last = Some(place);
        [place.x - origin.x, place.y - origin.y].map(|at| (at * SIDE) as f32)
    }

    fn origin(self) -> World {
        self.origin.unwrap_or(World::MIDDLE)
    }
}

impl MapGeometry {
    /// The line through `places`: a route.
    ///
    /// # Errors
    ///
    /// [`MapGeometryError::TooManyPoints`].
    pub fn line(places: impl IntoIterator<Item = GeoPoint>) -> Result<Self, MapGeometryError> {
        Self::many_lines([places])
    }

    /// Many lines that are drawn in one way: all tracks of a year.
    ///
    /// # Errors
    ///
    /// [`MapGeometryError::TooManyPoints`].
    pub fn many_lines<L: IntoIterator<Item = GeoPoint>>(
        lines: impl IntoIterator<Item = L>,
    ) -> Result<Self, MapGeometryError> {
        Self::strokes(lines, Form::Lines)
    }

    /// A dot at each of `places`, as wide as the [stroke](MapShape::stroke) that draws them. For a great many
    /// that are all alike; a [`MapMarker`](crate::MapMarker) is a widget.
    ///
    /// # Errors
    ///
    /// [`MapGeometryError::TooManyPoints`]: there are a third as many dots as points at most.
    pub fn dots(places: impl IntoIterator<Item = GeoPoint>) -> Result<Self, MapGeometryError> {
        let each = places.into_iter().map(|place| [place]);
        Self::strokes(each, Form::Dots)
    }

    fn strokes<L: IntoIterator<Item = GeoPoint>>(
        lines: impl IntoIterator<Item = L>,
        form: impl FnOnce(LineMesh) -> Form,
    ) -> Result<Self, MapGeometryError> {
        let (mut mesh, mut plane) = (LineMesh::builder(), Plane::default());
        let mut points = Vec::new();
        let mut left = LineMesh::MAX_POINTS;
        for line in lines {
            // An endless number of empty ones is refused too.
            left = left.checked_sub(1).ok_or(MapGeometryError::TooManyPoints)?;
            let mut last = None;
            points.clear();
            for place in line {
                left = left.checked_sub(1).ok_or(MapGeometryError::TooManyPoints)?;
                points.push(plane.put(place, &mut last));
            }
            mesh.line(points.iter().copied());
        }
        let mesh = mesh.finish()?;
        Ok(Self(Arc::new(Geometry {
            origin: plane.origin(),
            form: form(mesh),
        })))
    }

    /// The area inside `border`, which goes back to its first place by itself.
    ///
    /// Each step goes the shorter way round the earth, so the border of an area around the whole of it names places
    /// less than half the earth apart: one each 90 degrees along the north, and back along the south.
    ///
    /// # Errors
    ///
    /// [`MapGeometryError`], each kind for its reason.
    pub fn area(border: impl IntoIterator<Item = GeoPoint>) -> Result<Self, MapGeometryError> {
        Self::many_areas([[border]])
    }

    /// Many areas that are drawn in one way, each a border and then the borders of the holes in it: a
    /// country with its islands.
    ///
    /// # Errors
    ///
    /// [`MapGeometryError`], each kind for its reason.
    pub fn many_areas<R, A>(areas: impl IntoIterator<Item = A>) -> Result<Self, MapGeometryError>
    where
        R: IntoIterator<Item = GeoPoint>,
        A: IntoIterator<Item = R>,
    {
        let (mut mesh, mut plane) = (AreaMesh::builder(), Plane::default());
        let mut left = LineMesh::MAX_POINTS;
        for area in areas {
            left = left.checked_sub(1).ok_or(MapGeometryError::TooManyPoints)?;
            // The middle of the border, whose copy of the world its holes are in.
            let mut middle = None;
            let mut rings: Vec<Vec<[f32; 2]>> = Vec::new();
            for ring in area {
                left = left.checked_sub(1).ok_or(MapGeometryError::TooManyPoints)?;
                let mut last = middle;
                let mut points = Vec::new();
                let (mut west, mut east) = (f64::INFINITY, f64::NEG_INFINITY);
                for place in ring {
                    left = left.checked_sub(1).ok_or(MapGeometryError::TooManyPoints)?;
                    points.push(plane.put(place, &mut last));
                    let x = last.map_or(0.0, |last| last.x);
                    (west, east) = (west.min(x), east.max(x));
                }
                if rings.is_empty() && !points.is_empty() {
                    let x = f64::midpoint(west, east);
                    middle = Some(World { x, y: 0.5 });
                }
                rings.push(points);
            }
            mesh.area(&rings)?;
        }
        Ok(Self(Arc::new(Geometry {
            origin: plane.origin(),
            form: Form::Area(mesh.finish()),
        })))
    }

    /// Its lines, its dots or the borders of its areas.
    fn lines(&self) -> &LineMesh {
        match &self.0.form {
            Form::Lines(mesh) | Form::Dots(mesh) => mesh,
            Form::Area(mesh) => mesh.outline(),
        }
    }

    /// Which copies of it have something from `west` to `east` of the world.
    fn copies(&self, west: f64, east: f64) -> RangeInclusive<i64> {
        let bounds = self.lines().bounds();
        let at = |x: f64| self.0.origin.x + x / SIDE;
        let (left, right) = (at(bounds.left()), at(bounds.right()));
        (west - right).ceil() as i64..=(east - left).floor() as i64
    }

    /// Whether `place` is on it, up to `within` of the world away.
    pub(crate) fn is_at(&self, place: World, within: f64) -> bool {
        self.nearest(place, within).is_some() || self.is_inside(place)
    }

    /// Which of its lines or dots, in the order they were given, is nearest to `place`, up to `within` of the
    /// world away.
    pub(crate) fn nearest(&self, place: World, within: f64) -> Option<usize> {
        if within.is_nan() || within < 0.0 {
            return None;
        }
        let reach = within * SIDE;
        let reach_sq = reach * reach;
        let bounds = self.lines().bounds();
        let mut best: Option<(f64, usize)> = None;
        for at in self.locals(place, within) {
            if at[0] < bounds.left() - reach
                || at[0] > bounds.right() + reach
                || at[1] < bounds.top() - reach
                || at[1] > bounds.bottom() + reach
            {
                continue;
            }
            let mut line = 0;
            for four in self.lines().points().windows(4) {
                let [before, a, b, after] = [four[0], four[1], four[2], four[3]];
                let is_mark = |point: [f32; 2]| point[0] == f32::MAX;
                if is_mark(a)
                    || is_mark(b)
                    || before == LineMesh::RING_BREAK
                    || after == LineMesh::RING_BREAK
                {
                    continue;
                }
                let away_sq = away_squared(at, a, b);
                if away_sq <= reach_sq && best.is_none_or(|(least, _)| away_sq < least) {
                    best = Some((away_sq, line));
                }
                line += usize::from(is_mark(after));
            }
        }
        best.map(|(_, line)| line)
    }

    /// Whether `place` is in one of its areas.
    fn is_inside(&self, place: World) -> bool {
        let Form::Area(mesh) = &self.0.form else {
            return false;
        };
        let bounds = mesh.outline().bounds();
        let points = mesh.outline().points();
        let is_in = |[x, y]: [f64; 2], corners: &[u32; 3]| {
            let side = |a: u32, b: u32| {
                let [a, b] = [a, b].map(|corner| points[corner as usize].map(f64::from));
                (b[0] - a[0]).mul_add(y - a[1], -((b[1] - a[1]) * (x - a[0])))
            };
            let [first, second, third] = *corners;
            let sides = [side(first, second), side(second, third), side(third, first)];
            sides.iter().all(|side| *side >= 0.0) || sides.iter().all(|side| *side <= 0.0)
        };
        let triangles = mesh.outline().triangles().as_chunks::<3>().0;
        (self.locals(place, 0.0)).any(|at| {
            at[0] >= bounds.left()
                && at[0] <= bounds.right()
                && at[1] >= bounds.top()
                && at[1] <= bounds.bottom()
                && triangles.iter().any(|corners| is_in(at, corners))
        })
    }

    /// `place` in the numbers of the mesh, from each copy of it that comes `within` of the world: one that is
    /// wider than the world is there more than once.
    fn locals(&self, place: World, within: f64) -> impl Iterator<Item = [f64; 2]> {
        let from = self.0.origin;
        // The nearest is never further than a world from the next copy.
        let within = within.min(1.0);
        self.copies(place.x - within, place.x + within)
            .map(move |copy| [place.x - copy as f64 - from.x, place.y - from.y].map(|at| at * SIDE))
    }
}

/// Squared distance from `at` to the segment between `a` and `b`.
fn away_squared(at: [f64; 2], a: [f32; 2], b: [f32; 2]) -> f64 {
    let (a, b) = (a.map(f64::from), b.map(f64::from));
    let (from, on) = (
        Offset::new(at[0] - a[0], at[1] - a[1]),
        Offset::new(b[0] - a[0], b[1] - a[1]),
    );
    let length = on.dot(on);
    let share = if length > 0.0 {
        (from.dot(on) / length).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let delta = from - on * share;
    delta.dot(delta)
}

/// How a [`MapGeometry`] is drawn.
///
/// ```
/// use flui_map::{GeoPoint, MapGeometry, MapShape};
/// use flui_sdk::painting::{LinePattern, styling::Color};
///
/// # fn shapes(route: &MapGeometry, zone: &MapGeometry) -> Result<[MapShape; 4], Box<dyn std::error::Error>> {
/// let blue = Color::rgb(0x1A, 0x73, 0xE8);
/// Ok([
///     MapShape::fill(zone, blue.with_opacity(0.2)),
///     MapShape::stroke(zone, 2.0, blue).pattern(LinePattern::dashes(3.0, 2.0)?),
///     // A line with an edge is two.
///     MapShape::stroke(route, 9.0, Color::WHITE),
///     MapShape::stroke(route, 6.0, blue),
/// ])
/// # }
/// ```
#[derive(Debug, Clone, PartialEq)]
pub struct MapShape {
    geometry: MapGeometry,
    color: Color,
    /// How wide it is drawn along; `None` for a fill.
    width: Option<ByZoom>,
    pattern: Option<LinePattern>,
}

impl MapShape {
    /// Fills the areas of `geometry`. One of lines or dots has none, and is not drawn.
    #[must_use]
    pub fn fill(geometry: &MapGeometry, color: Color) -> Self {
        Self {
            geometry: geometry.clone(),
            color,
            width: None,
            pattern: None,
        }
    }

    /// Draws the lines of `geometry`, its dots or the borders of its areas, `width` points wide on the
    /// screen: a number, or one [by the zoom](ByZoom).
    #[must_use]
    pub fn stroke(geometry: &MapGeometry, width: impl Into<ByZoom>, color: Color) -> Self {
        Self {
            geometry: geometry.clone(),
            color,
            width: Some(width.into()),
            pattern: None,
        }
    }

    /// Draws a stroke by `pattern`: dashes, or arrows the way the line goes.
    #[must_use]
    pub const fn pattern(mut self, pattern: LinePattern) -> Self {
        self.pattern = Some(pattern);
        self
    }

    /// Draws it once where the canvas has a unit for each of its own.
    fn paint(&self, canvas: &mut Canvas, ratio: f64) {
        let Some(width) = &self.width else {
            if let Form::Area(mesh) = &self.geometry.0.form {
                canvas.draw_area_mesh(mesh, self.color);
            }
            return;
        };
        let width = line_width(width, OWN_ZOOM, ratio);
        let stroke = match self.pattern {
            Some(pattern) => width.patterned(pattern),
            None => width.into(),
        };
        let color = self.color.with_alpha(u8::MAX);
        canvas.draw_line_mesh(self.geometry.lines(), stroke, color);
    }
}

/// The shapes over one view, and which copies of the world it shows.
#[derive(Default)]
pub(crate) struct Over {
    shapes: RefCell<Rc<[MapShape]>>,
    picture_validity: Cell<Option<PictureValidity>>,
    /// Another picture of them is wanted.
    pub(crate) changed: Rc<ChangeNotifier>,
    unpainted: Cell<bool>,
}

/// What a picture of the shapes is good for.
#[derive(Debug, Clone, Copy, PartialEq)]
struct PictureValidity {
    /// The place that is the corner of the picture.
    corner: World,
    /// The parts of the row of worlds that may come into view before the corner is another, in eighths.
    west: i64,
    east: i64,
    /// The size of the world in it.
    side: f64,
    ratio: f64,
}

impl Over {
    /// Draws `shapes` from now on. It is called as the view is built.
    pub(crate) fn draw(&self, shapes: &Rc<[MapShape]>) {
        if *self.shapes.borrow() != *shapes {
            let old = self.shapes.replace(Rc::clone(shapes));
            self.unpainted.set(true);
            drop(old);
        }
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.shapes.borrow().is_empty()
    }

    /// The picture has its corner at `corner` and a world `side` wide, and the view shows what lies between
    /// `west` and `east`. Whether it has to be painted anew.
    pub(crate) fn follow(
        &self,
        corner: World,
        side: f64,
        [west, east]: [f64; 2],
        ratio: f64,
    ) -> bool {
        const PARTS: f64 = 8.0;
        let picture_validity = PictureValidity {
            corner,
            west: (west * PARTS).floor() as i64,
            east: (east * PARTS).ceil() as i64,
            side,
            ratio,
        };
        let is_other = self.picture_validity.replace(Some(picture_validity))
            != Some(picture_validity)
            && !self.is_empty();
        if is_other {
            self.unpainted.set(true);
        }
        is_other
    }

    fn paint(&self, canvas: &mut Canvas) {
        self.unpainted.set(false);
        let Some(picture_validity) = self.picture_validity.get() else {
            return;
        };
        for shape in self.shapes.borrow().iter() {
            if shape.color.is_transparent() {
                continue;
            }
            let geometry = &shape.geometry;
            // Lines cross, and dots lie over one another: each place is coloured once.
            let is_seen_through = shape.width.is_some() && !shape.color.is_opaque();
            if is_seen_through {
                canvas.save_layer_opacity(None, f64::from(shape.color.alpha_f32()));
            }
            for copy in geometry.copies(
                picture_validity.west as f64 / 8.0,
                picture_validity.east as f64 / 8.0,
            ) {
                let origin = geometry.0.origin;
                canvas.save();
                canvas.translate(
                    (origin.x + copy as f64 - picture_validity.corner.x) * picture_validity.side,
                    (origin.y - picture_validity.corner.y) * picture_validity.side,
                );
                canvas.scale(picture_validity.side / SIDE, picture_validity.side / SIDE);
                shape.paint(canvas, picture_validity.ratio);
                canvas.restore();
            }
            if is_seen_through {
                canvas.restore();
            }
        }
    }
}

/// Paints the shapes over a [`Sheet`].
#[derive(Debug)]
pub(crate) struct OverPainter {
    pub(crate) sheet: Rc<Sheet>,
}

impl CustomPainter for OverPainter {
    fn paint(&self, ctx: &mut CustomPaintContext<'_>) {
        self.sheet.over.paint(ctx.canvas());
    }

    fn should_repaint(&self, old: &dyn CustomPainter) -> bool {
        let old: &dyn Any = old;
        (old.downcast_ref::<Self>()).is_none_or(|old| {
            !Rc::ptr_eq(&old.sheet, &self.sheet) || self.sheet.over.unpainted.get()
        })
    }

    fn repaint(&self) -> Option<Rc<dyn Listenable>> {
        Some(Rc::clone(&self.sheet.over.changed) as Rc<dyn Listenable>)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dots_and_areas_hit_inside_bounds_and_reject_outside_aabb() {
        let p = |lat, lon| GeoPoint::try_new(lat, lon).expect("valid coords");
        let dots = MapGeometry::dots([p(10.0, 10.0), p(20.0, 20.0)]).expect("dots");
        assert_eq!(dots.nearest(World::from(p(20.0, 20.0)), 0.001), Some(1));
        assert_eq!(dots.nearest(World::from(p(-40.0, -40.0)), 0.001), None);

        let square = MapGeometry::area([p(0.0, 0.0), p(0.0, 10.0), p(10.0, 10.0), p(10.0, 0.0)])
            .expect("area");
        assert!(square.is_at(World::from(p(5.0, 5.0)), 0.0));
        assert!(!square.is_at(World::from(p(30.0, 30.0)), 0.0));
    }
}
