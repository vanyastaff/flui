//! The device pixels a recorded draw reaches: the box of each instance and
//! mesh, as its geometry and as every fragment its vertex stage may shade.

use flui_foundation::geometry::Rect;

use crate::pixel_space::RootRect;
use crate::record::command_ir::{
    DrawRun, DrawSegment, GradientRun, ResidentMeshBatch, ScissorRect, ScissorRegion, ShaderFill,
    ShaderFillGeometry, ShaderFillPaint, TessellatedBatch, spans_within,
};
use crate::record::glyph_quad::GlyphQuad;
use crate::record::path_tiles::MAX_HALF_BOX;

/// Which box of a draw is asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Reach {
    /// The shape itself, with no anti-aliasing fringe.
    Geometry,
    /// Every pixel the draw may change: the shape and the fringe its shader
    /// covers past it.
    Ink,
}

impl Reach {
    pub(crate) fn of(self, (geometry, ink): ([f32; 4], [f32; 4])) -> [f32; 4] {
        match self {
            Self::Geometry => geometry,
            Self::Ink => ink,
        }
    }
}

/// A box in device pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct PixelBox {
    pub(crate) left: f32,
    pub(crate) top: f32,
    pub(crate) right: f32,
    pub(crate) bottom: f32,
}

impl From<[f32; 4]> for PixelBox {
    fn from([left, top, right, bottom]: [f32; 4]) -> Self {
        Self {
            left,
            top,
            right,
            bottom,
        }
    }
}

impl PixelBox {
    pub(crate) const EMPTY: Self = Self {
        left: f32::INFINITY,
        top: f32::INFINITY,
        right: f32::NEG_INFINITY,
        bottom: f32::NEG_INFINITY,
    };
    /// The box of a run with an edge that is not finite: it meets every other.
    pub(crate) const EVERYWHERE: Self = Self {
        left: f32::NEG_INFINITY,
        top: f32::NEG_INFINITY,
        right: f32::INFINITY,
        bottom: f32::INFINITY,
    };

    /// The box of `rect`, in `f32`s.
    pub(crate) fn of(rect: Rect<f64>) -> Self {
        let edges = [rect.left(), rect.top(), rect.right(), rect.bottom()];
        Self::from(edges.map(|edge| edge as f32))
    }

    /// The pixels of a target of `width` by `height`.
    pub(crate) const fn of_size((width, height): (u32, u32)) -> Self {
        Self {
            left: 0.0,
            top: 0.0,
            right: width as f32,
            bottom: height as f32,
        }
    }

    /// The box in root coordinates, `None` where it holds nothing.
    pub(crate) fn rect(self) -> Option<Rect<f64>> {
        let edge = f64::from;
        (self.left < self.right && self.top < self.bottom).then(|| {
            Rect::from_ltrb(
                edge(self.left),
                edge(self.top),
                edge(self.right),
                edge(self.bottom),
            )
        })
    }

    /// The whole pixels the box touches as a scissor, `None` where they are not finite.
    pub(crate) fn scissor(self) -> ScissorRect {
        let Self {
            left,
            top,
            right,
            bottom,
        } = self.rounded_out();
        let is_finite = [left, top, right, bottom]
            .iter()
            .all(|edge| edge.is_finite());
        is_finite.then(|| {
            let side = |from: f32, to: f32| (to - from).max(0.0) as u32;
            RootRect::new(
                left as i64,
                top as i64,
                side(left, right),
                side(top, bottom),
            )
        })
    }

    /// The box moved by `x` and `y`.
    pub(crate) fn offset(self, x: f32, y: f32) -> Self {
        Self {
            left: self.left + x,
            top: self.top + y,
            right: self.right + x,
            bottom: self.bottom + y,
        }
    }

    pub(crate) fn union(self, other: Self) -> Self {
        Self {
            left: self.left.min(other.left),
            top: self.top.min(other.top),
            right: self.right.max(other.right),
            bottom: self.bottom.max(other.bottom),
        }
    }

    /// The whole pixels the box touches.
    pub(crate) fn rounded_out(self) -> Self {
        Self {
            left: self.left.floor(),
            top: self.top.floor(),
            right: self.right.ceil(),
            bottom: self.bottom.ceil(),
        }
    }

    /// The whole pixels inside the box.
    pub(crate) fn rounded_in(self) -> Self {
        Self {
            left: self.left.ceil(),
            top: self.top.ceil(),
            right: self.right.floor(),
            bottom: self.bottom.floor(),
        }
    }

    /// The part of the box a draw under `scissor` may write.
    pub(crate) fn within(self, scissor: ScissorRect) -> Self {
        let Some(scissor) = scissor else {
            return self;
        };
        self.cut_to(Self {
            left: scissor.x as f32,
            top: scissor.y as f32,
            right: scissor.right() as f32,
            bottom: scissor.bottom() as f32,
        })
    }

    /// The part of the box inside `other`, [`Self::EMPTY`] where the two share
    /// no pixel.
    pub(crate) fn cut_to(self, other: Self) -> Self {
        let cut = Self {
            left: self.left.max(other.left),
            top: self.top.max(other.top),
            right: self.right.min(other.right),
            bottom: self.bottom.min(other.bottom),
        };
        if cut.left < cut.right && cut.top < cut.bottom {
            cut
        } else {
            Self::EMPTY
        }
    }

    /// Whether the box holds no pixel.
    pub(crate) fn is_empty(self) -> bool {
        self.left >= self.right || self.top >= self.bottom
    }

    /// Its sides in whole pixels.
    pub(crate) fn size(self) -> (u32, u32) {
        (
            (self.right - self.left) as u32,
            (self.bottom - self.top) as u32,
        )
    }

    /// The pixels the box holds.
    pub(crate) fn area(self) -> f64 {
        (f64::from(self.right) - f64::from(self.left)).max(0.0)
            * (f64::from(self.bottom) - f64::from(self.top)).max(0.0)
    }

    /// Whether `other` lies inside the box.
    pub(crate) fn contains(self, other: Self) -> bool {
        self.left <= other.left
            && self.top <= other.top
            && self.right >= other.right
            && self.bottom >= other.bottom
    }

    /// Whether the two share a pixel.
    pub(crate) fn meets(self, other: Self) -> bool {
        self.left < other.right
            && other.left < self.right
            && self.top < other.bottom
            && other.top < self.bottom
    }
}

/// `a.hypot(b)`, which is a call into the mathematics library, with no call where a part is
/// zero: in every row and column of an upright transform.
fn length(a: f32, b: f32) -> f32 {
    if a == 0.0 || b == 0.0 {
        a.abs() + b.abs()
    } else {
        a.hypot(b)
    }
}

/// The box `[min_x, min_y, max_x, max_y]` of a local rectangle
/// `[x, y, w, h]` under a 2x2 column-major linear part
/// `[m00, m10, m01, m11]` and a translation; `None` when an input or an edge
/// of the result is not finite.
///
/// Each row of the affine takes its extremes at an end of each side, so the
/// box needs no corner.
pub(crate) fn transform_quad_aabb(
    rect: [f32; 4],
    transform: [f32; 4],
    translate: [f32; 2],
) -> Option<[f32; 4]> {
    let [left, top, width, height] = rect;
    let (right, bottom) = (left + width, top + height);
    let [m00, m10, m01, m11] = transform;
    let [tx, ty] = translate;
    // A finite side times a finite coefficient is never NaN, so `min` and
    // `max` below lose none, and an overflow reaches the box.
    if !all_finite([left, top, right, bottom]) || !all_finite(transform) {
        return None;
    }
    let row = |across: f32, down: f32, shift: f32| {
        let (from_left, from_right) = (across * left, across * right);
        let (from_top, from_bottom) = (down * top, down * bottom);
        [
            from_left.min(from_right) + from_top.min(from_bottom) + shift,
            from_left.max(from_right) + from_top.max(from_bottom) + shift,
        ]
    };
    let ([min_x, max_x], [min_y, max_y]) = (row(m00, m01, tx), row(m10, m11, ty));
    let out = [min_x, min_y, max_x, max_y];
    all_finite(out).then_some(out)
}

/// Whether every value is finite, with no branch between them.
fn all_finite(values: [f32; 4]) -> bool {
    values
        .iter()
        .fold(true, |finite, value| finite & value.is_finite())
}

/// Exact axis-aligned bounding box `[min_x, min_y, max_x, max_y]` of a circle
/// of `radius` mapped by the column-major 2x2 matrix `[m00, m10, m01, m11]`
/// and translated to `center`.
///
/// By Cauchy-Schwarz, the extreme projection of `{M * u : ||u||_2 <= r}` along
/// each device axis is the Euclidean row norm `||(m00, m01)||_2 * r` and
/// `||(m10, m11)||_2 * r` (up to `sqrt(2)` tighter per axis than the L1 bound
/// `(|m00| + |m01|) * r` on rotated circles).
pub(crate) fn transformed_circle_aabb(
    center: [f32; 2],
    transform: [f32; 4],
    radius: f32,
) -> Option<[f32; 4]> {
    if !center.iter().all(|v| v.is_finite())
        || !transform.iter().all(|v| v.is_finite())
        || !radius.is_finite()
    {
        return None;
    }
    let r = radius.abs();
    let [m00, m10, m01, m11] = transform;
    let rx = length(m00, m01) * r;
    let ry = length(m10, m11) * r;
    let [cx, cy] = center;
    let out = [cx - rx, cy - ry, cx + rx, cy + ry];
    out.iter().all(|v| v.is_finite()).then_some(out)
}

/// The box of a quad's corners; `None` when one is not finite.
pub(crate) fn quad_corners_aabb(corners: [[f32; 2]; 4]) -> Option<[f32; 4]> {
    points_aabb(corners.into_iter())
}

/// Unpadded geometric box and conservative rasterized ink box of an SDF rounded
/// box or superellipse (`rect_instanced.wgsl`, `gradients/*.wgsl`,
/// `image_shader.wgsl`, `fragment_program_host.wgsl`).
///
/// The vertex stage expands the local box outward by `1.5 / max(|col_i|, 1e-6)`
/// along each column of the 2x2 linear matrix `M = [m00, m10, m01, m11]`, so no
/// fragment outside `raw ± (1.5 * (|m00|/|c0| + |m01|/|c1|), 1.5 * (|m10|/|c0| + |m11|/|c1|))`
/// is ever shaded, even for rotated subpixel-thin shapes (`subpixelShape`) or
/// heavily sheared transforms (where `qx` or `qy` reaches `3.0` device px).
/// Conformal axis-aligned integer-grid boxes at least two device pixels across
/// each axis with no thin stroke write zero alpha outside `raw`.
pub(crate) fn sdf_box_bounds(
    bounds: [f32; 4],
    transform: [f32; 4],
    translate: [f32; 2],
    stroke_width: f32,
) -> Option<([f32; 4], [f32; 4])> {
    if !stroke_width.is_finite() {
        return None;
    }
    let raw = transform_quad_aabb(bounds, transform, translate)?;
    let [m00, m10, m01, m11] = transform;
    let col0_len = length(m00, m10);
    let col1_len = length(m01, m11);
    let axis_aligned = (m10 == 0.0 && m01 == 0.0) || (m00 == 0.0 && m11 == 0.0);
    let exact_integer_grid = axis_aligned
        && col0_len > 0.0
        && (col0_len - col1_len).abs() <= 1e-6 * col0_len
        && bounds[2].abs() * col0_len >= 2.0
        && bounds[3].abs() * col1_len >= 2.0
        && (stroke_width == 0.0 || stroke_width * col0_len >= 1.0)
        && raw.iter().all(|v| v.fract() == 0.0);
    if exact_integer_grid {
        return Some((raw, raw));
    }
    let col0_safe = col0_len.max(1e-6);
    let col1_safe = col1_len.max(1e-6);
    let qx = 1.5 * (m00.abs() / col0_safe + m01.abs() / col1_safe) + 0.01;
    let qy = 1.5 * (m10.abs() / col0_safe + m11.abs() / col1_safe) + 0.01;
    let padded = [raw[0] - qx, raw[1] - qy, raw[2] + qx, raw[3] + qy];
    padded
        .iter()
        .all(|v| v.is_finite())
        .then_some((raw, padded))
}

/// Unpadded geometric ellipse AABB and conservative rasterized ink AABB of a
/// pie-slice arc (`arc_instanced.wgsl`).
///
/// Conformal transforms keep Euclidean rotation invariance; sheared or
/// anisotropic transforms fall back to the exact expanded vertex quad.
pub(crate) fn arc_bounds(
    center: [f32; 2],
    transform: [f32; 4],
    radius: f32,
) -> Option<([f32; 4], [f32; 4])> {
    let raw = transformed_circle_aabb(center, transform, radius)?;
    let r_safe = radius.abs().max(1e-6);
    let [m00, m10, m01, m11] = transform;
    let col0_len = length(m00, m10);
    let col1_len = length(m01, m11);
    let col0_safe = col0_len.max(1e-6);
    let col1_safe = col1_len.max(1e-6);
    let qx = 1.5 * (m00.abs() / col0_safe + m01.abs() / col1_safe) + 0.01;
    let qy = 1.5 * (m10.abs() / col0_safe + m11.abs() / col1_safe) + 0.01;
    let quad_rx = (m00.abs() + m01.abs()) * r_safe + qx;
    let quad_ry = (m10.abs() + m11.abs()) * r_safe + qy;

    let det = (m00 * m11 - m01 * m10).abs();
    let conformal = det > 1e-6
        && (m00 * m01 + m10 * m11).abs() <= 1e-4 * (col0_len * col1_len)
        && (col0_len - col1_len).abs() <= 1e-4 * col0_len.max(col1_len);
    let (rx, ry) = if conformal {
        let gx = (m00 * r_safe).hypot(m01 * r_safe) + 1.01;
        let gy = (m10 * r_safe).hypot(m11 * r_safe) + 1.01;
        (gx.min(quad_rx), gy.min(quad_ry))
    } else {
        (quad_rx, quad_ry)
    };
    let [cx, cy] = center;
    let padded = [cx - rx, cy - ry, cx + rx, cy + ry];
    padded
        .iter()
        .all(|v| v.is_finite())
        .then_some((raw, padded))
}

/// Where a gradient instance puts its box.
struct GradientPlacement {
    bounds: [f32; 4],
    transform: [f32; 4],
    translate: [f32; 2],
}

/// The part `unit_ltrb` of the unit square takes in a box of `size` at
/// `origin`, as `[x, y, width, height]`.
pub(crate) fn scaled_unit_rect(
    origin: [f32; 2],
    size: [f32; 2],
    unit_ltrb: [f32; 4],
) -> Option<[f32; 4]> {
    let [min_u, min_v, max_u, max_v] = unit_ltrb;
    let out = [
        origin[0] + min_u * size[0],
        origin[1] + min_v * size[1],
        (max_u - min_u) * size[0],
        (max_v - min_v) * size[1],
    ];
    out.iter().all(|v| v.is_finite()).then_some(out)
}

impl DrawSegment {
    /// Hands `visit` the box `[left, top, right, bottom]` of each draw of
    /// `run`, in device pixels, and the scissor it draws under; `None` once an
    /// edge is not finite.
    pub(crate) fn visit_boxes(
        &self,
        run: &DrawRun,
        reach: Reach,
        visit: &mut impl FnMut([f32; 4], ScissorRect),
    ) -> Option<()> {
        const IDENTITY: [f32; 4] = [1.0, 0.0, 0.0, 1.0];
        match run {
            DrawRun::Rect(range) => {
                for (piece, region) in spans_within(&self.rect_scissors, range.clone()) {
                    for rect in &self.rect_batch.instances[piece] {
                        let boxes = sdf_box_bounds(
                            rect.bounds,
                            rect.transform,
                            rect.transform_translate,
                            rect.stroke_width,
                        )?;
                        visit(reach.of(boxes), region.scissor);
                    }
                }
            }
            DrawRun::EllipticalRect(range) => {
                for (piece, region) in spans_within(&self.elliptical_rect_scissors, range.clone()) {
                    for rect in &self.elliptical_rect_batch.instances[piece] {
                        let boxes = sdf_box_bounds(
                            rect.bounds,
                            rect.transform,
                            rect.transform_translate,
                            rect.stroke_width,
                        )?;
                        visit(reach.of(boxes), region.scissor);
                    }
                }
            }
            DrawRun::Arc(range) => {
                for (piece, region) in spans_within(&self.arc_scissors, range.clone()) {
                    for arc in &self.arc_batch.instances[piece] {
                        let boxes = arc_bounds(
                            arc.transform_translate,
                            arc.transform,
                            arc.center_radius[2],
                        )?;
                        visit(reach.of(boxes), region.scissor);
                    }
                }
            }
            DrawRun::Shadow(range) => {
                for (piece, region) in spans_within(&self.shadow_scissors, range.clone()) {
                    for shadow in &self.shadow_batch.instances[piece] {
                        let reached = transform_quad_aabb(shadow.bounds, IDENTITY, [0.0; 2])?;
                        visit(reached, region.scissor);
                    }
                }
            }
            DrawRun::LinearGradient(range) => self.visit_gradient_boxes(
                &self.linear_gradient_runs,
                range,
                &self.linear_gradient_batch.instances,
                |quad| GradientPlacement {
                    bounds: quad.bounds,
                    transform: quad.transform,
                    translate: [quad.transform_translate[0], quad.transform_translate[1]],
                },
                reach,
                visit,
            )?,
            DrawRun::RadialGradient(range) => self.visit_gradient_boxes(
                &self.radial_gradient_runs,
                range,
                &self.radial_gradient_batch.instances,
                |quad| GradientPlacement {
                    bounds: quad.bounds,
                    transform: quad.transform,
                    translate: [quad.transform_translate[0], quad.transform_translate[1]],
                },
                reach,
                visit,
            )?,
            DrawRun::SweepGradient(range) => self.visit_gradient_boxes(
                &self.sweep_gradient_runs,
                range,
                &self.sweep_gradient_batch.instances,
                |quad| GradientPlacement {
                    bounds: quad.bounds,
                    transform: quad.transform,
                    translate: [quad.transform_translate[0], quad.transform_translate[1]],
                },
                reach,
                visit,
            )?,
            DrawRun::Tess(range) => {
                for batch in &self.tess_batches[range.clone()] {
                    self.visit_tess_box(batch, visit)?;
                }
            }
            DrawRun::ResidentMesh(range) | DrawRun::PathTiles(range) => {
                for batch in &self.resident_mesh_batches[range.clone()] {
                    self.visit_resident_mesh_boxes(batch, visit)?;
                }
            }
            DrawRun::CachedImage(range) => {
                for draw in &self.cached_images[range.clone()] {
                    visit(quad_corners_aabb(draw.instance.corners())?, draw.scissor);
                }
            }
            DrawRun::ExternalImage(range) | DrawRun::ReadingImage(range) => {
                for image in &self.external_images[range.clone()] {
                    visit(quad_corners_aabb(image.instance.corners())?, image.scissor);
                }
            }
            DrawRun::ShaderFill(range) => {
                for fill in &self.shader_fills[range.clone()] {
                    self.visit_shader_fill_box(fill, reach, visit)?;
                }
            }
            DrawRun::Glyph(range) => {
                let glyphs = &self.glyph_batch.instances;
                visit_glyphs(glyphs, &self.glyph_scissors, range.clone(), visit)?;
            }
            DrawRun::PlacedGlyph(range) | DrawRun::GradientGlyph(range) => {
                let glyphs = &self.placed_glyph_batch.instances;
                visit_glyphs(glyphs, &self.placed_glyph_scissors, range.clone(), visit)?;
            }
        }
        Some(())
    }

    /// The pixels `run` may change, each draw cut by the scissor it is under.
    pub(crate) fn ink_of(&self, run: &DrawRun) -> PixelBox {
        self.reached(run, Reach::Ink, PixelBox::within)
            .rounded_out()
    }

    /// [`Self::ink_of`] a run of one box a draw, with the pixels each draw may change in `each`:
    /// in the order of the draws, or nothing where a box is not finite.
    pub(crate) fn ink_of_each(&self, run: &DrawRun, each: &mut Vec<PixelBox>) -> PixelBox {
        each.clear();
        let known = self.visit_boxes(run, Reach::Ink, &mut |drawn, scissor| {
            each.push(PixelBox::from(drawn).within(scissor).rounded_out());
        });
        if known.is_none() {
            each.clear();
            return PixelBox::EVERYWHERE;
        }
        each.iter().copied().fold(PixelBox::EMPTY, PixelBox::union)
    }

    /// The pixels `run` may change under no scissor, which a recording keeps:
    /// it draws under the scissor of each entry it is spliced at.
    pub(crate) fn ink_under_no_scissor(&self, run: &DrawRun) -> PixelBox {
        self.reached(run, Reach::Ink, |drawn, _| drawn)
            .rounded_out()
    }

    /// The pixels the indices of `batch` may change under no scissor, for a
    /// batch no run names: the growth of one recorded before.
    pub(crate) fn ink_of_tess_batch(&self, batch: &TessellatedBatch) -> PixelBox {
        let mut held = PixelBox::EMPTY;
        let known = self.visit_tess_box(batch, &mut |drawn, _| held = held.union(drawn.into()));
        known.map_or(PixelBox::EVERYWHERE, |()| held).rounded_out()
    }

    /// [`Self::ink_of_tess_batch`] of the instances of `batch`.
    pub(crate) fn ink_of_resident_mesh_batch(&self, batch: &ResidentMeshBatch) -> PixelBox {
        let mut held = PixelBox::EMPTY;
        let known =
            self.visit_resident_mesh_boxes(batch, &mut |drawn, _| held = held.union(drawn.into()));
        known.map_or(PixelBox::EVERYWHERE, |()| held).rounded_out()
    }

    /// Hands `visit` each copy `batch` draws on the target that holds `target`: the
    /// box of what is drawn of it, and how much of the copy that is, from none
    /// to one. A copy whose box is not finite is not drawn.
    pub(crate) fn visit_copies_on(
        &self,
        batch: &ResidentMeshBatch,
        target: PixelBox,
        visit: &mut impl FnMut(PixelBox, f64),
    ) {
        let _finite = self.visit_resident_mesh_boxes(batch, &mut |copy, scissor| {
            let copy = PixelBox::from(copy);
            let drawn = copy.within(scissor).cut_to(target);
            let (whole, drawn_area) = (copy.area(), drawn.area());
            if drawn_area > 0.0 {
                visit(drawn, drawn_area / whole);
            }
        });
    }

    /// Whether `ink`, kept for `run` since it was recorded, still holds every
    /// sample its shapes cover. The shapes moved with their recording, and
    /// each position rounded once on the way
    /// ([`crate::record::pixel_shift`]), by less than a sample's distance from
    /// a pixel's edge where the recording kept a box at all
    /// (`ChunkRecording::ink_at`), so a shape may reach that far out of its
    /// box, also over the edge of a scissor that cuts the box to nothing.
    /// A run with an edge that is not finite has no shape to compare.
    pub(crate) fn holds_ink(&self, run: &DrawRun, ink: PixelBox) -> bool {
        const SAMPLE: f32 = 1.0 / 16.0;
        let drawn = self.reached(run, Reach::Geometry, PixelBox::within);
        if drawn == PixelBox::EMPTY || drawn == PixelBox::EVERYWHERE {
            return true;
        }
        let slack = |edge: f32| SAMPLE + edge.abs() * f32::EPSILON;
        let sampled = PixelBox {
            left: drawn.left + slack(drawn.left),
            top: drawn.top + slack(drawn.top),
            right: drawn.right - slack(drawn.right),
            bottom: drawn.bottom - slack(drawn.bottom),
        };
        sampled.left >= sampled.right
            || sampled.top >= sampled.bottom
            || (ink.left <= sampled.left
                && ink.top <= sampled.top
                && ink.right >= sampled.right
                && ink.bottom >= sampled.bottom)
    }

    /// The union of the boxes of `run`, each as `cut` leaves it.
    fn reached(
        &self,
        run: &DrawRun,
        reach: Reach,
        cut: impl Fn(PixelBox, ScissorRect) -> PixelBox,
    ) -> PixelBox {
        let mut held = PixelBox::EMPTY;
        let known = self.visit_boxes(run, reach, &mut |drawn, scissor| {
            held = held.union(cut(drawn.into(), scissor));
        });
        known.map_or(PixelBox::EVERYWHERE, |()| held)
    }

    /// [`Self::visit_boxes`] of the indices of `batch`.
    fn visit_tess_box(
        &self,
        batch: &TessellatedBatch,
        visit: &mut impl FnMut([f32; 4], ScissorRect),
    ) -> Option<()> {
        if batch.index_count == 0 {
            return Some(());
        }
        let start = batch.index_start as usize;
        let corners = self.indices[start..start + batch.index_count as usize]
            .iter()
            .map(|&index| self.vertices[index as usize].position);
        visit(points_aabb(corners)?, batch.scissor);
        Some(())
    }

    /// [`Self::visit_boxes`] of the instances of `batch`.
    fn visit_resident_mesh_boxes(
        &self,
        batch: &ResidentMeshBatch,
        visit: &mut impl FnMut([f32; 4], ScissorRect),
    ) -> Option<()> {
        let [left, top, right, bottom] = batch.mesh_bounds;
        for draw in self.mesh_instances(batch) {
            let [m00, m01, m10, m11, tx, ty] = draw.affine;
            let drawn = transform_quad_aabb(
                [left, top, right - left, bottom - top],
                [m00, m01, m10, m11],
                [tx, ty],
            )?;
            visit(drawn, batch.scissor);
        }
        Some(())
    }

    /// [`Self::visit_boxes`] of the gradient `spans` in `range`: the box of a
    /// span's mesh where it draws one, else of each instance's quad.
    fn visit_gradient_boxes<T>(
        &self,
        spans: &[GradientRun],
        range: &std::ops::Range<usize>,
        instances: &[T],
        placement: impl Fn(&T) -> GradientPlacement,
        reach: Reach,
        visit: &mut impl FnMut([f32; 4], ScissorRect),
    ) -> Option<()> {
        for (piece, span) in spans_within(spans, range.clone()) {
            for instance in &instances[piece] {
                let GradientPlacement {
                    bounds,
                    transform,
                    translate,
                } = placement(instance);
                let Some(mesh) = span.mesh() else {
                    let boxes = sdf_box_bounds(bounds, transform, translate, 0.0)?;
                    visit(reach.of(boxes), span.scissor);
                    continue;
                };
                if mesh.is_empty() {
                    continue;
                }
                let corners = self.gradient_mesh_indices[mesh.start as usize..mesh.end as usize]
                    .iter()
                    .map(|&index| self.gradient_mesh_vertices[index as usize]);
                let [x, y, width, height] = bounds;
                let local = scaled_unit_rect([x, y], [width, height], points_aabb(corners)?)?;
                visit(
                    transform_quad_aabb(local, transform, translate)?,
                    span.scissor,
                );
            }
        }
        Some(())
    }

    /// [`Self::visit_boxes`] of `fill`: the box of its mesh or of its tiles where it draws them,
    /// else of its quad.
    fn visit_shader_fill_box(
        &self,
        fill: &ShaderFill,
        reach: Reach,
        visit: &mut impl FnMut([f32; 4], ScissorRect),
    ) -> Option<()> {
        let within = |range: &std::ops::Range<u32>| range.start as usize..range.end as usize;
        let [_, _, width, height] = fill.bounds;
        let unit = match &fill.geometry {
            ShaderFillGeometry::Box if fill.is_mask() => {
                // A mask gives its box no edge: it changes all its quad covers, the half pixel and one
                // more the vertex stage adds around the box among it.
                let [m00, m10, m01, m11] = fill.transform;
                let [across, down] =
                    [length(m00, m10), length(m01, m11)].map(|side| 1.5 / side.max(1e-6));
                let quad = [-across, -down, width + 2.0 * across, height + 2.0 * down];
                let quad = transform_quad_aabb(quad, fill.transform, fill.translate)?;
                visit(quad, fill.scissor);
                return Some(());
            }
            ShaderFillGeometry::Box => {
                let quad = [0.0, 0.0, width, height];
                let boxes = sdf_box_bounds(quad, fill.transform, fill.translate, 0.0)?;
                visit(reach.of(boxes), fill.scissor);
                return Some(());
            }
            ShaderFillGeometry::Patches => {
                let [left, top, right, bottom] =
                    transform_quad_aabb([0.0, 0.0, width, height], fill.transform, fill.translate)?;
                // Their outer sides are smoothed over half a pixel, by triangles a pixel wider.
                let drawn = [left - 1.0, top - 1.0, right + 1.0, bottom + 1.0];
                visit(reach.of(([left, top, right, bottom], drawn)), fill.scissor);
                return Some(());
            }
            ShaderFillGeometry::Lines(_) => {
                let ShaderFillPaint::Pen(pen) = &fill.paint else {
                    return None;
                };
                let around =
                    transform_quad_aabb([0.0, 0.0, width, height], fill.transform, fill.translate)?;
                let grown = |by: f32| {
                    let [left, top, right, bottom] = around;
                    [left - by, top - by, right + by, bottom + by]
                };
                visit(
                    reach.of((grown(pen.half_width()), grown(pen.reach()))),
                    fill.scissor,
                );
                return Some(());
            }
            ShaderFillGeometry::Area(_) => {
                let quad = [0.0, 0.0, width, height];
                let around = transform_quad_aabb(quad, fill.transform, fill.translate)?;
                visit(around, fill.scissor);
                return Some(());
            }
            ShaderFillGeometry::Tiles(placed) => {
                // A pixel is coloured whose box meets the contour.
                let grown = MAX_HALF_BOX * placed.unit * placed.lean.reach();
                let around = |by: f32| {
                    let local = [-by, -by, width + 2.0 * by, height + 2.0 * by];
                    transform_quad_aabb(local, fill.transform, fill.translate)
                };
                visit(reach.of((around(0.0)?, around(grown)?)), fill.scissor);
                return Some(());
            }
            ShaderFillGeometry::Mesh(drawn) => points_aabb(
                self.gradient_mesh_indices[within(drawn)]
                    .iter()
                    .map(|&index| self.gradient_mesh_vertices[index as usize]),
            )?,
            ShaderFillGeometry::TexturedMesh { indices: drawn, .. } => points_aabb(
                self.textured_mesh_indices[within(drawn)]
                    .iter()
                    .map(|&index| self.textured_mesh_vertices[index as usize].unit),
            )?,
        };
        let local = scaled_unit_rect([0.0; 2], [width, height], unit)?;
        visit(
            transform_quad_aabb(local, fill.transform, fill.translate)?,
            fill.scissor,
        );
        Some(())
    }
}

/// The box of `points`; `None` when there is none or one is not finite.
pub(crate) fn points_aabb(mut points: impl Iterator<Item = [f32; 2]>) -> Option<[f32; 4]> {
    let finite = |[x, y]: &[f32; 2]| x.is_finite() && y.is_finite();
    let [x, y] = points.next().filter(finite)?;
    points.try_fold([x, y, x, y], |[left, top, right, bottom], point| {
        let [x, y] = Some(point).filter(finite)?;
        Some([left.min(x), top.min(y), right.max(x), bottom.max(y)])
    })
}

/// Visits the box of each of the `glyphs` in `range`, with the scissor it is under; `None` once one
/// is not finite.
fn visit_glyphs<T: GlyphQuad>(
    glyphs: &[T],
    scissors: &[ScissorRegion],
    range: std::ops::Range<usize>,
    visit: &mut impl FnMut([f32; 4], ScissorRect),
) -> Option<()> {
    for (piece, region) in spans_within(scissors, range) {
        for glyph in &glyphs[piece] {
            visit(glyph.drawn_box()?, region.scissor);
        }
    }
    Some(())
}

#[cfg(test)]
mod tests {
    use super::{transform_quad_aabb, transformed_circle_aabb};

    #[test]
    fn rotated_circle_aabb_uses_exact_euclidean_extents() {
        let s = std::f32::consts::FRAC_1_SQRT_2;
        // 45-degree rotation scaled by radius 100 folded into linear columns.
        let transform = [100.0 * s, 100.0 * s, -100.0 * s, 100.0 * s];
        let aabb = transformed_circle_aabb([200.0, 150.0], transform, 1.0)
            .expect("finite rotated circle AABB");
        assert!((aabb[0] - 100.0).abs() < 1e-4);
        assert!((aabb[1] - 50.0).abs() < 1e-4);
        assert!((aabb[2] - 300.0).abs() < 1e-4);
        assert!((aabb[3] - 250.0).abs() < 1e-4);

        // Non-uniform `rotate(30 deg) * scale(100, 40)` separates row norms
        // `(sqrt(7900), sqrt(3700))` from transposed column norms `(100, 40)`.
        let (sin30, cos30) = std::f32::consts::FRAC_PI_6.sin_cos();
        let anisotropic = [100.0 * cos30, 100.0 * sin30, -40.0 * sin30, 40.0 * cos30];
        let rx = 7900.0_f32.sqrt();
        let ry = 3700.0_f32.sqrt();
        let aniso_aabb = transformed_circle_aabb([0.0, 0.0], anisotropic, 1.0)
            .expect("finite anisotropic rotated ellipse AABB");
        assert!((aniso_aabb[0] + rx).abs() < 1e-3);
        assert!((aniso_aabb[1] + ry).abs() < 1e-3);
        assert!((aniso_aabb[2] - rx).abs() < 1e-3);
        assert!((aniso_aabb[3] - ry).abs() < 1e-3);
    }

    #[test]
    fn quad_aabb_handles_identity_affine_and_non_finite_inputs() {
        assert_eq!(
            transform_quad_aabb([10.0, 20.0, 30.0, 40.0], [1.0, 0.0, 0.0, 1.0], [0.0, 0.0]),
            Some([10.0, 20.0, 40.0, 60.0])
        );
        // 90-degree CCW rotation: (x, y) -> (-y, x) + (100, 50)
        assert_eq!(
            transform_quad_aabb([0.0, 0.0, 20.0, 10.0], [0.0, 1.0, -1.0, 0.0], [100.0, 50.0]),
            Some([90.0, 50.0, 100.0, 70.0])
        );
        assert_eq!(
            transform_quad_aabb([0.0, 0.0, f32::NAN, 10.0], [1.0, 0.0, 0.0, 1.0], [0.0, 0.0]),
            None
        );
        assert_eq!(
            transform_quad_aabb(
                [0.0, 0.0, f32::NAN, 10.0],
                [0.0, 1.0, -1.0, 0.0],
                [10.0, 20.0]
            ),
            None
        );
        assert_eq!(
            transformed_circle_aabb([10.0, 20.0], [1.0, 0.0, 0.0, f32::INFINITY], 0.0),
            None
        );
        // Finite `left + width` overflowing to `+INFINITY` multiplied by `0.0`
        // produces `NaN` on corners 1 and 3 and must not be swallowed by `min`/`max`.
        assert_eq!(
            transform_quad_aabb(
                [2.0e38, 0.0, 2.0e38, 10.0],
                [0.0, 0.0, 0.0, 1.0],
                [5.0, 5.0]
            ),
            None
        );
    }
}
