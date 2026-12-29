use super::Matrix4;

/// A rotation in space as a quaternion of length one: it turns without a shear and mixes with another
/// along the shortest way ([`Self::slerp`]).
///
/// A quaternion and its negative are the same rotation, and compare as different.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct UnitQuaternion([f64; 4]);

impl UnitQuaternion {
    /// No rotation.
    pub const IDENTITY: Self = Self([0.0, 0.0, 0.0, 1.0]);

    /// The rotation of the quaternion `[x, y, z, w]`, brought to length one. `None` for one so short, or
    /// with a part so large, that it points nowhere.
    ///
    /// # Examples
    ///
    /// ```
    /// use flui_foundation::geometry::{Matrix4, UnitQuaternion};
    ///
    /// let quarter = UnitQuaternion::try_new([0.0, 0.0, 2.0, 2.0]).expect("a direction");
    /// let turned = Matrix4::rotation_z(std::f64::consts::FRAC_PI_2);
    /// assert!(Matrix4::from(quarter).approx_eq(&turned));
    /// ```
    #[must_use]
    pub fn try_new(parts: [f64; 4]) -> Option<Self> {
        let [x, y, z, w] = parts;
        let length = x.hypot(y).hypot(z).hypot(w);
        let points = length > 1e-12 && length.is_finite();
        points.then(|| Self(parts.map(|part| part / length)))
    }

    /// The parts, as `[x, y, z, w]`.
    #[must_use]
    pub const fn parts(self) -> [f64; 4] {
        self.0
    }

    /// The rotation a share `t` of the way to `other`, along the shorter arc between them. A `t` outside
    /// `0.0..=1.0` goes on along the same great circle.
    #[must_use]
    pub fn slerp(self, other: Self, t: f64) -> Self {
        let (a, b) = (self.0, other.0);
        let cos = a[0] * b[0] + a[1] * b[1] + a[2] * b[2] + a[3] * b[3];
        let b = if cos < 0.0 { b.map(|v| -v) } else { b };
        // The angle from the chord and the sum keeps its precision for nearly equal
        // rotations, where `acos(cos)` loses it, so extrapolation stays on the great
        // circle however far `t` carries a tiny arc.
        let norm = |v: [f64; 4]| v.iter().map(|c| c * c).sum::<f64>().sqrt();
        let chord = norm(std::array::from_fn(|i| a[i] - b[i]));
        let sum = norm(std::array::from_fn(|i| a[i] + b[i]));
        let theta = 2.0 * chord.atan2(sum);
        let sin = theta.sin();
        let (wa, wb) = if sin == 0.0 {
            // The same rotation: every weighting of it is that rotation.
            (1.0 - t, t)
        } else {
            (((1.0 - t) * theta).sin() / sin, (t * theta).sin() / sin)
        };
        let mixed = std::array::from_fn(|i| wa * a[i] + wb * b[i]);
        Self::try_new(mixed).unwrap_or(Self::IDENTITY)
    }

    /// The rotation with the orthonormal `columns`
    /// (Shepperd's method: divide by the largest of the four candidate magnitudes).
    pub(super) fn from_columns(columns: [[f64; 3]; 3]) -> Self {
        // r[row][col] = columns[col][row]
        let r = |row: usize, col: usize| columns[col][row];
        let trace = r(0, 0) + r(1, 1) + r(2, 2);
        let quat = if trace > 0.0 {
            let s = (trace + 1.0).sqrt() * 2.0;
            [
                (r(2, 1) - r(1, 2)) / s,
                (r(0, 2) - r(2, 0)) / s,
                (r(1, 0) - r(0, 1)) / s,
                s / 4.0,
            ]
        } else if r(0, 0) > r(1, 1) && r(0, 0) > r(2, 2) {
            let s = (1.0 + r(0, 0) - r(1, 1) - r(2, 2)).sqrt() * 2.0;
            [
                s / 4.0,
                (r(0, 1) + r(1, 0)) / s,
                (r(0, 2) + r(2, 0)) / s,
                (r(2, 1) - r(1, 2)) / s,
            ]
        } else if r(1, 1) > r(2, 2) {
            let s = (1.0 + r(1, 1) - r(0, 0) - r(2, 2)).sqrt() * 2.0;
            [
                (r(0, 1) + r(1, 0)) / s,
                s / 4.0,
                (r(1, 2) + r(2, 1)) / s,
                (r(0, 2) - r(2, 0)) / s,
            ]
        } else {
            let s = (1.0 + r(2, 2) - r(0, 0) - r(1, 1)).sqrt() * 2.0;
            [
                (r(0, 2) + r(2, 0)) / s,
                (r(1, 2) + r(2, 1)) / s,
                s / 4.0,
                (r(1, 0) - r(0, 1)) / s,
            ]
        };
        Self::try_new(quat).unwrap_or(Self::IDENTITY)
    }

    /// The columns of the matrix that turns by this rotation.
    pub(super) fn columns(self) -> [[f64; 3]; 3] {
        let [x, y, z, w] = self.0;
        [
            [
                1.0 - 2.0 * (y * y + z * z),
                2.0 * (x * y + z * w),
                2.0 * (x * z - y * w),
            ],
            [
                2.0 * (x * y - z * w),
                1.0 - 2.0 * (x * x + z * z),
                2.0 * (y * z + x * w),
            ],
            [
                2.0 * (x * z + y * w),
                2.0 * (y * z - x * w),
                1.0 - 2.0 * (x * x + y * y),
            ],
        ]
    }
}

impl From<UnitQuaternion> for Matrix4 {
    fn from(rotation: UnitQuaternion) -> Self {
        let mut matrix = Self::IDENTITY;
        for (to, column) in matrix.m.chunks_mut(4).zip(rotation.columns()) {
            to[..3].copy_from_slice(&column);
        }
        matrix
    }
}
