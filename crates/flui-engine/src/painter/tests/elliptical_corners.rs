//! A rounded rectangle's elliptical corners are drawn as ellipse quarters by
//! the instanced route, under any affine.

use super::*;
use flui_foundation::geometry::{Offset, Point, RRect, Radius};
use flui_painting::{
    paint::{Paint, Path},
    styling::{Color, ColorRamp},
};

/// The side of the square target every row draws into.
const SIZE: u32 = 200;

/// The box every row rounds, in its local units.
const BOX: Rect<f64> = Rect::from_ltrb(0.0, 0.0, 88.0, 64.0);

/// Where a row stands its box: `device = T(before) * R(angle) * S(scale) * T(after) * local`,
/// the painter's operations in that order.
struct Placement {
    before: (f64, f64),
    angle: f32,
    scale: (f32, f32),
    after: (f64, f64),
}

impl Placement {
    fn apply(&self, painter: &mut FramePainter) {
        painter.translate(Offset::new(self.before.0, self.before.1));
        painter.rotate(self.angle);
        painter.scale(self.scale.0, self.scale.1);
        painter.translate(Offset::new(self.after.0, self.after.1));
    }

    fn to_device(&self) -> glam::DAffine2 {
        glam::DAffine2::from_translation(glam::dvec2(self.before.0, self.before.1))
            * glam::DAffine2::from_angle(f64::from(self.angle))
            * glam::DAffine2::from_scale(glam::dvec2(
                f64::from(self.scale.0),
                f64::from(self.scale.1),
            ))
            * glam::DAffine2::from_translation(glam::dvec2(self.after.0, self.after.1))
    }
}

/// Whether the rounded rectangle covers every point within `radius` device
/// pixels of `center` (`Some(true)`), none of them (`Some(false)`), or some.
fn firm(shape: &RRect, to_local: glam::DAffine2, center: glam::DVec2, radius: f64) -> Option<bool> {
    let mut seen = None;
    for step in 0..=32 {
        let offset = if step == 32 {
            glam::DVec2::ZERO
        } else {
            let theta = f64::from(step) * std::f64::consts::TAU / 32.0;
            glam::dvec2(theta.cos(), theta.sin()) * radius
        };
        let local = to_local.transform_point2(center + offset);
        let inside = shape.contains(Point::new(local.x, local.y));
        match seen {
            None => seen = Some(inside),
            Some(previous) if previous != inside => return None,
            Some(_) => {}
        }
    }
    seen
}

/// Whether `local` lies in the radius box of a corner of `shape` that is an
/// ellipse with two different semi-axes.
fn in_elliptical_corner(shape: &RRect, local: glam::DVec2) -> bool {
    let shape = shape.normalized();
    let (left, top, right, bottom) = (shape.left(), shape.top(), shape.right(), shape.bottom());
    [
        (
            shape.top_left,
            local.x < left + shape.top_left.x,
            local.y < top + shape.top_left.y,
        ),
        (
            shape.top_right,
            local.x > right - shape.top_right.x,
            local.y < top + shape.top_right.y,
        ),
        (
            shape.bottom_right,
            local.x > right - shape.bottom_right.x,
            local.y > bottom - shape.bottom_right.y,
        ),
        (
            shape.bottom_left,
            local.x < left + shape.bottom_left.x,
            local.y > bottom - shape.bottom_left.y,
        ),
    ]
    .into_iter()
    .any(|(radius, in_x, in_y)| {
        in_x && in_y && radius.x > 0.0 && radius.y > 0.0 && radius.x != radius.y
    })
}

/// Four independent elliptical corners, a square one among them, are drawn
/// as ellipse quarters by `EllipticalRectInstance` under the grid, a
/// rotation, a non-uniform scale and a uniform one, and a degenerate corner
/// (`ry = 0`) and radii longer than the sides are drawn as `RRect::contains`
/// reads them: the corner square, the radii fitted. Every pixel at least
/// 1.5 device pixels from the true outline has the true coverage, enough of
/// them lie between the true ellipse and the circle of the corner's longer
/// radius that the old route fails, and a pixel whose centre is within 0.1
/// pixel of an elliptical arc is half covered.
///
/// Red-check: with each corner drawn as the circle of its longer radius, the
/// pixels between that circle and the ellipse take the circle's coverage; with
/// `draw_path` sending elliptical corners to the path route, its row records
/// no `EllipticalRectInstance`.
///
/// ```diff
/// src/record/batches/corners.rs
/// -        let circular = radii
/// -            .into_iter()
/// -            .all(|radius| radius.x == radius.y && radius.x <= widest);
/// +        let circular = true;
///          if circular {
/// -            Self::Circular(radii.map(|radius| radius.x as f32))
/// +            Self::Circular(radii.map(|radius| radius.x.max(radius.y).min(widest) as f32))
/// ```
///
/// ```diff
/// src/painter/draw.rs
/// -                Some(PathShape::RRect(rrect)) => return self.draw_rrect(rrect, paint),
/// +                Some(PathShape::RRect(rrect)) if rrect.top_left.x == rrect.top_left.y => {
/// +                    return self.draw_rrect(rrect, paint);
/// +                }
/// +                Some(PathShape::RRect(_)) => {}
/// ```
#[test]
fn elliptical_corners_are_ellipse_quarters_under_any_affine() {
    let four = [
        Radius::elliptical(30.0, 10.0),
        Radius::elliptical(8.0, 24.0),
        Radius::circular(16.0),
        Radius::ZERO,
    ];
    // The top left is square and takes no room of the top, though it names a radius longer than
    // the top; the right side fits the others by 0.8.
    let degenerate = [
        Radius::elliptical(200.0, 0.0),
        Radius::elliptical(40.0, 50.0),
        Radius::circular(30.0),
        Radius::elliptical(10.0, 20.0),
    ];
    let on_grid = Placement {
        before: (20.0, 32.0),
        angle: 0.0,
        scale: (1.0, 1.0),
        after: (0.0, 0.0),
    };
    let rows = [
        ("axis-aligned", four, on_grid, false),
        (
            "axis-aligned, through its path",
            four,
            Placement {
                before: (20.0, 32.0),
                angle: 0.0,
                scale: (1.0, 1.0),
                after: (0.0, 0.0),
            },
            true,
        ),
        (
            "rotated by 30 degrees",
            four,
            Placement {
                before: (100.0, 100.0),
                angle: 30.0_f32.to_radians(),
                scale: (1.0, 1.0),
                after: (-44.0, -32.0),
            },
            false,
        ),
        (
            "scaled by (2, 0.5)",
            four,
            Placement {
                before: (12.0, 48.0),
                angle: 0.0,
                scale: (2.0, 0.5),
                after: (0.0, 0.0),
            },
            false,
        ),
        (
            "degenerate and too long, scaled by 1.5",
            degenerate,
            Placement {
                before: (16.0, 40.0),
                angle: 0.0,
                scale: (1.5, 1.5),
                after: (0.0, 0.0),
            },
            false,
        ),
    ];
    let (device, queue) = test_device_and_queue();
    for (row, corners, placement, through_path) in rows {
        let [top_left, top_right, bottom_right, bottom_left] = corners;
        let rrect =
            RRect::from_rect_and_corners(BOX, top_left, top_right, bottom_right, bottom_left);
        // The old route: each corner the circle of the longer radius it names, no
        // longer than half the shorter side.
        let half = BOX.width().min(BOX.height()) * 0.5;
        let circle = |radius: Radius<f64>| Radius::circular(radius.x.max(radius.y).min(half));
        let old = RRect::from_rect_and_corners(
            BOX,
            circle(rrect.top_left),
            circle(rrect.top_right),
            circle(rrect.bottom_right),
            circle(rrect.bottom_left),
        );

        let mut counts = None;
        let pixels = render_to_rgba(&device, &queue, SIZE, wgpu::Color::BLACK, |painter| {
            placement.apply(painter);
            let paint = Paint::fill(Color::WHITE);
            if through_path {
                painter.draw_path(&Path::from_rrect(rrect), &paint);
            } else {
                painter.draw_rrect(rrect, &paint);
            }
            counts = Some(painter.current_rounded_box_counts());
        });
        assert_eq!(
            counts,
            Some((0, 1, 0)),
            "{row}: one EllipticalRectInstance, no RectInstance and no tessellated vertex"
        );

        let to_local = placement.to_device().inverse();
        let (mut decided, mut edge) = (0, 0);
        for y in 0..SIZE {
            for x in 0..SIZE {
                let center = glam::dvec2(f64::from(x) + 0.5, f64::from(y) + 0.5);
                let coverage = pixel_at(&pixels, SIZE, x, y)[0];
                match firm(&rrect, to_local, center, 1.5) {
                    Some(inside) => {
                        assert!(
                            if inside {
                                coverage >= 240
                            } else {
                                coverage <= 15
                            },
                            "{row}: pixel ({x}, {y}) is {} the outline by 1.5 px, coverage {coverage}",
                            if inside { "inside" } else { "outside" },
                        );
                        if firm(&old, to_local, center, 2.0) == Some(!inside)
                            && firm(&rrect, to_local, center, 2.0) == Some(inside)
                        {
                            decided += 1;
                        }
                    }
                    None => {
                        if firm(&rrect, to_local, center, 0.1).is_none()
                            && in_elliptical_corner(&rrect, to_local.transform_point2(center))
                        {
                            edge += 1;
                            assert!(
                                (77..=178).contains(&coverage),
                                "{row}: pixel ({x}, {y}) on an elliptical arc, coverage {coverage}"
                            );
                        }
                    }
                }
            }
        }
        assert!(
            decided >= 8,
            "{row}: {decided} pixels lie 2 px inside one of the ellipse and the circle and 2 px outside the other"
        );
        assert!(
            edge >= 1,
            "{row}: no pixel centre within 0.1 px of an elliptical arc"
        );
    }
}

/// Checks every pixel of `pixels` against the exact elliptical outline of
/// `rrect` placed by `placement`, and against the old max-radius circle.
fn assert_matches_elliptical_outline(
    row: &str,
    rrect: RRect,
    placement: &Placement,
    pixels: &[u8],
    check_soft_edge: bool,
) {
    let half = BOX.width().min(BOX.height()) * 0.5;
    let circle = |radius: Radius<f64>| Radius::circular(radius.x.max(radius.y).min(half));
    let old = RRect::from_rect_and_corners(
        BOX,
        circle(rrect.top_left),
        circle(rrect.top_right),
        circle(rrect.bottom_right),
        circle(rrect.bottom_left),
    );
    let to_local = placement.to_device().inverse();
    let (mut decided, mut edge) = (0, 0);
    for y in 0..SIZE {
        for x in 0..SIZE {
            let center = glam::dvec2(f64::from(x) + 0.5, f64::from(y) + 0.5);
            let coverage = pixel_at(pixels, SIZE, x, y)[0];
            match firm(&rrect, to_local, center, 1.5) {
                Some(inside) => {
                    assert!(
                        if inside {
                            coverage >= 240
                        } else {
                            coverage <= 15
                        },
                        "{row}: pixel ({x}, {y}) is {} the outline by 1.5 px, coverage {coverage}",
                        if inside { "inside" } else { "outside" },
                    );
                    if firm(&old, to_local, center, 2.0) == Some(!inside)
                        && firm(&rrect, to_local, center, 2.0) == Some(inside)
                    {
                        decided += 1;
                    }
                }
                None if check_soft_edge
                    && firm(&rrect, to_local, center, 0.1).is_none()
                    && in_elliptical_corner(&rrect, to_local.transform_point2(center)) =>
                {
                    edge += 1;
                    assert!(
                        (77..=178).contains(&coverage),
                        "{row}: pixel ({x}, {y}) on an elliptical arc, coverage {coverage}"
                    );
                }
                None => {}
            }
        }
    }
    assert!(
        decided >= 8,
        "{row}: {decided} pixels lie 2 px inside one of the ellipse and the circle and 2 px outside the other"
    );
    if check_soft_edge {
        assert!(
            edge >= 1,
            "{row}: no pixel centre within 0.1 px of an elliptical arc"
        );
    }
}

/// Linear, radial, sweep, image-shader and fragment-program fills of a rounded
/// rectangle with four independent elliptical corners draw exact ellipse
/// quarters under axis-aligned, rotated and non-uniformly scaled transforms.
#[test]
fn elliptical_shader_fills_are_ellipse_quarters_under_any_affine() {
    use flui_painting::paint::{FragmentProgram, Image, ImageShader, Shader, TileMode};

    let four = [
        Radius::elliptical(30.0, 10.0),
        Radius::elliptical(8.0, 24.0),
        Radius::circular(16.0),
        Radius::ZERO,
    ];
    let rrect = RRect::from_rect_and_corners(BOX, four[0], four[1], four[2], four[3]);
    let white_image = Image::from_rgba8(2, 2, vec![255; 16]);
    let program = FragmentProgram::try_new(
        "elliptical_solid_white",
        "fn flui_fragment(fc: vec2<f32>, uv: vec2<f32>) -> vec4<f32> { return vec4<f32>(1.0); }",
        0,
    )
    .expect("valid fragment program");

    let shaders: [(&str, Shader); 5] = [
        (
            "linear gradient",
            Shader::LinearGradient {
                from: Offset::new(0.0, 0.0),
                to: Offset::new(88.0, 64.0),
                ramp: ColorRamp::from([Color::WHITE, Color::WHITE]),
                tile_mode: TileMode::Clamp,
            },
        ),
        (
            "radial gradient",
            Shader::RadialGradient {
                center: Offset::new(44.0, 32.0),
                radius: 60.0,
                ramp: ColorRamp::from([Color::WHITE, Color::WHITE]),
                tile_mode: TileMode::Clamp,
                focal: None,
                focal_radius: None,
            },
        ),
        (
            "sweep gradient",
            Shader::SweepGradient {
                center: Offset::new(44.0, 32.0),
                ramp: ColorRamp::from([Color::WHITE, Color::WHITE]),
                tile_mode: TileMode::Clamp,
                start_angle: 0.0,
                end_angle: std::f64::consts::TAU,
            },
        ),
        (
            "image shader",
            Shader::Image(ImageShader::from_image(
                white_image,
                TileMode::Clamp,
                TileMode::Clamp,
            )),
        ),
        ("fragment program", Shader::Fragment(program.shader())),
    ];

    let placements = [
        (
            "axis-aligned",
            Placement {
                before: (20.0, 32.0),
                angle: 0.0,
                scale: (1.0, 1.0),
                after: (0.0, 0.0),
            },
        ),
        (
            "rotated by 30 degrees",
            Placement {
                before: (100.0, 100.0),
                angle: 30.0_f32.to_radians(),
                scale: (1.0, 1.0),
                after: (-44.0, -32.0),
            },
        ),
        (
            "scaled by (2, 0.5)",
            Placement {
                before: (12.0, 48.0),
                angle: 0.0,
                scale: (2.0, 0.5),
                after: (0.0, 0.0),
            },
        ),
    ];

    let (device, queue) = test_device_and_queue();
    for (shader_name, shader) in shaders {
        for (place_name, placement) in &placements {
            let paint = Paint::fill(Color::WHITE).with_shader(shader.clone());
            let pixels = render_to_rgba(&device, &queue, SIZE, wgpu::Color::BLACK, |painter| {
                placement.apply(painter);
                painter.draw_rrect(rrect, &paint);
            });
            let label = format!("{shader_name}, {place_name}");
            assert_matches_elliptical_outline(&label, rrect, placement, &pixels, true);
        }
    }
}

/// An elliptical `clip_rrect` takes the analytic SDF clip slot (zero offscreen
/// clip mask passes) and clips to exact ellipse quarters under any affine,
/// both feathered (`Clip::AntiAlias`) and thresholded (`Clip::HardEdge`).
#[test]
fn elliptical_clip_rrect_uses_sdf_slot_and_clips_to_ellipses() {
    use flui_painting::paint::Clip;

    let four = [
        Radius::elliptical(30.0, 10.0),
        Radius::elliptical(8.0, 24.0),
        Radius::circular(16.0),
        Radius::ZERO,
    ];
    let degenerate = [
        Radius::elliptical(200.0, 0.0),
        Radius::elliptical(40.0, 50.0),
        Radius::circular(30.0),
        Radius::elliptical(10.0, 20.0),
    ];
    let rows = [
        (
            "axis-aligned",
            four,
            Placement {
                before: (20.0, 32.0),
                angle: 0.0,
                scale: (1.0, 1.0),
                after: (0.0, 0.0),
            },
            true,
        ),
        (
            "rotated by 30 degrees",
            four,
            Placement {
                before: (100.0, 100.0),
                angle: 30.0_f32.to_radians(),
                scale: (1.0, 1.0),
                after: (-44.0, -32.0),
            },
            false,
        ),
        (
            "scaled by (2, 0.5)",
            four,
            Placement {
                before: (12.0, 48.0),
                angle: 0.0,
                scale: (2.0, 0.5),
                after: (0.0, 0.0),
            },
            false,
        ),
        (
            "degenerate and too long, scaled by 1.5",
            degenerate,
            Placement {
                before: (16.0, 40.0),
                angle: 0.0,
                scale: (1.5, 1.5),
                after: (0.0, 0.0),
            },
            true,
        ),
    ];

    let (device, queue) = test_device_and_queue();
    let (target, view) = crate::tests::support::create_target(
        &device,
        "elliptical clip",
        SIZE,
        SIZE,
        READBACK_FORMAT,
        wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
    );
    let mut painter = FramePainter::with_shared_device(
        Arc::clone(&device),
        Arc::clone(&queue),
        READBACK_FORMAT,
        (SIZE, SIZE),
    );

    for (row, corners, placement, expect_early_z_slot) in rows {
        let rrect =
            RRect::from_rect_and_corners(BOX, corners[0], corners[1], corners[2], corners[3]);
        for clip in [Clip::AntiAlias, Clip::HardEdge] {
            let mut encoder = crate::device::encoder::FrameEncoder::new(&device, None);
            {
                let _clear = encoder.begin_render_pass(
                    "Test Pass",
                    &wgpu::RenderPassDescriptor {
                        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                            view: &view,
                            resolve_target: None,
                            depth_slice: None,
                            ops: wgpu::Operations {
                                load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                                store: wgpu::StoreOp::Store,
                            },
                        })],
                        ..Default::default()
                    },
                );
            }
            painter.begin_frame().expect("frame begins");
            let passes_before = painter.replay.early_z_passes();
            // Three rectangles beside the clipped one send the segment to the
            // early-Z pass, whose shader then cuts by the slot of the corners.
            for left in 0..3 {
                painter.draw_rect(
                    Rect::from_xywh(f64::from(left), 0.0, 1.0, 1.0),
                    &Paint::fill(Color::BLACK),
                );
            }
            placement.apply(&mut painter);
            painter.clip_rrect(rrect, clip);
            painter.draw_rect(BOX.inflate(4.0, 4.0), &Paint::fill(Color::WHITE));
            painter
                .render_to_view(&view, &mut encoder)
                .expect("elliptical clip frame renders");
            let work = encoder.work();
            let early_z_passes = painter.replay.early_z_passes() - passes_before;
            painter
                .submit_encoder(encoder)
                .expect("elliptical clip frame submits");
            painter.finish_frame();
            let pixels =
                crate::tests::support::readback_bytes(&device, &queue, &target, SIZE, SIZE);
            let label = format!("{row}, {clip:?}");
            assert_eq!(
                early_z_passes,
                usize::from(expect_early_z_slot),
                "{label}: the pass"
            );
            if expect_early_z_slot {
                assert_eq!(
                    work.clip_masks, 0,
                    "{label}: elliptical clip_rrect must use the analytic SDF clip slot, not a mask pass"
                );
            }
            assert_matches_elliptical_outline(
                &label,
                rrect,
                &placement,
                &pixels,
                matches!(clip, Clip::AntiAlias),
            );
        }
    }
}

/// Stroked `draw_rrect` and eccentric `draw_drrect` rings with elliptical
/// corners follow the true elliptical boundaries rather than circles of the
/// longer radius.
#[test]
fn elliptical_stroke_and_drrect_follow_ellipses() {
    let outer = RRect::from_rect_and_corners(
        BOX,
        Radius::elliptical(30.0, 10.0),
        Radius::elliptical(8.0, 24.0),
        Radius::circular(16.0),
        Radius::ZERO,
    );
    let inner = outer.inflate(-8.0);
    let placements = [
        (
            "axis-aligned",
            Placement {
                before: (20.0, 32.0),
                angle: 0.0,
                scale: (1.0, 1.0),
                after: (0.0, 0.0),
            },
        ),
        (
            "rotated by 30 degrees",
            Placement {
                before: (100.0, 100.0),
                angle: 30.0_f32.to_radians(),
                scale: (1.0, 1.0),
                after: (-44.0, -32.0),
            },
        ),
    ];

    let half = BOX.width().min(BOX.height()) * 0.5;
    let fitted = outer.normalized();
    let circle = |radius: Radius<f64>| Radius::circular(radius.x.max(radius.y).min(half));
    let old_outer = RRect::from_rect_and_corners(
        BOX,
        circle(fitted.top_left),
        circle(fitted.top_right),
        circle(fitted.bottom_right),
        circle(fitted.bottom_left),
    );
    let old_inner = old_outer.inflate(-8.0);

    let (device, queue) = test_device_and_queue();
    for (place_name, placement) in &placements {
        let pixels = render_to_rgba(&device, &queue, SIZE, wgpu::Color::BLACK, |painter| {
            placement.apply(painter);
            painter.draw_drrect(outer, inner, &Paint::fill(Color::WHITE));
        });
        let to_local = placement.to_device().inverse();
        let mut decided = 0;
        for y in 0..SIZE {
            for x in 0..SIZE {
                let center = glam::dvec2(f64::from(x) + 0.5, f64::from(y) + 0.5);
                let coverage = pixel_at(&pixels, SIZE, x, y)[0];
                let out_in = firm(&outer, to_local, center, 1.5);
                let in_in = firm(&inner, to_local, center, 1.5);
                if let (Some(in_outer), Some(in_inner)) = (out_in, in_in) {
                    let in_ring = in_outer && !in_inner;
                    assert!(
                        if in_ring {
                            coverage >= 240
                        } else {
                            coverage <= 15
                        },
                        "drrect ({place_name}): pixel ({x}, {y}) expected in_ring={in_ring}, coverage={coverage}"
                    );
                    let old_ring = firm(&old_outer, to_local, center, 2.0) == Some(true)
                        && firm(&old_inner, to_local, center, 2.0) == Some(false);
                    if in_ring != old_ring
                        && firm(&outer, to_local, center, 2.0) == Some(in_outer)
                        && firm(&inner, to_local, center, 2.0) == Some(in_inner)
                    {
                        decided += 1;
                    }
                }
            }
        }
        assert!(
            decided >= 8,
            "drrect ({place_name}): only {decided} pixels distinguished ellipse ring from circle ring"
        );

        // Stroked elliptical rrect: stroke width 8 centered on `outer` covers
        // points near `outer` and leaves points 6 px outside `outer` or 6 px
        // inside `outer` empty.
        let stroke_pixels = render_to_rgba(&device, &queue, SIZE, wgpu::Color::BLACK, |painter| {
            placement.apply(painter);
            painter.draw_rrect(outer, &Paint::stroke(Color::WHITE, 8.0));
        });
        let mut stroke_decided = 0;
        for y in 0..SIZE {
            for x in 0..SIZE {
                let center = glam::dvec2(f64::from(x) + 0.5, f64::from(y) + 0.5);
                let coverage = pixel_at(&stroke_pixels, SIZE, x, y)[0];
                if firm(&outer, to_local, center, 6.5).is_some() {
                    assert!(
                        coverage <= 15,
                        "stroke ({place_name}): pixel ({x}, {y}) is 6.5 px from outline, coverage={coverage}"
                    );
                }
                if firm(&outer, to_local, center, 6.0).is_some()
                    && coverage <= 15
                    && firm(&old_outer, to_local, center, 1.5).is_none()
                {
                    stroke_decided += 1;
                } else if firm(&outer, to_local, center, 2.0).is_none() {
                    assert!(
                        coverage >= 240,
                        "stroke ({place_name}): pixel ({x}, {y}) is within 2 px of outline, coverage={coverage}"
                    );
                }
            }
        }
        assert!(
            stroke_decided >= 8,
            "stroke ({place_name}): only {stroke_decided} pixels distinguished elliptical stroke from circular stroke"
        );
    }
}
