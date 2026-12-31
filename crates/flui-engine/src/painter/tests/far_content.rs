//! A layer blur that carries the edge of its content on (`TileMode::Clamp`) wherever the content
//! lies (ADR-0447).

use super::pixel_at;
use super::textured_vertices::{SIZE, painter, render_with};
use crate::record::{
    command_ir::{ImageFilterPass, ImageFilterSpec, MorphOp},
    resample::ResampleFilter,
};
use flui_foundation::geometry::Rect;
use flui_painting::{
    paint::{Clip, ColorMatrix, Paint, TileMode},
    styling::Color,
};

/// A box four viewports wide, each of its sides of two colours, drawn through `passes` with
/// `offset` between it and the viewport along each axis.
fn filtered(passes: &[ImageFilterPass], clip: Option<Rect<f64>>, [x, y]: [f64; 2]) -> Vec<u8> {
    let side = f64::from(SIZE);
    render_with(&mut painter(), |painter| {
        if let Some(clip) = clip {
            painter.clip_rect(clip, Clip::HardEdge);
        }
        painter.save_layer_with_image_filter(ImageFilterSpec::Chain(passes.into()));
        // The viewport's middle is where the two colours meet along an axis the box is not moved on.
        let content = Rect::from_xywh(x - 1.5 * side, y - 1.5 * side, 4.0 * side, 4.0 * side);
        let middle = [content.left() + 2.0 * side, content.top() + 2.0 * side];
        painter.draw_rect(content, &Paint::fill(Color::BLUE));
        for (rect, color) in [
            (
                Rect::from_ltrb(content.left(), content.top(), middle[0], middle[1]),
                Color::RED,
            ),
            (
                Rect::from_ltrb(middle[0], middle[1], content.right(), content.bottom()),
                Color::GREEN,
            ),
        ] {
            painter.draw_rect(rect, &Paint::fill(color));
        }
        painter.restore_layer();
    })
}

/// Past the kernel's reach from its content the blur shows the edge of it, and shows the same
/// however far the content goes on: beside the viewport, above it and past its corner, inside a
/// clip, and with steps before the blur and after it.
///
/// Red-check: leave out the frame of its own `FilterPlan` gives the input of a clamped
/// blur, and the layer is dropped once its content is a viewport away; give it to a chain of one
/// blur alone, and the chain of two is.
///
/// ```diff
/// src/painter/filter_plan.rs
/// -                (pass.moves_its_input() || smears || only_blur).then_some(index)
/// +                (pass.moves_its_input() || only_blur).then_some(index)
/// ```
///
/// ```diff
/// src/painter/filter_plan.rs
/// -                (pass.moves_its_input() || smears || only_blur).then_some(index)
/// +                (pass.moves_its_input() || (smears && self.passes.len() == 1) || only_blur)
/// +                    .then_some(index)
/// ```
#[test]
fn a_clamped_blur_fills_the_viewport_however_far_its_content_is() {
    let blur = |sigma, tile_mode| ImageFilterPass::Blur {
        sigma_x: sigma,
        sigma_y: sigma,
        correlation: 0.0,
        tile_mode,
    };
    let along = |sigma_x, sigma_y| ImageFilterPass::Blur {
        sigma_x,
        sigma_y,
        correlation: 0.0,
        tile_mode: TileMode::Clamp,
    };
    let dimmed = ImageFilterPass::ColorMatrix(ColorMatrix::grayscale());
    let dilated = ImageFilterPass::Morph {
        radius: [3.0, 2.0],
        op: MorphOp::Dilate,
    };
    let moved = ImageFilterPass::Resample {
        map: glam::DAffine2::from_translation(glam::DVec2::new(5.0, -3.0)),
        filter: ResampleFilter::Nearest,
    };
    // Paints transparent pixels too.
    let tint = ColorMatrix::new([
        1.0, 0.0, 0.0, 0.0, 0.0, //
        0.0, 1.0, 0.0, 0.0, 0.0, //
        0.0, 0.0, 1.0, 0.0, 0.0, //
        0.0, 0.0, 0.0, 1.0, 0.5,
    ]);
    let tinted = ImageFilterPass::ColorMatrix(tint);
    let clip = Rect::from_ltrb(10.0, 6.0, 50.0, 60.0);
    let cases = [
        (vec![blur(2.0, TileMode::Clamp)], None),
        (vec![along(6.0, 0.0)], None),
        (vec![along(0.0, 6.0)], None),
        (vec![blur(9.0, TileMode::Clamp)], None),
        (vec![blur(9.0, TileMode::Clamp)], Some(clip)),
        (
            vec![blur(4.0, TileMode::Clamp), blur(2.0, TileMode::Clamp)],
            None,
        ),
        (
            vec![blur(4.0, TileMode::Clamp), blur(2.0, TileMode::Decal)],
            Some(clip),
        ),
        (vec![blur(4.0, TileMode::Clamp), dimmed.clone()], None),
        (vec![dimmed.clone(), blur(4.0, TileMode::Clamp)], None),
        (vec![dimmed, blur(9.0, TileMode::Clamp)], Some(clip)),
        (vec![dilated.clone(), blur(4.0, TileMode::Clamp)], None),
        (vec![moved, blur(4.0, TileMode::Clamp)], None),
        (
            vec![
                dilated,
                blur(3.0, TileMode::Clamp),
                blur(2.0, TileMode::Decal),
            ],
            Some(clip),
        ),
        (vec![blur(4.0, TileMode::Clamp), tinted], None),
    ];
    for (case, (passes, clip)) in cases.iter().enumerate() {
        let shown = clip.unwrap_or(Rect::from_ltrb(0.0, 0.0, f64::from(SIZE), f64::from(SIZE)));
        for (axis, towards) in [
            ("beside", [-1.0, 0.0]),
            ("on the other side", [1.0, 0.0]),
            ("above", [0.0, -1.0]),
            ("below", [0.0, 1.0]),
            ("past a corner", [-1.0, 1.0]),
        ] {
            // The far edge of the box is 2.5 viewports from the origin and the near one 1.5, and
            // whole steps of 64 keep the texels of a halved level where they are.
            let at = |viewports: f64| {
                let apart = f64::from(SIZE) * (viewports + 2.5);
                filtered(passes, *clip, towards.map(|sign| sign * apart))
            };
            let near = at(1.0);
            for y in 0..SIZE {
                for x in 0..SIZE {
                    let is_shown = (shown.left()..shown.right()).contains(&f64::from(x))
                        && (shown.top()..shown.bottom()).contains(&f64::from(y));
                    let alpha = pixel_at(&near, SIZE, x, y)[3];
                    assert_eq!(
                        alpha,
                        if is_shown { 255 } else { 0 },
                        "case {case}, {axis}: ({x}, {y})"
                    );
                }
            }
            if towards.contains(&0.0) {
                let [first, last] = [pixel_at(&near, SIZE, 12, 8), pixel_at(&near, SIZE, 48, 56)];
                assert_ne!(first, last, "case {case}, {axis}: the edge has two colours");
            }
            for viewports in [2.0, 5.0, 1000.0] {
                assert!(
                    at(viewports) == near,
                    "case {case}, {axis}: another picture {viewports} viewports away"
                );
            }
        }
    }
}

/// A step that shrinks its input past what a texture or a pixel index holds is refused, after a
/// clamped blur as alone: the limit is an error of the frame, and no layer goes missing without one.
///
/// Red-check: answer every error of the input's frame with a layer that is not drawn, or leave
/// `asks_for` out of the one that is.
///
/// ```diff
/// src/painter/filter_plan.rs
/// -            Err(RecordError::Geometry(GeometryError::Unrepresentable { .. }))
/// -                if smeared && !demand.asks_for(read) =>
/// +            Err(_) =>
/// ```
///
/// ```diff
/// src/painter/filter_plan.rs
/// -                if smeared && !demand.asks_for(read) =>
/// +                if smeared =>
/// ```
#[test]
fn a_frame_past_the_texture_side_is_refused_under_a_clamped_blur() {
    let blur = ImageFilterPass::Blur {
        sigma_x: 4.0,
        sigma_y: 4.0,
        correlation: 0.0,
        tile_mode: TileMode::Clamp,
    };
    let refusal = |scale: f64, passes: &dyn Fn(ImageFilterPass) -> Vec<ImageFilterPass>| {
        let shrink = ImageFilterPass::Resample {
            map: glam::DAffine2::from_scale(glam::DVec2::splat(scale)),
            filter: ResampleFilter::Nearest,
        };
        let mut painter = painter();
        painter.begin_frame().expect("the frame begins");
        painter.save_layer_with_image_filter(ImageFilterSpec::Chain(passes(shrink).into()));
        let side = 2.0 * scale * f64::from(SIZE);
        painter.draw_rect(
            Rect::from_ltrb(0.0, 0.0, side, side),
            &Paint::fill(Color::BLUE),
        );
        painter.restore_layer();
        painter.recording_result().err()
    };
    let past_a_texture = 2048.0;
    let past_an_index = f64::from(1 << 19);
    for scale in [past_a_texture, past_an_index] {
        let alone = refusal(scale, &|shrink| vec![shrink]);
        let blurred = refusal(scale, &|shrink| vec![blur.clone(), shrink]);
        assert!(alone.is_some(), "a step of {scale} alone is refused");
        assert_eq!(
            alone.map(|error| std::mem::discriminant(&error)),
            blurred.map(|error| std::mem::discriminant(&error)),
            "a step of {scale} after a blur"
        );
    }
}

/// Content past every pixel a frame can be placed at is no error of a frame that shows none of
/// it: the layer is not drawn, and what follows it is.
///
/// Red-check: answer the error of the input's frame whatever the steps ask for.
///
/// ```diff
/// src/painter/filter_plan.rs
/// -                if smeared && !demand.asks_for(read) =>
/// +                if false =>
/// ```
#[test]
fn a_clamped_blur_of_content_past_every_pixel_index_draws_nothing() {
    let blur = ImageFilterPass::Blur {
        sigma_x: 4.0,
        sigma_y: 4.0,
        correlation: 0.0,
        tile_mode: TileMode::Clamp,
    };
    let away = f64::from(1 << 25);
    for towards in [[-1.0, 0.0], [1.0, 0.0], [0.0, -1.0], [0.0, 1.0]] {
        let pixels = render_with(&mut painter(), |painter| {
            painter.save_layer_with_image_filter(ImageFilterSpec::Chain(vec![blur.clone()].into()));
            let [x, y] = towards.map(|sign| sign * away);
            painter.draw_rect(Rect::from_xywh(x, y, 64.0, 64.0), &Paint::fill(Color::BLUE));
            painter.restore_layer();
            painter.recording_result().expect("no error of the frame");
            painter.draw_rect(
                Rect::from_ltrb(0.0, 0.0, 8.0, 8.0),
                &Paint::fill(Color::RED),
            );
        });
        assert_eq!(
            pixel_at(&pixels, SIZE, 4, 4),
            [255, 0, 0, 255],
            "{towards:?}"
        );
        assert_eq!(pixel_at(&pixels, SIZE, 40, 40), [0; 4], "{towards:?}");
    }
}

/// A box an odd number of pixels wide stands on whole pixels past 2^23, where `f32` holds no half
/// pixel, and a map brings the picture of it back into view: its sides are as sharp as near the
/// corner of the window.
///
/// Red-check: add the half size to the box's own place in `middleInPass` before the origin is taken
/// from it.
///
/// ```diff
/// src/shaders/include/sdf.wgsl
/// -    let corner = roundedToFloat(map * bounds.xy + roundedToFloat(translate - origin));
/// -    return corner + map * (0.5 * bounds.zw);
/// +    return (map * (bounds.xy + 0.5 * bounds.zw) + translate) - origin;
/// ```
///
/// Metal's compiler draws that picture by itself where a sum does not go through `roundedToFloat`.
#[test]
fn a_box_past_the_half_pixels_of_f32_keeps_its_sides() {
    let shown = |away: f64| {
        render_with(&mut painter(), |painter| {
            let back = ImageFilterPass::Resample {
                map: glam::DAffine2::from_translation(glam::DVec2::new(away, 0.0)),
                filter: ResampleFilter::Nearest,
            };
            painter.save_layer_with_image_filter(ImageFilterSpec::Chain(smallvec::smallvec![back]));
            let content = Rect::from_xywh(away + 9.0, 11.0, 21.0, 17.0);
            painter.draw_rect(content, &Paint::fill(Color::BLUE));
            painter.restore_layer();
        })
    };
    let near = shown(0.0);
    assert_eq!(pixel_at(&near, SIZE, 9, 20), [0, 0, 255, 255]);
    let far = shown(f64::from(1 << 23));
    for (x, y) in (0..SIZE).flat_map(|y| (0..SIZE).map(move |x| (x, y))) {
        let (is, was) = (pixel_at(&far, SIZE, x, y), pixel_at(&near, SIZE, x, y));
        assert_eq!(is, was, "at {x},{y}");
    }
}
