//! GPU readback and `GpuWork` tests for analytical `DrawOp::BoxShadow` and `DrawOp::Shadow`.

use std::f64::consts::{FRAC_PI_2, PI};

use flui_foundation::geometry::{Offset, RRect, RSuperellipse, Radius, Rect};
use flui_layer::{DamageRegion, FullReason, SceneBuilder};
use flui_painting::{
    BoxShadowSide, BoxShape, Canvas,
    paint::{Paint, Path},
    styling::{
        Border, BorderRadius, BorderRadiusExt, BorderSide, BorderStyle, BoxDecoration, BoxShadow,
        Color, DecorationPaintOptions,
    },
};

use crate::device::encoder::GpuWork;

fn pixel_at(bytes: &[u8], width: u32, x: u32, y: u32) -> [u8; 4] {
    let idx = ((y * width + x) * 4) as usize;
    [bytes[idx], bytes[idx + 1], bytes[idx + 2], bytes[idx + 3]]
}

#[test]
fn inset_box_shadow_renders_per_corner_rotated_and_bordered_in_single_pass() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };

    // 1. Single-pass `GpuWork` verification: 1 render pass, 0 offscreen texture copies,
    //    0 clip masks, 2 instanced draws (background RRect + ShadowInstance), 0 tessellation.
    let single_pass_dec = BoxDecoration::with_color(Color::WHITE)
        .set_border_radius(Some(BorderRadius::circular(16.0)))
        .set_box_shadow(Some(vec![BoxShadow {
            color: Color::rgba(0, 0, 0, 220),
            offset: Offset::new(10.0, 10.0),
            blur_radius: 10.0,
            spread_radius: 2.0,
            inset: true,
        }]));
    let mut sp_canvas = Canvas::new();
    single_pass_dec.paint(
        &mut sp_canvas,
        Rect::from_xywh(16.0, 16.0, 64.0, 64.0),
        flui_foundation::geometry::DevicePixelRatio::ONE,
        DecorationPaintOptions::default(),
    );
    let mut sp_builder = SceneBuilder::new();
    sp_builder.add_picture(sp_canvas.finish());
    let sp_scene = sp_builder.build();
    let domain = std::sync::Arc::clone(renderer.context().domain());
    let mut sp_painter = crate::painter::FramePainter::with_domain(
        domain,
        wgpu::TextureFormat::Rgba8Unorm,
        (96, 96),
    );
    sp_painter.begin_frame().expect("begin frame");
    {
        let mut dispatcher = crate::layers::dispatcher::LayerDispatcher::new(&mut sp_painter);
        crate::layers::recorder::record_scene(
            sp_scene.version(),
            None,
            crate::record::cache::CachePolicy::Enabled,
            &mut dispatcher,
        )
        .expect("record single-pass inset shadow");
    }
    assert_eq!(
        sp_painter.draw_order_len(),
        0,
        "analytical inset shadow must allocate 0 offscreen DrawItems/targets"
    );
    assert_eq!(
        sp_painter.current_segment_counts(),
        (0, 1, 1),
        "expected 0 tessellated vertices, 1 ShadowInstance, and 1 background RectInstance"
    );
    sp_painter.finish_frame();

    let mut sp_capture = renderer.retained_capture((96, 96)).expect("capture");
    sp_capture.apply_damage(DamageRegion::Full(FullReason::FirstFrame));
    sp_capture
        .render_scene(&sp_scene)
        .expect("render single-pass inset shadow");
    let gpu = sp_capture.counters().gpu;
    assert_eq!(
        gpu,
        GpuWork::default()
            .render_passes(1)
            .pipeline_binds(2)
            .bind_group_binds(1)
            .draws(2)
            .texture_creations(1)
            .bind_group_creations(1)
            .uploaded_bytes(gpu.uploaded_bytes),
        "borderless rounded inset shadow must execute with 0 offscreen passes and 0 tessellation \
         (the 1 texture and 1 bind group are the cold frame's Early-Z depth buffer and viewport)"
    );

    // 2. Pin `spread_radius`: `spread = 12.0` contracts the lit cutout inward so `(48, 28)` is
    //    substantially darker than `spread = 0.0`, and full-choke `spread = 40.0` fills the center.
    let render_spread = |spread: f64| -> Vec<u8> {
        let dec = BoxDecoration::with_color(Color::WHITE).set_box_shadow(Some(vec![BoxShadow {
            color: Color::rgba(0, 0, 0, 240),
            offset: Offset::ZERO,
            blur_radius: 4.0,
            spread_radius: spread,
            inset: true,
        }]));
        let mut c = Canvas::new();
        dec.paint(
            &mut c,
            Rect::from_xywh(16.0, 16.0, 64.0, 64.0),
            flui_foundation::geometry::DevicePixelRatio::ONE,
            DecorationPaintOptions::default(),
        );
        let mut b = SceneBuilder::new();
        b.add_picture(c.finish());
        renderer.render_scene(&b.build(), (96, 96)).expect("spread")
    };
    let no_spread = render_spread(0.0);
    let wide_spread = render_spread(12.0);
    let choked_spread = render_spread(40.0);
    assert!(
        pixel_at(&no_spread, 96, 48, 26)[0] > 245
            && (70..=105).contains(&pixel_at(&wide_spread, 96, 48, 26)[0]),
        "spread=12 must place Gaussian penumbra over y=26 compared to spread=0: s0={:?}, s12={:?}",
        pixel_at(&no_spread, 96, 48, 26),
        pixel_at(&wide_spread, 96, 48, 26)
    );
    assert!(
        pixel_at(&choked_spread, 96, 48, 48)[0] < 30,
        "full-choke spread >= half-width must darken box center: {:?}",
        pixel_at(&choked_spread, 96, 48, 48)
    );

    // 3. CSS padding-edge inset + asymmetric per-corner `BorderRadius::only(28, 0, 0, 0)`:
    //    - Solid `8px` blue border (`16..24`) must NOT hide a `blur_radius = 2` inset shadow:
    //      shadow starts at `y = 24` (`(48, 26)` is darkened!), while border `(48, 20)` is pure blue.
    //    - Top-left corner `r = 28` leaves `(20, 20)` outside on pure green backdrop (zero bleed!),
    //      while bottom-right sharp corner `r = 0` darkens right into `(70, 70)`.
    let bordered_asym = BoxDecoration::with_color(Color::WHITE)
        .set_border_radius(Some(BorderRadius::only(
            Radius::circular(28.0),
            Radius::ZERO,
            Radius::ZERO,
            Radius::ZERO,
        )))
        .set_border(Some(Border::all(BorderSide::new(
            Color::rgb(0, 120, 255),
            8.0,
            BorderStyle::Solid,
        ))))
        .set_box_shadow(Some(vec![BoxShadow {
            color: Color::rgba(0, 0, 0, 230),
            offset: Offset::new(0.0, 4.0),
            blur_radius: 2.0,
            spread_radius: 0.0,
            inset: true,
        }]));
    let mut c_asym = Canvas::new();
    c_asym.draw_rect(
        Rect::from_xywh(0.0, 0.0, 96.0, 96.0),
        &Paint::fill(Color::rgb(0, 255, 0)),
    );
    bordered_asym.paint(
        &mut c_asym,
        Rect::from_xywh(16.0, 16.0, 64.0, 64.0),
        flui_foundation::geometry::DevicePixelRatio::ONE,
        DecorationPaintOptions::default(),
    );
    let mut b_asym = SceneBuilder::new();
    b_asym.add_picture(c_asym.finish());
    let asym_bytes = renderer
        .render_scene(&b_asym.build(), (96, 96))
        .expect("render asymmetric bordered inset shadow");
    let outside_tl = pixel_at(&asym_bytes, 96, 20, 20);
    assert!(
        outside_tl[0] < 5 && outside_tl[1] > 250 && outside_tl[2] < 5,
        "asymmetric r=28 top-left corner must not bleed onto green backdrop at (20,20): {outside_tl:?}"
    );
    let on_border = pixel_at(&asym_bytes, 96, 48, 20);
    assert!(
        on_border[0] < 15 && (110..=130).contains(&on_border[1]) && on_border[2] > 240,
        "8px solid border must sit above background at (48,20): {on_border:?}"
    );
    let just_inside_border = pixel_at(&asym_bytes, 96, 48, 26);
    assert!(
        just_inside_border[0] < 120,
        "2px-blur inset shadow must start inside the 8px padding edge at y=26: {just_inside_border:?}"
    );

    // 4. Quarter-turn (`90°`) and `30°` rotated inset shadow: must rotate cleanly with the box
    //    instead of vanishing (`outer_w < 0`) or bleeding outside the rotated silhouette.
    let mut c_rot = Canvas::new();
    c_rot.draw_rect(
        Rect::from_xywh(0.0, 0.0, 96.0, 96.0),
        &Paint::fill(Color::rgb(0, 255, 0)),
    );
    c_rot.save();
    c_rot.translate(48.0, 48.0);
    c_rot.rotate(FRAC_PI_2);
    let rot_dec = BoxDecoration::with_color(Color::WHITE).set_box_shadow(Some(vec![BoxShadow {
        color: Color::rgba(200, 0, 0, 255),
        offset: Offset::new(10.0, 0.0),
        blur_radius: 0.0,
        spread_radius: 0.0,
        inset: true,
    }]));
    rot_dec.paint(
        &mut c_rot,
        Rect::from_xywh(-24.0, -24.0, 48.0, 48.0),
        flui_foundation::geometry::DevicePixelRatio::ONE,
        DecorationPaintOptions::default(),
    );
    c_rot.restore();
    let mut b_rot = SceneBuilder::new();
    b_rot.add_picture(c_rot.finish());
    let rot_bytes = renderer
        .render_scene(&b_rot.build(), (96, 96))
        .expect("render 90-degree rotated inset shadow");
    // Local `+X` maps to device `+Y` under `+90°`, so the `10px` top strip `y in 24..34` is red!
    let rot_band = pixel_at(&rot_bytes, 96, 48, 28);
    let rot_center = pixel_at(&rot_bytes, 96, 48, 48);
    assert!(
        (195..=205).contains(&rot_band[0]) && rot_band[1] < 10,
        "90-deg rotated inset shadow must appear along top edge (48,28): {rot_band:?}"
    );
    assert_eq!(rot_center, [255, 255, 255, 255]);

    // 30-degree rotation must not paint outside the rotated box onto the green backdrop.
    let mut c_rot30 = Canvas::new();
    c_rot30.draw_rect(
        Rect::from_xywh(0.0, 0.0, 96.0, 96.0),
        &Paint::fill(Color::rgb(0, 255, 0)),
    );
    c_rot30.save();
    c_rot30.translate(48.0, 48.0);
    c_rot30.rotate(PI / 6.0);
    c_rot30.draw_rrect(
        RRect::from_rect_circular(Rect::from_xywh(-30.0, -15.0, 60.0, 30.0), 6.0),
        &Paint::fill(Color::WHITE),
    );
    c_rot30.draw_box_shadow(
        RRect::from_rect_circular(Rect::from_xywh(-30.0, -15.0, 60.0, 30.0), 6.0),
        BoxShadowSide::Inset { spread: 2.0 },
        Offset::new(6.0, 6.0),
        flui_painting::BlurSigma::try_new(4.0).unwrap(),
        Color::BLACK,
    );
    c_rot30.restore();
    let mut b_rot30 = SceneBuilder::new();
    b_rot30.add_picture(c_rot30.finish());
    let rot30_bytes = renderer
        .render_scene(&b_rot30.build(), (96, 96))
        .expect("render 30-deg rotated inset shadow");
    // `(72, 26)` is outside the 30-deg rotated `60x30` box (`p_local ≈ (9.8, -31.0)`), so it must stay green,
    // while `(25, 34)` (`p_local ≈ (-27.0, 0.0)`) is inside the left shadow band (`< 120`) and center `(48, 48)` stays white!
    let outside_rot30 = pixel_at(&rot30_bytes, 96, 72, 26);
    let inside_rot30_shadow = pixel_at(&rot30_bytes, 96, 25, 34);
    let inside_rot30_center = pixel_at(&rot30_bytes, 96, 48, 48);
    assert!(
        outside_rot30[0] < 5 && outside_rot30[1] > 250 && outside_rot30[2] < 5,
        "30-deg rotated inset shadow bled outside rotated box at (72,26): {outside_rot30:?}"
    );
    assert!(
        inside_rot30_shadow[0] < 140 && inside_rot30_center[0] > 240,
        "30-deg rotated inset shadow must darken inner edge (25,34)={inside_rot30_shadow:?} while leaving center (48,48)={inside_rot30_center:?} lit"
    );

    // 5. Crisp `BoxShape::Circle` inset shadow + single-pass analytical drop shadows (`Rect`,
    //    `Oval`, and pill `RSuperellipse`) verified with pixel readback AND `GpuWork`.
    let circle_dec = BoxDecoration::with_color(Color::WHITE)
        .set_shape(BoxShape::Circle)
        .set_box_shadow(Some(vec![BoxShadow {
            color: Color::rgba(200, 0, 0, 255),
            offset: Offset::new(8.0, 0.0),
            blur_radius: 0.0,
            spread_radius: 0.0,
            inset: true,
        }]));
    let mut c2 = Canvas::new();
    c2.draw_rect(
        Rect::from_xywh(0.0, 0.0, 64.0, 64.0),
        &Paint::fill(Color::BLACK),
    );
    circle_dec.paint(
        &mut c2,
        Rect::from_xywh(8.0, 8.0, 48.0, 48.0),
        flui_foundation::geometry::DevicePixelRatio::ONE,
        DecorationPaintOptions::default(),
    );
    let mut b2 = SceneBuilder::new();
    b2.add_picture(c2.finish());
    let circle_bytes = renderer
        .render_scene(&b2.build(), (64, 64))
        .expect("render crisp circle inset shadow");
    assert!((195..=205).contains(&pixel_at(&circle_bytes, 64, 12, 32)[0]));
    assert!(pixel_at(&circle_bytes, 64, 32, 32)[0] > 250);

    let mut c3 = Canvas::new();
    c3.draw_shadow(
        &Path::rectangle(Rect::from_xywh(6.0, 6.0, 20.0, 20.0)),
        Color::BLACK,
        4.0,
    );
    c3.draw_shadow(
        &Path::oval(Rect::from_xywh(36.0, 6.0, 22.0, 16.0)),
        Color::BLACK,
        4.0,
    );
    // Oversized pill radius `999.0` must normalize cleanly and cast a dark shadow!
    c3.draw_shadow(
        &Path::from_rsuperellipse(RSuperellipse::from_rect_and_radius(
            Rect::from_xywh(8.0, 36.0, 48.0, 20.0),
            Radius::circular(999.0),
        )),
        Color::BLACK,
        4.0,
    );
    let mut b3 = SceneBuilder::new();
    b3.add_picture(c3.finish());
    let mut cap3 = renderer.retained_capture((64, 64)).expect("capture");
    cap3.apply_damage(DamageRegion::Full(FullReason::FirstFrame));
    cap3.render_scene(&b3.build())
        .expect("render analytic shadows");
    let drop_bytes = cap3.read_rgba().expect("read analytic drop shadows");
    let gpu3 = cap3.counters().gpu;
    assert_eq!(
        gpu3,
        GpuWork::default()
            .render_passes(1)
            .pipeline_binds(1)
            .bind_group_binds(1)
            .draws(1)
            .bind_group_creations(1)
            .uploaded_bytes(gpu3.uploaded_bytes)
    );
    assert!(
        pixel_at(&drop_bytes, 64, 16, 18)[0] < 220
            && pixel_at(&drop_bytes, 64, 47, 16)[0] < 220
            && pixel_at(&drop_bytes, 64, 32, 48)[0] < 220,
        "all three analytical drop shadows (Rect, Oval, pill RSuperellipse) must darken their interiors"
    );
    // Corner discrimination: `Oval` top-left bounding box `(36, 8)` curves away from the corner
    // and must be strictly lighter than `Rect` top-left `(6, 8)`.
    let rect_corner_lum = pixel_at(&drop_bytes, 64, 6, 8)[0];
    let oval_corner_lum = pixel_at(&drop_bytes, 64, 36, 8)[0];
    assert!(
        oval_corner_lum > rect_corner_lum + 10,
        "oval drop shadow corner ({oval_corner_lum}) must be lighter than rectangle corner ({rect_corner_lum})"
    );

    // Compare `RSuperellipse` (`n = 4`) vs inscribed `RRect` (`n = 2`) drop shadow at the corner shoulder:
    // the squircle extends further toward the corner, casting a strictly darker shadow there!
    let mut rse_vs_rr = Canvas::new();
    rse_vs_rr.draw_shadow(
        &Path::from_rsuperellipse(RSuperellipse::from_rect_and_radius(
            Rect::from_xywh(6.0, 6.0, 40.0, 40.0),
            Radius::circular(20.0),
        )),
        Color::BLACK,
        2.0,
    );
    rse_vs_rr.draw_shadow(
        &Path::from_rrect(RRect::from_rect_circular(
            Rect::from_xywh(54.0, 6.0, 40.0, 40.0),
            20.0,
        )),
        Color::BLACK,
        2.0,
    );
    let mut b_cmp = SceneBuilder::new();
    b_cmp.add_picture(rse_vs_rr.finish());
    let cmp_bytes = renderer
        .render_scene(&b_cmp.build(), (104, 56))
        .expect("render superellipse vs rrect shadow");
    let rse_shoulder_lum = pixel_at(&cmp_bytes, 104, 11, 12)[0];
    let rr_shoulder_lum = pixel_at(&cmp_bytes, 104, 59, 12)[0];
    assert!(
        rse_shoulder_lum + 8 < rr_shoulder_lum,
        "superellipse drop shadow shoulder ({rse_shoulder_lum}) must be darker than inscribed RRect ({rr_shoulder_lum})"
    );

    // 6. Edge cases:
    //    - Anisotropic `scale(4.0, 1.0)` drop shadow stays continuous across the local face diagonal
    //      (its values against the convolution are `shape_blurs_match_the_convolution_of_each_shape`'s).
    //    - Negative-width `Path::rectangle(Rect::from_xywh(40, 20, -20, 20))` still casts its shadow.
    //    - Oversized single corner `TL = 56` on `64x64`: collapsed cutout excludes `(36, 1)` past midpoint,
    //      and zero-spread cutout preserves `TL = 56` penumbra at `(24, 10)`.
    //    - Crisp `sigma = 0, spread = 0, offset = (8, 0)` box inset shadow cancels shared top edge `(32, 8)`.
    let mut aniso_sh = Canvas::new();
    aniso_sh.save();
    aniso_sh.scale(4.0, 1.0);
    aniso_sh.draw_shadow(
        &Path::rectangle(Rect::from_xywh(4.0, 10.0, 20.0, 20.0)),
        Color::BLACK,
        4.0,
    );
    aniso_sh.restore();
    let mut b_aniso = SceneBuilder::new();
    b_aniso.add_picture(aniso_sh.finish());
    let aniso_bytes = renderer
        .render_scene(&b_aniso.build(), (128, 64))
        .expect("render anisotropic drop shadow");
    // Offset center in device space: `rect` is `[16..96] x [10..30]`, center `(56, 20)`,
    // `dev_offset.y = 4 * 0.5 * 4 = +8` -> shifted center `(56, 28)`.
    // Displacements `(+32, +7.5)` -> pixel `(88, 35)` and `(+32, +8.5)` -> pixel `(88, 36)` must be continuous!
    let seam_a = pixel_at(&aniso_bytes, 128, 88, 35)[0];
    let seam_b = pixel_at(&aniso_bytes, 128, 88, 36)[0];
    assert!(
        seam_a.abs_diff(seam_b) <= 20,
        "anisotropic scale(4,1) drop shadow must not jump across local face diagonal: y=35 ({seam_a}) vs y=36 ({seam_b})"
    );

    let mut neg_rect_sh = Canvas::new();
    neg_rect_sh.draw_shadow(
        &Path::rectangle(Rect::from_xywh(40.0, 20.0, -20.0, 20.0)),
        Color::BLACK,
        4.0,
    );
    let mut b_neg = SceneBuilder::new();
    b_neg.add_picture(neg_rect_sh.finish());
    let neg_bytes = renderer
        .render_scene(&b_neg.build(), (64, 64))
        .expect("render negative-width rect_hint shadow");
    assert!(
        pixel_at(&neg_bytes, 64, 30, 32)[0] < 220,
        "negative-width Path::rectangle hint must still cast its shadow"
    );

    let big_tl = RRect::from_rect_and_corners(
        Rect::from_xywh(0.0, 0.0, 64.0, 64.0),
        Radius::circular(56.0),
        Radius::ZERO,
        Radius::ZERO,
        Radius::ZERO,
    );
    let mut c_zone = Canvas::new();
    c_zone.draw_rect(
        Rect::from_xywh(0.0, 0.0, 64.0, 64.0),
        &Paint::fill(Color::rgb(0, 255, 0)),
    );
    c_zone.draw_box_shadow(
        big_tl,
        BoxShadowSide::Inset { spread: 40.0 },
        Offset::ZERO,
        flui_painting::BlurSigma::ZERO,
        Color::BLACK,
    );
    let mut b_zone = SceneBuilder::new();
    b_zone.add_picture(c_zone.finish());
    let zone_bytes = renderer
        .render_scene(&b_zone.build(), (64, 64))
        .expect("render big TL collapsed cutout");
    assert_eq!(
        pixel_at(&zone_bytes, 64, 36, 1),
        [0, 255, 0, 255],
        "pixel (36, 1) past box midpoint but outside TL=56 corner must remain green"
    );

    let mut c_zero_spread = Canvas::new();
    c_zero_spread.draw_rrect(big_tl, &Paint::fill(Color::WHITE));
    c_zero_spread.draw_box_shadow(
        big_tl,
        BoxShadowSide::Inset { spread: 0.0 },
        Offset::ZERO,
        flui_painting::BlurSigma::try_new(2.0).unwrap(),
        Color::BLACK,
    );
    let mut b_zs = SceneBuilder::new();
    b_zs.add_picture(c_zero_spread.finish());
    let zs_bytes = renderer
        .render_scene(&b_zs.build(), (64, 64))
        .expect("render big TL zero-spread penumbra");
    assert!(
        pixel_at(&zs_bytes, 64, 24, 10)[0] < 225,
        "zero-spread cutout must preserve TL=56 radius so (24, 10) receives penumbra: {:?}",
        pixel_at(&zs_bytes, 64, 24, 10)
    );

    let mut c_shared = Canvas::new();
    c_shared.draw_rect(
        Rect::from_xywh(0.0, 0.0, 64.0, 64.0),
        &Paint::fill(Color::WHITE),
    );
    c_shared.draw_box_shadow(
        RRect::from_rect_circular(Rect::from_xywh(8.0, 8.0, 48.0, 48.0), 0.0),
        BoxShadowSide::Inset { spread: 0.0 },
        Offset::new(8.0, 0.0),
        flui_painting::BlurSigma::ZERO,
        Color::BLACK,
    );
    let mut b_shared = SceneBuilder::new();
    b_shared.add_picture(c_shared.finish());
    let shared_bytes = renderer
        .render_scene(&b_shared.build(), (64, 64))
        .expect("render crisp shared-edge inset shadow");
    assert_eq!(
        pixel_at(&shared_bytes, 64, 12, 32),
        [0, 0, 0, 255],
        "8px horizontal shadow strip at (12, 32) must be opaque black"
    );
    assert!(
        pixel_at(&shared_bytes, 64, 32, 8)[0] >= 250,
        "coincident top edge of silhouette and cutout at (32, 8) must cancel without 50% fringe: {:?}",
        pixel_at(&shared_bytes, 64, 32, 8)
    );
}
