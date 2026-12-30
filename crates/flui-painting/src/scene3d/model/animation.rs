//! The keys of an animation, and what stands between two of them (glTF 2.0, "Computing Interpolated
//! Values").

use std::{sync::Arc, time::Duration};

use flui_foundation::geometry::UnitQuaternion;

use super::Pose;

/// An animation of a model: what each of its channels moves.
#[derive(Debug)]
pub(in crate::scene3d) struct Motion {
    pub(in crate::scene3d) name: Option<String>,
    pub(in crate::scene3d) duration: Duration,
    pub(in crate::scene3d) channels: Vec<Channel>,
}

/// What moves over time.
#[derive(Debug)]
pub(in crate::scene3d) enum Channel {
    /// One property of a node of the model.
    Node { node: usize, track: Track },
    /// All of those of the model's weights at `weights`, a row of keys for each.
    Weights { weights: usize, keys: Keys<1> },
}

#[derive(Debug)]
pub(in crate::scene3d) enum Track {
    Translation(Keys<3>),
    /// Quaternions, each of which has a direction.
    Rotation(Keys<4>),
    Scale(Keys<3>),
}

impl Track {
    /// Puts into `pose` what the track says of the moment `time`, in seconds.
    pub(super) fn pose(&self, pose: &mut Pose, time: f64) {
        match self {
            Self::Translation(keys) => pose.translation = keys.at(time, mix),
            Self::Scale(keys) => pose.scale = keys.at(time, mix),
            Self::Rotation(keys) => {
                let turned = keys.at(time, |from, to, part| {
                    match (UnitQuaternion::try_new(from), UnitQuaternion::try_new(to)) {
                        (Some(from), Some(to)) => from.slerp(to, part).parts(),
                        _ => from,
                    }
                });
                // A curve may pass through no rotation at all; the node keeps its own there.
                if let Some(turned) = UnitQuaternion::try_new(turned) {
                    pose.rotation = turned;
                }
            }
        }
    }
}

pub(super) fn mix<const N: usize>(from: [f64; N], to: [f64; N], part: f64) -> [f64; N] {
    std::array::from_fn(|at| from[at].mul_add(1.0 - part, to[at] * part))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::scene3d) enum Interpolation {
    /// A value holds until the next key.
    Step,
    /// A value goes straight to the next, a rotation along the arc between them.
    Linear,
    /// A curve through the values, with a tangent into and out of each.
    CubicSpline,
}

impl Interpolation {
    /// How many vectors stand for one key.
    pub(in crate::scene3d) const fn vectors_per_key(self) -> usize {
        match self {
            Self::Step | Self::Linear => 1,
            Self::CubicSpline => 3,
        }
    }
}

/// Vectors of `N` numbers at moments of time, a row of them for each moment.
#[derive(Debug)]
pub(in crate::scene3d) struct Keys<const N: usize> {
    /// In seconds, each after the one before.
    times: Arc<[f32]>,
    /// For each time a row of values, or the tangents into them, the values and the tangents out of them.
    values: Vec<[f32; N]>,
    /// How many vectors make a row.
    row: usize,
    interpolation: Interpolation,
}

impl<const N: usize> Keys<N> {
    /// `None` where `values` are not as many as `times` has keys, each a row of `row`, or there is no key.
    pub(in crate::scene3d) fn try_new(
        times: Arc<[f32]>,
        values: Vec<[f32; N]>,
        row: usize,
        interpolation: Interpolation,
    ) -> Option<Self> {
        let vectors = times.len().checked_mul(interpolation.vectors_per_key())?;
        let expected = vectors.checked_mul(row)?;
        (!times.is_empty() && values.len() == expected).then_some(Self {
            times,
            values,
            row,
            interpolation,
        })
    }

    /// The first value of each key, without its tangents.
    pub(in crate::scene3d) fn values(&self) -> impl Iterator<Item = [f64; N]> + '_ {
        (0..self.times.len()).map(|key| self.value(key, 0))
    }

    /// The vector at `column` of the row `at`.
    fn vector(&self, at: usize, column: usize) -> [f64; N] {
        self.values[at * self.row + column].map(f64::from)
    }

    fn value(&self, key: usize, column: usize) -> [f64; N] {
        match self.interpolation {
            Interpolation::Step | Interpolation::Linear => self.vector(key, column),
            Interpolation::CubicSpline => self.vector(key * 3 + 1, column),
        }
    }

    /// The first value at `time`, `between` two keys where the interpolation is linear.
    fn at(&self, time: f64, between: impl Fn([f64; N], [f64; N], f64) -> [f64; N]) -> [f64; N] {
        self.at_column(0, time, between)
    }

    /// The value of `column` at `time`. Before the first key it is that of the first, and after the last
    /// that of the last.
    fn at_column(
        &self,
        column: usize,
        time: f64,
        between: impl Fn([f64; N], [f64; N], f64) -> [f64; N],
    ) -> [f64; N] {
        let next = self.times.partition_point(|&key| f64::from(key) <= time);
        let Some(key) = next.checked_sub(1) else {
            return self.value(0, column);
        };
        if next == self.times.len() || self.interpolation == Interpolation::Step {
            return self.value(key, column);
        }
        let start = f64::from(self.times[key]);
        let length = f64::from(self.times[next]) - start;
        let part = (time - start) / length;
        let (from, to) = (self.value(key, column), self.value(next, column));
        if self.interpolation == Interpolation::Linear {
            return between(from, to, part);
        }
        let leaving = self.vector(key * 3 + 2, column);
        let arriving = self.vector(next * 3, column);
        let (square, cube) = (part * part, part * part * part);
        let weights = [
            2.0 * cube - 3.0 * square + 1.0,
            (cube - 2.0 * square + part) * length,
            3.0 * square - 2.0 * cube,
            (cube - square) * length,
        ];
        std::array::from_fn(|at| {
            weights[0] * from[at]
                + weights[1] * leaving[at]
                + weights[2] * to[at]
                + weights[3] * arriving[at]
        })
    }
}

impl Keys<1> {
    /// The row at `time`.
    pub(super) fn row(&self, time: f64) -> impl Iterator<Item = f64> + '_ {
        (0..self.row).map(move |column| {
            let [number] = self.at_column(column, time, mix);
            number
        })
    }
}
