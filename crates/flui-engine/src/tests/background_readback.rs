//! What a frame clears to (ADR-0469 §2): the scene's background, read back
//! from a window's full and partial frames and from an offscreen render.

use std::sync::Arc;

use flui_foundation::{RenderId, SurfaceGeneration, geometry::Rect};
use flui_layer::{
    BoundaryContent, Chunk, Scene, SceneBackground, SceneBuilder, SceneOp, SceneOwner,
};
use flui_painting::{
    Canvas,
    paint::{BlendMode, Paint},
    styling::{Color, OpaqueColor},
};

use crate::{frame::damage::FramePlan, headless::HeadlessRenderer};

const SIDE: u32 = 32;

/// The square a partial frame damages.
fn square() -> Rect<f64> {
    Rect::from_xywh(8.0, 8.0, 12.0, 12.0)
}

/// A square outside the damage, which a partial frame keeps.
fn kept() -> Rect<f64> {
    Rect::from_xywh(24.0, 24.0, 6.0, 6.0)
}

/// A version of `owner` whose root draws each rect with its paint over
/// `background`.
fn version(
    owner: &mut SceneOwner,
    draws: &[(Rect<f64>, Paint)],
    background: SceneBackground,
) -> Scene {
    {
        let mut writer = owner.writer();
        writer.set_background(background);
        let mut canvas = Canvas::new();
        for (rect, paint) in draws {
            canvas.draw_rect(*rect, paint);
        }
        let mut content = BoundaryContent::builder();
        content.chunk(Arc::new(Chunk::new(
            RenderId::new(2),
            0,
            writer.next_content_version().expect("a content version"),
            canvas.finish(),
        )));
        writer.push(SceneOp::Publish {
            node: writer.current().root(),
            content: Arc::new(content.finish()),
        });
    }
    owner
        .apply(flui_layer::SurfaceKey {
            size: (SIDE, SIDE),
            generation: SurfaceGeneration::ZERO,
        })
        .expect("the scene applies");
    Scene::from_version(owner.current().clone())
}

fn px(pixels: &[u8], x: u32, y: u32) -> [u8; 4] {
    let i = ((y * SIDE + x) * 4) as usize;
    [pixels[i], pixels[i + 1], pixels[i + 2], pixels[i + 3]]
}

/// What two frames of a window read back: `before` drawn whole over
/// `background`, then `after` drawn as a partial frame damaging [`square`].
struct TwoFrames {
    full: Vec<u8>,
    partial: Vec<u8>,
}

fn two_frames(
    renderer: &HeadlessRenderer,
    background: SceneBackground,
    before: &[(Rect<f64>, Paint)],
    after: &[(Rect<f64>, Paint)],
) -> TwoFrames {
    let mut owner = SceneOwner::new();
    let first = version(&mut owner, before, background);
    let mut capture = renderer
        .retained_capture((SIDE, SIDE))
        .expect("a capture of a positive size");
    capture.mark_full_repaint();
    capture
        .render_scene(&first)
        .expect("the full frame renders");
    let full = capture.read_rgba().expect("readback");

    // Into the retained target, so the next frame can be partial.
    capture.mark_dirty(Rect::from_ltrb(0.0, 0.0, 1.0, 1.0));
    capture.render_scene(&first).expect("the warm-up renders");
    assert_eq!(capture.last_plan(), Some(FramePlan::RetainedFull));

    let second = version(&mut owner, after, background);
    capture.mark_dirty(square());
    capture
        .render_scene(&second)
        .expect("the partial frame renders");
    assert!(
        matches!(capture.last_plan(), Some(FramePlan::RetainedPartial(_))),
        "the frame is partial: {:?}",
        capture.last_plan()
    );
    let partial = capture.read_rgba().expect("readback");
    TwoFrames { full, partial }
}

/// A transparent background reads alpha 0 where nothing is drawn, on a full
/// frame and inside a partial frame's damage that held opaque content the
/// frame before, on a device without dual-source blending: the damage clear
/// writes with blending off instead of filling over the retained pixels, and
/// only inside the damage.
#[test]
fn transparent_background_clears_alpha_zero_on_full_and_partial_frames() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let renderer = pollster::block_on(renderer.without_dual_source_blending())
        .expect("a device without dual-source blending");
    let transparent = SceneBackground::for_window(OpaqueColor::WHITE, true);
    let frames = two_frames(
        &renderer,
        transparent,
        &[
            (square(), Paint::fill(Color::RED)),
            (kept(), Paint::fill(Color::GREEN)),
        ],
        &[],
    );
    assert_eq!(
        px(&frames.full, 2, 2),
        [0; 4],
        "the full clear writes alpha 0"
    );
    assert_eq!(
        px(&frames.full, 12, 12),
        [255, 0, 0, 255],
        "the square is drawn"
    );
    for (x, y) in [(8, 8), (12, 12), (19, 19)] {
        assert_eq!(
            px(&frames.partial, x, y),
            [0; 4],
            "the damage clear writes alpha 0 over the square at ({x}, {y})"
        );
    }
    assert_eq!(
        px(&frames.partial, 26, 26),
        px(&frames.full, 26, 26),
        "outside the damage is kept"
    );
    assert_eq!(px(&frames.partial, 26, 26)[3], 255);
}

/// An opaque mid-tone background, as a dark theme hands the window, clears a
/// partial frame's damage to the texels the full clear writes: the damage
/// clear's uniform and shader carry the colour as the clear load does.
#[test]
fn a_mid_tone_background_clears_a_partial_frame_as_the_full_frame_does() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let surface = OpaqueColor::try_new(Color::rgb(0x1C, 0x1B, 0x1F)).expect("opaque");
    let frames = two_frames(
        &renderer,
        SceneBackground::Opaque(surface),
        &[(square(), Paint::fill(Color::RED))],
        &[],
    );
    let cleared = px(&frames.full, 2, 2);
    assert_eq!(cleared[3], 255);
    assert!(
        cleared[..3]
            .iter()
            .zip([0x1C, 0x1B, 0x1F])
            .all(|(read, set)| read.abs_diff(set) <= 1),
        "the full clear writes the colour: {cleared:?}"
    );
    for (x, y) in [(8, 8), (12, 12), (19, 19)] {
        assert_eq!(
            px(&frames.partial, x, y),
            cleared,
            "the damage clear writes the full clear's texels at ({x}, {y})"
        );
    }
}

/// A partial frame's first draw that reads the destination, a blend mode no
/// fixed-function blend folds, reads the damage cleared to the background,
/// not the retained square: over transparent, `Difference` leaves its source.
#[test]
fn a_destination_reading_first_draw_sees_the_damage_cleared() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let transparent = SceneBackground::for_window(OpaqueColor::WHITE, true);
    let frames = two_frames(
        &renderer,
        transparent,
        &[(square(), Paint::fill(Color::RED))],
        &[(
            square(),
            Paint::fill(Color::BLUE).with_blend_mode(BlendMode::Difference),
        )],
    );
    assert_eq!(px(&frames.full, 12, 12), [255, 0, 0, 255]);
    assert_eq!(
        px(&frames.partial, 12, 12),
        [0, 0, 255, 255],
        "the blend reads the cleared damage, not the red square"
    );
}

/// An opaque black background reads black where nothing is drawn, and an
/// offscreen render of a scene that names no background still reads white.
#[test]
fn opaque_background_and_headless_default() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let mut owner = SceneOwner::new();
    let black = version(&mut owner, &[], SceneBackground::Opaque(OpaqueColor::BLACK));
    let pixels = renderer
        .render_scene(&black, (SIDE, SIDE))
        .expect("the offscreen render");
    assert_eq!(px(&pixels, 4, 4), [0, 0, 0, 255]);

    let mut capture = renderer
        .retained_capture((SIDE, SIDE))
        .expect("a capture of a positive size");
    capture.mark_full_repaint();
    capture
        .render_scene(&black)
        .expect("the window frame renders");
    let pixels = capture.read_rgba().expect("readback");
    assert_eq!(
        px(&pixels, 4, 4),
        [0, 0, 0, 255],
        "a window frame reads black"
    );

    let unnamed = SceneBuilder::new().build();
    let pixels = renderer
        .render_scene(&unnamed, (SIDE, SIDE))
        .expect("the offscreen render");
    assert_eq!(px(&pixels, 4, 4), [255; 4], "the default stays white");
}
