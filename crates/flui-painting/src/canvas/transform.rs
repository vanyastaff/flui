//! Canvas transforms. Each method mutates the current matrix, which every
//! `DrawCommand` records at emission so the engine needs no external state.
//!
//! Any factor is accepted here. A non-finite one makes the matrix non-finite,
//! and every op recorded under it is refused by its kind (ADR-0306 §4) until a
//! `restore` brings back a finite matrix. A matrix with a perspective row
//! ([`Matrix4::has_perspective_row`]) refuses the ops recorded under it the
//! same way (ADR-0465 §2) while it holds one: a later factor can clear the
//! row, so the refusal is read from each product.

use crate::display_list::TransformRefusal;
use flui_foundation::geometry::Matrix4;

use super::Canvas;

impl Canvas {
    /// Translates the coordinate system.
    #[inline]
    pub fn translate(&mut self, dx: f64, dy: f64) {
        let translation = Matrix4::translation(dx, dy, 0.0);
        self.transform *= translation;
        self.transform_refusal = TransformRefusal::of(&self.transform);
    }

    /// Scales the coordinate system with separate factors for each axis.
    #[inline]
    pub fn scale(&mut self, sx: f64, sy: f64) {
        let scaling = Matrix4::scaling(sx, sy, 1.0);
        self.transform *= scaling;
        self.transform_refusal = TransformRefusal::of(&self.transform);
    }

    /// Rotates the coordinate system around the origin.
    #[inline]
    pub fn rotate(&mut self, radians: f64) {
        let rotation = Matrix4::rotation_z(radians);
        self.transform *= rotation;
        self.transform_refusal = TransformRefusal::of(&self.transform);
    }

    /// Skews the coordinate system along the X and Y axes.
    ///
    /// The shear factors map `(x, y)` to `(x + sx * y, y + sy * x)`.
    /// Useful for italic text effects, parallax, and perspective-like
    /// distortions.
    #[inline]
    pub fn skew(&mut self, sx: f64, sy: f64) {
        let skew_matrix = Matrix4::new(
            1.0, sy, 0.0, 0.0, sx, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
        );
        self.transform *= skew_matrix;
        self.transform_refusal = TransformRefusal::of(&self.transform);
    }

    /// Applies a transform to the current coordinate system.
    ///
    /// Accepts both `Transform` and `Matrix4` types via the `Into`
    /// trait, allowing for idiomatic Rust usage with the high-level
    /// `Transform` API.
    ///
    /// A canvas draws only under an affine map of its plane. While the
    /// product has a perspective row ([`Matrix4::has_perspective_row`], a
    /// camera over a turn about X or Y), every op recorded is refused by its
    /// kind and counted in `DisplayList::refused().perspective`: a draw and a
    /// colour fill are left out, a clip hides what follows until its scope's
    /// restore, and a save layer composites nothing (ADR-0465 §2). A subtree
    /// drawn under a camera is wrapped in a `Transform3d` layer, which draws it
    /// projected (ADR-0437 §2). A turn about X or Y without a camera has no
    /// perspective row and records.
    pub fn transform<T: Into<Matrix4>>(&mut self, transform: T) {
        let matrix = transform.into();
        self.transform *= matrix;
        self.transform_refusal = TransformRefusal::of(&self.transform);
    }

    /// Sets the transform matrix directly, in place of the one the canvas
    /// had. What is drawn next no longer follows the transform the recording
    /// started under, which [`Self::placement_used`] reports. A matrix with
    /// a perspective row refuses what is recorded under it, as
    /// [`Self::transform`] states.
    pub fn set_transform<T: Into<Matrix4>>(&mut self, transform: T) {
        self.transform = transform.into();
        self.transform_refusal = TransformRefusal::of(&self.transform);
        self.placement_used.set(true);
    }

    /// Whether the recording being made set the transform outright
    /// ([`Self::set_transform`]) or read where the canvas is
    /// ([`Self::transform_matrix`], [`Self::bounds`]), since it started. A
    /// recorder that starts a recording under a transform of its own (a
    /// render object's origin) reads it: such a recording may not be the one
    /// a start under another transform would have made, moved.
    #[must_use]
    pub fn placement_used(&self) -> bool {
        self.placement_used.get()
    }

    /// Returns the current transform matrix. It names where the canvas is,
    /// so reading it counts as [`Self::placement_used`].
    #[inline]
    #[must_use]
    pub fn transform_matrix(&self) -> Matrix4 {
        self.placement_used.set(true);
        self.transform
    }
}
