//! Where a frame shows its native views, as the thread that presents it tells the host.

use flui_foundation::NativeViewId;
use flui_foundation::geometry::{Matrix4, Rect, Size};

/// What a window does with the native views it holds under its surface
/// ([`SurfaceTarget::native_view_layer`](crate::SurfaceTarget::native_view_layer)).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct NativeViewLayer {
    /// Which transforms it gives a view. A view whose scene asks for another is not placed.
    pub transforms: NativeViewTransforms,
    /// Whether the window system composes the surface by its alpha whatever alpha mode the
    /// surface was configured with. A browser does so with the canvas of a WebGL context,
    /// for which `wgpu` lists the opaque mode alone.
    pub always_shows_alpha: bool,
    /// Whether the window system shows nothing under the surface now, however the surface is
    /// configured. A browser does so while a page's canvas alone fills the screen.
    pub is_covered: bool,
}

impl NativeViewLayer {
    /// A layer that takes `transforms`, under a surface that shows its alpha where it was
    /// configured to.
    #[must_use]
    pub const fn new(transforms: NativeViewTransforms) -> Self {
        Self {
            transforms,
            always_shows_alpha: false,
            is_covered: false,
        }
    }

    /// The layer while nothing under the surface is seen: a frame places no view then.
    #[must_use]
    pub const fn covered(mut self) -> Self {
        self.is_covered = true;
        self
    }

    /// The layer under a surface the window system always composes by its alpha.
    #[must_use]
    pub const fn always_showing_alpha(mut self) -> Self {
        self.always_shows_alpha = true;
        self
    }
}

/// Which transforms a host gives a native view, each including the ones before. None gives a
/// perspective: what one holds is drawn aside, and a view in it is not placed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
#[non_exhaustive]
pub enum NativeViewTransforms {
    /// The view stands upright: moved, and scaled by one factor of each axis.
    Upright,
    /// Turned, mirrored and sheared in the plane too.
    Affine,
}

impl NativeViewTransforms {
    /// Whether a host of these gives a view `transform`, one from the view's plane to the
    /// surface's.
    ///
    /// ```
    /// use flui_foundation::geometry::Matrix4;
    /// use flui_platform::native_view::NativeViewTransforms::{Affine, Upright};
    ///
    /// let scrolled = Matrix4::translation(0.0, -40.0, 0.0) * Matrix4::scaling(2.0, 2.0, 1.0);
    /// assert!(Upright.takes(&scrolled));
    /// let turned = Matrix4::rotation_z(0.1);
    /// assert!(!Upright.takes(&turned));
    /// assert!(Affine.takes(&turned));
    /// ```
    #[must_use]
    pub fn takes(self, transform: &Matrix4) -> bool {
        let [x_x, y_x, _, w_x, x_y, y_y, _, w_y, ..] = transform.to_col_major_array();
        let stays_in_the_plane = w_x == 0.0 && w_y == 0.0;
        match self {
            Self::Affine => stays_in_the_plane,
            Self::Upright => {
                // A half turn made of sines leaves a rest of about 1e-16 of the scale.
                let rest = f64::EPSILON * (x_x.abs() + y_y.abs());
                stays_in_the_plane
                    && x_x > 0.0
                    && y_y > 0.0
                    && y_x.abs() <= rest
                    && x_y.abs() <= rest
            }
        }
    }
}

/// The native views of a frame about to be drawn
/// ([`SurfaceTarget::native_views_of_frame`](crate::SurfaceTarget::native_views_of_frame)).
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct NativeViewsOfFrame<'a> {
    /// Every view the frame leaves a hole for, back to front. One that is not here is hidden
    /// with the frame.
    pub placed: &'a [NativeViewPlacement],
    /// Whether the surface shows what lies under it. `false` leaves [`placed`](Self::placed)
    /// empty: the surface offers no alpha.
    pub surface_shows_them: bool,
}

impl<'a> NativeViewsOfFrame<'a> {
    /// The frame that leaves a hole for each of `placed`.
    #[must_use]
    pub const fn placed(placed: &'a [NativeViewPlacement]) -> Self {
        Self {
            placed,
            surface_shows_them: true,
        }
    }

    /// A frame on a surface without alpha, under which no view can be seen.
    pub const ON_AN_OPAQUE_SURFACE: Self = Self {
        placed: &[],
        surface_shows_them: false,
    };
}

/// Where a frame shows a native view.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct NativeViewPlacement {
    /// The view.
    pub view: NativeViewId,
    /// Its size, in logical pixels.
    pub size: Size<f64>,
    /// From the view's own space, whose origin is its top left corner, onto the surface in
    /// device pixels: the window's pixel ratio is in it.
    pub transform: Matrix4,
    /// What the host shows of the view, on the surface in device pixels. The hole lies in this
    /// rectangle and gives the view its shape, so the host cuts the view to it and to nothing
    /// finer. It is never empty.
    pub visible: Rect<f64>,
}

impl NativeViewPlacement {
    /// The view `view` of `size`, brought onto the surface by `transform` and shown within
    /// `visible`.
    #[must_use]
    pub const fn new(
        view: NativeViewId,
        size: Size<f64>,
        transform: Matrix4,
        visible: Rect<f64>,
    ) -> Self {
        Self {
            view,
            size,
            transform,
            visible,
        }
    }
}
