//! What a frame clears to (ADR-0469 §2): the scene's background, read back
//! from a window's full and partial frames and from an offscreen render.

use std::sync::Arc;

use flui_foundation::{RenderId, SurfaceGeneration, geometry::Rect};
use flui_layer::{
    BoundaryContent, Chunk, Scene, SceneBackground, SceneBuilder, SceneOp, SceneOwner,
};
use flui_painting::{
    Canvas,
    paint::Paint,
    styling::{Color, OpaqueColor},
};

use crate::frame::damage::FramePlan;

const SIDE: u32 = 32;

/// A version of `owner` whose root draws `square` in red, when given, over
/// `background`.
fn version(
    owner: &mut SceneOwner,
    square: Option<Rect<f64>>,
    background: SceneBackground,
) -> Scene {
    {
        let mut writer = owner.writer();
        writer.set_background(background);
        let mut canvas = Canvas::new();
        if let Some(square) = square {
            canvas.draw_rect(square, &Paint::fill(Color::RED));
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

/// A transparent background reads alpha 0 where nothing is drawn, on a full
/// frame and inside a partial frame's damage that held opaque content the
/// frame before, on a device without dual-source blending: the damage clear
/// writes with blending off instead of filling over the retained pixels.
#[test]
fn transparent_background_clears_alpha_zero_on_full_and_partial_frames() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let renderer = pollster::block_on(renderer.without_dual_source_blending())
        .expect("a device without dual-source blending");
    let transparent = SceneBackground::for_window(OpaqueColor::WHITE, true);
    let square = Rect::from_xywh(8.0, 8.0, 12.0, 12.0);
    let mut owner = SceneOwner::new();
    let drawn = version(&mut owner, Some(square), transparent);

    let mut capture = renderer
        .retained_capture((SIDE, SIDE))
        .expect("a capture of a positive size");
    capture.mark_full_repaint();
    capture
        .render_scene(&drawn)
        .expect("the full frame renders");
    let pixels = capture.read_rgba().expect("readback");
    assert_eq!(px(&pixels, 2, 2), [0; 4], "the full clear writes alpha 0");
    assert_eq!(px(&pixels, 12, 12), [255, 0, 0, 255], "the square is drawn");

    // Into the retained target, so the next frame can be partial.
    capture.mark_dirty(Rect::from_ltrb(0.0, 0.0, 1.0, 1.0));
    capture.render_scene(&drawn).expect("the warm-up renders");
    assert_eq!(capture.last_plan(), Some(FramePlan::RetainedFull));

    let cleared = version(&mut owner, None, transparent);
    capture.mark_dirty(square);
    capture
        .render_scene(&cleared)
        .expect("the partial frame renders");
    assert!(
        matches!(capture.last_plan(), Some(FramePlan::RetainedPartial(_))),
        "the frame is partial: {:?}",
        capture.last_plan()
    );
    let pixels = capture.read_rgba().expect("readback");
    for (x, y) in [(8, 8), (12, 12), (19, 19)] {
        assert_eq!(
            px(&pixels, x, y),
            [0; 4],
            "the damage clear writes alpha 0 over the square at ({x}, {y})"
        );
    }
    assert_eq!(px(&pixels, 2, 2), [0; 4], "outside the damage is kept");
}

/// An opaque black background reads black where nothing is drawn, and an
/// offscreen render of a scene that names no background still reads white.
#[test]
fn opaque_background_and_headless_default() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let mut owner = SceneOwner::new();
    let black = version(
        &mut owner,
        None,
        SceneBackground::Opaque(OpaqueColor::BLACK),
    );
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
