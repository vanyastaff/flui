//! Point type for coordinates in 2D space.
//!
//! API design inspired by kurbo, glam, and euclid.
//!
//! # Semantic Distinction
//!
//! - [`Point`]: Absolute position in coordinate system (location)
//! - [`Vec2`]: Direction and magnitude (displacement)
//!
//! # Operator Semantics
//!
//! ```text
//! Point - Point = Vec2  (displacement between positions)
//! Point + Vec2  = Point (translate position)
//! Point - Vec2  = Point (translate in opposite direction)
//! ```
use std::{
    fmt,
    iter::Sum,
    ops::{Add, AddAssign, Div, DivAssign, Mul, MulAssign, Neg, Sub, SubAssign},
};

use super::{
    Offset, Vec2,
    error::GeometryError,
    traits::{CoordinateSpace, FloatUnit, NumericUnit},
};

/// Absolute position in 2D space.
///
/// Generic over unit type `T`. Common usage:
/// - `Point` - UI coordinates
/// - `DevicePoint` - Screen pixels
/// - `Point` - Normalized/dimensionless coordinates
///
/// # Examples
///
/// ```
/// use flui_foundation::geometry::Point;
///
/// let ui_pos = Point::<f64>::new(100.0, 200.0);
/// let normalized = Point::<f64>::new(0.5, 0.75);
/// ```
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Point<T: CoordinateSpace = f64> {
    /// The x coordinate (horizontal position).
    pub x: T,
    /// The y coordinate (vertical position).
    pub y: T,
}

impl<T: CoordinateSpace> Default for Point<T> {
    #[inline]
    fn default() -> Self {
        Self {
            x: T::zero(),
            y: T::zero(),
        }
    }
}

// ============================================================================
// Constants (f64 only for backwards compatibility)
// ============================================================================

impl Point<f64> {
    /// The origin point (0, 0).
    pub const ORIGIN: Self = Self::new(0.0, 0.0);

    /// Alias for [`ORIGIN`](Self::ORIGIN).
    pub const ZERO: Self = Self::ORIGIN;

    /// Point at positive infinity.
    pub const INFINITY: Self = Self::new(f64::INFINITY, f64::INFINITY);

    /// Point at negative infinity.
    pub const NEG_INFINITY: Self = Self::new(f64::NEG_INFINITY, f64::NEG_INFINITY);

    /// Point with NaN coordinates.
    pub const NAN: Self = Self::new(f64::NAN, f64::NAN);
}

// ============================================================================
// Basic Constructors (generic over Unit)
// ============================================================================

impl<T: CoordinateSpace> Point<T> {
    /// Creates a point from x and y coordinates.
    #[inline]
    pub const fn new(x: T, y: T) -> Self {
        Self { x, y }
    }

    /// Creates a point with both coordinates set to the same value.
    #[inline]
    pub fn splat(value: T) -> Self {
        Self { x: value, y: value }
    }

    /// Swaps x and y coordinates.
    ///
    /// # Examples
    ///
    /// ```
    /// use flui_foundation::geometry::Point;
    ///
    /// let p = Point::new(10.0, 20.0);
    /// assert_eq!(p.swap(), Point::new(20.0, 10.0));
    /// ```
    #[inline]
    #[must_use]
    pub fn swap(self) -> Self {
        Self {
            x: self.y,
            y: self.x,
        }
    }
}

// ============================================================================
// Safe Constructors (NumericUnit with Into<f64> + From<f64>)
// ============================================================================

impl<T: NumericUnit> Point<T>
where
    T: Into<f64> + FloatUnit,
{
    /// Creates a point with validation, returning an error for invalid
    /// coordinates.
    #[inline]
    pub fn try_new(x: T, y: T) -> Result<Self, GeometryError> {
        let point = Self { x, y };
        if !point.is_valid() {
            return Err(GeometryError::InvalidCoordinates {
                x: x.into(),
                y: y.into(),
            });
        }
        Ok(point)
    }

    /// Creates a point, clamping invalid values to valid range: NaN becomes zero and an
    /// infinity the scalar's own finite extreme, so the result always passes
    /// [`Self::is_valid`] whatever `T` is.
    #[inline]
    pub fn new_clamped(x: T, y: T) -> Self {
        let clamp = |v: T| {
            let wide: f64 = v.into();
            if wide.is_nan() {
                T::zero()
            } else if wide == f64::INFINITY {
                T::MAX
            } else if wide == f64::NEG_INFINITY {
                T::MIN
            } else {
                v
            }
        };

        Self {
            x: clamp(x),
            y: clamp(y),
        }
    }
}

// ============================================================================
// Validation Methods (NumericUnit with Into<f64>)
// ============================================================================

impl<T: NumericUnit> Point<T>
where
    T: Into<f64>,
{
    /// Checks if coordinates are valid (finite, not NaN).
    #[inline]
    #[must_use]
    pub fn is_valid(&self) -> bool {
        let x_f32: f64 = self.x.into();
        let y_f32: f64 = self.y.into();
        x_f32.is_finite() && y_f32.is_finite()
    }

    /// Checks if both coordinates are finite.
    #[inline]
    #[must_use]
    pub fn is_finite(&self) -> bool {
        self.is_valid()
    }

    /// Checks if any coordinate is NaN.
    #[inline]
    #[must_use]
    pub fn is_nan(&self) -> bool {
        let x_f32: f64 = self.x.into();
        let y_f32: f64 = self.y.into();
        x_f32.is_nan() || y_f32.is_nan()
    }
}

// ============================================================================
// Legacy Generic Methods (T: Clone + Debug + Default + PartialEq)
// ============================================================================

impl<T> Point<T>
where
    T: CoordinateSpace + Clone + fmt::Debug + Default + PartialEq,
{
    /// Applies a transformation function to both coordinates.
    ///
    /// This enables converting between different unit types.
    ///
    /// # Examples
    ///
    /// ```
    /// use flui_foundation::geometry::Point;
    ///
    /// let p: Point = Point::new(3.0, 4.0);
    /// let p_doubled: Point = p.map(|coord| coord * 2.0);
    /// assert_eq!(p_doubled, Point::new(6.0, 8.0));
    /// ```
    #[inline]
    #[must_use]
    pub fn map<U>(self, f: impl Fn(T) -> U) -> Point<U>
    where
        U: CoordinateSpace,
    {
        Point {
            x: f(self.x),
            y: f(self.y),
        }
    }

    /// Returns a point with a new x coordinate.
    #[inline]
    #[must_use]
    pub fn with_x(self, x: T) -> Self {
        Self::new(x, self.y)
    }

    /// Returns a point with a new y coordinate.
    #[inline]
    #[must_use]
    pub fn with_y(self, y: T) -> Self {
        Self::new(self.x, y)
    }
}

// ============================================================================
// Accessors & Conversion (f64 specialization)
// ============================================================================

impl Point<f64> {
    /// Creates a point from a two-element array.
    #[inline]
    #[must_use]
    pub const fn from_array(a: [f64; 2]) -> Self {
        Self::new(a[0], a[1])
    }

    /// Creates a point from a tuple.
    #[inline]
    #[must_use]
    pub const fn from_tuple(t: (f64, f64)) -> Self {
        Self::new(t.0, t.1)
    }

    /// Converts to a vector with same coordinates.
    #[inline]
    #[must_use]
    pub const fn to_vec2(self) -> Vec2<f64> {
        Vec2::new(self.x, self.y)
    }
}

// ============================================================================
// Geometric Operations (f64 only)
// ============================================================================

impl<T> Point<T>
where
    T: NumericUnit + Into<f64> + FloatUnit,
{
    /// Euclidean distance to another point.
    ///
    /// Coordinates are converted to `f64` before subtraction so `f32`
    /// differences can use the full range of the returned type.
    ///
    /// # Examples
    ///
    /// ```
    /// use flui_foundation::geometry::Point;
    ///
    /// let p1 = Point::new(0.0, 0.0);
    /// let p2 = Point::new(3.0, 4.0);
    /// assert_eq!(p1.distance(p2), 5.0);
    /// ```
    #[inline]
    #[must_use]
    pub fn distance(self, other: Self) -> f64 {
        let dx = other.x.into() - self.x.into();
        let dy = other.y.into() - self.y.into();
        dx.hypot(dy)
    }

    /// Squared euclidean distance to another point.
    ///
    /// Coordinates are converted to `f64` before subtraction, as in
    /// [`distance`](Self::distance). Comparing squared distances avoids the
    /// square root, but the result may overflow sooner than the distance.
    #[inline]
    #[must_use]
    pub fn distance_squared(self, other: Self) -> f64 {
        let dx = other.x.into() - self.x.into();
        let dy = other.y.into() - self.y.into();
        dx * dx + dy * dy
    }

    /// Midpoint between this point and another.
    ///
    /// Finite coordinates cannot overflow while averaging. Primitive floats use
    /// their native standard-library midpoint; NaN coordinates or opposite
    /// infinities produce NaN in that coordinate.
    ///
    /// # Examples
    ///
    /// ```
    /// use flui_foundation::geometry::Point;
    ///
    /// let p1 = Point::new(0.0, 0.0);
    /// let p2 = Point::new(10.0, 20.0);
    /// assert_eq!(p1.midpoint(p2), Point::new(5.0, 10.0));
    /// ```
    #[inline]
    #[must_use]
    pub fn midpoint(self, other: Self) -> Self {
        Self::new(
            FloatUnit::midpoint(self.x, other.x),
            FloatUnit::midpoint(self.y, other.y),
        )
    }
}

impl Point<f64> {}

// ============================================================================
// Interpolation (generic with NumericUnit)
// ============================================================================

impl<T> Point<T>
where
    T: NumericUnit + Into<f64> + FloatUnit,
{
    /// Linear interpolation between two points.
    ///
    /// - `t = 0.0` returns `self`
    /// - `t = 0.5` returns midpoint
    /// - `t = 1.0` returns `other`
    #[inline]
    #[must_use]
    pub fn lerp(self, other: Self, t: f64) -> Self {
        let x0: f64 = self.x.into();
        let y0: f64 = self.y.into();
        let x1: f64 = other.x.into();
        let y1: f64 = other.y.into();

        Self::new(
            T::from_f64(x0 + (x1 - x0) * t),
            T::from_f64(y0 + (y1 - y0) * t),
        )
    }
}

// ============================================================================
// Component-wise Operations (generic with PartialOrd)
// ============================================================================

impl<T> Point<T>
where
    T: CoordinateSpace + PartialOrd + Clone + fmt::Debug + Default + PartialEq,
{
    /// Returns a point with the minimum of each coordinate.
    #[inline]
    #[must_use]
    pub fn min(self, other: Self) -> Self {
        Self {
            x: if self.x <= other.x { self.x } else { other.x },
            y: if self.y <= other.y { self.y } else { other.y },
        }
    }

    /// Returns a point with the maximum of each coordinate.
    #[inline]
    #[must_use]
    pub fn max(self, other: Self) -> Self {
        Self {
            x: if self.x >= other.x { self.x } else { other.x },
            y: if self.y >= other.y { self.y } else { other.y },
        }
    }

    /// Clamps each coordinate between min and max values.
    #[inline]
    #[must_use]
    pub fn clamp(self, min: Self, max: Self) -> Self {
        self.max(min).min(max)
    }
}

// ============================================================================
// f64-specific operations
// ============================================================================

impl Point<f64> {
    /// Returns a point with absolute values of both coordinates.
    #[inline]
    #[must_use]
    pub fn abs(self) -> Self {
        Self::new(self.x.abs(), self.y.abs())
    }

    /// Returns the minimum coordinate value.
    #[inline]
    #[must_use]
    pub fn min_element(self) -> f64 {
        self.x.min(self.y)
    }

    /// Returns the maximum coordinate value.
    #[inline]
    #[must_use]
    pub fn max_element(self) -> f64 {
        self.x.max(self.y)
    }
}

// ============================================================================
// Rounding Operations (f64 only)
// ============================================================================

impl Point<f64> {
    /// Rounds both coordinates to the nearest integer.
    #[inline]
    #[must_use]
    pub fn round(self) -> Self {
        Self::new(self.x.round(), self.y.round())
    }

    /// Rounds both coordinates up.
    #[inline]
    #[must_use]
    pub fn ceil(self) -> Self {
        Self::new(self.x.ceil(), self.y.ceil())
    }

    /// Rounds both coordinates down.
    #[inline]
    #[must_use]
    pub fn floor(self) -> Self {
        Self::new(self.x.floor(), self.y.floor())
    }

    /// Truncates both coordinates toward zero.
    #[inline]
    #[must_use]
    pub fn trunc(self) -> Self {
        Self::new(self.x.trunc(), self.y.trunc())
    }

    /// Expands both coordinates away from zero.
    #[inline]
    #[must_use]
    pub fn expand(self) -> Self {
        Self::new(
            if self.x >= 0.0 {
                self.x.ceil()
            } else {
                self.x.floor()
            },
            if self.y >= 0.0 {
                self.y.ceil()
            } else {
                self.y.floor()
            },
        )
    }

    /// Returns the fractional part of each coordinate.
    #[inline]
    #[must_use]
    pub fn fract(self) -> Self {
        Self::new(self.x.fract(), self.y.fract())
    }
}

// ============================================================================
// Validation (f64 only)
// ============================================================================

impl Point<f64> {}

// ============================================================================
// Operators: Point - Point = Vec2 (generic)
// ============================================================================

impl<T> Sub for Point<T>
where
    T: NumericUnit,
{
    type Output = Vec2<T>;

    /// Returns the displacement vector from `rhs` to `self`.
    ///
    /// # Examples
    ///
    /// ```
    /// use flui_foundation::geometry::{Point, Vec2};
    ///
    /// let p1 = Point::<f64>::new(10.0, 20.0);
    /// let p2 = Point::<f64>::new(3.0, 5.0);
    /// let v: Vec2 = p1 - p2;
    /// assert_eq!(v, Vec2::new(7.0, 15.0));
    ///
    /// // Works with Pixels too
    /// let p1 = Point::new(100.0, 200.0);
    /// let p2 = Point::new(30.0, 50.0);
    /// let v: Vec2 = p1 - p2;
    /// assert_eq!(v.x, 70.0);
    /// ```
    #[inline]
    fn sub(self, rhs: Self) -> Vec2<T> {
        Vec2::new(T::sub(self.x, rhs.x), T::sub(self.y, rhs.y))
    }
}

// ============================================================================
// Operators: Point ± Vec2 = Point (generic)
// ============================================================================

impl<T> Add<Vec2<T>> for Point<T>
where
    T: NumericUnit,
{
    type Output = Self;

    #[inline]
    fn add(self, rhs: Vec2<T>) -> Self {
        Self::new(T::add(self.x, rhs.x), T::add(self.y, rhs.y))
    }
}

impl<T> AddAssign<Vec2<T>> for Point<T>
where
    T: NumericUnit,
{
    #[inline]
    fn add_assign(&mut self, rhs: Vec2<T>) {
        self.x = T::add(self.x, rhs.x);
        self.y = T::add(self.y, rhs.y);
    }
}

impl<T> Sub<Vec2<T>> for Point<T>
where
    T: NumericUnit,
{
    type Output = Self;

    #[inline]
    fn sub(self, rhs: Vec2<T>) -> Self {
        Self::new(T::sub(self.x, rhs.x), T::sub(self.y, rhs.y))
    }
}

impl<T> SubAssign<Vec2<T>> for Point<T>
where
    T: NumericUnit,
{
    #[inline]
    fn sub_assign(&mut self, rhs: Vec2<T>) {
        self.x = T::sub(self.x, rhs.x);
        self.y = T::sub(self.y, rhs.y);
    }
}

// ============================================================================
// Operators: Point ± Offset = Point (generic)
// ============================================================================

impl<T> Add<Offset<T>> for Point<T>
where
    T: NumericUnit,
{
    type Output = Self;

    /// The position `rhs` away from `self`. The scalars must match, so a logical point
    /// cannot be moved by a device-grid offset.
    #[inline]
    fn add(self, rhs: Offset<T>) -> Self {
        Self::new(T::add(self.x, rhs.dx), T::add(self.y, rhs.dy))
    }
}

impl<T> AddAssign<Offset<T>> for Point<T>
where
    T: NumericUnit,
{
    #[inline]
    fn add_assign(&mut self, rhs: Offset<T>) {
        *self = *self + rhs;
    }
}

impl<T> Sub<Offset<T>> for Point<T>
where
    T: NumericUnit,
{
    type Output = Self;

    #[inline]
    fn sub(self, rhs: Offset<T>) -> Self {
        Self::new(T::sub(self.x, rhs.dx), T::sub(self.y, rhs.dy))
    }
}

impl<T> SubAssign<Offset<T>> for Point<T>
where
    T: NumericUnit,
{
    #[inline]
    fn sub_assign(&mut self, rhs: Offset<T>) {
        *self = *self - rhs;
    }
}

// ============================================================================
// Operators: Scalar multiplication/division (generic)
// ============================================================================

impl<T, Rhs> Mul<Rhs> for Point<T>
where
    T: CoordinateSpace + Mul<Rhs, Output = T> + Clone + fmt::Debug + Default + PartialEq,
    Rhs: Clone,
{
    type Output = Point<T>;

    #[inline]
    fn mul(self, rhs: Rhs) -> Point<T> {
        Point {
            x: self.x * rhs.clone(),
            y: self.y * rhs,
        }
    }
}

// Reverse multiplication: f64 * Point
impl Mul<Point<f64>> for f64 {
    type Output = Point<f64>;

    #[inline]
    fn mul(self, rhs: Point<f64>) -> Point<f64> {
        Point {
            x: self * rhs.x,
            y: self * rhs.y,
        }
    }
}

impl<T, Rhs> Div<Rhs> for Point<T>
where
    T: CoordinateSpace + Div<Rhs, Output = T> + Clone + fmt::Debug + Default + PartialEq,
    Rhs: Clone,
{
    type Output = Point<T>;

    #[inline]
    fn div(self, rhs: Rhs) -> Point<T> {
        Point {
            x: self.x / rhs.clone(),
            y: self.y / rhs,
        }
    }
}

impl<T, Rhs> MulAssign<Rhs> for Point<T>
where
    T: CoordinateSpace + MulAssign<Rhs> + Clone + fmt::Debug + Default + PartialEq,
    Rhs: Clone,
{
    #[inline]
    fn mul_assign(&mut self, rhs: Rhs) {
        self.x *= rhs.clone();
        self.y *= rhs;
    }
}

impl<T, Rhs> DivAssign<Rhs> for Point<T>
where
    T: CoordinateSpace + DivAssign<Rhs> + Clone + fmt::Debug + Default + PartialEq,
    Rhs: Clone,
{
    #[inline]
    fn div_assign(&mut self, rhs: Rhs) {
        self.x /= rhs.clone();
        self.y /= rhs;
    }
}

impl<T> Neg for Point<T>
where
    T: CoordinateSpace + Neg<Output = T> + Clone + fmt::Debug + Default + PartialEq,
{
    type Output = Self;

    #[inline]
    fn neg(self) -> Self {
        Self {
            x: -self.x,
            y: -self.y,
        }
    }
}

// ============================================================================
// Checked Arithmetic (NumericUnit with validation)
// ============================================================================

impl<T: NumericUnit> Point<T>
where
    T: Into<f64> + FloatUnit,
{
    /// Checked addition with a vector, returns None if result is invalid.
    ///
    /// # Examples
    ///
    /// ```
    /// use flui_foundation::geometry::Point;
    ///
    /// let p = Point::<f64>::new(1.0, 2.0);
    /// let result = p.checked_add_vec(3.0, 4.0);
    /// assert!(result.is_some());
    /// assert_eq!(result.unwrap(), Point::new(4.0, 6.0));
    /// ```
    #[inline]
    #[must_use]
    pub fn checked_add_vec(self, dx: T, dy: T) -> Option<Self> {
        let result = Self {
            x: self.x.add(dx),
            y: self.y.add(dy),
        };

        if result.is_valid() {
            Some(result)
        } else {
            None
        }
    }

    /// Saturating addition with a vector, clamps invalid values to valid range.
    ///
    /// # Examples
    ///
    /// ```
    /// use flui_foundation::geometry::Point;
    ///
    /// let p = Point::<f64>::new(1.0, 2.0);
    /// let result = p.saturating_add_vec((f64::NAN), 4.0);
    /// // NaN gets clamped to 0
    /// assert_eq!(result.x, 0.0);
    /// assert_eq!(result.y, 6.0);
    /// ```
    #[inline]
    #[must_use]
    pub fn saturating_add_vec(self, dx: T, dy: T) -> Self {
        Self::new_clamped(self.x.add(dx), self.y.add(dy))
    }

    /// Checked scalar multiplication, returns None if result is invalid.
    ///
    /// # Examples
    ///
    /// ```
    /// use flui_foundation::geometry::Point;
    ///
    /// let p = Point::<f64>::new(1.0, 2.0);
    /// let result = p.checked_mul(2.0);
    /// assert!(result.is_some());
    /// assert_eq!(result.unwrap(), Point::new(2.0, 4.0));
    ///
    /// let infinity = p.checked_mul(f64::INFINITY);
    /// assert!(infinity.is_none());
    /// ```
    #[inline]
    #[must_use]
    pub fn checked_mul(self, scalar: f64) -> Option<Self> {
        let x_f32: f64 = self.x.into();
        let y_f32: f64 = self.y.into();
        let result = Self {
            x: T::from_f64(x_f32 * scalar),
            y: T::from_f64(y_f32 * scalar),
        };

        if result.is_valid() {
            Some(result)
        } else {
            None
        }
    }

    /// Saturating scalar multiplication, clamps invalid values to valid range.
    ///
    /// # Examples
    ///
    /// ```
    /// use flui_foundation::geometry::Point;
    ///
    /// let p = Point::<f64>::new(1.0, 2.0);
    /// let result = p.saturating_mul(f64::INFINITY);
    /// assert_eq!(result.x, (f64::MAX));
    /// assert_eq!(result.y, (f64::MAX));
    /// ```
    #[inline]
    #[must_use]
    pub fn saturating_mul(self, scalar: f64) -> Self {
        let x_f32: f64 = self.x.into();
        let y_f32: f64 = self.y.into();
        Self::new_clamped(T::from_f64(x_f32 * scalar), T::from_f64(y_f32 * scalar))
    }
}

// ============================================================================
// Type Conversion Methods (generic)
// ============================================================================

impl<T: CoordinateSpace> Point<T> {
    /// Converts point to different unit type.
    ///
    /// # Examples
    ///
    /// ```
    /// use flui_foundation::geometry::Point;
    ///
    /// let p = Point::<f64>::new(100.0, 200.0);
    /// let p_f32: Point = p.cast();
    /// assert_eq!(p_f32.x, 100.0);
    /// assert_eq!(p_f32.y, 200.0);
    #[inline]
    #[must_use]
    pub fn cast<U>(self) -> Point<U>
    where
        U: CoordinateSpace,
        T: Into<U>,
    {
        Point {
            x: self.x.into(),
            y: self.y.into(),
        }
    }
}

// ============================================================================
// GPU Conversion Methods (NumericUnit → f64)
// ============================================================================

impl<T: NumericUnit> Point<T>
where
    T: Into<f64>,
{
    /// Converts to raw array [x, y] for GPU buffers.
    ///
    /// # Examples
    ///
    /// ```
    /// use flui_foundation::geometry::Point;
    ///
    /// let p = Point::<f64>::new(100.0, 200.0);
    /// let arr = p.to_array();
    /// assert_eq!(arr, [100.0, 200.0]);
    #[inline]
    #[must_use]
    pub fn to_array(self) -> [f64; 2] {
        [self.x.into(), self.y.into()]
    }

    /// Converts to tuple (x, y).
    ///
    /// # Examples
    ///
    /// ```
    /// use flui_foundation::geometry::Point;
    ///
    /// let p = Point::<f64>::new(100.0, 200.0);
    /// let tuple = p.to_tuple();
    /// assert_eq!(tuple, (100.0, 200.0));
    #[inline]
    #[must_use]
    pub fn to_tuple(self) -> (f64, f64) {
        (self.x.into(), self.y.into())
    }
}

// ============================================================================
// From Trait Implementations
// ============================================================================

// Note: We cannot implement From<Point<T>> for Point generically
// because it conflicts with the reflexive impl From<T> for T when T=f64.
// Instead, users should use .cast() or .into() on specific types.

/// Converts from `Point<T>` to `(f64, f64)` for any T that converts to f64.
impl<T: CoordinateSpace> From<Point<T>> for (f64, f64)
where
    T: Into<f64>,
{
    #[inline]
    fn from(p: Point<T>) -> (f64, f64) {
        (p.x.into(), p.y.into())
    }
}

/// Converts from `Point<T>` to `[f64; 2]` for any T that converts to f64.
impl<T: CoordinateSpace> From<Point<T>> for [f64; 2]
where
    T: Into<f64>,
{
    #[inline]
    fn from(p: Point<T>) -> [f64; 2] {
        [p.x.into(), p.y.into()]
    }
}

// ============================================================================
// Conversions (f64 only - specialized)
// ============================================================================

impl From<(f64, f64)> for Point<f64> {
    #[inline]
    fn from((x, y): (f64, f64)) -> Self {
        Self::new(x, y)
    }
}

impl From<[f64; 2]> for Point<f64> {
    #[inline]
    fn from([x, y]: [f64; 2]) -> Self {
        Self::new(x, y)
    }
}

impl From<Vec2<f64>> for Point<f64> {
    #[inline]
    fn from(v: Vec2<f64>) -> Self {
        Self::new(v.x, v.y)
    }
}

// ============================================================================
// Display (generic)
// ============================================================================

impl<T> fmt::Display for Point<T>
where
    T: CoordinateSpace + fmt::Display + Clone + fmt::Debug + Default + PartialEq,
{
    #[inline]
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "({}, {})", self.x, self.y)
    }
}

// ============================================================================
// Convenience function (f64 only)
// ============================================================================

/// Shorthand for `Point::new(x, y)`.
///
/// # Examples
///
/// ```
/// use flui_foundation::geometry::point;
///
/// let p = point(10.0, 20.0);
#[inline]
#[must_use]
pub const fn point(x: f64, y: f64) -> Point<f64> {
    Point::new(x, y)
}

// ============================================================================
// Along trait - Axis-based access (generic)
// ============================================================================

impl<T> super::traits::Along for Point<T>
where
    T: CoordinateSpace + Clone + fmt::Debug + Default + PartialEq,
{
    type Unit = T;

    #[inline]
    fn along(&self, axis: super::axis::Axis) -> Self::Unit {
        match axis {
            super::axis::Axis::Horizontal => self.x,
            super::axis::Axis::Vertical => self.y,
        }
    }

    #[inline]
    fn apply_along(
        &self,
        axis: super::axis::Axis,
        f: impl FnOnce(Self::Unit) -> Self::Unit,
    ) -> Self {
        match axis {
            super::axis::Axis::Horizontal => Self::new(f(self.x), self.y),
            super::axis::Axis::Vertical => Self::new(self.x, f(self.y)),
        }
    }
}

// ============================================================================
// Half trait - Compute half value (generic)
// ============================================================================

impl<T: CoordinateSpace> super::traits::Half for Point<T>
where
    T: super::traits::Half,
{
    #[inline]
    fn half(self) -> Self {
        Self {
            x: self.x.half(),
            y: self.y.half(),
        }
    }
}

// Negate is now replaced by std::ops::Neg (see Neg impl above)

// ============================================================================
// IsZero trait - Zero check (generic)
// ============================================================================

impl<T: CoordinateSpace> super::traits::IsZero for Point<T>
where
    T: super::traits::IsZero,
{
    #[inline]
    fn is_zero(&self) -> bool {
        self.x.is_zero() && self.y.is_zero()
    }
}

// ============================================================================
// Double trait - Compute double value (generic)
// ============================================================================

impl<T: CoordinateSpace> super::traits::Double for Point<T>
where
    T: super::traits::Double,
{
    #[inline]
    fn double(self) -> Self {
        Self {
            x: self.x.double(),
            y: self.y.double(),
        }
    }
}

// ============================================================================
// Sum trait - Iterator support (generic)
// ============================================================================

impl<T> Sum for Point<T>
where
    T: NumericUnit,
{
    #[inline]
    fn sum<I: Iterator<Item = Self>>(iter: I) -> Self {
        iter.fold(Point::default(), |acc, p| {
            Point::new(T::add(acc.x, p.x), T::add(acc.y, p.y))
        })
    }
}

impl<'a, T> Sum<&'a Point<T>> for Point<T>
where
    T: NumericUnit,
{
    #[inline]
    fn sum<I: Iterator<Item = &'a Self>>(iter: I) -> Self {
        iter.fold(Point::default(), |acc, p| {
            Point::new(T::add(acc.x, p.x), T::add(acc.y, p.y))
        })
    }
}

// ============================================================================
// ApproxEq trait - Approximate equality (generic)
// ============================================================================

impl<T: CoordinateSpace> super::traits::ApproxEq for Point<T>
where
    T: super::traits::ApproxEq,
{
    #[inline]
    fn approx_eq_eps(&self, other: &Self, epsilon: f64) -> bool {
        self.x.approx_eq_eps(&other.x, epsilon) && self.y.approx_eq_eps(&other.y, epsilon)
    }
}

// ============================================================================
// Sign trait - Sign operations (generic)
// ============================================================================

impl<T: CoordinateSpace> super::traits::Sign for Point<T>
where
    T: super::traits::Sign + Clone + std::fmt::Debug + Default + PartialEq,
{
    #[inline]
    fn is_positive(&self) -> bool {
        self.x.is_positive() && self.y.is_positive()
    }

    #[inline]
    fn is_negative(&self) -> bool {
        self.x.is_negative() && self.y.is_negative()
    }

    #[inline]
    fn signum(self) -> Self {
        Self {
            x: super::traits::Sign::signum(self.x),
            y: super::traits::Sign::signum(self.y),
        }
    }
}

// ============================================================================
// Specialized implementations for Pixels
// ============================================================================

impl Point<f64> {
    /// Scales the point by a given factor.
    ///
    /// # Examples
    ///
    /// ```
    /// use flui_foundation::geometry::Point;
    ///
    /// let p = Point::new(100.0, 200.0);
    /// let scaled = p.scale(2.0);  // 2x Retina display
    #[inline]
    #[must_use]
    pub fn scale(self, factor: f64) -> Point<f64> {
        Point {
            x: self.x * factor,
            y: self.y * factor,
        }
    }

    /// Calculates the Euclidean distance from the origin (0, 0) to this point.
    ///
    /// # Examples
    ///
    /// ```
    /// use flui_foundation::geometry::Point;
    ///
    /// let p = Point::new(3.0, 4.0);
    /// assert_eq!(p.magnitude(), 5.0);
    #[inline]
    #[must_use]
    pub fn magnitude(self) -> f64 {
        self.x.hypot(self.y)
    }
}

// ============================================================================
// Generic relative positioning (requires Sub)
// ============================================================================

impl<T> Point<T>
where
    T: CoordinateSpace + Sub<T, Output = T> + Clone + fmt::Debug + Default + PartialEq,
{
    /// Returns the position of this point relative to the given origin.
    ///
    /// # Examples
    ///
    /// ```
    /// use flui_foundation::geometry::Point;
    ///
    /// let p = Point::new(100.0, 150.0);
    /// let origin = Point::new(20.0, 30.0);
    /// let relative = p.relative_to(&origin);
    /// assert_eq!(relative, Point::new(80.0, 120.0));
    /// ```
    #[inline]
    #[must_use]
    pub fn relative_to(&self, origin: &Point<T>) -> Point<T> {
        Point {
            x: self.x - origin.x,
            y: self.y - origin.y,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn new_clamped_maps_nan_to_zero_and_infinity_to_the_finite_range() {
        let p = Point::<f64>::new_clamped(f64::NAN, 2.0);
        assert_eq!((p.x, p.y), (0.0, 2.0));
        let p = Point::<f64>::new_clamped(f64::INFINITY, f64::NEG_INFINITY);
        assert_eq!((p.x, p.y), (f64::MAX, f64::MIN));
    }

    fn checked_operations_reject_non_finite_results() {
        let p = Point::new(1.0, 2.0);
        assert_eq!(p.checked_add_vec(3.0, 4.0), Some(Point::new(4.0, 6.0)));
        assert!(p.checked_add_vec(f64::NAN, 4.0).is_none());
        assert_eq!(p.checked_mul(2.0), Some(Point::new(2.0, 4.0)));
        assert!(p.checked_mul(f64::INFINITY).is_none());
    }

    #[test]
    fn point_contract() {
        crate::test_cases::run_cases(&[
            (
                "new clamped maps nan to zero and infinity to the finite range",
                new_clamped_maps_nan_to_zero_and_infinity_to_the_finite_range,
            ),
            (
                "checked operations reject non finite results",
                checked_operations_reject_non_finite_results,
            ),
        ]);
    }
}
