//! A gradient over a grid of coloured points.

use std::sync::Arc;

use flui_foundation::geometry::{Offset, Point, Rect};

use super::{
    color::Color,
    color_ramp::{GradientAlpha, GradientColorSpace},
};

/// Where the sides of a [`MeshPoint`] leave it: the Bézier handles towards its four neighbours, each
/// from the point, in the units of [`MeshPoint::at`].
#[derive(Copy, Clone, Debug, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[expect(
    clippy::exhaustive_structs,
    reason = "a point of a grid has four neighbours"
)]
pub struct MeshHandles {
    /// Towards the point before it in its row.
    pub left: Offset<f64>,
    /// Towards the point above it.
    pub top: Offset<f64>,
    /// Towards the point after it in its row.
    pub right: Offset<f64>,
    /// Towards the point below it.
    pub bottom: Offset<f64>,
}

/// A coloured point of a [`MeshGradient`].
#[derive(Copy, Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[expect(
    clippy::exhaustive_structs,
    reason = "a point is a place, a colour and how its sides leave it"
)]
pub struct MeshPoint {
    /// Where it stands: `0.0` is the left or the top side of the box the gradient fills and `1.0`
    /// the right or the bottom one. A point may stand outside.
    pub at: Point<f64>,
    /// The colour there.
    pub color: Color,
    /// How the curves to its neighbours leave it; `None` for curves that pass the point smoothly.
    pub handles: Option<MeshHandles>,
}

impl MeshPoint {
    /// A point at `at` in `color`, which the curves of the grid pass smoothly.
    #[must_use]
    pub const fn new(at: Point<f64>, color: Color) -> Self {
        Self {
            at,
            color,
            handles: None,
        }
    }
}

/// A gradient over a grid of coloured points that may stand anywhere: the colours flow between
/// neighbours along curves, so moving a point bends the gradient around it.
///
/// Four neighbours bound a patch whose sides are cubic Bézier curves, and inside a patch a colour
/// goes from corner to corner by a cubic that levels off where the colours of a row or a column
/// turn. Between points of one alpha a line of points shows no colour past the two it lies between;
/// where the alphas differ too, none past the range of all the points. The points
/// are in the units of the box the gradient fills. What no patch covers shows what lies under the
/// gradient, and where patches overlap the later one, by rows, is on top.
///
/// The colours blend in Oklab, each weighed by its alpha ([`in_color_space`](Self::in_color_space)
/// says another space). Clones share the points.
///
/// ```
/// use flui_foundation::geometry::Point;
/// use flui_painting::styling::{Color, MeshGradient};
///
/// let [dusk, rose, sky] = [Color::rgb(48, 25, 120), Color::rgb(240, 110, 150), Color::rgb(90, 180, 250)];
/// let mesh = MeshGradient::try_even(3, [
///     dusk, rose, sky, //
///     sky, Color::WHITE, rose, //
///     rose, sky, dusk,
/// ])?;
/// // The bright middle moves up and to the left.
/// let moved = mesh.with_point_at(1, 1, Point::new(0.35, 0.4));
/// assert_eq!((moved.columns(), moved.rows()), (3, 3));
/// # Ok::<(), flui_painting::styling::MeshGradientError>(())
/// ```
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(try_from = "StoredMesh", into = "StoredMesh"))]
pub struct MeshGradient {
    columns: u16,
    rows: u16,
    /// By rows, `columns` in each.
    points: Arc<[MeshPoint]>,
    color_space: GradientColorSpace,
}

/// The points given do not make a [`MeshGradient`].
#[derive(Copy, Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum MeshGradientError {
    /// The grid has fewer than two columns or two rows, or more than
    /// [`MeshGradient::MAX_SIDE`] of either.
    #[error("a mesh gradient has 2 to 64 columns and rows of points, not {columns} by {rows}")]
    Side {
        /// The columns asked for.
        columns: usize,
        /// The rows the points make.
        rows: usize,
    },
    /// The last row lacks points.
    #[error("{points} points do not fill rows of {columns}")]
    Uneven {
        /// The columns asked for.
        columns: usize,
        /// The points given.
        points: usize,
    },
    /// A place or a handle is not a number, or lies further than [`MeshGradient::FARTHEST`].
    #[error("point {index} of a mesh gradient, or a handle of it, stands too far to be drawn")]
    Place {
        /// Which point, by rows.
        index: usize,
    },
}

impl MeshGradient {
    /// The most columns, and the most rows, of points.
    pub const MAX_SIDE: usize = 64;

    /// The furthest a place or a handle may lie from the corner of the box, in boxes.
    pub const FARTHEST: f64 = 1e6;

    /// The gradient of `points`, given by rows of `columns`.
    ///
    /// # Errors
    ///
    /// [`MeshGradientError`] where they do not make a grid of two by two or more, or one of them
    /// stands nowhere.
    pub fn try_new(
        columns: usize,
        points: impl IntoIterator<Item = MeshPoint>,
    ) -> Result<Self, MeshGradientError> {
        let side = 2..=Self::MAX_SIDE;
        // One past the most is enough to refuse, whatever the iterator goes on with.
        let most = columns.min(Self::MAX_SIDE) * Self::MAX_SIDE;
        let points: Arc<[MeshPoint]> = points.into_iter().take(most + 1).collect();
        let rows = match points.len().checked_div(columns) {
            Some(_) if points.len() > most => Self::MAX_SIDE + 1,
            rows => rows.unwrap_or(0),
        };
        if !side.contains(&columns) || !side.contains(&rows) {
            return Err(MeshGradientError::Side { columns, rows });
        }
        if points.len() != columns * rows {
            return Err(MeshGradientError::Uneven {
                columns,
                points: points.len(),
            });
        }
        if let Some(index) = points.iter().position(|point| !stands(point)) {
            return Err(MeshGradientError::Place { index });
        }
        #[expect(clippy::cast_possible_truncation, reason = "both are within MAX_SIDE")]
        let (columns, rows) = (columns as u16, rows as u16);
        Ok(Self {
            columns,
            rows,
            points,
            color_space: GradientColorSpace::default(),
        })
    }

    /// The gradient of `colors`, given by rows of `columns`, at even steps over the box.
    ///
    /// # Errors
    ///
    /// As [`Self::try_new`].
    pub fn try_even<Colors>(columns: usize, colors: Colors) -> Result<Self, MeshGradientError>
    where
        Colors: IntoIterator<Item = Color, IntoIter: ExactSizeIterator>,
    {
        let colors = colors.into_iter();
        let rows = colors.len().checked_div(columns).unwrap_or(0);
        let step =
            |index: usize, count: usize| index as f64 / count.saturating_sub(1).max(1) as f64;
        Self::try_new(
            columns,
            colors.enumerate().map(|(index, color)| {
                let (column, row) = (index % columns.max(1), index / columns.max(1));
                MeshPoint::new(Point::new(step(column, columns), step(row, rows)), color)
            }),
        )
    }

    /// This gradient with its colours blended in `space`.
    #[must_use]
    pub fn in_color_space(mut self, space: GradientColorSpace) -> Self {
        self.color_space = space;
        self
    }

    /// This gradient with the point of `column` and `row` at `at`.
    ///
    /// # Panics
    ///
    /// Where the grid has no such point, or `at` lies further than [`Self::FARTHEST`].
    #[must_use]
    pub fn with_point_at(mut self, column: usize, row: usize, at: Point<f64>) -> Self {
        let index = self.index(column, row);
        assert!(
            is_near(at.x, at.y),
            "a point of a mesh gradient stands at a place that can be drawn"
        );
        let mut points = self.points.to_vec();
        points[index].at = at;
        self.points = points.into();
        self
    }

    /// How many points a row has.
    #[must_use]
    pub const fn columns(&self) -> usize {
        self.columns as usize
    }

    /// How many points a column has.
    #[must_use]
    pub const fn rows(&self) -> usize {
        self.rows as usize
    }

    /// The points, by rows.
    #[must_use]
    pub fn points(&self) -> &[MeshPoint] {
        &self.points
    }

    /// The space the colours blend in.
    #[must_use]
    pub const fn color_space(&self) -> GradientColorSpace {
        self.color_space
    }

    /// `color` as this gradient blends it: its components in the space of the gradient, each times
    /// its alpha, and the alpha. What a renderer interpolates.
    #[must_use]
    pub fn encoded(&self, color: Color) -> [f32; 4] {
        self.color_space
            .encoded(GradientAlpha::Premultiplied, color)
    }

    /// The handles of the point of `column` and `row`: its own, or those of smooth curves, which run
    /// along the line between its neighbours and take a third of the way to each.
    ///
    /// # Panics
    ///
    /// Where the grid has no such point.
    #[must_use]
    pub fn handles(&self, column: usize, row: usize) -> MeshHandles {
        let index = self.index(column, row);
        let point = &self.points[index];
        if let Some(handles) = point.handles {
            return handles;
        }
        let columns = self.columns();
        let at = |present: bool, index: usize| present.then(|| self.points[index].at);
        let [left, right] = smooth_handles(
            at(column > 0, index.wrapping_sub(1)),
            point.at,
            at(column + 1 < columns, index + 1),
        );
        let [top, bottom] = smooth_handles(
            at(row > 0, index.wrapping_sub(columns)),
            point.at,
            at(row + 1 < self.rows(), index + columns),
        );
        MeshHandles {
            left,
            top,
            right,
            bottom,
        }
    }

    /// A box that holds every patch, in the units of the points.
    #[must_use]
    pub fn bounds(&self) -> Rect<f64> {
        let mut held: Option<Rect<f64>> = None;
        for row in 0..self.rows() {
            for column in 0..self.columns() {
                let at = self.points[self.index(column, row)].at;
                let MeshHandles {
                    left,
                    top,
                    right,
                    bottom,
                } = self.handles(column, row);
                // A patch lies in the hull of its sixteen control points: a corner, the ends of the
                // two handles on its sides, and their sum. A handle that points out of the grid is
                // of no patch.
                let of_a_patch = |handle, held| if held { handle } else { Offset::ZERO };
                let left = of_a_patch(left, column > 0);
                let right = of_a_patch(right, column + 1 < self.columns());
                let top = of_a_patch(top, row > 0);
                let bottom = of_a_patch(bottom, row + 1 < self.rows());
                for across in [Offset::ZERO, left, right] {
                    for down in [Offset::ZERO, top, bottom] {
                        let point = at + across + down;
                        let point = Rect::from_points(point, point);
                        held = Some(held.map_or(point, |held| held.union(&point)));
                    }
                }
            }
        }
        held.unwrap_or(Rect::ZERO)
    }

    /// The gradient `t` of the way from `a` to `b`, point by point, blended in the space of `b`;
    /// `None` between grids of different sizes.
    #[must_use]
    pub fn lerp(a: &Self, b: &Self, t: f64) -> Option<Self> {
        if (a.columns, a.rows) != (b.columns, b.rows) {
            return None;
        }
        let mix = |from: f64, to: f64| from + (to - from) * t;
        let offset = |from: Offset<f64>, to: Offset<f64>| {
            Offset::new(mix(from.dx, to.dx), mix(from.dy, to.dy))
        };
        let points = std::iter::zip(a.points.iter(), b.points.iter()).enumerate();
        let points = points.map(|(index, (from, to))| {
            let (column, row) = (index % a.columns(), index / a.columns());
            // Between two smooth points the curves stay smooth.
            let handles = (from.handles.is_some() || to.handles.is_some()).then(|| {
                let (from, to) = (a.handles(column, row), b.handles(column, row));
                MeshHandles {
                    left: offset(from.left, to.left),
                    top: offset(from.top, to.top),
                    right: offset(from.right, to.right),
                    bottom: offset(from.bottom, to.bottom),
                }
            });
            MeshPoint {
                at: Point::new(mix(from.at.x, to.at.x), mix(from.at.y, to.at.y)),
                color: Color::lerp(from.color, to.color, t),
                handles,
            }
        });
        Self::try_new(a.columns(), points)
            .ok()
            .map(|mesh| mesh.in_color_space(b.color_space))
    }

    fn index(&self, column: usize, row: usize) -> usize {
        assert!(
            column < self.columns() && row < self.rows(),
            "a mesh gradient of {} by {} has no point at column {column}, row {row}",
            self.columns,
            self.rows,
        );
        row * self.columns() + column
    }
}

/// Whether a place or a handle can be drawn: neither number is NaN or past
/// [`MeshGradient::FARTHEST`].
fn is_near(x: f64, y: f64) -> bool {
    x.abs() <= MeshGradient::FARTHEST && y.abs() <= MeshGradient::FARTHEST
}

/// Whether the place of `point` and its handles can be drawn.
fn stands(point: &MeshPoint) -> bool {
    is_near(point.at.x, point.at.y)
        && point.handles.is_none_or(|handles| {
            [handles.left, handles.top, handles.right, handles.bottom]
                .into_iter()
                .all(|handle| is_near(handle.dx, handle.dy))
        })
}

/// The handles of a point at `at` towards the one before it and the one after it: on one line, along
/// the way from neighbour to neighbour, each as long as a third of the way to its own; straight to
/// the one neighbour of a point at an end.
fn smooth_handles(
    before: Option<Point<f64>>,
    at: Point<f64>,
    after: Option<Point<f64>>,
) -> [Offset<f64>; 2] {
    let way = |from: Point<f64>, to: Point<f64>| Offset::new(to.x - from.x, to.y - from.y);
    match (before, after) {
        (Some(before), Some(after)) => {
            let (back, ahead) = (way(at, before).distance(), way(at, after).distance());
            let along = way(before, after);
            let sum = 3.0 * (back + ahead);
            if sum > 0.0 {
                [along * (-back / sum), along * (ahead / sum)]
            } else {
                [Offset::ZERO; 2]
            }
        }
        (Some(before), None) => [way(at, before) * (1.0 / 3.0), Offset::ZERO],
        (None, Some(after)) => [Offset::ZERO, way(at, after) * (1.0 / 3.0)],
        (None, None) => [Offset::ZERO; 2],
    }
}

/// How a [`MeshGradient`] is written, and read back through [`MeshGradient::try_new`].
#[cfg(feature = "serde")]
#[derive(serde::Serialize, serde::Deserialize)]
#[serde(rename = "MeshGradient")]
struct StoredMesh {
    columns: usize,
    points: Vec<MeshPoint>,
    #[serde(default)]
    color_space: GradientColorSpace,
}

#[cfg(feature = "serde")]
impl From<MeshGradient> for StoredMesh {
    fn from(mesh: MeshGradient) -> Self {
        Self {
            columns: mesh.columns(),
            points: mesh.points.to_vec(),
            color_space: mesh.color_space,
        }
    }
}

#[cfg(feature = "serde")]
impl TryFrom<StoredMesh> for MeshGradient {
    type Error = MeshGradientError;

    fn try_from(stored: StoredMesh) -> Result<Self, MeshGradientError> {
        Self::try_new(stored.columns, stored.points)
            .map(|mesh| mesh.in_color_space(stored.color_space))
    }
}
