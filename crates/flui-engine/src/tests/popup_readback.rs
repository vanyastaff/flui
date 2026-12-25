//! The page of a popup is on a surface of its own, so the window's pixels hold none of it
//! (ADR-0536 §5).

use std::sync::Arc;

use flui_foundation::geometry::Rect;
use flui_foundation::{IdMint, RenderId};
use flui_layer::{
    BoundaryContent, Chunk, DamageRegion, FullReason, PopupLayer, Scene, SceneOp, SceneOwner,
    SurfaceKey,
};
use flui_painting::styling::Color;
use flui_painting::{Canvas, paint::Paint};

const SIDE: u32 = 32;

/// A red page over a green window leaves the window green.
///
/// Two rules leave it out, and either holds alone: the walk that records a frame skips a popup, and
/// the scene gives what is under one no reach in the window. Red-check: take both out.
#[test]
fn a_popup_layer_is_left_out_of_the_window() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let window = Rect::from_xywh(0.0, 0.0, f64::from(SIDE), f64::from(SIDE));
    let popup = IdMint::new().next().expect("a fresh mint issues");
    let mut owner = SceneOwner::new();
    let mut writer = owner.writer();
    let root = writer.current().root();
    let mut content = BoundaryContent::builder();
    let mut fill = |content: &mut flui_layer::ContentBuilder, ordinal, color| {
        let version = writer.next_content_version().expect("a content version");
        let mut canvas = Canvas::new();
        canvas.draw_rect(window, &Paint::fill(color));
        content.chunk(Arc::new(Chunk::new(
            RenderId::new(1),
            ordinal,
            version,
            canvas.finish(),
        )));
    };
    fill(&mut content, 0, Color::GREEN);
    content.push_effect(PopupLayer::new(popup, window), RenderId::new(2), 0);
    fill(&mut content, 1, Color::RED);
    content.pop_effect();
    writer.push(SceneOp::Publish {
        node: root,
        content: Arc::new(content.finish()),
    });
    owner
        .apply(SurfaceKey {
            size: (SIDE, SIDE),
            generation: flui_foundation::SurfaceGeneration::ZERO,
        })
        .expect("the scene applies");

    let mut capture = renderer.retained_capture((SIDE, SIDE)).expect("capture");
    capture.apply_damage(DamageRegion::Full(FullReason::FirstFrame));
    capture
        .render_scene(&Scene::from_version(owner.current().clone()))
        .expect("the frame renders");
    let pixels = capture.read_rgba().expect("readback");
    let drawn: std::collections::BTreeSet<&[u8]> = pixels.chunks(4).collect();
    assert_eq!(drawn.into_iter().collect::<Vec<_>>(), [[0, 255, 0, 255]]);
}
