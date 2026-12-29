//! The shadows of a path and of a box, and the blurred coverage of a mask filter: one analytic
//! instance where the shape has a closed form, its silhouette blurred by the replay where not.

use flui_foundation::geometry::{Offset, Rect};
use flui_painting::{
    BoxShadowSide, EdgePlacement,
    paint::{BlendMode, DeviceKernel, MaskFilter, Paint, PaintStyle, Path},
    styling::Color,
};

use super::{
    super::{
        command_ir::{DrawItem, DrawSegment, GroupClip, PathShadowOp, Silhouette, TilePlacement},
        path_tiles::TileScale,
        stage_geometry::ShadowTile,
        state_stack::GpuStateStack,
        vertex::Vertex,
    },
    DrawBatcher, RecordTarget,
    paths::tessellate_outline,
};

/// The blur, offset, style, blend mode and colour of a path shadow or mask
/// blur, in device pixels.
#[derive(Clone, Copy)]
struct PathShadowStyle {
    /// The Gaussian on the device.
    blur: DeviceKernel,
    offset: [f32; 2],
    color: [f32; 4],
    blur_style: flui_painting::paint::BlurStyle,
    blend_mode: BlendMode,
}

struct ShadowAffineFrame {
    bounds: [f32; 4],
    outer_center: [f32; 2],
    local_size: [f32; 2],
    inv_linear: [f32; 4],
}

impl DrawBatcher {
    /// Record a drop shadow for `path`: `sigma = elevation` and an offset of
    /// half of what the transform makes of the elevation down the device,
    /// the blur carried by the transform whole (ADR-0545), in a colour of 32% of `color`'s alpha.
    ///
    /// Unedited rectangles, ovals, rounded rectangles and rounded
    /// superellipses take the analytic instance (`shadow.wgsl`); any other
    /// path is cast as a [`DrawItem::PathShadow`], whose replay
    /// blurs its silhouette on the GPU with the same Gaussian (ADR-0428).
    pub(crate) fn draw_shadow(
        &mut self,
        target: &mut RecordTarget<'_>,
        state: &GpuStateStack,
        path: &Path,
        color: Color,
        elevation: f32,
    ) {
        if target.segment.recording_result().is_err() {
            return;
        }

        let blur_radius = elevation.max(0.0);

        if blur_radius < 0.1 {
            return;
        }

        // Unedited rectangles, ovals, rounded rectangles and rounded superellipses take
        // one analytic instance (`shadow.wgsl`) with per-corner elliptical radii under
        // the full 2D affine CTM, which convolves the shape with the Gaussian
        // (ADR-0479).
        if let Some((rrect, shape_flag)) = analytic_silhouette(path) {
            if rrect.rect.width() == 0.0 || rrect.rect.height() == 0.0 {
                return;
            }
            if Self::try_draw_analytic_elevation(
                target, state, &rrect, shape_flag, color, elevation,
            ) {
                return;
            }
        }

        let Some(blur) = state.carried_blur(f64::from(elevation)) else {
            return;
        };
        let shadow_color = color
            .with_opacity(f64::from(color.opacity()) * 0.32)
            .to_rgba_f32_array();

        self.cast_silhouette(
            target,
            state,
            path,
            &Paint::fill(Color::WHITE),
            PathShadowStyle {
                blur,
                offset: elevation_offset(blur),
                color: shadow_color,
                blur_style: flui_painting::paint::BlurStyle::Normal,
                blend_mode: BlendMode::SrcOver,
            },
        );
    }

    /// Casts the silhouette of `path`, a fill or a stroke drawn with `paint`, blurred as `style`:
    /// seals the current segment and pushes a [`DrawItem::PathShadow`]. The silhouette is the
    /// tiles of the path, or its triangles, on the frame's budget and in the pool's recycled
    /// buffers, where the tiles refuse it.
    fn cast_silhouette(
        &mut self,
        target: &mut RecordTarget<'_>,
        state: &GpuStateStack,
        path: &Path,
        paint: &Paint,
        style: PathShadowStyle,
    ) {
        let tiled = self.tiled_silhouette(state, path, paint, style.blur);
        let (silhouette, device_bounds) = if let Some(tiled) = tiled {
            target.seal();
            tiled
        } else {
            // Flatten at the transform's scale so curves do not facet on a scaled frame.
            self.prime_tessellator_scale(state);
            let Some((vertices, indices)) =
                tessellate_outline(&mut self.tessellator, target.segment, path, paint)
            else {
                return;
            };
            if indices.is_empty() {
                return;
            }
            target.seal();
            Self::triangle_silhouette(target, state, vertices, indices)
        };
        if !(device_bounds.is_finite()
            && device_bounds.width() > 0.0
            && device_bounds.height() > 0.0)
        {
            target.pool.park_silhouette(silhouette);
            return;
        }
        let record_error = target.segment.budget.error();
        let chain = state.clip_chain_ref();
        target.push_apart(DrawItem::PathShadow(PathShadowOp {
            silhouette,
            device_bounds,
            blur: style.blur,
            offset: style.offset,
            color: style.color,
            blur_style: style.blur_style,
            blend_mode: style.blend_mode,
            shown_as: None,
            scissor: state.current_scissor(),
            clip: (!chain.is_unclipped()).then(|| GroupClip {
                chain: chain.clone(),
            }),
            record_error,
            stage: None,
        }));
    }

    /// The tiles of `path` for a mask that `blur` softens, and the box they fill on the device;
    /// `None` where the tiles refuse the path.
    fn tiled_silhouette(
        &mut self,
        state: &GpuStateStack,
        path: &Path,
        paint: &Paint,
        blur: DeviceKernel,
    ) -> Option<(Silhouette, Rect<f64>)> {
        let transform = state.current_transform();
        let [x, y, w] = [transform.x_axis, transform.y_axis, transform.w_axis]
            .map(|column| [column.x, column.y].map(f64::from));
        // The tiles are cut for the texel of the mask, which a wide blur makes wider than a
        // device pixel: a texel is then no wider than a tile's reach allows.
        let texel = ShadowTile::texel_of(blur);
        let scale = TileScale::of([
            x[0] / texel[0],
            x[1] / texel[1],
            y[0] / texel[0],
            y[1] / texel[1],
        ])?;
        let tiles = self
            .path_cache
            .tiles(path, paint, scale, state.max_scale())?;
        let unit = scale.units().recip();
        let [across, down] = tiles.anchor;
        let place = TilePlacement {
            linear: [x[0] * unit, x[1] * unit, y[0] * unit, y[1] * unit],
            origin: [0, 1].map(|axis| x[axis] * across + y[axis] * down + w[axis]),
        };
        let bounds = place.bounds_of(tiles.contour());
        let silhouette = Silhouette::Tiles {
            slot: tiles.slot,
            generation: tiles.generation,
            place,
        };
        Some((silhouette, bounds))
    }

    /// The triangles `vertices` and `indices`, in the path's local space, on the device, and
    /// their box there, which is not finite where a vertex is not.
    fn triangle_silhouette(
        target: &mut RecordTarget<'_>,
        state: &GpuStateStack,
        vertices: &[Vertex],
        indices: &[u32],
    ) -> (Silhouette, Rect<f64>) {
        let transform = state.current_transform();
        let (m00, m01, m10, m11) = (
            transform.x_axis.x,
            transform.x_axis.y,
            transform.y_axis.x,
            transform.y_axis.y,
        );
        let (tx, ty) = (transform.w_axis.x, transform.w_axis.y);
        let budget = &mut target.segment.budget;
        let (mut placed, mut kept) = target.pool.take_path_shadow_buffers(budget);
        placed.extend(
            budget,
            vertices.iter().map(|vertex| {
                let [x, y] = vertex.position;
                Vertex {
                    position: [m00 * x + m10 * y + tx, m01 * x + m11 * y + ty],
                    ..*vertex
                }
            }),
        );
        kept.extend_from_slice(budget, indices);
        let bounds = if placed.iter().all(Vertex::has_finite_position) {
            super::vertices_aabb(&placed)
        } else {
            Rect::from_ltrb(f64::NAN, f64::NAN, f64::NAN, f64::NAN)
        };
        let silhouette = Silhouette::Triangles {
            vertices: placed,
            indices: kept,
        };
        (silhouette, bounds)
    }

    /// Emit an outer box/oval/superellipse drop shadow through `shadow.wgsl` under any
    /// invertible 2D affine CTM (`inv_linear`), preserving all four independent elliptical
    /// corner radii and `n = 4` superellipse silhouettes.
    fn try_draw_analytic_elevation(
        target: &mut RecordTarget<'_>,
        state: &GpuStateStack,
        rrect: &flui_foundation::geometry::RRect,
        shape_flag: u32,
        color: Color,
        elevation: f32,
    ) -> bool {
        if !(rrect.rect.width() > 0.0
            && rrect.rect.height() > 0.0
            && rrect.rect.is_finite()
            && elevation.is_finite()
            && elevation >= 0.0)
        {
            return false;
        }
        let matrix = glam::DMat4::from_cols_array(&state.current_transform_matrix().m);
        if crate::record::clip_geometry::ValidatedAffine::try_new(matrix).is_err() {
            return false;
        }

        let Some(fitted) = Self::fit_shadow_rrect(rrect) else {
            return false;
        };
        let Some(blur) = state.carried_blur(f64::from(elevation)) else {
            return false;
        };
        let dev_offset = glam::Vec2::from(elevation_offset(blur));
        let Some(frame) = Self::shadow_affine_frame(
            &matrix,
            fitted.rect,
            blur.lengths(),
            (f64::from(dev_offset.x), f64::from(dev_offset.y)),
        ) else {
            return false;
        };
        let (outer_radii_x, outer_radii_y) = Self::shadow_radii(&fitted);
        let shadow_color = color.with_opacity(f64::from(color.opacity()) * 0.32);
        let params = crate::record::effects::ShadowParams::new(
            dev_offset,
            instance_sigma(elevation, blur),
            shadow_color,
        );
        let instance = crate::record::instancing::ShadowInstance::with_affine(
            frame.bounds,
            frame.outer_center,
            frame.local_size,
            frame.inv_linear,
            outer_radii_x,
            outer_radii_y,
            [0.0, 0.0],
            0.0,
            shape_flag,
            &params,
        );
        Self::push_shadow(target, state, instance);
        true
    }

    /// Emit an analytic `MaskFilter` blur for an SDF shape (`rect`, `rrect`,
    /// `circle`, `oval`, `rsuperellipse`) through `ShadowInstance` and
    /// `shadow.wgsl` in zero extra render passes and zero new pipelines
    /// (ADR-0455 §2).
    pub(super) fn try_draw_analytic_mask_blur(
        target: &mut RecordTarget<'_>,
        state: &GpuStateStack,
        rrect: &flui_foundation::geometry::RRect,
        shape_flag: u32,
        color: Color,
        filter: flui_painting::paint::MaskFilter,
    ) -> bool {
        use crate::record::effects::shadow::{
            SHADOW_FLAG_MASK_INNER, SHADOW_FLAG_MASK_OUTER, SHADOW_FLAG_MASK_SOLID,
        };
        use flui_painting::paint::BlurStyle;

        let sigma = filter.sigma();
        if !(rrect.rect.width() > 0.0
            && rrect.rect.height() > 0.0
            && rrect.rect.is_finite()
            && (sigma as f32).is_finite()
            && sigma > 0.0)
        {
            return false;
        }
        let matrix = glam::DMat4::from_cols_array(&state.current_transform_matrix().m);
        if crate::record::clip_geometry::ValidatedAffine::try_new(matrix).is_err() {
            return false;
        }
        let Some(fitted) = Self::fit_shadow_rrect(rrect) else {
            return false;
        };
        let Some(blur) = state.carried_blur(sigma) else {
            return false;
        };
        let Some(frame) =
            Self::shadow_affine_frame(&matrix, fitted.rect, blur.lengths(), (0.0, 0.0))
        else {
            return false;
        };
        let (outer_radii_x, outer_radii_y) = Self::shadow_radii(&fitted);
        let mask_flag = match filter.style() {
            BlurStyle::Normal => 0,
            BlurStyle::Solid => SHADOW_FLAG_MASK_SOLID,
            BlurStyle::Outer => SHADOW_FLAG_MASK_OUTER,
            BlurStyle::Inner => SHADOW_FLAG_MASK_INNER,
        };
        let params = crate::record::effects::ShadowParams::new(
            glam::Vec2::ZERO,
            instance_sigma(sigma as f32, blur),
            color,
        );
        let instance = crate::record::instancing::ShadowInstance::with_affine(
            frame.bounds,
            frame.outer_center,
            frame.local_size,
            frame.inv_linear,
            outer_radii_x,
            outer_radii_y,
            [0.0, 0.0],
            0.0,
            shape_flag | mask_flag,
            &params,
        );
        Self::push_shadow(target, state, instance);
        true
    }

    /// Records the shadow `instance` under the clip of `state`.
    fn push_shadow(
        target: &mut RecordTarget<'_>,
        state: &GpuStateStack,
        instance: crate::record::instancing::ShadowInstance,
    ) {
        // Named before the segment is borrowed: a full table seals it.
        let instance = instance.with_clip_id(Self::intern_state_clip(target, state));
        let segment = &mut *target.segment;
        let index = segment.shadow_batch.len();
        let _ = segment
            .shadow_batch
            .add_budgeted(&mut segment.budget, instance);
        segment.record_run(
            super::super::command_ir::DrawRun::Shadow(index..segment.shadow_batch.len()),
            state.clip_chain_ref(),
        );
        DrawSegment::push_scissor_region(
            &mut segment.budget,
            &mut segment.shadow_scissors,
            state.current_scissor(),
        );
    }

    /// `rrect` with the corners it is drawn with, `None` where one is not finite.
    fn fit_shadow_rrect(
        rrect: &flui_foundation::geometry::RRect,
    ) -> Option<flui_foundation::geometry::RRect> {
        rrect.is_finite().then(|| rrect.normalized())
    }

    /// The radii of `fitted` along x and along y, `[top_left, top_right, bottom_right,
    /// bottom_left]`.
    fn shadow_radii(fitted: &flui_foundation::geometry::RRect) -> ([f32; 4], [f32; 4]) {
        let corners = [
            fitted.top_left,
            fitted.top_right,
            fitted.bottom_right,
            fitted.bottom_left,
        ];
        (
            corners.map(|corner| corner.x as f32),
            corners.map(|corner| corner.y as f32),
        )
    }

    fn shadow_affine_frame(
        matrix: &glam::DMat4,
        rect: flui_foundation::geometry::Rect<f64>,
        sigma: [f64; 2],
        dev_offset: (f64, f64),
    ) -> Option<ShadowAffineFrame> {
        let m00 = matrix.x_axis.x;
        let m01 = matrix.x_axis.y;
        let m10 = matrix.y_axis.x;
        let m11 = matrix.y_axis.y;
        let tx = matrix.w_axis.x;
        let ty = matrix.w_axis.y;

        let det = m00 * m11 - m01 * m10;
        if !det.is_finite() || det.abs() <= 1e-18 {
            return None;
        }
        let inv_det = 1.0 / det;
        let inv_linear = [
            (m11 * inv_det) as f32,
            (-m01 * inv_det) as f32,
            (-m10 * inv_det) as f32,
            (m00 * inv_det) as f32,
        ];
        if !inv_linear.into_iter().all(f32::is_finite) {
            return None;
        }

        let local_w = rect.width() as f32;
        let local_h = rect.height() as f32;
        if !(local_w > 0.0 && local_h > 0.0 && local_w.is_finite() && local_h.is_finite()) {
            return None;
        }

        let cx_local = rect.left() + rect.width() * 0.5;
        let cy_local = rect.top() + rect.height() * 0.5;
        let outer_center = [
            (m00 * cx_local + m10 * cy_local + tx) as f32,
            (m01 * cx_local + m11 * cy_local + ty) as f32,
        ];
        if !outer_center.into_iter().all(f32::is_finite) {
            return None;
        }

        let corners = [
            (rect.left(), rect.top()),
            (rect.right(), rect.top()),
            (rect.right(), rect.bottom()),
            (rect.left(), rect.bottom()),
        ];
        let mut min_x = f64::INFINITY;
        let mut min_y = f64::INFINITY;
        let mut max_x = f64::NEG_INFINITY;
        let mut max_y = f64::NEG_INFINITY;
        for (px, py) in corners {
            let dx = m00 * px + m10 * py + tx + dev_offset.0;
            let dy = m01 * px + m11 * py + ty + dev_offset.1;
            let dx_unshifted = m00 * px + m10 * py + tx;
            let dy_unshifted = m01 * px + m11 * py + ty;
            min_x = min_x.min(dx).min(dx_unshifted);
            min_y = min_y.min(dy).min(dy_unshifted);
            max_x = max_x.max(dx).max(dx_unshifted);
            max_y = max_y.max(dy).max(dy_unshifted);
        }
        let [margin_x, margin_y] = sigma.map(|sigma| 2.0 + 3.0 * sigma);
        let bounds = [
            (min_x - margin_x) as f32,
            (min_y - margin_y) as f32,
            (max_x - min_x + margin_x * 2.0) as f32,
            (max_y - min_y + margin_y * 2.0) as f32,
        ];
        if !(bounds.into_iter().all(f32::is_finite) && bounds[2] > 0.0 && bounds[3] > 0.0) {
            return None;
        }
        Some(ShadowAffineFrame {
            bounds,
            outer_center,
            local_size: [local_w, local_h],
            inv_linear,
        })
    }

    /// Record the shadow of a box (`DrawOp::BoxShadow`): one analytic instance of `shadow.wgsl`,
    /// at `offset`, in `color` as authored, under any invertible 2D affine map. Outside, the
    /// blurred silhouette; inside, what the blurred hole leaves of the silhouette it is cut to.
    ///
    /// An outer shadow with no blur is a fill of its silhouette, and is recorded as one, so its
    /// edges land on the device grid as a rectangle's or a rounded rectangle's do (ADR-0425 §4).
    /// A circle is not fitted, so `flui-painting` records its sharp shadow as a circle, not here.
    pub(crate) fn draw_box_shadow(
        &mut self,
        target: &mut RecordTarget<'_>,
        state: &GpuStateStack,
        (silhouette, side): (flui_foundation::geometry::RRect, BoxShadowSide),
        offset: Offset<f64>,
        sigma: flui_painting::BlurSigma,
        color: Color,
    ) {
        if target.segment.recording_result().is_err() || color.opacity() <= 0.0 {
            return;
        }
        if side == BoxShadowSide::Outer && sigma == flui_painting::BlurSigma::ZERO {
            self.draw_rrect(
                target,
                state,
                silhouette.translate_offset(offset),
                &Paint::fill(color),
            );
            return;
        }
        let spread = match side {
            BoxShadowSide::Outer => 0.0,
            BoxShadowSide::Inset { spread, .. } => spread,
        };
        if ![offset.dx, offset.dy, spread]
            .into_iter()
            .all(f64::is_finite)
        {
            return;
        }
        if !(silhouette.rect.width() > 0.0
            && silhouette.rect.height() > 0.0
            && silhouette.rect.is_finite())
        {
            return;
        }

        let matrix = glam::DMat4::from_cols_array(&state.current_transform_matrix().m);
        if crate::record::clip_geometry::ValidatedAffine::try_new(matrix).is_err() {
            return;
        }

        let fitted = match side {
            BoxShadowSide::Outer => Self::fit_shadow_rrect(&silhouette),
            // Cut where the fill of its box ends (ADR-0425 §4). The canvas records it with the
            // corners it has, some of them longer than a side (`BoxShadowSide::Inset`).
            BoxShadowSide::Inset { cut, .. } => silhouette.is_finite().then(|| match cut {
                EdgePlacement::DeviceGrid => state.fit_rrect_bounds(silhouette),
                EdgePlacement::AsRecorded => silhouette,
            }),
        };
        let Some(fitted) = fitted else {
            return;
        };
        // An inset shadow may have no blur; its hole then has a sharp edge.
        let blurred = state.carried_blur(f64::from(sigma.get()));
        let (sigma, reach) = blurred.map_or((0.0, [0.0; 2]), |blur| {
            (instance_sigma(sigma.get(), blur), blur.lengths())
        });
        let dev_offset_x = matrix.x_axis.x * offset.dx + matrix.y_axis.x * offset.dy;
        let dev_offset_y = matrix.x_axis.y * offset.dx + matrix.y_axis.y * offset.dy;
        let dev_offset = glam::Vec2::new(dev_offset_x as f32, dev_offset_y as f32);
        let spread_f32 = spread as f32;
        if !(dev_offset.is_finite() && spread_f32.is_finite()) {
            return;
        }

        let (flags, inner_size, frame) = match side {
            BoxShadowSide::Outer => (
                0,
                [0.0, 0.0],
                Self::shadow_affine_frame(
                    &matrix,
                    fitted.rect,
                    reach,
                    (dev_offset_x, dev_offset_y),
                ),
            ),
            BoxShadowSide::Inset { .. } => {
                if blurred.is_none()
                    && dev_offset_x.abs() <= 1e-6
                    && dev_offset_y.abs() <= 1e-6
                    && spread <= 0.0
                {
                    return;
                }
                let inner_w = (fitted.rect.width() - 2.0 * spread).max(0.0) as f32;
                let inner_h = (fitted.rect.height() - 2.0 * spread).max(0.0) as f32;
                if !(inner_w.is_finite() && inner_h.is_finite()) {
                    return;
                }
                (
                    crate::record::effects::shadow::SHADOW_FLAG_INSET,
                    [inner_w, inner_h],
                    // An inset shadow is cut to `fitted.rect`, so neither its blur nor its
                    // offset widens the quad.
                    Self::shadow_affine_frame(&matrix, fitted.rect, [0.0; 2], (0.0, 0.0)),
                )
            }
        };
        let Some(frame) = frame else {
            return;
        };
        let (outer_radii_x, outer_radii_y) = Self::shadow_radii(&fitted);
        let params = crate::record::effects::ShadowParams::new(dev_offset, sigma, color);
        let instance = crate::record::instancing::ShadowInstance::with_affine(
            frame.bounds,
            frame.outer_center,
            frame.local_size,
            frame.inv_linear,
            outer_radii_x,
            outer_radii_y,
            inner_size,
            spread_f32,
            flags,
            &params,
        );
        Self::push_shadow(target, state, instance);
    }

    /// Records the blurred coverage of `path` in `paint.color`: a shape whose blur has a closed
    /// form as one instance, any other as its silhouette.
    ///
    /// A shader paint with a mask filter reaches here as its coverage in white, from the
    /// painter's `draw_mask_blurred_shader`, which draws the shader through it.
    pub(super) fn draw_mask_blurred_path(
        &mut self,
        target: &mut RecordTarget<'_>,
        state: &GpuStateStack,
        path: &Path,
        paint: &Paint,
        filter: MaskFilter,
    ) {
        if paint.style == PaintStyle::Fill
            && paint.blend_mode == BlendMode::SrcOver
            && !paint.has_shader()
            && let Some((rrect, shape_flag)) = analytic_silhouette(path)
            && rrect.rect.width() > 0.0
            && rrect.rect.height() > 0.0
            && Self::try_draw_analytic_mask_blur(
                target,
                state,
                &rrect,
                shape_flag,
                paint.color,
                filter,
            )
        {
            return;
        }

        if let Some(blur) = state.carried_blur(filter.sigma()) {
            let style = PathShadowStyle {
                blur,
                offset: [0.0, 0.0],
                color: paint.color.to_rgba_f32_array(),
                blur_style: filter.style(),
                blend_mode: paint.blend_mode,
            };
            self.cast_silhouette(target, state, path, paint, style);
        }
    }
}

/// The rounded box that `path` was made as, sides in order, with the `SHADOW_FLAG_*` of its
/// corners: what one analytic instance of `shadow.wgsl` blurs. `None` for any other path.
fn analytic_silhouette(path: &Path) -> Option<(flui_foundation::geometry::RRect, u32)> {
    use flui_foundation::geometry::RRect;

    let sorted = |rect: Rect<f64>| {
        Rect::from_ltrb(
            rect.left().min(rect.right()),
            rect.top().min(rect.bottom()),
            rect.left().max(rect.right()),
            rect.top().max(rect.bottom()),
        )
    };
    if let Some(rrect) = path.rrect_hint() {
        return Some((rrect, 0));
    }
    if let Some(rse) = path.rsuperellipse_hint() {
        let rrect = RRect::from_rect_and_corners(
            rse.outer_rect(),
            rse.tl_radius(),
            rse.tr_radius(),
            rse.br_radius(),
            rse.bl_radius(),
        );
        return Some((
            rrect,
            crate::record::effects::shadow::SHADOW_FLAG_SUPERELLIPSE,
        ));
    }
    if let Some(rect) = path.rect_hint() {
        return Some((RRect::from_rect_circular(sorted(rect), 0.0), 0));
    }
    let oval = sorted(path.oval_hint()?);
    Some((
        RRect::from_rect_elliptical(oval, oval.width() * 0.5, oval.height() * 0.5),
        0,
    ))
}

/// The least deviation of a blur a shape's instance draws, in device pixels. The edge of a
/// narrower one is the shape's own, with its anti-aliasing; the shader's rows would lie closer
/// together than its coordinates can tell apart.
const LEAST_SHAPE_BLUR: f64 = 1.0 / 64.0;

/// The deviation in the shape's own units that its instance draws for a stated `sigma`, which the
/// map carries as `blur`: none, and so a sharp edge, below [`LEAST_SHAPE_BLUR`].
fn instance_sigma(sigma: f32, blur: DeviceKernel) -> f32 {
    let [across, down] = blur.lengths();
    if across.max(down) < LEAST_SHAPE_BLUR {
        0.0
    } else {
        sigma
    }
}

/// Where the shadow of an elevation lands beside its path, in device pixels: half an elevation
/// away in the path's own space, towards what the map takes lowest on the device. `blur` is what
/// the map makes of a deviation of one elevation, and half of the lowest point of its ellipse is
/// that place: straight down unless the map leans the ellipse across the device's axes.
fn elevation_offset(blur: DeviceKernel) -> [f32; 2] {
    let [across, down] = blur.lengths();
    [blur.correlation() * across, down].map(|sigma| (0.5 * sigma) as f32)
}
