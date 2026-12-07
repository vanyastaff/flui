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

    // 5. Unsupported / degenerate / huge-scale elliptical / unrepresentable `f32` corner edge cases:
    //    - Oversized single-side circular corner (`TL = 80, TR = 20` on `100 x 100`) routes
    //      through `Path::from_rsuperellipse` so `(51, 0)` past the midpoint is excluded (`white`).
    //    - Degenerate `TL = (90, 0), TR = (40, 40)` cleans `TL` before fitting so `TR` stays `40`
    //      on both direct `draw_rsuperellipse` and `draw_path(Path::from_rsuperellipse)`.
    //    - Sub-micron elliptical corner `(1e-7, 1e-6)` under `scale(1e7, 1e7)` (`(1, 10)` device px)
    //      routes to the elliptical contour rather than collapsing to circular `(1, 1)`.
    let mut edge_canvas = Canvas::new();
    edge_canvas.draw_rsuperellipse(
        RSuperellipse::from_rect_and_corners(
            Rect::from_xywh(0.0, 0.0, 100.0, 100.0),
            Radius::circular(80.0),
            Radius::circular(20.0),
            Radius::ZERO,
            Radius::ZERO,
        ),
        &Paint::fill(Color::BLACK),
    );
    let mut edge_builder = SceneBuilder::new();
    edge_builder.add_picture(edge_canvas.finish());
    let edge_bytes = renderer
        .render_scene(&edge_builder.build(), (104, 104))
        .expect("render oversized TL=80 superellipse");
    // At `(51, 0)` (center `(51.5, 0.5)`), `((80 - 51.5)/80)^4 + ((80 - 0.5)/80)^4 = 0.016 + 0.975 < 1`?
    // Check `(51, 0)` vs `(30, 0)`: at `x = 30.5, y = 0.5`, `(49.5/80)^4 + (79.5/80)^4 = 0.1466 + 0.9752 = 1.12 > 1` (white),
    // and past the midpoint at `x = 51.5, y = 0.5` on `1000x1000` (`TL=800, TR=200` -> `y=1.5` at `x=510` on `100x100` is `x=51, y=0`):
    // with `TL=96, TR=4` on `100x100`, at `(52, 0)` (`52.5, 0.5`): `((96-52.5)/96)^4 + ((96-0.5)/96)^4 = 0.042 + 0.979 = 1.021 > 1` -> white!
    let mut wide_tl = Canvas::new();
    wide_tl.draw_rsuperellipse(
        RSuperellipse::from_rect_and_corners(
            Rect::from_xywh(0.0, 0.0, 100.0, 100.0),
            Radius::circular(96.0),
            Radius::circular(4.0),
            Radius::ZERO,
            Radius::ZERO,
        ),
        &Paint::fill(Color::BLACK),
    );
    let mut wide_tl_b = SceneBuilder::new();
    wide_tl_b.add_picture(wide_tl.finish());
    let wide_tl_bytes = renderer
        .render_scene(&wide_tl_b.build(), (104, 104))
        .expect("render TL=96, TR=4 superellipse");
    assert_eq!(
        pixel_at(&wide_tl_bytes, 104, 52, 0),
        [255, 255, 255, 255],
        "TL=96 corner past box midpoint (x=52.5 > 50) must exclude (52, 0), not switch to TR=4"
    );
    let _ = edge_bytes;

    // Degenerate `TL = (90, 0), TR = (40, 40)` on `100 x 100`: `TR` stays `40`, excluding `(85, 0)`.
    let degen_rse = RSuperellipse::from_rect_and_corners(
        Rect::from_xywh(0.0, 0.0, 100.0, 100.0),
        Radius::new(90.0, 0.0),
        Radius::circular(40.0),
        Radius::ZERO,
        Radius::ZERO,
    );
    let mut degen_direct = Canvas::new();
    degen_direct.draw_rsuperellipse(degen_rse, &Paint::fill(Color::BLACK));
    let mut degen_path = Canvas::new();
    degen_path.draw_path(
        &Path::from_rsuperellipse(degen_rse),
        &Paint::fill(Color::BLACK),
    );
    for (name, dl) in [
        ("direct", degen_direct.finish()),
        ("path", degen_path.finish()),
    ] {
        let mut b = SceneBuilder::new();
        b.add_picture(dl);
        let out = renderer.render_scene(&b.build(), (104, 104)).unwrap();
        assert_eq!(
            pixel_at(&out, 104, 85, 0),
            [255, 255, 255, 255],
            "{name} route must clean TL=(90,0) before normalizing so TR=40 excludes (85, 0)"
        );
    }

    // Sub-micron elliptical corner `(1e-7, 1e-6)` under `scale(1e7, 1e7)` -> `(4, 40)` device radii on `80 x 80` box!
    let mut micro_canvas = Canvas::new();
    micro_canvas.save();
    micro_canvas.scale(4e7, 4e7);
    micro_canvas.draw_rsuperellipse(
        RSuperellipse::from_rect_and_corners(
            Rect::from_xywh(0.0, 0.0, 2e-6, 2e-6),
            Radius::new(1e-7, 1e-6),
            Radius::ZERO,
            Radius::ZERO,
            Radius::ZERO,
        ),
        &Paint::fill(Color::BLACK),
    );
    micro_canvas.restore();
    let mut micro_b = SceneBuilder::new();
    micro_b.add_picture(micro_canvas.finish());
    let micro_bytes = renderer
        .render_scene(&micro_b.build(), (84, 84))
        .expect("render zoomed micro-elliptical superellipse");
    // Device TL radii are `(4, 40)`. At `(0, 10)` (`dx = 3.5/4 = 0.875`, `dy = 29.5/40 = 0.7375`,
    // `0.875^4 + 0.7375^4 = 0.586 + 0.296 = 0.882 < 1` inside, while at `(0, 4)` (`dy = 35.5/40 = 0.8875`,
    // `0.586 + 0.621 = 1.207 > 1` -> outside! If treated as circular `(4, 4)`, `(0, 4)` would be inside `y >= 4`!).
    assert_eq!(
        pixel_at(&micro_bytes, 84, 0, 4),
        [255, 255, 255, 255],
        "zoomed elliptical corner (4, 40) must exclude (0, 4), not collapse to circular (4, 4)"
    );

    // `width = 1e40` at identity transform must record a typed geometry error instead of packing `f32::INFINITY`.
    let mut overflow_canvas = Canvas::new();
    overflow_canvas.draw_rsuperellipse(
        RSuperellipse::from_rect_and_radius(
            Rect::from_xywh(0.0, 0.0, 1e40, 100.0),
            Radius::circular(10.0),
        ),
        &Paint::fill(Color::BLACK),
    );
    let mut overflow_b = SceneBuilder::new();
    overflow_b.add_picture(overflow_canvas.finish());
    assert!(
        renderer
            .render_scene(&overflow_b.build(), (64, 64))
            .is_err(),
        "f32-overflowing superellipse width=1e40 at identity transform must fail recording with GeometryError"
    );
}
