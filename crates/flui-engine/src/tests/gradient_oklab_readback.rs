//! GPU readback tests for Oklab/LinearSrgb multi-stop gradients and gradient
//! `TileMode`s (`Repeat`, `Mirror`, `Decal`).

use flui_foundation::geometry::{Offset, Rect};
use flui_layer::SceneBuilder;
use flui_painting::{
    Canvas,
    paint::{GradientColorSpace, Paint, Shader, TileMode},
    styling::Color,
};

fn pixel_at(bytes: &[u8], width: u32, x: u32, y: u32) -> [u8; 4] {
    let idx = ((y * width + x) * 4) as usize;
    [bytes[idx], bytes[idx + 1], bytes[idx + 2], bytes[idx + 3]]
}

#[test]
fn oklab_and_1024_stop_gradients_and_tile_modes_read_back() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };

    // 1. Oklab vs sRGB Red -> Cyan midpoint: sRGB collapses to [128,128,128] gray,
    //    whereas Oklab preserves high perceptual lightness.
    let render_midpoint = |space: GradientColorSpace| -> [u8; 4] {
        let mut builder = SceneBuilder::new();
        let mut canvas = Canvas::new();
        let shader = Shader::simple_linear(
            Offset::new(0.0, 0.0),
            Offset::new(64.0, 0.0),
            vec![Color::rgb(255, 0, 0), Color::rgb(0, 255, 255)],
        )
        .with_color_space(space);
        canvas.draw_rect(
            Rect::from_xywh(0.0, 0.0, 64.0, 64.0),
            &Paint::fill(Color::WHITE).with_shader(shader),
        );
        builder.add_picture(canvas.finish());
        let bytes = renderer
            .render_scene(&builder.build(), (64, 64))
            .expect("gradient scene renders");
        pixel_at(&bytes, 64, 32, 32)
    };

    let srgb_mid = render_midpoint(GradientColorSpace::Srgb);
    let oklab_mid = render_midpoint(GradientColorSpace::Oklab);
    assert!(
        srgb_mid[0].abs_diff(128) <= 6 && srgb_mid[1].abs_diff(128) <= 6,
        "sRGB midpoint of Red..Cyan is neutral gray: {srgb_mid:?}"
    );
    assert!(
        oklab_mid[0].abs_diff(209) <= 4
            && oklab_mid[1].abs_diff(170) <= 4
            && oklab_mid[2].abs_diff(149) <= 4,
        "Oklab midpoint of Red..Cyan matches Ottosson [209, 170, 149]: {oklab_mid:?}"
    );

    // 2. 1024-stop single gradient draw (> 256 legacy cap, spanning 2 stop-texture rows)
    //    with a narrow green pulse strictly in row 1 (stops 512..=528, texels 1024..=1057)
    //    covering fragment centre x=32.5 (stop ~519.5), so any 2-stop endpoint interpolation
    //    or row-0 truncation renders black at (32, 32).
    let mut colors = vec![Color::BLACK; 1024];
    colors[0] = Color::rgb(0, 0, 255);
    colors[1023] = Color::rgb(255, 0, 0);
    for slot in &mut colors[512..=528] {
        *slot = Color::rgb(0, 255, 0);
    }
    let mut builder = SceneBuilder::new();
    let mut canvas = Canvas::new();
    canvas.draw_rect(
        Rect::from_xywh(0.0, 0.0, 64.0, 64.0),
        &Paint::fill(Color::WHITE).with_shader(Shader::simple_linear(
            Offset::new(0.0, 0.0),
            Offset::new(64.0, 0.0),
            colors,
        )),
    );
    builder.add_picture(canvas.finish());
    let multi_bytes = renderer
        .render_scene(&builder.build(), (64, 64))
        .expect("1024-stop gradient renders");
    let quarter_px = pixel_at(&multi_bytes, 64, 16, 32);
    let mid_px = pixel_at(&multi_bytes, 64, 32, 32);
    let three_quarter_px = pixel_at(&multi_bytes, 64, 48, 32);
    assert_eq!(quarter_px, [0, 0, 0, 255]);
    assert_eq!(three_quarter_px, [0, 0, 0, 255]);
    assert!(
        mid_px[1] > 235 && mid_px[0] == 0 && mid_px[2] == 0,
        "1024-stop binary search resolves interior row-boundary green pulse: {mid_px:?}"
    );

    // 3. LinearGradient TileMode::Decal + SweepGradient 90-degree sector TileMode::Decal.
    let mut tile_builder = SceneBuilder::new();
    let mut bg = Canvas::new();
    bg.draw_rect(
        Rect::from_xywh(0.0, 0.0, 64.0, 64.0),
        &Paint::fill(Color::BLACK),
    );
    bg.draw_rect(
        Rect::from_xywh(0.0, 0.0, 64.0, 32.0),
        &Paint::fill(Color::WHITE).with_shader(Shader::linear_gradient(
            Offset::new(16.0, 0.0),
            Offset::new(48.0, 0.0),
            vec![Color::RED, Color::RED],
            None,
            TileMode::Decal,
        )),
    );
    bg.draw_rect(
        Rect::from_xywh(0.0, 32.0, 64.0, 32.0),
        &Paint::fill(Color::WHITE).with_shader(Shader::sweep_gradient(
            Offset::new(32.0, 48.0),
            vec![Color::GREEN, Color::GREEN],
            None,
            TileMode::Decal,
            0.0,
            std::f64::consts::FRAC_PI_2,
        )),
    );
    tile_builder.add_picture(bg.finish());
    let tile_bytes = renderer
        .render_scene(&tile_builder.build(), (64, 64))
        .expect("decal linear and sweep gradients render");
    assert_eq!(pixel_at(&tile_bytes, 64, 8, 16), [0, 0, 0, 255]);
    assert_eq!(pixel_at(&tile_bytes, 64, 32, 16), [255, 0, 0, 255]);
    assert_eq!(pixel_at(&tile_bytes, 64, 42, 56), [0, 255, 0, 255]);
    assert_eq!(pixel_at(&tile_bytes, 64, 20, 40), [0, 0, 0, 255]);
}

#[test]
fn sector_sweep_gradients_with_nonzero_start_clamp_and_decal_correctly() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };

    // 1. Sector [PI/2, PI] with TileMode::Clamp: angles in [0, PI/2) before
    //    start_angle must yield t < 0 and clamp to stop 0 (RED), not wrap
    //    modulo 2*PI to t > 1 (BLUE).
    let mut clamp_builder = SceneBuilder::new();
    let mut canvas = Canvas::new();
    canvas.draw_rect(
        Rect::from_xywh(0.0, 0.0, 64.0, 64.0),
        &Paint::fill(Color::WHITE).with_shader(Shader::sweep_gradient(
            Offset::new(32.5, 32.5),
            vec![Color::rgb(255, 0, 0), Color::rgb(0, 0, 255)],
            None,
            TileMode::Clamp,
            std::f64::consts::FRAC_PI_2,
            std::f64::consts::PI,
        )),
    );
    clamp_builder.add_picture(canvas.finish());
    let clamp_bytes = renderer
        .render_scene(&clamp_builder.build(), (64, 64))
        .expect("clamped sector sweep renders");

    // 45 deg (48, 48) is before PI/2 -> stop 0 (RED).
    assert_eq!(pixel_at(&clamp_bytes, 64, 48, 48), [255, 0, 0, 255]);
    // 135 deg (16, 48) is midpoint 3*PI/4 -> 50/50 RED/BLUE.
    let mid = pixel_at(&clamp_bytes, 64, 16, 48);
    assert!(
        mid[0].abs_diff(128) <= 4 && mid[1] == 0 && mid[2].abs_diff(128) <= 4 && mid[3] == 255,
        "midpoint of [PI/2, PI] sector is purple: {mid:?}"
    );
    // 225 deg (16, 16) is past PI -> stop 1 (BLUE).
    assert_eq!(pixel_at(&clamp_bytes, 64, 16, 16), [0, 0, 255, 255]);

    // 2. Sector [-PI/4, +PI/4] straddling the +X seam with TileMode::Decal over BLACK:
    //    +X (0 rad, pixel (48, 32)) lies at t = 0.5 inside the cone, while -X
    //    (PI rad, pixel (16, 32)) lies outside and stays BLACK.
    let mut seam_builder = SceneBuilder::new();
    let mut seam_canvas = Canvas::new();
    seam_canvas.draw_rect(
        Rect::from_xywh(0.0, 0.0, 64.0, 64.0),
        &Paint::fill(Color::BLACK),
    );
    seam_canvas.draw_rect(
        Rect::from_xywh(0.0, 0.0, 64.0, 64.0),
        &Paint::fill(Color::WHITE).with_shader(Shader::sweep_gradient(
            Offset::new(32.5, 32.5),
            vec![Color::rgb(255, 0, 0), Color::rgb(0, 0, 255)],
            None,
            TileMode::Decal,
            -std::f64::consts::FRAC_PI_4,
            std::f64::consts::FRAC_PI_4,
        )),
    );
    seam_builder.add_picture(seam_canvas.finish());
    let seam_bytes = renderer
        .render_scene(&seam_builder.build(), (64, 64))
        .expect("seam-straddling decal sector sweep renders");

    let seam_mid = pixel_at(&seam_bytes, 64, 48, 32);
    assert!(
        seam_mid[0].abs_diff(128) <= 4
            && seam_mid[1] == 0
            && seam_mid[2].abs_diff(128) <= 4
            && seam_mid[3] == 255,
        "+X midpoint of [-PI/4, PI/4] sector is continuous purple: {seam_mid:?}"
    );
    assert_eq!(pixel_at(&seam_bytes, 64, 16, 32), [0, 0, 0, 255]);
}
