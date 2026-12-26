//! The page of a popup is on a surface of its own, which holds it alone, and the window's pixels
//! hold none of it
//! (ADR-0536 §5).

use std::sync::Arc;

use flui_foundation::geometry::{DevicePixelRatio, Matrix4, Point, Rect};
use flui_foundation::{IdMint, PopupId, RenderId};
use flui_layer::{
    BoundaryContent, Chunk, DamageRect, DamageRegion, FullReason, OpacityLayer, PopupLayer,
    PopupView, Region, Scene, SceneOp, SceneOwner, SceneVersion, SurfaceKey, TransformLayer,
};
use flui_painting::styling::Color;
use flui_painting::{Canvas, paint::Paint};

use crate::tests::retained_capture::RetainedCapture;

const SIDE: u32 = 32;

/// The space the page is laid out in starts 3 by 2 in the window, and the page 4 by 4 in it.
const PAGE: Rect = Rect {
    min: Point::new(4.0, 4.0),
    max: Point::new(10.0, 9.0),
};

const GREEN: [u8; 4] = [0, 255, 0, 255];
const RED: [u8; 4] = [255, 0, 0, 255];
const BLUE: [u8; 4] = [0, 0, 255, 255];
const NOTHING: [u8; 4] = [0; 4];

/// A green window with the page of a popup in it, under a layer that moves and halves what it
/// shows.
struct Window {
    owner: SceneOwner,
    popup: PopupId,
}

impl Window {
    fn new() -> Self {
        Self {
            owner: SceneOwner::new(),
            popup: IdMint::new().next().expect("a fresh mint issues"),
        }
    }

    /// Publishes the window with a page of `color`.
    fn publish(&mut self, color: Color) -> SceneVersion {
        let mut writer = self.owner.writer();
        let root = writer.current().root();
        let mut content = BoundaryContent::builder();
        let mut fill = |content: &mut flui_layer::ContentBuilder, ordinal, rect, color| {
            let version = writer.next_content_version().expect("a content version");
            let mut canvas = Canvas::new();
            canvas.draw_rect(rect, &Paint::fill(color));
            content.chunk(Arc::new(Chunk::new(
                RenderId::new(1),
                ordinal,
                version,
                canvas.finish(),
            )));
        };
        let window = Rect::from_xywh(0.0, 0.0, f64::from(SIDE), f64::from(SIDE));
        fill(&mut content, 0, window, Color::GREEN);
        let moved = TransformLayer::at_rest(Matrix4::translation(3.0, 2.0, 0.0));
        content.push_effect(moved, RenderId::new(2), 0);
        content.push_effect(OpacityLayer::new(0.5), RenderId::new(3), 0);
        content.push_effect(PopupLayer::new(self.popup, PAGE), RenderId::new(4), 0);
        fill(&mut content, 1, PAGE, color);
        content.pop_effect();
        content.pop_effect();
        content.pop_effect();
        writer.push(SceneOp::Publish {
            node: root,
            content: Arc::new(content.finish()),
        });
        self.owner
            .apply(SurfaceKey {
                size: (SIDE, SIDE),
                generation: flui_foundation::SurfaceGeneration::ZERO,
            })
            .expect("the scene applies");
        self.owner.current().clone()
    }
}

/// Whether each pixel of `capture` is `inside` in `rect` and `outside` out of it.
fn holds(capture: &mut RetainedCapture, rect: Rect, inside: [u8; 4], outside: [u8; 4]) {
    let pixels = capture.read_rgba().expect("readback");
    for (at, pixel) in (0_u32..).zip(pixels.chunks(4)) {
        let (x, y) = (f64::from(at % SIDE) + 0.5, f64::from(at / SIDE) + 0.5);
        let expected = if rect.contains(Point::new(x, y)) {
            inside
        } else {
            outside
        };
        assert_eq!(pixel, expected, "at {x} {y}");
    }
}

/// A red page over a green window leaves the window green.
///
/// Two rules leave it out, and either holds alone: the walk that records a frame skips a popup, and
/// the scene gives what is under one no reach in the window. Red-check: take both out.
#[test]
fn a_popup_layer_is_left_out_of_the_window() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let version = Window::new().publish(Color::RED);
    let mut capture = renderer.retained_capture((SIDE, SIDE)).expect("capture");
    capture.apply_damage(DamageRegion::Full(FullReason::FirstFrame));
    capture
        .render_scene(&Scene::from_version(version))
        .expect("the frame renders");
    holds(&mut capture, Rect::ZERO, RED, GREEN);
}

/// The surface of a popup shows its page alone, at the surface's scale and where the surface has
/// it, and nothing around it; a page that changed is drawn again whole, whatever part of the window
/// the damage names; a popup the scene has no page of shows nothing.
///
/// Red-check: draw the page under its ancestors, clear to the window's background, or cut the
/// second frame by the window's damage.
#[test]
fn the_surface_of_a_popup_shows_its_page_alone() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let mut window = Window::new();
    let scale = DevicePixelRatio::try_new(2.0).expect("a ratio");
    let view = PopupView::new(window.popup, scale).corner(Point::new(1.0, 3.0));
    let page = Rect::from_xywh(2.0, 6.0, 12.0, 10.0);
    let mut capture = renderer.retained_capture((SIDE, SIDE)).expect("capture");
    let first = window.publish(Color::RED);
    capture.apply_damage(DamageRegion::Full(FullReason::FirstFrame));
    capture
        .render_scene(&Scene::of_popup(first, view))
        .expect("the frame renders");
    holds(&mut capture, page, RED, NOTHING);

    let second = window.publish(Color::BLUE);
    let far = DamageRect::try_covering(Rect::from_xywh(30.0, 30.0, 1.0, 1.0), (SIDE, SIDE))
        .expect("finite")
        .expect("on the surface");
    capture.apply_damage(DamageRegion::Region(Region::new(far)));
    capture
        .render_scene(&Scene::of_popup(second.clone(), view))
        .expect("the frame renders");
    holds(&mut capture, page, BLUE, NOTHING);

    let mut ids = IdMint::new();
    ids.next().expect("the id of the popup above");
    let other = PopupView::new(ids.next().expect("a second id"), scale);
    capture.apply_damage(DamageRegion::Full(FullReason::FirstFrame));
    capture
        .render_scene(&Scene::of_popup(second, other))
        .expect("the frame renders");
    holds(&mut capture, Rect::ZERO, RED, NOTHING);
}
