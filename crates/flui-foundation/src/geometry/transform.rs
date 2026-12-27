//! 2D Transform API - High-level, type-safe transformations
//!
//! Provides an ergonomic API for working with 2D transformations that compiles
//! down to efficient Matrix4 operations.
//!
//! # Philosophy
//!
//! This API is built around these principles:
//! - **Declarative**: Express what you want, not how to build the matrix
//! - **Composable**: Chain transforms with `.then()` for readability
//! - **Type-Safe**: Compile-time guarantees about transform correctness
//! - **Zero-Cost**: Compiles to direct Matrix4 operations
//!
//! # Examples
//!
//! ## Basic Transforms
//!
//! ```rust
//! use flui_foundation::geometry::{Transform, Matrix4, Offset};
//! use std::f64::consts::PI;
//!
//! // Translation - move by offset
//! let t = Transform::translate(50.0, 100.0);
//! let t = Transform::translate_offset(Offset::new(50.0, 100.0));
//!
//! // Rotation - spin around origin
//! let t = Transform::rotate(PI / 4.0);          // Radians
//! let t = Transform::rotate_degrees(45.0);      // Degrees
//!
//! // Scale - resize uniformly or independently
//! let t = Transform::scale(2.0);                // Uniform 2x
//! let t = Transform::scale_xy(2.0, 3.0);        // 2x width, 3x height
//! ```
//!
//! ## Skew Transforms (Shear)
//!
//! ```rust
//! # use flui_foundation::geometry::{Matrix4, Offset, Transform};
//! # use std::f64::consts::PI;
//! // Italic text effect - horizontal shear
//! let italic = Transform::skew(0.2, 0.0);
//! // Result: text leans right at ~11.3° angle
//!
//! // Both axes at once: a square becomes a rhombus. A skew keeps parallel
//! // lines parallel, so it gives no perspective and no trapezoid.
//! let both = Transform::skew(0.3, 0.3);
//! ```
//!
//! ## Pivot Point Transforms
//!
//! ```rust
//! # use flui_foundation::geometry::{Matrix4, Offset, Transform};
//! # use std::f64::consts::PI;
//! // Rotate button around its center (not origin)
//! let button_center = (100.0, 50.0);
//! let t = Transform::rotate_around(
//!     PI / 4.0,              // 45° rotation
//!     button_center.0,       // pivot X
//!     button_center.1,       // pivot Y
//! );
//!
//! // Scale icon around its center
//! let icon_center = (64.0, 64.0);
//! let t = Transform::scale_around(
//!     2.0, 2.0,              // 2x scale
//!     icon_center.0,         // pivot X
//!     icon_center.1,         // pivot Y
//! );
//! ```
//!
//! ## Composition (Fluent API)
//!
//! ```rust
//! # use flui_foundation::geometry::{Matrix4, Offset, Transform};
//! # use std::f64::consts::PI;
//! // Transforms applied left-to-right: translate → rotate → scale
//! let transform = Transform::translate(50.0, 50.0)
//!     .then(Transform::rotate(PI / 4.0))
//!     .then(Transform::scale(2.0));
//!
//! // Automatic optimization - Identity is eliminated
//! let t = Transform::translate(10.0, 10.0)
//!     .then(Transform::Identity);  // No-op, removed
//! assert_eq!(t, Transform::translate(10.0, 10.0));
//!
//! // Nested compositions are flattened
//! let t1 = Transform::translate(10.0, 10.0)
//!     .then(Transform::rotate(PI / 4.0));
//! let t2 = Transform::scale(2.0)
//!     .then(Transform::skew(0.1, 0.0));
//! let combined = t1.then(t2);  // Single Compose with 4 transforms
//! assert!(matches!(&combined, Transform::Compose(parts) if parts.len() == 4));
//! ```
//!
//! ## Conversion to Matrix4 (Idiomatic Rust)
//!
//! ```rust
//! # use flui_foundation::geometry::{Matrix4, Offset, Transform};
//! # use std::f64::consts::PI;
//! let transform = Transform::rotate(PI / 4.0);
//!
//! // Owned conversion (consumes transform)
//! let matrix: Matrix4 = transform.into();
//!
//! // Reference conversion (borrows, transform still usable)
//! let transform = Transform::rotate(PI / 4.0);
//! let matrix: Matrix4 = (&transform).into();
//! let matrix2: Matrix4 = transform.into();  // Can still use it
//!
//! // Backward compatible method
//! let transform = Transform::scale(2.0);
//! let matrix = transform.to_matrix();
//! ```
//!
//! ## Query Transform Properties
//!
//! ```rust
//! # use flui_foundation::geometry::{Matrix4, Offset, Transform};
//! # use std::f64::consts::PI;
//! let transform = Transform::translate(10.0, 20.0)
//!     .then(Transform::rotate(PI / 4.0))
//!     .then(Transform::scale(2.0))
//!     .then(Transform::skew(0.1, 0.0));
//!
//! assert!(transform.has_translation());
//! assert!(transform.has_rotation());
//! assert!(transform.has_scale());
//! assert!(transform.has_skew());
//! assert!(!transform.is_identity());
//! ```
//!
//! ## Inverse Transforms
//!
//! ```rust
//! # use flui_foundation::geometry::{Matrix4, Offset, Transform};
//! # use std::f64::consts::PI;
//! // For hit testing, reverse animations
//! let forward = Transform::translate(100.0, 50.0)
//!     .then(Transform::rotate(PI / 4.0));
//!
//! let backward = forward.inverse().unwrap();
//!
//! // Non-invertible transforms return None
//! let t = Transform::scale(0.0);  // Scale by zero
//! assert!(t.inverse().is_none());
//! ```
//!
//! ## Real-World Use Cases
//!
//! ```rust
//! # use flui_foundation::geometry::{Matrix4, Offset, Transform};
//! # use std::f64::consts::PI;
//! # let (pan_x, pan_y, zoom_level, time) = (10.0, 20.0, 1.5, 0.25);
//! # let (center_x, center_y, progress) = (32.0, 32.0, 0.5);
//! # let (card_center_x, card_center_y) = (100.0, 60.0);
//! # let (text, curve_height) = ("FLUI", 12.0);
//! // UI Container with zoom and pan
//! let container_transform = Transform::translate(pan_x, pan_y)
//!     .then(Transform::scale(zoom_level));
//!
//! // Animated rotating loader
//! let angle = time * 2.0 * PI;  // Full rotation per second
//! let loader = Transform::rotate_around(
//!     angle,
//!     center_x, center_y,
//! );
//!
//! // A card that tilts as it turns (a skew, not a perspective)
//! let flip_angle = PI * progress;
//! let card = Transform::rotate_around(flip_angle, card_center_x, card_center_y)
//!     .then(Transform::skew(0.2 * progress, 0.0));
//!
//! // Text on curved path (with rotation and offset)
//! for (i, ch) in text.chars().enumerate() {
//!     let angle = i as f64 * 0.1;
//!     let t = Transform::rotate(angle)
//!         .then(Transform::translate(i as f64 * 10.0, curve_height));
//!     // Draw character with transform
//! }
//! ```

use std::f64::consts::PI;

use super::{Matrix4, Offset};

/// High-level 2D transformation API
///
/// Represents common 2D transformations in a type-safe, composable way.
/// Each variant compiles down to efficient Matrix4 operations.
///
/// # Transform Order
///
/// When composing transforms with `.then()`, they are applied in the order
/// specified:
///
/// ```rust
/// # use flui_foundation::geometry::Transform;
/// # use std::f64::consts::PI;
/// // Translate THEN rotate THEN scale
/// let transform = Transform::translate(10.0, 10.0)
///     .then(Transform::rotate(PI / 4.0))
///     .then(Transform::scale(2.0));
/// # let _ = transform;
/// ```
///
/// The semantics match the Canvas2D API.
#[derive(Debug, Clone, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[non_exhaustive]
pub enum Transform {
    /// Identity transform (no transformation)
    #[default]
    Identity,

    /// Translation by (x, y) offset
    Translate {
        /// X-axis translation offset
        x: f64,
        /// Y-axis translation offset
        y: f64,
    },

    /// Rotation by angle in radians (counter-clockwise)
    Rotate {
        /// Rotation angle in radians (counter-clockwise)
        angle: f64,
    },

    /// Uniform scale (same factor for X and Y)
    Scale {
        /// Scale factor (applies to both X and Y axes)
        factor: f64,
    },

    /// Non-uniform scale (different factors for X and Y)
    ScaleXY {
        /// X-axis scale factor
        x: f64,
        /// Y-axis scale factor
        y: f64,
    },

    /// Skew transform (shear along X and Y axes)
    ///
    /// Common use cases:
    /// - Italic text: `Skew { x: 0.2, y: 0.0 }`
    /// - A square to a rhombus: `Skew { x: 0.3, y: 0.3 }` (parallel lines stay parallel, so a
    ///   skew gives no perspective)
    Skew {
        /// Skew angle along X-axis in radians (horizontal shear)
        x: f64,
        /// Skew angle along Y-axis in radians (vertical shear)
        y: f64,
    },

    /// Rotation around a specific pivot point
    ///
    /// Equivalent to: translate(-pivot) → rotate(angle) → translate(pivot)
    RotateAround {
        /// Rotation angle in radians (counter-clockwise)
        angle: f64,
        /// Pivot point X coordinate
        pivot_x: f64,
        /// Pivot point Y coordinate
        pivot_y: f64,
    },

    /// Scale around a specific pivot point
    ///
    /// Equivalent to: translate(-pivot) → scale(x, y) → translate(pivot)
    ScaleAround {
        /// X-axis scale factor
        x: f64,
        /// Y-axis scale factor
        y: f64,
        /// Pivot point X coordinate
        pivot_x: f64,
        /// Pivot point Y coordinate
        pivot_y: f64,
    },

    /// Composition of multiple transforms (applied in order)
    ///
    /// Transforms are applied left-to-right (first to last).
    Compose(Vec<Transform>),

    /// Raw matrix transform (escape hatch for complex cases)
    ///
    /// Use this when you need full control or have a precomputed matrix.
    /// For most cases, prefer the typed variants above.
    Matrix(Box<Matrix4>),
}

const _: () = assert!(std::mem::size_of::<Transform>() <= 40);

impl Transform {
    // ===== Convenience Constructors =====

    /// Create a translation transform
    #[inline]
    pub fn translate(x: f64, y: f64) -> Self {
        Self::Translate { x, y }
    }

    /// Create a translation transform from an Offset
    #[inline]
    pub fn translate_offset(offset: Offset<f64>) -> Self {
        Self::Translate {
            x: offset.dx,
            y: offset.dy,
        }
    }

    /// Create a rotation transform (angle in radians, counter-clockwise)
    #[inline]
    pub fn rotate(angle: f64) -> Self {
        Self::Rotate { angle }
    }

    /// Create a rotation transform (angle in degrees, counter-clockwise)
    #[inline]
    pub fn rotate_degrees(degrees: f64) -> Self {
        Self::Rotate {
            angle: degrees * PI / 180.0,
        }
    }

    /// Create a uniform scale transform (same factor for X and Y)
    #[inline]
    pub fn scale(factor: f64) -> Self {
        Self::Scale { factor }
    }

    /// Create a non-uniform scale transform (different factors for X and Y)
    #[inline]
    pub fn scale_xy(x: f64, y: f64) -> Self {
        Self::ScaleXY { x, y }
    }

    /// Create a skew transform (shear along X and Y axes)
    ///
    /// Angles in radians. For italic text, use `skew(0.2, 0.0)`.
    #[inline]
    pub fn skew(x: f64, y: f64) -> Self {
        Self::Skew { x, y }
    }

    /// Create a rotation around a pivot point
    #[inline]
    pub fn rotate_around(angle: f64, pivot_x: f64, pivot_y: f64) -> Self {
        Self::RotateAround {
            angle,
            pivot_x,
            pivot_y,
        }
    }

    /// Create a scale around a pivot point
    #[inline]
    pub fn scale_around(x: f64, y: f64, pivot_x: f64, pivot_y: f64) -> Self {
        Self::ScaleAround {
            x,
            y,
            pivot_x,
            pivot_y,
        }
    }

    /// Create identity transform
    #[inline]
    pub fn identity() -> Self {
        Self::Identity
    }

    /// Create from a raw Matrix4
    #[inline]
    pub fn from_matrix(matrix: Matrix4) -> Self {
        Self::Matrix(Box::new(matrix))
    }

    // ===== Composition API =====

    /// Chain this transform with another (applies this transform THEN other)
    ///
    /// # Examples
    ///
    /// ```rust
    /// # use flui_foundation::geometry::{Matrix4, Transform};
    /// # use std::f64::consts::PI;
    /// let transform = Transform::translate(10.0, 10.0)
    ///     .then(Transform::rotate(PI / 4.0))
    ///     .then(Transform::scale(2.0));
    /// ```
    #[inline]
    pub fn then(self, other: Transform) -> Self {
        match (self, other) {
            // Identity optimizations
            (Transform::Identity, other) => other,
            (this, Transform::Identity) => this,

            // Flatten nested compositions
            (Transform::Compose(mut transforms), Transform::Compose(mut other_transforms)) => {
                transforms.append(&mut other_transforms);
                Transform::Compose(transforms)
            }
            (Transform::Compose(mut transforms), other) => {
                transforms.push(other);
                Transform::Compose(transforms)
            }
            (this, Transform::Compose(other_transforms)) => {
                let mut transforms = Vec::with_capacity(1 + other_transforms.len());
                transforms.push(this);
                transforms.extend(other_transforms);
                Transform::Compose(transforms)
            }

            // Build new composition
            (this, other) => Transform::Compose(vec![this, other]),
        }
    }

    /// Convenience alias for `then()` for chaining
    #[inline]
    pub fn and_then(self, other: Transform) -> Self {
        self.then(other)
    }

    // ===== Internal Matrix Conversion =====

    /// Internal method for matrix conversion
    ///
    /// Use `Into<Matrix4>` trait instead: `let matrix: Matrix4 =
    /// transform.into();`
    fn to_matrix_internal(&self) -> Matrix4 {
        match self {
            Transform::Identity => Matrix4::identity(),

            Transform::Translate { x, y } => Matrix4::translation(*x, *y, 0.0),

            Transform::Rotate { angle } => Matrix4::rotation_z(*angle),

            Transform::Scale { factor } => Matrix4::scaling(*factor, *factor, 1.0),

            Transform::ScaleXY { x, y } => Matrix4::scaling(*x, *y, 1.0),

            Transform::Skew { x, y } => Matrix4::skew_2d(*x, *y),

            Transform::RotateAround {
                angle,
                pivot_x,
                pivot_y,
            } => {
                // translate(-pivot) * rotate(angle) * translate(pivot)
                Matrix4::translation(*pivot_x, *pivot_y, 0.0)
                    * Matrix4::rotation_z(*angle)
                    * Matrix4::translation(-pivot_x, -pivot_y, 0.0)
            }

            Transform::ScaleAround {
                x,
                y,
                pivot_x,
                pivot_y,
            } => {
                // translate(-pivot) * scale(x, y) * translate(pivot)
                Matrix4::translation(*pivot_x, *pivot_y, 0.0)
                    * Matrix4::scaling(*x, *y, 1.0)
                    * Matrix4::translation(-pivot_x, -pivot_y, 0.0)
            }

            Transform::Compose(transforms) => {
                // Apply transforms left-to-right (multiply matrices right-to-left)
                transforms
                    .iter()
                    .map(Transform::to_matrix_internal)
                    .fold(Matrix4::identity(), |acc, matrix| matrix * acc)
            }

            Transform::Matrix(matrix) => **matrix,
        }
    }

    /// Convenience method for backward compatibility
    ///
    /// Prefer using `.into()` trait: `let matrix: Matrix4 = transform.into();`
    #[inline]
    pub fn to_matrix(&self) -> Matrix4 {
        self.to_matrix_internal()
    }

    // ===== Query Methods =====

    /// Check if this is an identity transform (no transformation)
    #[inline]
    pub fn is_identity(&self) -> bool {
        match self {
            Transform::Identity => true,
            Transform::Matrix(m) => m.is_identity(),
            Transform::Compose(transforms) => transforms.iter().all(Transform::is_identity),
            _ => false,
        }
    }

    /// Check if this transform includes translation
    #[inline]
    pub fn has_translation(&self) -> bool {
        match self {
            Transform::Translate { .. }
            | Transform::RotateAround { .. }
            | Transform::ScaleAround { .. } => true,
            Transform::Compose(transforms) => transforms.iter().any(Transform::has_translation),
            Transform::Matrix(m) => m.m[12] != 0.0 || m.m[13] != 0.0,
            _ => false,
        }
    }

    /// Check if this transform includes rotation
    #[inline]
    pub fn has_rotation(&self) -> bool {
        match self {
            Transform::Rotate { .. } | Transform::RotateAround { .. } => true,
            Transform::Compose(transforms) => transforms.iter().any(Transform::has_rotation),
            _ => false,
        }
    }

    /// Check if this transform includes scaling
    #[inline]
    pub fn has_scale(&self) -> bool {
        match self {
            Transform::Scale { .. } | Transform::ScaleXY { .. } | Transform::ScaleAround { .. } => {
                true
            }
            Transform::Compose(transforms) => transforms.iter().any(Transform::has_scale),
            _ => false,
        }
    }

    /// Check if this transform includes skew
    #[inline]
    pub fn has_skew(&self) -> bool {
        match self {
            Transform::Skew { .. } => true,
            Transform::Compose(transforms) => transforms.iter().any(Transform::has_skew),
            _ => false,
        }
    }

    // ===== Inversion =====

    /// Computes a finite inverse, preserving simple analytical variants.
    ///
    /// Translation and rotation require finite inputs. Scaling requires finite,
    /// nonzero inputs with finite reciprocals; there is no epsilon cutoff.
    /// Complex variants use [`Matrix4::try_inverse`] and its computed range limits.
    #[inline]
    pub fn inverse(&self) -> Option<Transform> {
        fn finite_reciprocal(value: f64) -> Option<f64> {
            if !value.is_finite() || value == 0.0 {
                return None;
            }
            let reciprocal = value.recip();
            if reciprocal.is_finite() {
                Some(reciprocal)
            } else {
                None
            }
        }

        match self {
            Transform::Identity => Some(Transform::Identity),
            Transform::Translate { x, y } if x.is_finite() && y.is_finite() => {
                Some(Transform::Translate { x: -x, y: -y })
            }
            Transform::Rotate { angle } if angle.is_finite() => {
                Some(Transform::Rotate { angle: -angle })
            }
            Transform::Translate { .. } | Transform::Rotate { .. } => None,
            Transform::Scale { factor } => {
                finite_reciprocal(*factor).map(|factor| Transform::Scale { factor })
            }
            Transform::ScaleXY { x, y } => Some(Transform::ScaleXY {
                x: finite_reciprocal(*x)?,
                y: finite_reciprocal(*y)?,
            }),
            _ => self
                .to_matrix_internal()
                .try_inverse()
                .map(Transform::from_matrix),
        }
    }

    /// Decompose a 2D affine transform into translate, rotate, and scale
    /// components
    ///
    /// This is useful for applying transforms via painter APIs that only
    /// support primitive operations (translate, rotate, scale) rather than
    /// arbitrary matrices.
    ///
    /// # Returns
    ///
    /// A tuple of (translation, rotation_radians, scale_x, scale_y).
    /// Column lengths use `f64::hypot`, and the signed second scale uses a
    /// normalized determinant when direct products overflow or underflow,
    /// avoiding intermediate range loss for finite scales. Below the existing epsilon threshold, rotation is
    /// zero and the second scale is its unsigned column length.
    ///
    /// # Examples
    ///
    /// ```rust
    /// # use flui_foundation::geometry::{Matrix4, Transform};
    /// # use std::f64::consts::PI;
    /// let transform = Transform::translate(50.0, 100.0)
    ///     .then(Transform::rotate(PI / 4.0))
    ///     .then(Transform::scale_xy(2.0, 3.0));
    ///
    /// let (tx, ty, rotation, sx, sy) = transform.decompose();
    /// // Apply via painter: translate(tx, ty) → rotate(rotation) → scale(sx, sy)
    /// ```
    #[inline]
    pub fn decompose(&self) -> (f64, f64, f64, f64, f64) {
        let matrix = self.to_matrix_internal();

        // Extract translation from matrix (m[12], m[13] are 2D translation)
        let tx = matrix.m[12];
        let ty = matrix.m[13];

        // For 2D affine transforms, the matrix looks like:
        // [ m[0]  m[4]  0   m[12] ]   [ a  c  0  tx ]
        // [ m[1]  m[5]  0   m[13] ] = [ b  d  0  ty ]
        // [ m[2]  m[6]  1   m[14] ]   [ 0  0  1  0  ]
        // [ m[3]  m[7]  0   m[15] ]   [ 0  0  0  1  ]

        let a = matrix.m[0];
        let b = matrix.m[1];
        let c = matrix.m[4];
        let d = matrix.m[5];

        // Extract scale from column vectors
        let sx = a.hypot(b);
        let sy = if sx > f64::EPSILON {
            let det = a * d - b * c;
            if det.is_finite() && det != 0.0 {
                // Keep direct products when representable: normalizing a much
                // smaller component first can underflow it before multiplication.
                det / sx
            } else {
                // Normalize only at range loss, preserving the reflection sign.
                (a / sx) * d - (b / sx) * c
            }
        } else {
            c.hypot(d)
        };

        // Extract rotation from normalized column vector
        let rotation = if sx > f64::EPSILON {
            b.atan2(a) // Rotation angle in radians
        } else {
            0.0
        };

        (tx, ty, rotation, sx, sy)
    }
}

// ===== Idiomatic Rust Trait Implementations =====

/// Convert Matrix4 to Transform (wraps in Matrix variant)
impl From<Matrix4> for Transform {
    fn from(matrix: Matrix4) -> Self {
        if matrix.is_identity() {
            Transform::Identity
        } else {
            Transform::from_matrix(matrix)
        }
    }
}

/// Convert Offset to Transform (creates Translation)
impl From<Offset<f64>> for Transform {
    fn from(offset: Offset<f64>) -> Self {
        Transform::translate(offset.dx, offset.dy)
    }
}

/// Convert Transform to Matrix4 (the main conversion)
///
/// This is the idiomatic Rust way to convert Transform to Matrix4:
///
/// ```rust
/// # use flui_foundation::geometry::{Matrix4, Transform};
/// # use std::f64::consts::PI;
/// let transform = Transform::rotate(PI / 4.0);
/// let matrix: Matrix4 = transform.into();
/// ```
impl From<Transform> for Matrix4 {
    fn from(transform: Transform) -> Self {
        transform.to_matrix_internal()
    }
}

/// Convert &Transform to Matrix4 (reference conversion)
///
/// Allows converting from a reference without moving:
///
/// ```rust
/// # use flui_foundation::geometry::{Matrix4, Transform};
/// # use std::f64::consts::PI;
/// let transform = Transform::rotate(PI / 4.0);
/// let matrix: Matrix4 = (&transform).into();
/// // transform is still usable here
/// ```
impl From<&Transform> for Matrix4 {
    fn from(transform: &Transform) -> Self {
        transform.to_matrix_internal()
    }
}
