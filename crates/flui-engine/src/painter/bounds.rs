//! Device-pixel bounding-box helpers and content-aware offscreen sizing for
//! recorded 2D primitive batches and compositing layers (ADR-0102 §6).

use flui_foundation::geometry::Rect;
use flui_painting::paint::{BlendMode, TileMode};

use crate::record::command_ir::{
    DrawItem, DrawSegment, GradientRun, ImageFilterPass, InstanceSpan, LayerFilter,
    LayerFilterChain, ShaderFillMesh,
};

/// Conservative device-space extent of recorded content inside a layer.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum ContentBounds {
    /// No draw produces any pixel.
    Empty,
    /// Every drawn pixel lies inside this finite device-space rectangle.
    Bounded(Rect<f64>),
    /// A coordinate is non-finite or an inner periodic effect addresses its
    /// attachment edge, so callers fall back to the full layer region.
    Unbounded,
}

impl ContentBounds {
    fn union(self, other: Self) -> Self {
        match (self, other) {
            (Self::Unbounded, _) | (_, Self::Unbounded) => Self::Unbounded,
            (Self::Empty, rest) | (rest, Self::Empty) => rest,
            (Self::Bounded(a), Self::Bounded(b)) => {
                let joined = a.union(&b);
                if joined.is_finite() {
                    Self::Bounded(joined)
                } else {
                    Self::Unbounded
                }
            }
        }
    }
}

/// Transform a local axis-aligned rectangle `[x, y, w, h]` by a 2x2
/// column-major linear matrix `[m00, m10, m01, m11]` plus translation
/// `[tx, ty]`. Returns `[min_x, min_y, max_x, max_y]`, or `None` if any
/// resulting coordinate is non-finite.
pub(super) fn transform_quad_aabb(
    rect: [f32; 4],
    transform: [f32; 4],
    translate: [f32; 2],
) -> Option<[f32; 4]> {
    if !rect.iter().all(|v| v.is_finite())
        || !transform.iter().all(|v| v.is_finite())
        || !translate.iter().all(|v| v.is_finite())
    {
        return None;
    }
    let [left, top, width, height] = rect;
    let [m00, m10, m01, m11] = transform;
    let [tx, ty] = translate;

    let out = if m00 == 1.0 && m10 == 0.0 && m01 == 0.0 && m11 == 1.0 && tx == 0.0 && ty == 0.0 {
        let right = left + width;
        let bottom = top + height;
        [
            left.min(right),
            top.min(bottom),
            left.max(right),
            top.max(bottom),
        ]
    } else {
        let corners = [
            (left, top),
            (left + width, top),
            (left, top + height),
            (left + width, top + height),
        ];
        let mut min_x = f32::INFINITY;
        let mut min_y = f32::INFINITY;
        let mut max_x = f32::NEG_INFINITY;
        let mut max_y = f32::NEG_INFINITY;
        for (px, py) in corners {
            let dx = m00 * px + m01 * py + tx;
            let dy = m10 * px + m11 * py + ty;
            if !dx.is_finite() || !dy.is_finite() {
                return None;
            }
            min_x = min_x.min(dx);
            min_y = min_y.min(dy);
            max_x = max_x.max(dx);
            max_y = max_y.max(dy);
        }
        [min_x, min_y, max_x, max_y]
    };
    out.iter().all(|v| v.is_finite()).then_some(out)
}

/// Exact axis-aligned bounding box `[min_x, min_y, max_x, max_y]` of a circle
/// of `radius` mapped by the column-major 2x2 matrix `[m00, m10, m01, m11]`
/// and translated to `center`.
///
/// By Cauchy-Schwarz, the extreme projection of `{M * u : ||u||_2 <= r}` along
/// each device axis is the Euclidean row norm `||(m00, m01)||_2 * r` and
/// `||(m10, m11)||_2 * r` (up to `sqrt(2)` tighter per axis than the L1 bound
/// `(|m00| + |m01|) * r` on rotated circles).
pub(super) fn transformed_circle_aabb(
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
    let rx = m00.hypot(m01) * r;
    let ry = m10.hypot(m11) * r;
    let [cx, cy] = center;
    let out = [cx - rx, cy - ry, cx + rx, cy + ry];
    out.iter().all(|v| v.is_finite()).then_some(out)
}

fn quad_corners_aabb(corners: [[f32; 2]; 4]) -> Option<[f32; 4]> {
    let mut min_x = f32::INFINITY;
    let mut min_y = f32::INFINITY;
    let mut max_x = f32::NEG_INFINITY;
    let mut max_y = f32::NEG_INFINITY;
    for [x, y] in corners {
        if !x.is_finite() || !y.is_finite() {
            return None;
        }
        min_x = min_x.min(x);
        min_y = min_y.min(y);
        max_x = max_x.max(x);
        max_y = max_y.max(y);
    }
    Some([min_x, min_y, max_x, max_y])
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
pub(super) fn sdf_box_bounds(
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
    let col0_len = m00.hypot(m10);
    let col1_len = m01.hypot(m11);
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

/// Unpadded geometric ellipse AABB and conservative rasterized ink AABB of an
/// SDF circle (`subpixel_grow = true`, `circle_instanced.wgsl`) or pie-slice
/// arc (`subpixel_grow = false`, `arc_instanced.wgsl`).
///
/// Conformal transforms keep Euclidean rotation invariance (including
/// `subpixelShape` axis growth when thinner than a device pixel); sheared or
/// anisotropic transforms fall back to the exact expanded vertex quad.
pub(super) fn circle_bounds(
    center: [f32; 2],
    transform: [f32; 4],
    radius: f32,
    subpixel_grow: bool,
) -> Option<([f32; 4], [f32; 4])> {
    let raw = transformed_circle_aabb(center, transform, radius)?;
    let r_safe = radius.abs().max(1e-6);
    let [m00, m10, m01, m11] = transform;
    let col0_len = m00.hypot(m10);
    let col1_len = m01.hypot(m11);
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
        let (r_gx, r_gy) = if subpixel_grow {
            (
                r_safe.max(0.5 * col1_len / det),
                r_safe.max(0.5 * col0_len / det),
            )
        } else {
            (r_safe, r_safe)
        };
        let gx = (m00 * r_gx).hypot(m01 * r_gy) + 1.01;
        let gy = (m10 * r_gx).hypot(m11 * r_gy) + 1.01;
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

struct GradientPlacement {
    bounds: [f32; 4],
    transform: [f32; 4],
    translate: [f32; 2],
}

fn shader_mesh_bounds<'a>(
    mut points: impl Iterator<Item = &'a [f32; 2]>,
    size: [f32; 2],
    transform: [f32; 4],
    translate: [f32; 2],
) -> ContentBounds {
    let Some(&[first_x, first_y]) = points.next() else {
        return ContentBounds::Empty;
    };
    if !first_x.is_finite() || !first_y.is_finite() {
        return ContentBounds::Unbounded;
    }
    let (mut min_u, mut min_v, mut max_u, mut max_v) = (first_x, first_y, first_x, first_y);
    for &[u, v] in points {
        if !u.is_finite() || !v.is_finite() {
            return ContentBounds::Unbounded;
        }
        min_u = min_u.min(u);
        min_v = min_v.min(v);
        max_u = max_u.max(u);
        max_v = max_v.max(v);
    }
    match scaled_unit_rect([0.0, 0.0], size, [min_u, min_v, max_u, max_v])
        .and_then(|local| transform_quad_aabb(local, transform, translate))
    {
        Some([l, t, r, b]) => rect_to_bounds(Rect::from_ltrb(
            f64::from(l),
            f64::from(t),
            f64::from(r),
            f64::from(b),
        )),
        None => ContentBounds::Unbounded,
    }
}

fn scaled_unit_rect(origin: [f32; 2], size: [f32; 2], unit_ltrb: [f32; 4]) -> Option<[f32; 4]> {
    let [min_u, min_v, max_u, max_v] = unit_ltrb;
    let out = [
        origin[0] + min_u * size[0],
        origin[1] + min_v * size[1],
        (max_u - min_u) * size[0],
        (max_v - min_v) * size[1],
    ];
    out.iter().all(|v| v.is_finite()).then_some(out)
}

fn pick_box(pair: ([f32; 4], [f32; 4]), padded: bool) -> [f32; 4] {
    if padded { pair.1 } else { pair.0 }
}

fn union_gradient_batch<T>(
    runs: &[GradientRun],
    instances: &[T],
    mesh_vertices: &[[f32; 2]],
    mesh_indices: &[u32],
    padded: bool,
    fields: fn(&T) -> GradientPlacement,
    union_aabb: &mut impl FnMut([f32; 4]),
) -> Option<()> {
    if runs.is_empty() {
        for inst in instances {
            let p = fields(inst);
            union_aabb(pick_box(
                sdf_box_bounds(p.bounds, p.transform, p.translate, 0.0)?,
                padded,
            ));
        }
        return Some(());
    }
    for run in runs {
        if let Some(mesh) = &run.mesh {
            let p = fields(instances.get(run.start as usize)?);
            let slice = mesh_indices.get(mesh.start as usize..mesh.end as usize)?;
            let mut min_u = f32::INFINITY;
            let mut min_v = f32::INFINITY;
            let mut max_u = f32::NEG_INFINITY;
            let mut max_v = f32::NEG_INFINITY;
            for &idx in slice {
                let &[u, v] = mesh_vertices.get(idx as usize)?;
                if !u.is_finite() || !v.is_finite() {
                    return None;
                }
                min_u = min_u.min(u);
                min_v = min_v.min(v);
                max_u = max_u.max(u);
                max_v = max_v.max(v);
            }
            if min_u <= max_u {
                let local = scaled_unit_rect(
                    [p.bounds[0], p.bounds[1]],
                    [p.bounds[2], p.bounds[3]],
                    [min_u, min_v, max_u, max_v],
                )?;
                union_aabb(transform_quad_aabb(local, p.transform, p.translate)?);
            }
        } else {
            for inst in instances.get(run.instances())? {
                let p = fields(inst);
                union_aabb(pick_box(
                    sdf_box_bounds(p.bounds, p.transform, p.translate, 0.0)?,
                    padded,
                ));
            }
        }
    }
    Some(())
}

fn segment_bounds(segment: &DrawSegment, padded: bool) -> ContentBounds {
    // Every field by name: an arena a new draw kind brings does not compile
    // here until its bounds are counted.
    let DrawSegment {
        budget: _,
        rect_batch,
        elliptical_rect_batch,
        circle_batch,
        arc_batch,
        shadow_batch,
        linear_gradient_batch,
        radial_gradient_batch,
        sweep_gradient_batch,
        current_gradient_stops: _,
        gradient_mesh_vertices,
        gradient_mesh_indices,
        vertices,
        indices: _,
        tess_batches: _,
        resident_mesh_instances,
        resident_mesh_batches,
        glyph_batch,
        glyph_scissors: _,
        rect_scissors: _,
        elliptical_rect_scissors: _,
        circle_scissors: _,
        arc_scissors: _,
        shadow_scissors: _,
        linear_gradient_runs,
        radial_gradient_runs,
        sweep_gradient_runs,
        cached_images,
        external_images,
        attachment_to_root: _,
        clip_table: _,
        runs: _,
        record_error: _,
    } = segment;

    let mut min_x = f32::INFINITY;
    let mut min_y = f32::INFINITY;
    let mut max_x = f32::NEG_INFINITY;
    let mut max_y = f32::NEG_INFINITY;

    let mut union_aabb = |box_ltrb: [f32; 4]| {
        min_x = min_x.min(box_ltrb[0]);
        min_y = min_y.min(box_ltrb[1]);
        max_x = max_x.max(box_ltrb[2]);
        max_y = max_y.max(box_ltrb[3]);
    };

    let ok = (|| -> Option<()> {
        for v in vertices {
            let [x, y] = v.position;
            if !x.is_finite() || !y.is_finite() {
                return None;
            }
            union_aabb([x, y, x, y]);
        }

        for batch in resident_mesh_batches {
            let [left, top, right, bottom] = batch.mesh_bounds;
            let start = batch.instance_start as usize;
            for draw in &resident_mesh_instances[start..start + batch.instance_count as usize] {
                let [m00, m01, m10, m11, tx, ty] = draw.affine;
                union_aabb(transform_quad_aabb(
                    [left, top, right - left, bottom - top],
                    [m00, m01, m10, m11],
                    [tx, ty],
                )?);
            }
        }

        for instance in &rect_batch.instances {
            union_aabb(pick_box(
                sdf_box_bounds(
                    instance.bounds,
                    instance.transform,
                    instance.transform_translate,
                    instance.stroke_width,
                )?,
                padded,
            ));
        }

        for instance in &elliptical_rect_batch.instances {
            union_aabb(pick_box(
                sdf_box_bounds(
                    instance.bounds,
                    instance.transform,
                    instance.transform_translate,
                    instance.stroke_width,
                )?,
                padded,
            ));
        }

        for instance in &circle_batch.instances {
            let radius = instance.center_radius[2].max(1e-6);
            union_aabb(pick_box(
                circle_bounds(
                    instance.transform_translate,
                    instance.transform,
                    radius,
                    true,
                )?,
                padded,
            ));
        }

        for instance in &arc_batch.instances {
            union_aabb(pick_box(
                circle_bounds(
                    instance.transform_translate,
                    instance.transform,
                    instance.center_radius[2],
                    false,
                )?,
                padded,
            ));
        }

        for instance in &shadow_batch.instances {
            union_aabb(transform_quad_aabb(
                instance.bounds,
                [1.0, 0.0, 0.0, 1.0],
                [0.0, 0.0],
            )?);
        }

        union_gradient_batch(
            linear_gradient_runs,
            &linear_gradient_batch.instances,
            gradient_mesh_vertices,
            gradient_mesh_indices,
            padded,
            |i| GradientPlacement {
                bounds: i.bounds,
                transform: i.transform,
                translate: [i.transform_translate[0], i.transform_translate[1]],
            },
            &mut union_aabb,
        )?;
        union_gradient_batch(
            radial_gradient_runs,
            &radial_gradient_batch.instances,
            gradient_mesh_vertices,
            gradient_mesh_indices,
            padded,
            |i| GradientPlacement {
                bounds: i.bounds,
                transform: i.transform,
                translate: [i.transform_translate[0], i.transform_translate[1]],
            },
            &mut union_aabb,
        )?;
        union_gradient_batch(
            sweep_gradient_runs,
            &sweep_gradient_batch.instances,
            gradient_mesh_vertices,
            gradient_mesh_indices,
            padded,
            |i| GradientPlacement {
                bounds: i.bounds,
                transform: i.transform,
                translate: [i.transform_translate[0], i.transform_translate[1]],
            },
            &mut union_aabb,
        )?;

        for draw in cached_images {
            union_aabb(quad_corners_aabb(draw.instance.corners())?);
        }

        for (_, instance, _, _) in external_images {
            union_aabb(quad_corners_aabb(instance.corners())?);
        }

        for instance in &glyph_batch.instances {
            union_aabb(transform_quad_aabb(
                instance.dst_rect,
                instance.transform,
                [instance.origin[0], instance.origin[1]],
            )?);
        }
        Some(())
    })();

    if ok.is_none() {
        return ContentBounds::Unbounded;
    }
    if min_x > max_x || min_y > max_y {
        return ContentBounds::Empty;
    }
    let rect = Rect::from_ltrb(
        f64::from(min_x),
        f64::from(min_y),
        f64::from(max_x),
        f64::from(max_y),
    );
    if rect.is_finite() {
        ContentBounds::Bounded(rect)
    } else {
        ContentBounds::Unbounded
    }
}

fn rect_to_bounds(rect: Rect<f64>) -> ContentBounds {
    if !rect.is_finite() {
        ContentBounds::Unbounded
    } else if rect.width() <= 0.0 || rect.height() <= 0.0 {
        ContentBounds::Empty
    } else {
        ContentBounds::Bounded(rect)
    }
}

fn item_bounds(item: &DrawItem, padded: bool) -> ContentBounds {
    match item {
        DrawItem::Segment(seg) => segment_bounds(seg, padded),
        DrawItem::OpacityLayer(layer) => rect_to_bounds(layer.bounds),
        DrawItem::Filter(op) => rect_to_bounds(op.output_support),
        DrawItem::AdvancedShape(op) => {
            if !op.device_bounds.is_finite() {
                ContentBounds::Unbounded
            } else if op.device_bounds.width() <= 0.0 || op.device_bounds.height() <= 0.0 {
                ContentBounds::Empty
            } else if padded {
                rect_to_bounds(op.device_bounds.expand(1.0))
            } else {
                rect_to_bounds(op.device_bounds)
            }
        }
        DrawItem::PathShadow(op) => {
            let [sx, sy] = op.sigma.map(f64::from);
            let [dx, dy] = op.offset.map(f64::from);
            if !(sx.is_finite()
                && sy.is_finite()
                && sx >= 0.0
                && sy >= 0.0
                && dx.is_finite()
                && dy.is_finite()
                && op.device_bounds.is_finite())
            {
                return ContentBounds::Unbounded;
            }
            if op.device_bounds.width() <= 0.0 || op.device_bounds.height() <= 0.0 {
                return ContentBounds::Empty;
            }
            let reach_x = (3.0 * sx).ceil() + 1.0;
            let reach_y = (3.0 * sy).ceil() + 1.0;
            let shadow = Rect::from_ltrb(
                op.device_bounds.left() + dx - reach_x,
                op.device_bounds.top() + dy - reach_y,
                op.device_bounds.right() + dx + reach_x,
                op.device_bounds.bottom() + dy + reach_y,
            );
            rect_to_bounds(shadow.union(&op.device_bounds))
        }
        DrawItem::ShaderFill(op) => {
            let translate = [op.transform_translate[0], op.transform_translate[1]];
            let size = [op.bounds[2], op.bounds[3]];
            match &op.mesh {
                None => {
                    match sdf_box_bounds([0.0, 0.0, size[0], size[1]], op.transform, translate, 0.0)
                    {
                        Some(pair) => {
                            let [l, t, r, b] = pick_box(pair, padded);
                            rect_to_bounds(Rect::from_ltrb(
                                f64::from(l),
                                f64::from(t),
                                f64::from(r),
                                f64::from(b),
                            ))
                        }
                        None => ContentBounds::Unbounded,
                    }
                }
                Some(ShaderFillMesh::PastBox(positions)) => {
                    shader_mesh_bounds(positions.iter(), size, op.transform, translate)
                }
                Some(ShaderFillMesh::Positions { positions, .. }) => {
                    shader_mesh_bounds(positions.iter(), size, op.transform, translate)
                }
                Some(ShaderFillMesh::Textured { vertices, .. }) => shader_mesh_bounds(
                    vertices.iter().map(|v| &v.unit),
                    size,
                    op.transform,
                    translate,
                ),
            }
        }
        DrawItem::Spatial(op) => {
            let [ox, oy, xx, xy] = op.origin_and_x;
            let [yx, yy] = op.axis_y;
            let corners = [
                [ox, oy],
                [ox + xx, oy + xy],
                [ox + xx + yx, oy + xy + yy],
                [ox + yx, oy + yy],
            ];
            match quad_corners_aabb(corners) {
                Some([l, t, r, b]) => rect_to_bounds(Rect::from_ltrb(
                    f64::from(l),
                    f64::from(t),
                    f64::from(r),
                    f64::from(b),
                )),
                None => ContentBounds::Unbounded,
            }
        }
        DrawItem::Backdrop(op) => {
            if !op.output_bounds.is_finite()
                || op.chain.iter().any(|pass| {
                    matches!(
                        pass,
                        ImageFilterPass::Blur {
                            tile_mode: TileMode::Repeat | TileMode::Mirror,
                            ..
                        }
                    )
                })
            {
                return ContentBounds::Unbounded;
            }
            if op.output_bounds.width() <= 0.0 || op.output_bounds.height() <= 0.0 {
                return ContentBounds::Empty;
            }
            let Ok(read) = op
                .chain
                .iter()
                .rev()
                .try_fold(op.output_bounds, |demand, pass| pass.required_input(demand))
            else {
                return ContentBounds::Unbounded;
            };
            rect_to_bounds(op.output_bounds.union(&read))
        }
    }
}

/// Union of unpadded geometric device-pixel bounds across `final_segment` and
/// `items`, before SDF anti-aliasing fringe expansion. Used as the tile/clamp
/// domain (`u.content_rect_uv`) of `TileMode::Clamp`, `Repeat` and `Mirror`
/// blurs so edge clamping and period wrapping never sample transparent AA
/// padding outside the drawn shape.
pub(super) fn layer_geometric_bounds(
    final_segment: &DrawSegment,
    items: &[DrawItem],
) -> ContentBounds {
    items
        .iter()
        .fold(segment_bounds(final_segment, false), |acc, item| {
            acc.union(item_bounds(item, false))
        })
}

/// Union of unpadded, damage-independent geometric bounds across
/// `final_segment` and `items`, recursing into nested `OpacityLayer` and
/// `Filter` subtrees so `ImageFilter::Program`'s `uv` never shifts on partial
/// frames (ADR-0467 §2).
pub(super) fn unclipped_geometric_bounds(
    final_segment: &DrawSegment,
    items: &[DrawItem],
) -> ContentBounds {
    items
        .iter()
        .fold(segment_bounds(final_segment, false), |acc, item| {
            let bounds = match item {
                DrawItem::OpacityLayer(layer) => {
                    unclipped_geometric_bounds(&layer.final_segment, &layer.items)
                }
                DrawItem::Filter(op) => rect_to_bounds(op.content_bounds),
                other => item_bounds(other, false),
            };
            acc.union(bounds)
        })
}

/// Union of conservative rasterized device-pixel bounds (including SDF vertex
/// quad and subpixel coverage fringes) across `final_segment` and `items`.
pub(super) fn layer_content_bounds(
    final_segment: &DrawSegment,
    items: &[DrawItem],
) -> ContentBounds {
    items
        .iter()
        .fold(segment_bounds(final_segment, true), |acc, item| {
            acc.union(item_bounds(item, true))
        })
}

/// Single offscreen sizing rule within a layer's `ADR-0102 §6` `region`
/// (already cut by ancestor clips and partial-frame damage).
///
/// Modes that preserve the destination under a transparent source, with
/// per-pixel filters that keep transparent black transparent, composite an
/// identity outside the recorded content and shrink to `content ∩ region`.
/// Destructive modes and filters that turn transparent black visible keep
/// the full `region`.
pub(super) fn offscreen_layer_bounds(
    region: Rect<f64>,
    blend: BlendMode,
    filters: &LayerFilterChain,
    final_segment: &DrawSegment,
    items: &[DrawItem],
) -> Rect<f64> {
    if region.width() <= 0.0 || region.height() <= 0.0 {
        return Rect::ZERO;
    }
    if !blend.keeps_destination_under_transparent_source()
        || filters.iter().any(LayerFilter::modifies_transparent_black)
    {
        return region;
    }
    match layer_content_bounds(final_segment, items) {
        ContentBounds::Empty => Rect::ZERO,
        ContentBounds::Bounded(content) => content
            .expand_to_int()
            .intersect(&region)
            .unwrap_or(Rect::ZERO),
        ContentBounds::Unbounded => region,
    }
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
