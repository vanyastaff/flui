//! GPU readback and boundary-comparison tests for `RSuperellipse` (`Canvas::draw_rsuperellipse`,
//! `Path::from_rsuperellipse`, and `ClipRSuperellipse`).

use flui_foundation::geometry::{Point, RRect, RSuperellipse, Radius, Rect};
use flui_layer::{DamageRegion, FullReason, SceneBuilder};
use flui_painting::{
    Canvas,
    paint::{BlendMode, Clip, ClipOp, Paint, Path},
    styling::Color,
};

use crate::frame::encoder::GpuWork;

fn pixel_at(bytes: &[u8], width: u32, x: u32, y: u32) -> [u8; 4] {
    let idx = ((y * width + x) * 4) as usize;
    [bytes[idx], bytes[idx + 1], bytes[idx + 2], bytes[idx + 3]]
}

#[test]
fn rsuperellipse_sdf_matches_cpu_path_and_handles_anisotropic_normals_and_tiny_radii() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };

    let outer = Rect::from_xywh(16.0, 16.0, 64.0, 64.0);
    let rse = RSuperellipse::from_rect_and_radius(outer, Radius::circular(28.0));
    let rrect = RRect::from_rect_circular(outer, 28.0);
    let rse_path = Path::from_rsuperellipse(rse);

    // 1. Multiple filled squircles + `draw_path` on an unedited `Path::from_rsuperellipse`
    //    coalesce into 1 render pass, 1 pipeline bind, and 1 instanced draw.
    let mut canvas = Canvas::new();
    canvas.draw_rsuperellipse(rse, &Paint::fill(Color::rgb(255, 0, 0)));
    canvas.draw_path(
        &Path::from_rsuperellipse(RSuperellipse::from_rect_and_radius(
            Rect::from_xywh(4.0, 4.0, 8.0, 8.0),
            Radius::circular(3.0),
        )),
        &Paint::fill(Color::rgb(0, 0, 255)),
    );
    let mut builder = SceneBuilder::new();
    builder.add_picture(canvas.finish());
    let mut capture = renderer.retained_capture((96, 96)).expect("capture");
    capture.apply_damage(DamageRegion::Full(FullReason::FirstFrame));
    capture
        .render_scene(&builder.build())
        .expect("render squircles");
    let rse_bytes = capture.read_rgba().expect("read squircles rgba");
    assert_eq!(
        capture.counters().gpu,
        GpuWork {
            render_passes: 1,
            pipeline_binds: 1,
            bind_group_binds: 1,
            draws: 1,
            texture_copies: 0,
            clip_masks: 0,
        },
        "draw_rsuperellipse and draw_path(Path::from_rsuperellipse) must coalesce into 1 rect_batch draw"
    );

    // `(17, 17)` is inside `outer` (`16..80`) but OUTSIDE the `r = 28` squircle corner
    // (`(26.5/28)^4 + (26.5/28)^4 = 1.604 > 1`), so an unrounded box regression fails here!
    assert_eq!(
        pixel_at(&rse_bytes, 96, 17, 17),
        [255, 255, 255, 255],
        "pixel (17, 17) outside squircle corner must remain white"
    );
    assert_eq!(
        pixel_at(&rse_bytes, 96, 8, 8),
        [0, 0, 255, 255],
        "draw_path(Path::from_rsuperellipse) fast path must render blue squircle at (8, 8)"
    );

    // `(22, 22)` lies on the squircle shoulder (`n = 4` covers it, `n = 2` inscribed RRect does not).
    let mut rrect_canvas = Canvas::new();
    rrect_canvas.draw_rrect(rrect, &Paint::fill(Color::rgb(255, 0, 0)));
    let mut rrect_builder = SceneBuilder::new();
    rrect_builder.add_picture(rrect_canvas.finish());
    let rrect_bytes = renderer
        .render_scene(&rrect_builder.build(), (96, 96))
        .expect("render rrect");
    let rse_shoulder = pixel_at(&rse_bytes, 96, 22, 22);
    assert!(
        rse_shoulder[0] == 255 && rse_shoulder[1] < 80,
        "squircle SDF must cover shoulder (22, 22): {rse_shoulder:?}"
    );
    assert_eq!(pixel_at(&rrect_bytes, 96, 22, 22), [255, 255, 255, 255]);

    // 2. Compare GPU SDF fill against tessellated CPU `Path::from_rsuperellipse` across the
    //    entire `28x28` top-left corner quadrant (`16..44 x 16..44`): every pixel > 1.2 px from
    //    the curve must agree on inside vs outside!
    let mut tess_canvas = Canvas::new();
    // `BlendMode::Darken` over white bypasses the `SrcOver` hint fast path and forces tessellation!
    tess_canvas.draw_rsuperellipse(
        rse,
        &Paint::fill(Color::rgb(255, 0, 0)).with_blend_mode(BlendMode::Darken),
    );
    let mut tess_builder = SceneBuilder::new();
    tess_builder.add_picture(tess_canvas.finish());
    let tess_bytes = renderer
        .render_scene(&tess_builder.build(), (96, 96))
        .expect("render tessellated squircle");
    for py in 16..44_u32 {
        for px in 16..44_u32 {
            let dx = (44.0 - (f64::from(px) + 0.5)).max(0.0) / 28.0;
            let dy = (44.0 - (f64::from(py) + 0.5)).max(0.0) / 28.0;
            let norm4 = (dx.powi(4) + dy.powi(4)).powf(0.25);
            let radial_px = (norm4 - 1.0) * 28.0;
            if radial_px.abs() > 1.5 {
                let sdf_inside = pixel_at(&rse_bytes, 96, px, py)[1] < 128;
                let cpu_inside = pixel_at(&tess_bytes, 96, px, py)[1] < 128;
                assert_eq!(
                    sdf_inside, cpu_inside,
                    "SDF and CPU Hermite contour disagreed at ({px},{py}), radial_px={radial_px:.2}"
                );
                assert_eq!(
                    sdf_inside,
                    rse_path.contains(Point::new(f64::from(px) + 0.5, f64::from(py) + 0.5))
                );
            }
        }
    }

    // 3. Tiny positive corner radius `r = 1e-11` on a fractional straight edge (`x = 50.25`):
    //    must anti-alias smoothly rather than overflowing `ax^4` to `+inf` (`alpha = 0`).
    let mut tiny_r_canvas = Canvas::new();
    tiny_r_canvas.draw_rsuperellipse(
        RSuperellipse::from_rect_and_radius(
            Rect::from_ltrb(10.0, 10.0, 50.25, 50.0),
            Radius::circular(1e-11),
        ),
        &Paint::fill(Color::BLACK),
    );
    let mut tiny_r_builder = SceneBuilder::new();
    tiny_r_builder.add_picture(tiny_r_canvas.finish());
    let tiny_r_bytes = renderer
        .render_scene(&tiny_r_builder.build(), (64, 64))
        .expect("render tiny-radius squircle");
    // Pixel `x = 50` (center `50.5`, `0.25 px` outside `50.25`) must carry ~20-35% AA coverage (`lum < 235`)!
    let fringe = pixel_at(&tiny_r_bytes, 64, 50, 30)[0];
    assert!(
        (160..=235).contains(&fringe),
        "tiny-radius straight edge at x=50.5 must anti-alias without ax^4 overflow: lum={fringe}"
    );

    // 4. Anisotropic `scale(1.0, 8.0)` independently on `ClipRSuperellipse` (left half) and
    //    `draw_rsuperellipse` (right half): pins `sdRoundedSuperellipseNormal` (`~1` device-pixel
    //    AA band on the stretched corner in both `clip.wgsl` and `rect_instanced.wgsl`).
    let mut aniso_canvas = Canvas::new();
    aniso_canvas.save();
    aniso_canvas.scale(1.0, 8.0);
    aniso_canvas.save();
    let clip_rse = RSuperellipse::from_rect_and_radius(
        Rect::from_xywh(8.0, 2.0, 20.0, 8.0),
        Radius::circular(4.0),
    );
    aniso_canvas.clip_rsuperellipse_with(clip_rse, ClipOp::Intersect, Clip::AntiAlias);
    aniso_canvas.draw_rect(
        Rect::from_xywh(0.0, 0.0, 32.0, 12.0),
        &Paint::fill(Color::BLACK),
    );
    aniso_canvas.restore();
    let draw_rse = RSuperellipse::from_rect_and_radius(
        Rect::from_xywh(36.0, 2.0, 20.0, 8.0),
        Radius::circular(4.0),
    );
    aniso_canvas.draw_rsuperellipse(draw_rse, &Paint::fill(Color::BLACK));
    aniso_canvas.restore();
    let mut aniso_builder = SceneBuilder::new();
    aniso_builder.add_picture(aniso_canvas.finish());
    let aniso_bytes = renderer
        .render_scene(&aniso_builder.build(), (64, 96))
        .expect("render anisotropic squircle + clip");
    assert_eq!(pixel_at(&aniso_bytes, 64, 18, 48), [0, 0, 0, 255]);
    assert_eq!(pixel_at(&aniso_bytes, 64, 8, 16), [255, 255, 255, 255]);
    assert_eq!(pixel_at(&aniso_bytes, 64, 46, 48), [0, 0, 0, 255]);
    assert_eq!(pixel_at(&aniso_bytes, 64, 36, 16), [255, 255, 255, 255]);
    for (label, probe_x) in [("ClipRSuperellipse", 9_u32), ("draw_rsuperellipse", 37_u32)] {
        let partial_rows = (16..48_u32)
            .filter(|&y| {
                let lum = pixel_at(&aniso_bytes, 64, probe_x, y)[0];
                lum > 10 && lum < 245
            })
            .count();
        assert!(
            (1..=8).contains(&partial_rows),
            "anisotropic {label} AA band along x={probe_x}.5 should stay tight, got {partial_rows} partial rows"
        );
    }
}
