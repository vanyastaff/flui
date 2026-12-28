//! Path, line, and shadow record methods: draw_path, line, draw_shadow,
//! draw_box_shadow.

use crate::shaders::keys::PipelineKey;
use flui_foundation::geometry::{Offset, Point, Rect};
use flui_painting::{
    BoxShadowSide, EdgePlacement,
    paint::{BlendMode, DeviceKernel, Paint, PaintStyle},
};
use flui_painting::{paint::Path, paint::Shader, styling::Color};

use super::{
    super::{
        command_ir::{DrawItem, DrawSegment, GroupClip, PathShadowOp, Silhouette, TilePlacement},
        path_cache::TileHit,
        path_tiles::TileScale,
        stage_geometry::ShadowTile,
        state_stack::{GpuStateStack, NotSnapped},
        vertex::Vertex,
    },
    DrawBatcher, RecordTarget, ShaderGeometry,
    gradients::{HeaderRamp, MAX_GRADIENT_STOPS, packed_geometry, place_header},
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

/// What the tiles of a path are filled with.
#[derive(Clone, Copy)]
enum TileInk<'a> {
    Color(Color),
    /// A linear, radial or sweep gradient.
    Gradient(&'a Shader),
}

impl<'a> TileInk<'a> {
    /// What `paint` fills tiles with; `None` for an image or a fragment program, which draw
    /// through pipelines of their own, and for a gradient under another mode than `SrcOver`:
    /// the warm-up would build six pipelines more a mode for a draw next to none make.
    fn of(paint: &'a Paint) -> Option<Self> {
        match &paint.shader {
            // A solid shader supplies its whole colour, its alpha included.
            Some(Shader::Solid { color }) => Some(Self::Color(*color)),
            Some(
                shader @ (Shader::LinearGradient { .. }
                | Shader::RadialGradient { .. }
                | Shader::SweepGradient { .. }),
            ) => (paint.blend_mode == BlendMode::SrcOver).then_some(Self::Gradient(shader)),
            _ => (!DrawBatcher::shades_with_gradient_pipeline(paint))
                .then_some(Self::Color(paint.color)),
        }
    }
}

/// Where a path drawn as tiles lies in a gradient.
struct GradientPlace {
    /// The index of the gradient's header among the segment's stops.
    header: u32,
    /// The origin of tile space in the box of the gradient.
    origin: [f32; 2],
}

/// Adds the stops of `shader`, a gradient, and its header to the open segment for the path of
/// `tiles`, or to the next one where they do not fit in this. `None`, and nothing is recorded,
/// for a gradient [`DrawBatcher::dispatch_shader`] refuses or cannot place, which says why.
fn place_in_gradient(
    target: &mut RecordTarget<'_>,
    shader: &Shader,
    opacity: f32,
    tiles: &TileHit,
    scale: TileScale,
    linear: [f32; 4],
) -> Option<GradientPlace> {
    let colors = shader.ramp()?.stops().len();
    if colors == 0 || colors > MAX_GRADIENT_STOPS {
        return None;
    }
    // The gradient is laid over the box the tiles colour a pixel in: ink on the half pixel
    // around the path takes the gradient's own colour there.
    let [left, top, right, bottom] = tiles.bounds.map(|edge| f64::from(edge) / scale.units());
    let [across, down] = tiles.anchor;
    let bounds = Rect::from_ltrb(across + left, down + top, across + right, down + bottom);
    if bounds.width() <= 0.0 || bounds.height() <= 0.0 {
        return None;
    }
    let packed = packed_geometry(shader, bounds).ok()??;
    let [m00, m01, m10, m11] = linear.map(f64::from);
    let pixels = bounds.width() * bounds.height() * (m00 * m11 - m01 * m10).abs();
    let budget = &target.segment.budget;
    let ramp = target.ramps.pack(shader, opacity, pixels, budget)?;
    let box_size = [bounds.width() as f32, bounds.height() as f32];
    let to_box = scale.units().recip() as f32;
    let place = |target: &mut RecordTarget<'_>| {
        let ramp = HeaderRamp::New(&ramp);
        place_header(target.segment, &ramp, &packed, box_size, to_box)
    };
    let placed = place(target).or_else(|| {
        target.seal();
        place(target)
    })?;
    Some(GradientPlace {
        header: placed.header,
        origin: [-left as f32, -top as f32],
    })
}

struct ShadowAffineFrame {
    bounds: [f32; 4],
    outer_center: [f32; 2],
    local_size: [f32; 2],
    inv_linear: [f32; 4],
}

// GPU rendering routinely converts between f32/u8/u32 for pixel coordinates,
// color channels, and buffer indices. These truncations are intentional.
impl DrawBatcher {
    /// Record a stroked line segment.
    ///
    /// Undashed `SrcOver` solid lines batch into `segment.rect_batch` as an oriented
    /// SDF quad (`rect_instanced.wgsl`), giving ~1-device-pixel L2-gradient antialiasing
    /// at any angle. Any other line is a path of one segment ([`Self::draw_path`]).
    pub(crate) fn draw_line(
        &mut self,
        target: &mut RecordTarget<'_>,
        state: &GpuStateStack,
        p1: Point<f64>,
        p2: Point<f64>,
        paint: &Paint,
    ) {
        if target.segment.recording_result().is_err() {
            return;
        }
        if ![p1.x, p1.y, p2.x, p2.y, paint.stroke_width]
            .into_iter()
            .all(f64::is_finite)
        {
            return;
        }

        if paint.mask_filter.is_none()
            && paint.blend_mode == BlendMode::SrcOver
            && !paint.has_shader()
            && paint.dash_pattern.is_none()
            && Self::try_draw_sdf_line(target, state, p1, p2, paint)
        {
            return;
        }

        // A line is always stroked whatever `paint.style` holds.
        let stroke: std::borrow::Cow<'_, Paint> = if paint.style == PaintStyle::Stroke {
            std::borrow::Cow::Borrowed(paint)
        } else {
            let mut stroke = paint.clone();
            stroke.style = PaintStyle::Stroke;
            std::borrow::Cow::Owned(stroke)
        };
        let mut line = Path::new();
        line.move_to(p1);
        line.line_to(p2);
        self.draw_path(target, state, &line, &stroke);
    }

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
    /// buffers, where the tiles refuse it or `paint` asks for no anti-aliasing.
    fn cast_silhouette(
        &mut self,
        target: &mut RecordTarget<'_>,
        state: &GpuStateStack,
        path: &Path,
        paint: &Paint,
        style: PathShadowStyle,
    ) {
        let tiled = if paint.anti_alias {
            self.tiled_silhouette(state, path, paint, style.blur)
        } else {
            None
        };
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
        target.order.push(DrawItem::PathShadow(PathShadowOp {
            silhouette,
            device_bounds,
            blur: style.blur,
            offset: style.offset,
            color: style.color,
            blur_style: style.blur_style,
            blend_mode: style.blend_mode,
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

    fn try_draw_sdf_line(
        target: &mut RecordTarget<'_>,
        state: &GpuStateStack,
        p1: Point<f64>,
        p2: Point<f64>,
        paint: &Paint,
    ) -> bool {
        if ![p1.x, p1.y, p2.x, p2.y, paint.stroke_width]
            .into_iter()
            .all(f64::is_finite)
        {
            return false;
        }
        let matrix = glam::DMat4::from_cols_array(&state.current_transform_matrix().m);
        if crate::record::clip_geometry::ValidatedAffine::try_new(matrix).is_err() {
            return false;
        }

        let m00 = matrix.x_axis.x;
        let m01 = matrix.x_axis.y;
        let m10 = matrix.y_axis.x;
        let m11 = matrix.y_axis.y;
        let abs_det = (m00 * m11 - m01 * m10).abs();
        if !abs_det.is_finite() || abs_det <= 1e-18 {
            return false;
        }

        let dx = p2.x - p1.x;
        let dy = p2.y - p1.y;
        let seg_len = dx.hypot(dy);
        if !seg_len.is_finite() {
            return false;
        }
        let dev_dx = m00 * dx + m10 * dy;
        let dev_dy = m01 * dx + m11 * dy;
        let dev_len = dev_dx.hypot(dev_dy);
        if dev_len <= 1e-6 && paint.stroke_cap == flui_painting::paint::StrokeCap::Butt {
            return true;
        }

        // A hairline parallel to an axis with butt or square caps is the one device row or
        // column that holds its centre line (ADR-0425 §4); a square cap reaches half a device
        // pixel past each end, as the quad below draws it.
        let hairline = paint.stroke_width <= 0.0;
        let placed = match (hairline, paint.stroke_cap) {
            (true, flui_painting::paint::StrokeCap::Round) => Some(Err(NotSnapped::Shape)),
            (true, flui_painting::paint::StrokeCap::Butt) => Some(state.fit_hairline(p1, p2, 0.0)),
            (true, flui_painting::paint::StrokeCap::Square) => {
                Some(state.fit_hairline(p1, p2, 0.5))
            }
            (false, _) => Self::axis_parallel_ink(p1, p2, paint).map(|ink| state.fit_edges(ink)),
        };
        let route = match placed {
            Some(placed) => match placed {
                Ok(fitted) => {
                    let mut instance =
                        crate::record::instancing::RectInstance::rect(&fitted, paint.color);
                    if !paint.anti_alias {
                        instance = instance.aliased();
                    }
                    Self::push_rect_instance(target, state, instance);
                    return true;
                }
                Err(route) => route,
            },
            None => NotSnapped::Shape,
        };

        let (w_f32, h_f32, corner_r, linear, trans) = if paint.stroke_width <= 0.0 {
            // ADR-0098 §6: a hairline is 1 device pixel wide in device space, and any
            // Round/Square cap extends 0.5 device pixels along the device stroke axis so
            // anisotropic scales never stretch hairline caps beyond `DrawOp::Line` damage.
            // Normalize `(dev_dx, dev_dy)` directly rather than `d2 - d1` so large translations
            // never cancel low-order mantissa bits of short segments.
            let tx = matrix.w_axis.x;
            let ty = matrix.w_axis.y;
            let d1x = m00 * p1.x + m10 * p1.y + tx;
            let d1y = m01 * p1.x + m11 * p1.y + ty;
            let (dux, duy) = if dev_len > 0.0 {
                (dev_dx / dev_len, dev_dy / dev_len)
            } else {
                (1.0, 0.0)
            };
            let (dnx, dny) = (-duy, dux);
            let ext_dev = match paint.stroke_cap {
                flui_painting::paint::StrokeCap::Butt => 0.0,
                flui_painting::paint::StrokeCap::Round
                | flui_painting::paint::StrokeCap::Square => 0.5,
            };
            let cr = if paint.stroke_cap == flui_painting::paint::StrokeCap::Round {
                0.5_f32
            } else {
                0.0_f32
            };
            (
                (dev_len + 2.0 * ext_dev) as f32,
                1.0_f32,
                cr,
                [dux as f32, duy as f32, dnx as f32, dny as f32],
                [
                    (d1x - dux * ext_dev - dnx * 0.5) as f32,
                    (d1y - duy * ext_dev - dny * 0.5) as f32,
                ],
            )
        } else {
            let (ux, uy) = if seg_len > 0.0 {
                (dx / seg_len, dy / seg_len)
            } else {
                (1.0, 0.0)
            };
            let effective_width = paint.stroke_width;
            if !(effective_width > 0.0 && effective_width.is_finite()) {
                return false;
            }
            let (nx, ny) = (-uy, ux);
            let half_w = effective_width * 0.5;
            let ext = match paint.stroke_cap {
                flui_painting::paint::StrokeCap::Butt => 0.0,
                flui_painting::paint::StrokeCap::Round
                | flui_painting::paint::StrokeCap::Square => half_w,
            };
            let len_total = seg_len + 2.0 * ext;
            let cr = if paint.stroke_cap == flui_painting::paint::StrokeCap::Round {
                half_w as f32
            } else {
                0.0
            };
            let ox = p1.x - ux * ext - nx * half_w;
            let oy = p1.y - uy * ext - ny * half_w;

            let line_frame = glam::DMat4::from_cols(
                glam::dvec4(ux, uy, 0.0, 0.0),
                glam::dvec4(nx, ny, 0.0, 0.0),
                glam::DVec4::Z,
                glam::dvec4(ox, oy, 0.0, 1.0),
            );
            let combined = matrix * line_frame;
            (
                len_total as f32,
                effective_width as f32,
                cr,
                [
                    combined.x_axis.x as f32,
                    combined.x_axis.y as f32,
                    combined.y_axis.x as f32,
                    combined.y_axis.y as f32,
                ],
                [combined.w_axis.x as f32, combined.w_axis.y as f32],
            )
        };
        if !(linear.into_iter().all(f32::is_finite)
            && trans.into_iter().all(f32::is_finite)
            && w_f32 > 0.0
            && w_f32.is_finite()
            && h_f32 > 0.0
            && h_f32.is_finite())
        {
            return false;
        }
        let det = f64::from(linear[0]) * f64::from(linear[3])
            - f64::from(linear[1]) * f64::from(linear[2]);
        if !det.is_finite() || det == 0.0 {
            return false;
        }

        let mut instance = crate::record::instancing::RectInstance::with_affine_transform(
            [0.0, 0.0, w_f32, h_f32],
            paint.color,
            [corner_r; 4],
            linear,
            trans,
            route,
        );
        if !paint.anti_alias {
            instance = instance.aliased();
        }
        Self::push_rect_instance(target, state, instance);
        true
    }

    /// The ink of a line parallel to an axis with a width and butt or square
    /// caps, the rectangle it covers in local space; `None` for an oblique
    /// line, a hairline or round caps, whose ink has no rectangle to fit
    /// (ADR-0425 §4).
    fn axis_parallel_ink(p1: Point<f64>, p2: Point<f64>, paint: &Paint) -> Option<Rect<f64>> {
        let width = paint.stroke_width;
        if width.is_nan()
            || width <= 0.0
            || paint.stroke_cap == flui_painting::paint::StrokeCap::Round
        {
            return None;
        }
        let half = width * 0.5;
        let ext = match paint.stroke_cap {
            flui_painting::paint::StrokeCap::Square => half,
            _ => 0.0,
        };
        if p1.y == p2.y {
            Some(Rect::from_ltrb(
                p1.x.min(p2.x) - ext,
                p1.y - half,
                p1.x.max(p2.x) + ext,
                p1.y + half,
            ))
        } else if p1.x == p2.x {
            Some(Rect::from_ltrb(
                p1.x - half,
                p1.y.min(p2.y) - ext,
                p1.x + half,
                p1.y.max(p2.y) + ext,
            ))
        } else {
            None
        }
    }

    /// Appends `instance` to the rect batch under the state's clip.
    pub(super) fn push_rect_instance(
        target: &mut RecordTarget<'_>,
        state: &GpuStateStack,
        instance: crate::record::instancing::RectInstance,
    ) {
        let clip_id = Self::intern_state_clip(target, state);
        let _ = target
            .segment
            .rect_batch
            .add_budgeted(&mut target.segment.budget, instance.with_clip_id(clip_id));
        target.segment.record_run(
            super::super::command_ir::DrawRun::Rect(
                target.segment.rect_batch.len().saturating_sub(1)..target.segment.rect_batch.len(),
            ),
            state.clip_chain_ref(),
        );
        DrawSegment::push_scissor_region(
            &mut target.segment.budget,
            &mut target.segment.rect_scissors,
            state.current_scissor(),
        );
    }

    /// Record a filled or stroked path as tiles of its contour or its outline, whatever shades
    /// it, and one the tiles do not draw from the per-frame tessellation cache.
    ///
    /// # Branch ordering (must be preserved for byte-identical output)
    ///
    /// 1. Prime the tessellator flatten-tolerance from the current CTM scale.
    /// 2. An anti-aliased path in a colour or a gradient, in a mode [`PipelineKey::for_tiles`] has a
    ///    key for, whose paint does not share its edges, is an instance of
    ///    its tiles (`draw_as_tiles`, ADR-0512, ADR-0520). What the tiles
    ///    refuse goes on.
    /// 3. An anti-aliased path in an image or a program, whose paint does not share its edges, is
    ///    a fill over its tiles in every mode (`shade_tiles`, ADR-0555). What the tiles refuse
    ///    goes on.
    /// 4. **Cache hit**: reconstruct `Vertex`s from UNTRANSFORMED cached
    ///    positions with the *current* `paint.color`, then submit. A dashed
    ///    stroke is cached under its pattern.
    /// 5. **Cache miss**: refuse a path the tessellator cannot take
    ///    ([`tessellate_outline`]), tessellate the fill, stroke or dashed
    ///    stroke, store its untransformed positions, then submit.
    pub(crate) fn draw_path(
        &mut self,
        target: &mut RecordTarget<'_>,
        state: &GpuStateStack,
        path: &Path,
        paint: &Paint,
    ) {
        if target.segment.recording_result().is_err() {
            return;
        }

        // Snapshot world scale once: it drives flatten-tolerance in the tessellator
        // AND the cache-key bucket, so a single read guarantees they can never desync
        // (scale-1 geometry must not be reused at scale 8, which would facet).
        let max_scale = state.max_scale();
        self.tessellator.set_max_scale(max_scale);

        // The blurred coverage takes `paint.color`: a shader paint with a mask
        // filter reaches here as its coverage in white, from the painter's
        // `draw_mask_blurred_shader`, which draws the shader through it.
        if let Some(filter) = paint.mask_filter {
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
            return;
        }

        // The pixels of a stroke without anti-aliasing are whole, so one thinner than a pixel would
        // miss some: it is a hairline of a fainter colour whatever draws it (ADR-0454 §5).
        let whole_pixels = (!paint.anti_alias).then(|| effective_stroke_paint(paint, state));
        let paint = whole_pixels.as_deref().unwrap_or(paint);
        // Whole pixels leave no seam between two paths that meet, so such a path is tiles where a
        // smooth one that shares its edges is triangles.
        let tiles_draw_it = !(paint.anti_alias && paint.shares_edges);

        // A path in a colour or a gradient is drawn as tiles at one
        // sample, a stroke as the tiles of its outline (ADR-0520), unless its
        // paint asks for edges without seams (`Paint::shares_edges`), under a
        // blend mode its coverage folds into (ADR-0512). What the tiles refuse is
        // drawn from triangles below.
        if tiles_draw_it
            && let Some(ink) = TileInk::of(paint)
            && let Some(key) = PipelineKey::for_tiles(paint.blend_mode, target.blends)
            && self.draw_as_tiles(target, state, path, paint, ink, key)
        {
            return;
        }

        // So is one in an image or a program, whose shader reads the tiles (ADR-0555): under any
        // blend mode, since what cannot fold a coverage keeps it beside the colour.
        if tiles_draw_it && self.shade_tiles(target, state, path, paint) {
            return;
        }

        // A tessellated stroke thinner than a pixel draws at the hairline's
        // width with its alpha scaled, or at its true width (ADR-0454 §5).
        let paint_cow = if paint.anti_alias {
            effective_stroke_paint(paint, state)
        } else {
            std::borrow::Cow::Borrowed(paint)
        };
        let paint = paint_cow.as_ref();

        if Self::shades_with_gradient_pipeline(paint) {
            self.draw_shaded_path(target, state, path, paint, max_scale);
            return;
        }

        // Key from path geometry, the paint's tessellation parameters and dash
        // pattern, and the bucketed world scale (so a scale-1 entry is not
        // reused at a larger scale with scale-1 chord density).
        let key = self.path_cache.key(path, paint, max_scale);
        let pipeline_key = PipelineKey::from_paint(paint);

        // Check cache for already-tessellated geometry. A mode the device does
        // not draw in place diverts to `DrawItem::AdvancedShape` and stays baked
        // (ADR-0466).
        if !target.blends.draws_in_place(pipeline_key.blend_mode()) {
            if let Some((positions, cached_indices)) = self.path_cache.get(&key) {
                let rgba = paint.color.to_rgba_f32_array();
                let vertices = positions
                    .iter()
                    .map(|&pos| Vertex::new(pos, rgba, [0.0, 0.0]));
                Self::submit_transformed_geometry(
                    target,
                    state,
                    vertices,
                    cached_indices,
                    pipeline_key,
                    Self::classify_tessellated_coverage(paint, state, target.blends),
                );
                return;
            }
        } else if let Some(hit) = self.path_cache.get_for_solid(&key) {
            match hit {
                crate::record::path_cache::SolidPathHit::Resident {
                    slot,
                    generation,
                    bounds: mesh_bounds,
                } => {
                    let transform = state.current_transform();
                    let affine = [
                        transform.x_axis.x,
                        transform.x_axis.y,
                        transform.y_axis.x,
                        transform.y_axis.y,
                        transform.w_axis.x,
                        transform.w_axis.y,
                    ];
                    if affine.iter().all(|v| v.is_finite())
                        && let Ok(instance_start) =
                            u32::try_from(target.segment.resident_mesh_instances.len())
                    {
                        target.segment.resident_mesh_instances.push(
                            &mut target.segment.budget,
                            crate::record::command_ir::ResidentMeshDraw {
                                affine,
                                color: paint.color.to_rgba_f32_array(),
                            },
                        );
                        target.segment.push_resident_mesh_batch(
                            crate::record::command_ir::ResidentMeshBatch {
                                slot,
                                generation,
                                geometry: crate::record::command_ir::PathGeometry::Mesh,
                                fill: crate::record::command_ir::PathFill::Color,
                                mesh_bounds,
                                pipeline_key,
                                scissor: state.current_scissor(),
                                clip: state.active_clip(),
                                instance_start,
                                instance_count: 1,
                                single_coverage: Self::classify_tessellated_coverage(
                                    paint,
                                    state,
                                    target.blends,
                                ),
                            },
                            state.clip_chain_ref(),
                            None,
                        );
                    }
                    return;
                }
                crate::record::path_cache::SolidPathHit::Baked(positions, cached_indices) => {
                    // Reconstruct full Vertex data with current paint color.
                    // The cache stores UNTRANSFORMED positions; bake the current transform now.
                    let rgba = paint.color.to_rgba_f32_array();
                    let vertices = positions
                        .iter()
                        .map(|&pos| Vertex::new(pos, rgba, [0.0, 0.0]));

                    // Bake current_transform into vertices: shape.wgsl has no model matrix.
                    Self::submit_transformed_geometry(
                        target,
                        state,
                        vertices,
                        cached_indices,
                        pipeline_key,
                        Self::classify_tessellated_coverage(paint, state, target.blends),
                    );
                    return;
                }
            }
        }

        // Cache miss: tessellate and store.
        let Some((vertices, indices)) =
            tessellate_outline(&mut self.tessellator, target.segment, path, paint)
        else {
            return;
        };
        self.scratch_positions.clear();
        self.scratch_positions
            .extend(vertices.iter().map(|v| v.position));
        self.path_cache
            .insert(&key, &self.scratch_positions, indices);

        Self::submit_transformed_geometry(
            target,
            state,
            vertices.iter().copied(),
            indices,
            pipeline_key,
            Self::classify_tessellated_coverage(paint, state, target.blends),
        );
    }

    /// Records `path`, a fill or a stroke, as tiles (ADR-0512): one instance of the tiles
    /// the path cache keeps for the scale of the current transform, in `ink`, drawn
    /// with `pipeline_key`, which blends whatever the paint's alpha, since
    /// the coverage is in the colour. `false` where the path is not drawn as
    /// tiles, and nothing was recorded.
    fn draw_as_tiles(
        &mut self,
        target: &mut RecordTarget<'_>,
        state: &GpuStateStack,
        path: &Path,
        paint: &Paint,
        ink: TileInk<'_>,
        pipeline_key: PipelineKey,
    ) -> bool {
        use crate::record::command_ir::{
            PathFill, PathGeometry, ResidentMeshBatch, ResidentMeshDraw,
        };
        let transform = state.current_transform();
        let linear = [
            transform.x_axis.x,
            transform.x_axis.y,
            transform.y_axis.x,
            transform.y_axis.y,
        ];
        let Some(scale) = TileScale::of(linear.map(f64::from)) else {
            return false;
        };
        let Some(tiles) = self.path_cache.tiles(path, paint, scale, state.max_scale()) else {
            return false;
        };
        // The instance takes tile space to device pixels: the path's
        // transform over the tile units to a unit of the path, from where
        // the transform puts the path's anchor.
        let [m00, m01, m10, m11] = linear.map(|m| (f64::from(m) / scale.units()) as f32);
        let [across, down] = tiles.anchor;
        let placed = |x: f32, y: f32, w: f32| {
            (f64::from(x) * across + f64::from(y) * down + f64::from(w)) as f32
        };
        let affine = [
            m00,
            m01,
            m10,
            m11,
            placed(transform.x_axis.x, transform.y_axis.x, transform.w_axis.x),
            placed(transform.x_axis.y, transform.y_axis.y, transform.w_axis.y),
        ];
        let is_finite = affine.iter().all(|v| v.is_finite());
        let (draw, fill) = match ink {
            _ if !is_finite => return matches!(ink, TileInk::Color(_)),
            TileInk::Color(color) => {
                let color = color.to_rgba_f32_array();
                (ResidentMeshDraw { affine, color }, PathFill::Color)
            }
            TileInk::Gradient(shader) => {
                let opacity = paint.color.alpha_f32();
                let Some(place) = place_in_gradient(target, shader, opacity, &tiles, scale, linear)
                else {
                    return false;
                };
                let draw = ResidentMeshDraw::in_gradient(affine, place.header, place.origin);
                (draw, PathFill::Gradient)
            }
        };
        let Ok(instance_start) = u32::try_from(target.segment.resident_mesh_instances.len()) else {
            return true;
        };
        target
            .segment
            .resident_mesh_instances
            .push(&mut target.segment.budget, draw);
        target.segment.push_resident_mesh_batch(
            ResidentMeshBatch {
                slot: tiles.slot,
                generation: tiles.generation,
                geometry: if paint.anti_alias {
                    PathGeometry::Tiles
                } else {
                    PathGeometry::HardTiles
                },
                fill,
                mesh_bounds: tiles.bounds,
                pipeline_key,
                scissor: state.current_scissor(),
                clip: state.active_clip(),
                instance_start,
                instance_count: 1,
                single_coverage: crate::device::samples::SingleCoverage::NotNeeded,
            },
            state.clip_chain_ref(),
            None,
        );
        true
    }

    /// Record the triangles of a path whose paint carries a shader and that no tiles draw.
    ///
    /// The tessellated outline (a fill, a stroke or a dashed stroke, in local space) is the
    /// coverage; the shader is evaluated where it lands, under the current transform, clip and
    /// blend mode, as it is for a rounded box. In a gradient the outline draws in a four-sample
    /// pass, like the solid tessellated route (ADR-0454 §2); in an image or a program at one
    /// sample, in whole pixels (ADR-0555 §1).
    ///
    /// Outlines share the solid route's path cache: an entry is local
    /// geometry, independent of how it is painted.
    fn draw_shaded_path(
        &mut self,
        target: &mut RecordTarget<'_>,
        state: &GpuStateStack,
        path: &Path,
        paint: &Paint,
        max_scale: f32,
    ) {
        let key = self.path_cache.key(path, paint, max_scale);
        if let Some((positions, indices)) = self.path_cache.get(&key) {
            Self::draw_shaded_mesh(target, state, positions, indices, paint);
            return;
        }
        let Some((vertices, indices)) =
            tessellate_outline(&mut self.tessellator, target.segment, path, paint)
        else {
            return;
        };
        self.scratch_positions.clear();
        self.scratch_positions
            .extend(vertices.iter().map(|v| v.position));
        Self::draw_shaded_mesh(target, state, &self.scratch_positions, indices, paint);
        self.path_cache
            .insert(&key, &self.scratch_positions, indices);
    }

    /// Paint local-space triangles with the shader of `paint`; the
    /// triangles are the coverage.
    fn draw_shaded_mesh(
        target: &mut RecordTarget<'_>,
        state: &GpuStateStack,
        positions: &[[f32; 2]],
        indices: &[u32],
        paint: &Paint,
    ) {
        let handled = Self::dispatch_shader(
            target,
            state,
            positions_bounds(positions),
            paint,
            ShaderGeometry::Mesh { positions, indices },
        );
        debug_assert!(
            handled,
            "BUG: dispatch_shader declined a shader shades_with_gradient_pipeline admitted"
        );
    }
}

// ─── Module-level helpers ─────────────────────────────────────────────────────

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

/// The local-space bounding box of tessellated positions; empty at the origin
/// for no positions.
fn positions_bounds(positions: &[[f32; 2]]) -> Rect<f64> {
    let Some(&[x, y]) = positions.first() else {
        return Rect::ZERO;
    };
    let start = [f64::from(x), f64::from(y), f64::from(x), f64::from(y)];
    let [left, top, right, bottom] = positions.iter().fold(start, |[l, t, r, b], &[x, y]| {
        let (x, y) = (f64::from(x), f64::from(y));
        [l.min(x), t.min(y), r.max(x), b.max(y)]
    });
    Rect::from_ltrb(left, top, right, bottom)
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

/// The paint a tessellated stroke thinner than a pixel draws with
/// (ADR-0454 §5), after Skia's `DrawTreatAAStrokeAsHairline`.
///
/// Its device lengths are `len0 = |M (w, 0)|` and `len1 = |M (0, w)|` for its
/// width `w` and the linear part `M` of the current transform. In an
/// `Absorbing`, `Saturating` or `Advanced` mode a stroke with both lengths at
/// most one pixel is tessellated at the hairline's local width,
/// `1 / max_scale`, and its alpha is multiplied by `(len0 + len1) / 2`. A
/// stroke with either length above one pixel, and every stroke in a
/// `Replacing` or `Masking` mode, keeps its true width: a scaled alpha would
/// replace the destination with a fainter colour, and the pass's samples give
/// its coverage. A width-0 hairline is left as it is.
pub(super) fn effective_stroke_paint<'a>(
    paint: &'a Paint,
    state: &GpuStateStack,
) -> std::borrow::Cow<'a, Paint> {
    if paint.style == PaintStyle::Fill
        || !(paint.stroke_width > 0.0 && paint.stroke_width.is_finite())
    {
        return std::borrow::Cow::Borrowed(paint);
    }
    match paint.blend_mode.coverage_class() {
        flui_painting::paint::CoverageClass::Absorbing
        | flui_painting::paint::CoverageClass::Saturating
        | flui_painting::paint::CoverageClass::Advanced => {}
        flui_painting::paint::CoverageClass::Replacing
        | flui_painting::paint::CoverageClass::Masking => {
            return std::borrow::Cow::Borrowed(paint);
        }
    }
    let m = state.current_transform();
    let len0 = paint.stroke_width * f64::from(m.x_axis.x.hypot(m.x_axis.y));
    let len1 = paint.stroke_width * f64::from(m.y_axis.x.hypot(m.y_axis.y));
    let max_scale = f64::from(crate::record::tessellator::clamp_tessellation_scale(
        state.max_scale(),
    ));
    if !(len0.is_finite() && len1.is_finite()) || len0 > 1.0 || len1 > 1.0 {
        return std::borrow::Cow::Borrowed(paint);
    }
    let mut adjusted = paint.clone();
    adjusted.stroke_width = 1.0 / max_scale;
    let coverage = len0.midpoint(len1);
    adjusted.color = paint
        .color
        .with_opacity((f64::from(paint.color.opacity()) * coverage).clamp(0.0, 1.0));
    // A gradient, an image shader and a fragment program read the paint's
    // alpha, so the coverage reaches them through it.
    std::borrow::Cow::Owned(adjusted)
}

/// Tessellates `path`'s outline under `paint`, a fill, a stroke or a dashed
/// stroke, once the path is admitted; `None` when it is refused or lyon fails.
///
/// A path is refused before lyon reads it:
/// - with a coordinate past `f32`, as [`GeometryError::Unrepresentable`]: a
///   finite value too large for the engine's payload is the engine's refusal
///   at its narrowing (ADR-0306 §4), which would otherwise make it infinite;
/// - with more commands than the frame's element budget has left, as a
///   [`RecordError::Limit`]: each command adds a vertex or more, so such a
///   path cannot fit, and lyon's work on it is bounded by the budget.
///
/// [`GeometryError::Unrepresentable`]: crate::error::GeometryError::Unrepresentable
/// [`RecordError::Limit`]: crate::record::command_ir::RecordError::Limit
fn tessellate_outline<'t>(
    tessellator: &'t mut crate::record::tessellator::Tessellator,
    segment: &mut DrawSegment,
    path: &Path,
    paint: &Paint,
) -> Option<(&'t [Vertex], &'t [u32])> {
    use flui_painting::paint::PathCommand;

    let commands = path.commands();
    if !segment
        .budget
        .admits_elements("tessellated path commands", commands.len())
    {
        return None;
    }
    let check_point = |point: Point<f64>| -> Result<(), crate::error::GeometryError> {
        if !point.x.is_finite() || !point.y.is_finite() {
            Err(crate::error::GeometryError::NonFinite {
                context: "path coordinate",
            })
        } else if point.x.abs() > f64::from(f32::MAX) || point.y.abs() > f64::from(f32::MAX) {
            Err(crate::error::GeometryError::Unrepresentable {
                context: "path coordinate past f32",
            })
        } else {
            Ok(())
        }
    };
    let checked = commands.into_iter().try_for_each(|command| match command {
        PathCommand::MoveTo(point) | PathCommand::LineTo(point) => check_point(point),
        PathCommand::QuadraticTo(control, to) => {
            check_point(control).and_then(|()| check_point(to))
        }
        PathCommand::CubicTo(first, second, to) => check_point(first)
            .and_then(|()| check_point(second))
            .and_then(|()| check_point(to)),
        PathCommand::Close => Ok(()),
    });
    if let Err(error) = checked {
        segment
            .budget
            .record_error(crate::record::command_ir::RecordError::Geometry(error));
        return None;
    }
    let result = match (&paint.dash_pattern, paint.style) {
        (_, PaintStyle::Fill) => tessellator.tessellate_flui_path_fill(path, paint),
        (Some(dash), _) => tessellator.tessellate_flui_path_dashed_stroke(path, paint, dash),
        (None, _) => tessellator.tessellate_flui_path_stroke(path, paint),
    };
    result
        .inspect_err(|error| tracing::warn!(%error, "failed to tessellate a path"))
        .ok()
}

#[cfg(test)]
mod tests {
    use super::super::SegmentPool;
    use super::*;

    #[test]
    fn draw_line_rejects_non_finite_inputs_even_on_tessellation_path() {
        let mut batcher = DrawBatcher::new();
        let mut segment = Box::new(DrawSegment::new());
        let mut draw_order = Vec::new();
        let mut pool = SegmentPool::new();
        let mut ramps = crate::record::ramps::Ramps::default();
        let mut target = RecordTarget {
            segment: &mut segment,
            order: &mut draw_order,
            pool: &mut pool,
            ramps: &mut ramps,
            blends: crate::shaders::keys::BlendSources::Two,
        };
        let state = GpuStateStack::new();
        // BlendMode::Plus bypasses `try_draw_sdf_line` and goes to `draw_path`,
        // sealing any emitted batch into `draw_order`.
        let mut paint = Paint::stroke(Color::BLUE, 2.0);
        paint.blend_mode = BlendMode::Plus;

        batcher.draw_line(
            &mut target,
            &state,
            Point::new(f64::NAN, 0.0),
            Point::new(10.0, 10.0),
            &paint,
        );
        batcher.draw_line(
            &mut target,
            &state,
            Point::new(0.0, 0.0),
            Point::new(f64::INFINITY, 10.0),
            &paint,
        );
        let mut bad_width = paint;
        bad_width.stroke_width = f64::NAN;
        batcher.draw_line(
            &mut target,
            &state,
            Point::new(0.0, 0.0),
            Point::new(10.0, 10.0),
            &bad_width,
        );
        assert!(
            target.segment.vertices.is_empty()
                && target.segment.tess_batches.is_empty()
                && target.order.is_empty(),
            "non-finite line endpoints or stroke_width must emit no geometry"
        );
    }

    /// Records `path` under a uniform `scale` and tells whether a mesh reached the segment
    /// or a shape mixed with a copy of what is under it.
    fn records_a_mesh(path: &Path, paint: &Paint, scale: f32) -> bool {
        let mut batcher = DrawBatcher::new();
        let mut segment = Box::new(DrawSegment::new());
        let mut draw_order = Vec::new();
        let mut pool = SegmentPool::new();
        let mut ramps = crate::record::ramps::Ramps::default();
        let mut target = RecordTarget {
            segment: &mut segment,
            order: &mut draw_order,
            pool: &mut pool,
            ramps: &mut ramps,
            blends: crate::shaders::keys::BlendSources::Two,
        };
        let mut state = GpuStateStack::new();
        state.scale(scale, scale);
        batcher.draw_path(&mut target, &state, path, paint);
        !target.segment.vertices.is_empty()
            || target
                .order
                .iter()
                .any(|item| matches!(item, crate::record::command_ir::DrawItem::AdvancedShape(_)))
    }

    /// The tessellator keeps a mesh finite in local space, and a transform can still carry a
    /// vertex past the `f32` range: such a mesh draws nothing rather than reach the GPU, on the
    /// route that draws in place and on the one that mixes with a copy.
    #[test]
    fn a_mesh_the_transform_carries_past_f32_draws_nothing() {
        let mut path = Path::new();
        path.move_to(Point::new(0.0, 0.0));
        path.line_to(Point::new(3.0e38, 0.0));
        path.line_to(Point::new(20.0, 20.0));
        path.close();
        for blend_mode in [BlendMode::SrcOver, BlendMode::Darken] {
            let mut paint = Paint::fill(Color::RED);
            paint.blend_mode = blend_mode;
            assert!(
                records_a_mesh(&path, &paint, 1.0),
                "{blend_mode:?}: a path reaching 3e38 draws at scale 1"
            );
            assert!(
                !records_a_mesh(&path, &paint, 2.0),
                "{blend_mode:?}: a scale of 2 carries 3e38 past f32, and the mesh draws nothing"
            );
        }
    }

    /// Records `path` with `paint` on a fresh segment of `budget` under
    /// `state`, and returns the segment's recording error with the calls into
    /// lyon it took.
    fn record_path(
        path: &Path,
        paint: &Paint,
        budget: crate::record::budget::RecordingBudget,
        state: &GpuStateStack,
    ) -> (Option<crate::record::command_ir::RecordError>, u64) {
        let mut batcher = DrawBatcher::new();
        let mut segment = Box::new(DrawSegment::new());
        segment.budget = budget;
        let mut draw_order = Vec::new();
        let mut pool = SegmentPool::new();
        let mut ramps = crate::record::ramps::Ramps::default();
        let mut target = RecordTarget {
            segment: &mut segment,
            order: &mut draw_order,
            pool: &mut pool,
            ramps: &mut ramps,
            blends: crate::shaders::keys::BlendSources::Two,
        };
        batcher.draw_path(&mut target, state, path, paint);
        (
            target.segment.budget.error(),
            batcher.tessellator.lyon_calls(),
        )
    }

    /// A finite coordinate past `f32` is refused at record with a geometry
    /// error before lyon reads it, on each route that tessellates (fill,
    /// stroke, dashed stroke, shader, mask blur), under a transform turned and
    /// stretched unevenly; the same path at an `f32` coordinate draws.
    #[test]
    fn a_path_coordinate_past_f32_is_refused_with_a_geometry_error() {
        use flui_painting::paint::{BlurStyle, DashPattern, MaskFilter, Shader};

        let path_through = |far: f64| {
            let mut path = Path::new();
            path.move_to(Point::new(0.0, 0.0));
            path.cubic_to(
                Point::new(far, 10.0),
                Point::new(20.0, 30.0),
                Point::new(40.0, 0.0),
            );
            path.close();
            path
        };
        let mut state = GpuStateStack::new();
        state.rotate(0.6);
        state.scale(3.0, 0.5);
        let stroke = Paint::stroke(Color::RED, 2.0).with_shared_edges(true);
        let mut dashed = stroke.clone();
        dashed.dash_pattern = Some(DashPattern::new(vec![4.0, 2.0], 0.0));
        let mut shaded = Paint::fill(Color::RED).with_shared_edges(true);
        shaded.shader = Some(Shader::linear_gradient(
            Offset::new(0.0, 0.0),
            Offset::new(40.0, 0.0),
            [Color::RED, Color::BLUE],
            flui_painting::paint::TileMode::Clamp,
        ));
        let mut blurred = Paint::fill(Color::RED);
        blurred.mask_filter = MaskFilter::blur(BlurStyle::Normal, 2.0);
        blurred.anti_alias = false;

        for paint in [
            Paint::fill(Color::RED).with_shared_edges(true),
            stroke,
            dashed,
            shaded,
            blurred,
        ] {
            let budget = crate::record::budget::RecordingBudget::default_frame;
            let (error, lyon_calls) = record_path(&path_through(1.0e39), &paint, budget(), &state);
            assert!(
                matches!(
                    error,
                    Some(crate::record::command_ir::RecordError::Geometry(
                        crate::error::GeometryError::Unrepresentable {
                            context: "path coordinate past f32"
                        }
                    ))
                ),
                "{:?} {:?}: {error:?}",
                paint.style,
                paint.dash_pattern
            );
            assert_eq!(lyon_calls, 0, "lyon read a coordinate past f32");

            let (error, lyon_calls) = record_path(&path_through(60.0), &paint, budget(), &state);
            assert!(error.is_none(), "{error:?}");
            assert_eq!(lyon_calls, 1, "{:?}", paint.dash_pattern);
        }

        // Non-finite path coordinates (`NaN` and `INFINITY`) fault with
        // `GeometryError::NonFinite` before lyon reads them, and `draw_shadow`
        // shares the same pre-lyon finiteness and `f32::MAX` guard.
        let record_shadow = |path: &Path| {
            let mut batcher = DrawBatcher::new();
            let mut segment = Box::new(DrawSegment::new());
            let mut draw_order = Vec::new();
            let mut pool = SegmentPool::new();
            let mut ramps = crate::record::ramps::Ramps::default();
            let mut target = RecordTarget {
                segment: &mut segment,
                order: &mut draw_order,
                pool: &mut pool,
                ramps: &mut ramps,
                blends: crate::shaders::keys::BlendSources::Two,
            };
            batcher.draw_shadow(&mut target, &state, path, Color::BLACK, 4.0);
            (
                target.segment.budget.error(),
                batcher.tessellator.lyon_calls(),
            )
        };
        for non_finite in [f64::NAN, f64::INFINITY] {
            let bad = path_through(non_finite);
            for (error, calls) in [
                record_path(
                    &bad,
                    &Paint::fill(Color::RED),
                    crate::record::budget::RecordingBudget::default_frame(),
                    &state,
                ),
                record_shadow(&bad),
            ] {
                assert!(
                    matches!(
                        error,
                        Some(crate::record::command_ir::RecordError::Geometry(
                            crate::error::GeometryError::NonFinite {
                                context: "path coordinate"
                            }
                        ))
                    ),
                    "{non_finite}: {error:?}"
                );
                assert_eq!(calls, 0);
            }
        }
        let (shadow_far, shadow_calls) = record_shadow(&path_through(1.0e39));
        assert!(matches!(
            shadow_far,
            Some(crate::record::command_ir::RecordError::Geometry(
                crate::error::GeometryError::Unrepresentable {
                    context: "path coordinate past f32"
                }
            ))
        ));
        assert_eq!(shadow_calls, 0);
    }

    /// A path with more commands than the frame's element budget has left is
    /// refused with a `Limit` before lyon reads it; one that fits draws.
    #[test]
    fn a_path_past_the_element_budget_is_refused_before_lyon() {
        let mut path = Path::new();
        path.move_to(Point::new(0.0, 0.0));
        for i in 1..200 {
            path.line_to(Point::new(f64::from(i), f64::from(i % 7)));
        }
        let state = GpuStateStack::new();
        let paint = Paint::stroke(Color::RED, 1.0).with_shared_edges(true);
        let commands = path.commands().len();

        let budget = crate::record::budget::RecordingBudget::new(usize::MAX, commands - 1);
        let (error, lyon_calls) = record_path(&path, &paint, budget, &state);
        assert!(
            matches!(
                error,
                Some(crate::record::command_ir::RecordError::Limit {
                    resource: "tessellated path commands",
                    ..
                })
            ),
            "{error:?}"
        );
        assert_eq!(
            lyon_calls, 0,
            "lyon tessellated a path the budget cannot hold"
        );

        let budget = crate::record::budget::RecordingBudget::default_frame();
        let (error, lyon_calls) = record_path(&path, &paint, budget, &state);
        assert!(error.is_none(), "{error:?}");
        assert_eq!(lyon_calls, 1);

        // `draw_shadow` enforces the same pre-lyon element budget on a path that leans too far
        // for tiles.
        let mut state = state;
        let lean = flui_foundation::geometry::Matrix4::skew_2d(1.0, 0.0);
        state.concat(&lean, flui_layer::Motion::AtRest);
        let mut batcher = DrawBatcher::new();
        let mut segment = Box::new(DrawSegment::new());
        segment.budget = crate::record::budget::RecordingBudget::new(usize::MAX, commands - 1);
        let mut draw_order = Vec::new();
        let mut pool = SegmentPool::new();
        let mut ramps = crate::record::ramps::Ramps::default();
        let mut target = RecordTarget {
            segment: &mut segment,
            order: &mut draw_order,
            pool: &mut pool,
            ramps: &mut ramps,
            blends: crate::shaders::keys::BlendSources::Two,
        };
        batcher.draw_shadow(&mut target, &state, &path, Color::BLACK, 4.0);
        assert!(matches!(
            target.segment.budget.error(),
            Some(crate::record::command_ir::RecordError::Limit {
                resource: "tessellated path commands",
                ..
            })
        ));
        assert_eq!(batcher.tessellator.lyon_calls(), 0);
    }

    /// A dashed stroke is cached under its pattern: the same dashes again are
    /// a hit, another pattern or the solid stroke of the same path a miss.
    #[test]
    fn a_dashed_stroke_is_cached_under_its_pattern() {
        use flui_painting::paint::DashPattern;

        let mut batcher = DrawBatcher::new();
        let mut segment = Box::new(DrawSegment::new());
        let mut draw_order = Vec::new();
        let mut pool = SegmentPool::new();
        let mut ramps = crate::record::ramps::Ramps::default();
        let mut target = RecordTarget {
            segment: &mut segment,
            order: &mut draw_order,
            pool: &mut pool,
            ramps: &mut ramps,
            blends: crate::shaders::keys::BlendSources::Two,
        };
        let state = GpuStateStack::new();
        let mut path = Path::new();
        path.move_to(Point::new(0.0, 0.0));
        path.cubic_to(
            Point::new(30.0, 40.0),
            Point::new(60.0, -40.0),
            Point::new(90.0, 0.0),
        );
        let solid = Paint::stroke(Color::RED, 3.0).with_shared_edges(true);
        let dashed = |intervals: Vec<f64>| {
            let mut paint = solid.clone();
            paint.dash_pattern = Some(DashPattern::new(intervals, 0.0));
            paint
        };
        let mut calls = |paint: &Paint| {
            let before = batcher.tessellator.lyon_calls();
            batcher.draw_path(&mut target, &state, &path, paint);
            batcher.tessellator.lyon_calls() - before
        };
        assert_eq!(calls(&dashed(vec![6.0, 4.0])), 1);
        assert_eq!(
            calls(&dashed(vec![6.0, 4.0])),
            0,
            "the same dashes are a hit"
        );
        assert_eq!(
            calls(&dashed(vec![6.0, 5.0])),
            1,
            "another pattern is a miss"
        );
        assert_eq!(calls(&solid), 1, "the solid stroke is a miss");
    }
}
