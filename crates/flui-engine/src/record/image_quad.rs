//! The quad a picture, or a part of one, is drawn over.

use flui_foundation::geometry::{Matrix4, Rect};
use flui_painting::paint::Paint;

use crate::record::{
    instancing::TextureInstance,
    state_stack::{GridRect, NotSnapped},
    texel_read::TexelRead,
};

/// The sides of a quad that leave parts of pixels uncovered: those where the picture ends between
/// pixels (ADR-0559 §1). A side two quads of one picture share is none of them, or what is under
/// the picture would show through it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct SmoothSides {
    pub(crate) left: bool,
    pub(crate) top: bool,
    pub(crate) right: bool,
    pub(crate) bottom: bool,
}

impl SmoothSides {
    pub(crate) const ALL: Self = Self {
        left: true,
        top: true,
        right: true,
        bottom: true,
    };

    pub(crate) const NONE: Self = Self {
        left: false,
        top: false,
        right: false,
        bottom: false,
    };

    /// The sides a picture drawn with `paint` has smooth: all of them, or none where the paint
    /// asks for whole pixels.
    pub(crate) fn of(paint: Option<&Paint>) -> Self {
        if paint.is_none_or(|paint| paint.anti_alias) {
            Self::ALL
        } else {
            Self::NONE
        }
    }

    /// The sides of `part` that lie on the outline of `whole`.
    pub(crate) fn on_outline(part: Rect<f64>, whole: Rect<f64>) -> Self {
        Self {
            left: part.left() <= whole.left(),
            top: part.top() <= whole.top(),
            right: part.right() >= whole.right(),
            bottom: part.bottom() >= whole.bottom(),
        }
    }

    /// The sides both hold.
    pub(crate) const fn and(self, other: Self) -> Self {
        Self {
            left: self.left && other.left,
            top: self.top && other.top,
            right: self.right && other.right,
            bottom: self.bottom && other.bottom,
        }
    }

    /// One bit a side, as `texture_instanced.wgsl` reads them.
    pub(crate) const fn bits(self) -> u32 {
        self.left as u32
            | (self.top as u32) << 1
            | (self.right as u32) << 2
            | (self.bottom as u32) << 3
    }
}

/// How far past a smooth side its quad reaches, in device pixels, which covers every pixel the
/// side leaves a part of. `SIDE_REACH` of `texture_instanced.wgsl`.
pub(crate) const SIDE_REACH: f64 = 1.0;

/// The thinnest a quad is, in device pixels, whose sides are drawn smoothly: far under a step of
/// eight bits of a pixel, and wide enough for `f32` to tell its sides apart. The first repeat of a
/// picture may be as thin, and the picture's side is its own.
const THINNEST: f64 = 1.0 / 1_048_576.0;

/// The longest edge, in device pixels, whose places `f32` tells apart finely enough to weigh a pixel
/// by them: a sixteenth of a pixel.
const LONGEST: f64 = 1_048_576.0;

/// A parallelogram in device pixels: a corner and the two edges from it.
#[derive(Clone, Copy, Debug)]
pub(crate) struct ImageQuad {
    origin: [f32; 2],
    pub(crate) x: [f32; 2],
    pub(crate) y: [f32; 2],
    pub(crate) bounds: Rect<f64>,
    smooth: SmoothSides,
}

/// An [`ImageQuad`] as it is handed to the GPU: past each of its smooth sides by [`SIDE_REACH`],
/// with the place in the texture its corners have there.
#[derive(Clone, Copy, Debug)]
pub(crate) struct DrawnQuad {
    pub(crate) origin: [f32; 2],
    pub(crate) x: [f32; 2],
    pub(crate) y: [f32; 2],
    pub(crate) uv: [f32; 4],
    pub(crate) smooth: SmoothSides,
}

impl ImageQuad {
    /// The quad of `dst` under `matrix`. `placed` is `dst` through the grid: a fitted
    /// destination is drawn at its device rectangle, so the source maps onto whole pixels and
    /// an image at one texel per pixel is sampled at texel centres; a destination that is not
    /// snapped keeps its true corners (ADR-0425 §4), and draws the sides of `smooth` smoothly.
    pub(crate) fn try_new(
        matrix: Matrix4,
        dst: Rect<f64>,
        placed: Result<GridRect, NotSnapped>,
        smooth: SmoothSides,
    ) -> Option<Self> {
        if !valid_affine(matrix) || !valid_rect(dst) {
            return None;
        }
        let (corners, smooth) = match placed {
            Ok(grid_rect) => {
                let device = grid_rect.device();
                let corners = [
                    [device.left(), device.top()],
                    [device.right(), device.top()],
                    [device.right(), device.bottom()],
                    [device.left(), device.bottom()],
                ];
                (corners, SmoothSides::NONE)
            }
            Err(_between_pixels) => {
                let map = |x, y| <[f64; 2]>::from(matrix.transform_point(x, y));
                let corners = [
                    map(dst.left(), dst.top()),
                    map(dst.right(), dst.top()),
                    map(dst.right(), dst.bottom()),
                    map(dst.left(), dst.bottom()),
                ];
                (corners, smooth)
            }
        };
        let origin = corners[0];
        let x = [corners[1][0] - origin[0], corners[1][1] - origin[1]];
        let y = [corners[3][0] - origin[0], corners[3][1] - origin[1]];
        if !corners
            .into_iter()
            .flatten()
            .chain(x)
            .chain(y)
            .all(|v| v.is_finite() && v.abs() <= f64::from(f32::MAX))
        {
            return None;
        }
        let origin = origin.map(|v| v as f32);
        let x = x.map(|v| v as f32);
        let y = y.map(|v| v as f32);
        if f64::from(x[0]) * f64::from(y[1]) - f64::from(x[1]) * f64::from(y[0]) == 0.0 {
            return None;
        }
        // The replay crop follows the narrowed quad sent to the GPU.
        let narrowed = corners_of(origin, x, y);
        if !narrowed.into_iter().flatten().all(f32::is_finite) {
            return None;
        }
        Some(Self {
            origin,
            x,
            y,
            bounds: bounds_of(narrowed.map(|corner| corner.map(f64::from))),
            smooth,
        })
    }

    /// The part of this quad between the fractions `[x0, y0, x1, y1]` of its two edges:
    /// the parts of one quad cut at the same fractions share their edges. A side inside the quad is
    /// not smooth.
    pub(crate) fn part(&self, fractions: [f64; 4]) -> Option<Self> {
        let [fx0, fy0, fx1, fy1] = fractions;
        let at = |fx: f64, fy: f64| {
            [
                f64::from(self.origin[0]) + fx * f64::from(self.x[0]) + fy * f64::from(self.y[0]),
                f64::from(self.origin[1]) + fx * f64::from(self.x[1]) + fy * f64::from(self.y[1]),
            ]
        };
        let corners = [at(fx0, fy0), at(fx1, fy0), at(fx1, fy1), at(fx0, fy1)];
        if !corners.into_iter().flatten().all(f64::is_finite) {
            return None;
        }
        let origin = corners[0];
        let outline = SmoothSides::on_outline(
            Rect::from_ltrb(fx0, fy0, fx1, fy1),
            Rect::from_ltrb(0.0, 0.0, 1.0, 1.0),
        );
        Some(Self {
            origin: origin.map(|v| v as f32),
            x: [
                (corners[1][0] - origin[0]) as f32,
                (corners[1][1] - origin[1]) as f32,
            ],
            y: [
                (corners[3][0] - origin[0]) as f32,
                (corners[3][1] - origin[1]) as f32,
            ],
            bounds: bounds_of(corners),
            smooth: self.smooth.and(outline),
        })
    }

    /// The draw of this quad that shows the part `uv` of a texture, read as `read` says, times the premultiplied
    /// `tint`.
    pub(crate) fn showing(&self, uv: [f32; 4], tint: [f32; 4], read: TexelRead) -> TextureInstance {
        let DrawnQuad {
            origin,
            x,
            y,
            uv,
            smooth,
        } = self.drawn(uv);
        TextureInstance::new(self.bounds, uv, tint)
            .with_quad(origin, x, y)
            .with_read(read.within_sides(smooth.bits()))
    }

    /// This quad, which shows the part `uv` of a texture, as it is drawn.
    pub(crate) fn drawn(&self, uv: [f32; 4]) -> DrawnQuad {
        let Self {
            origin,
            x,
            y,
            smooth,
            ..
        } = *self;
        let exact = DrawnQuad {
            origin,
            x,
            y,
            uv,
            smooth: SmoothSides::NONE,
        };
        if smooth == SmoothSides::NONE {
            return exact;
        }
        let [ox, oy] = origin.map(f64::from);
        let [xx, xy] = x.map(f64::from);
        let [yx, yy] = y.map(f64::from);
        let area = (xx * yy - xy * yx).abs();
        // How far apart the left and the right side are, and the top and the bottom one.
        let [across, down] = [area / yx.hypot(yy), area / xx.hypot(xy)];
        let is_measured = across.min(down) >= THINNEST && xx.hypot(xy).max(yx.hypot(yy)) <= LONGEST;
        if !is_measured {
            return exact;
        }
        let past = |is_smooth: bool, apart: f64| if is_smooth { SIDE_REACH / apart } else { 0.0 };
        let (left, right) = (past(smooth.left, across), past(smooth.right, across));
        let (top, bottom) = (past(smooth.top, down), past(smooth.bottom, down));
        let (wide, high) = (1.0 + left + right, 1.0 + top + bottom);
        let [u0, v0, u1, v1] = uv.map(f64::from);
        let (u, v) = (u1 - u0, v1 - v0);
        let drawn = DrawnQuad {
            origin: [
                (ox - left * xx - top * yx) as f32,
                (oy - left * xy - top * yy) as f32,
            ],
            x: [(xx * wide) as f32, (xy * wide) as f32],
            y: [(yx * high) as f32, (yy * high) as f32],
            uv: [
                (u0 - left * u) as f32,
                (v0 - top * v) as f32,
                (u1 + right * u) as f32,
                (v1 + bottom * v) as f32,
            ],
            smooth,
        };
        if drawn.tells_its_sides([across * wide, down * high]) {
            drawn
        } else {
            exact
        }
    }
}

impl DrawnQuad {
    /// Whether the distances between its sides, `apart`, are what the shader makes of the narrowed
    /// edges, to a sixteenth of a pixel: those of a thin quad under a strong shear cancel in `f32`.
    fn tells_its_sides(&self, apart: [f64; 2]) -> bool {
        let Self { x, y, .. } = *self;
        let area = (x[0] * y[1] - x[1] * y[0]).abs();
        let told = [area / y[0].hypot(y[1]), area / x[0].hypot(x[1])];
        told.into_iter()
            .zip(apart)
            .all(|(told, apart)| (f64::from(told) - apart).abs() <= 1.0 / 16.0)
    }
}

fn corners_of(origin: [f32; 2], x: [f32; 2], y: [f32; 2]) -> [[f32; 2]; 4] {
    [
        origin,
        [origin[0] + x[0], origin[1] + x[1]],
        [origin[0] + x[0] + y[0], origin[1] + x[1] + y[1]],
        [origin[0] + y[0], origin[1] + y[1]],
    ]
}

fn bounds_of(corners: [[f64; 2]; 4]) -> Rect<f64> {
    let [first, rest @ ..] = corners;
    let (mut least, mut most) = (first, first);
    for [x, y] in rest {
        least = [least[0].min(x), least[1].min(y)];
        most = [most[0].max(x), most[1].max(y)];
    }
    Rect::from_ltrb(least[0], least[1], most[0], most[1])
}

pub(crate) fn valid_affine(matrix: Matrix4) -> bool {
    matrix.m.into_iter().all(f64::is_finite)
        && matrix.m[3] == 0.0
        && matrix.m[7] == 0.0
        && matrix.m[11] == 0.0
        && matrix.m[15] == 1.0
}
pub(crate) fn valid_rect(rect: Rect<f64>) -> bool {
    [
        rect.left(),
        rect.top(),
        rect.right(),
        rect.bottom(),
        rect.width(),
        rect.height(),
    ]
    .into_iter()
    .all(f64::is_finite)
        && rect.width() > 0.0
        && rect.height() > 0.0
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A quad whose sides `f32` cannot tell apart is drawn as it is, where weighed by the shader's
    /// distances it would vanish; one as thin that stands upright is weighed.
    ///
    /// Red-check: leave `tells_its_sides` out of `drawn`, and the leaning quad is weighed.
    /// ```diff
    /// src/record/image_quad.rs
    /// -        if drawn.tells_its_sides([across * wide, down * high]) {
    /// +        if true {
    /// ```
    #[test]
    fn a_thin_quad_that_leans_past_what_f32_tells_keeps_its_hard_sides() {
        let smooth = |x: [f64; 2], y: [f64; 2]| {
            let mut matrix = Matrix4::IDENTITY;
            [matrix.m[0], matrix.m[1]] = x;
            [matrix.m[4], matrix.m[5]] = y;
            let dst = Rect::from_xywh(0.0, 0.0, 1.0, 1.0);
            let quad = ImageQuad::try_new(matrix, dst, Err(NotSnapped::Grid), SmoothSides::ALL)
                .expect("it has an area");
            quad.drawn([0.0, 0.0, 1.0, 1.0]).smooth
        };
        let leaning = smooth([100_000.0, 100_000.0], [100_000.0, 100_000.02]);
        assert_eq!(leaning, SmoothSides::NONE);
        assert_eq!(smooth([100_000.0, 0.0], [0.0, 0.01]), SmoothSides::ALL);
    }
}
