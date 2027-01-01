//! The page of a popup is on a surface of its own, which holds it alone, and the window's pixels
//! hold none of it
//! (ADR-0536 §5).

use std::sync::Arc;
use std::time::Duration;

use flui_foundation::geometry::{DevicePixelRatio, Matrix4, Point, Rect};
use flui_foundation::{IdMint, PopupId, RenderId};
use flui_layer::{
    BoundaryContent, Chunk, ClipRectLayer, CubicBezier, CubicBezierTrack, DamageRect, DamageRegion,
    FullReason, OpacityLayer, OverPopupsLayer, PopupLayer, PopupView, Region, Scene, SceneOp,
    SceneOwner, SceneVersion, SurfaceKey, TrackTime, TransformLayer, TransformTrack,
};
use flui_painting::styling::Color;
use flui_painting::{
    Canvas,
    paint::{Clip, Paint},
};

use crate::frame::damage::FramePlan;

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
    /// The green and the page last published, each recorded once.
    ground: Option<Arc<Chunk>>,
    page: Option<(Color, Arc<Chunk>)>,
    /// What moves the page in its own space.
    moves: Option<TransformTrack>,
    /// What is drawn over the popups, in blue, under a clip to the first 14 columns.
    over: Option<Rect>,
}

impl Window {
    fn new() -> Self {
        Self {
            owner: SceneOwner::new(),
            popup: IdMint::new().next().expect("a fresh mint issues"),
            ground: None,
            page: None,
            moves: None,
            over: None,
        }
    }

    /// Publishes the window with a page of `color`, and answers what the window owes for it.
    fn publish(&mut self, color: Color) -> (SceneVersion, DamageRegion) {
        let mut writer = self.owner.writer();
        let root = writer.current().root();
        let mut content = BoundaryContent::builder();
        let mut fill = |ordinal, rect, color| {
            let version = writer.next_content_version().expect("a content version");
            let mut canvas = Canvas::new();
            canvas.draw_rect(rect, &Paint::fill(color));
            let picture = canvas.finish();
            Arc::new(Chunk::new(RenderId::new(1), ordinal, version, picture))
        };
        let window = Rect::from_xywh(0.0, 0.0, f64::from(SIDE), f64::from(SIDE));
        let ground = self
            .ground
            .get_or_insert_with(|| fill(0, window, Color::GREEN));
        content.chunk(Arc::clone(ground));
        let moved = TransformLayer::at_rest(Matrix4::translation(3.0, 2.0, 0.0));
        content.push_effect(moved, RenderId::new(2), 0);
        content.push_effect(OpacityLayer::new(0.5), RenderId::new(3), 0);
        content.push_effect(PopupLayer::new(self.popup, PAGE), RenderId::new(4), 0);
        let moves = self
            .moves
            .clone()
            .map(|track| TransformLayer::tracked(Matrix4::IDENTITY, track));
        let on_a_track = moves.is_some();
        if let Some(moves) = moves {
            content.push_effect(moves, RenderId::new(5), 0);
        }
        let page = self.page.take().filter(|(of, _)| *of == color);
        let (_, page) = self
            .page
            .insert(page.unwrap_or_else(|| (color, fill(1, PAGE, color))));
        content.chunk(Arc::clone(page));
        if on_a_track {
            content.pop_effect();
        }
        content.pop_effect();
        content.pop_effect();
        content.pop_effect();
        if let Some(over) = self.over {
            let columns = Rect::from_xywh(0.0, 0.0, 14.0, f64::from(SIDE));
            let clip = ClipRectLayer::new(columns, Clip::HardEdge);
            content.push_effect(clip, RenderId::new(6), 0);
            content.push_effect(OverPopupsLayer, RenderId::new(7), 0);
            content.chunk(fill(2, over, Color::BLUE));
            content.pop_effect();
            content.pop_effect();
        }
        writer.push(SceneOp::Publish {
            node: root,
            content: Arc::new(content.finish()),
        });
        self.owner
            .apply(SurfaceKey::new(
                (SIDE, SIDE),
                flui_foundation::SurfaceGeneration::ZERO,
            ))
            .expect("the scene applies");
        (self.owner.current().clone(), self.owner.patch_damage())
    }
}

/// Whether each pixel of `pixels` is `inside` in `rect` and `outside` out of it.
fn holds(pixels: &[u8], rect: Rect, inside: [u8; 4], outside: [u8; 4]) {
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
/// the scene gives what is under one no reach in the window: only with both gone does the page
/// show in the window.
#[test]
fn a_popup_layer_is_left_out_of_the_window() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let (version, _) = Window::new().publish(Color::RED);
    let mut capture = renderer.retained_capture((SIDE, SIDE)).expect("capture");
    capture.apply_damage(DamageRegion::Full(FullReason::FirstFrame));
    capture
        .render_scene(&Scene::from_version(version))
        .expect("the frame renders");
    let pixels = capture.read_rgba().expect("the pixels read back");
    holds(&pixels, Rect::ZERO, RED, GREEN);
}

/// The surface of a popup shows its page alone, at the surface's scale and where the surface has
/// it, and nothing around it; a popup the scene has no page of shows nothing.
///
/// A page that changed, whose window owes nothing, is drawn again, as is one shown elsewhere on the
/// surface; the same page in the same place is not.
///
/// Red-check: owe a popup what the window owes, and the page that changed keeps
/// its old colour.
/// ```diff
/// src/frame/protocol.rs
/// -        if let Some(popup) = popup {
/// -            self.include_popup(scene, popup.popup(), changed, at);
/// -            return;
/// -        }
/// -        if changed {
/// +        if popup.is_none() && changed {
/// ```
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
    let mut draw = |scene, damage| {
        capture.apply_damage(damage);
        capture.render_scene(&scene).expect("the frame renders");
        (
            capture.last_plan(),
            capture.read_rgba().expect("the pixels read back"),
        )
    };
    let (first, damage) = window.publish(Color::RED);
    let (_, pixels) = draw(Scene::of_popup(first, view), damage);
    holds(&pixels, page, RED, NOTHING);

    let (second, damage) = window.publish(Color::BLUE);
    assert_eq!(damage, DamageRegion::Unchanged, "the window owes nothing");
    let (_, pixels) = draw(Scene::of_popup(second.clone(), view), damage);
    holds(&pixels, page, BLUE, NOTHING);
    let (plan, _) = draw(Scene::of_popup(second.clone(), view), damage);
    assert_eq!(plan, Some(FramePlan::Skip), "the same page again");

    let far = DamageRect::try_covering(Rect::from_xywh(30.0, 30.0, 1.0, 1.0), (SIDE, SIDE))
        .expect("finite")
        .expect("on the surface");
    let elsewhere = DamageRegion::Region(Region::new(far));
    // The first moves the capture onto its retained image, which the second could draw a part of.
    for _ in 0..2 {
        let (plan, pixels) = draw(Scene::of_popup(second.clone(), view), elsewhere);
        assert!(
            !matches!(plan, Some(FramePlan::Skip | FramePlan::RetainedPartial(_))),
            "a region of the window is no part of the page: {plan:?}"
        );
        holds(&pixels, page, BLUE, NOTHING);
    }

    let cornered = view.corner(Point::new(0.0, 0.0));
    let (_, pixels) = draw(Scene::of_popup(second.clone(), cornered), damage);
    let at_the_corner = Rect::from_xywh(0.0, 0.0, 12.0, 10.0);
    holds(&pixels, at_the_corner, BLUE, NOTHING);

    let ids = IdMint::new();
    ids.next().expect("the id of the popup above");
    let other = PopupView::new(ids.next().expect("a second id"), scale);
    let (_, pixels) = draw(Scene::of_popup(second.clone(), other), damage);
    holds(&pixels, Rect::ZERO, RED, NOTHING);

    let (_, pixels) = draw(Scene::from_version(second), damage);
    holds(&pixels, Rect::ZERO, RED, GREEN);
}

/// A patch draws again the surfaces it changed: a window under whose popup the page changed keeps
/// its frame, and a popup keeps its own while its window changes around it.
///
/// Red-check: owe a popup a frame for each version of its scene.
/// ```diff
/// src/frame/protocol.rs
/// -        let view = popup.map(|&popup| (scene.version().popup_changed(popup.popup()), popup));
/// +        let view = popup.map(|&popup| (Some(scene.version().id()), popup));
/// ```
#[test]
fn damage_under_a_popup_counts_toward_its_surface() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let mut window = Window::new();
    let view = PopupView::new(window.popup, DevicePixelRatio::ONE);
    let mut captures =
        [(); 2].map(|()| renderer.retained_capture((SIDE, SIDE)).expect("a capture"));
    let mut skips = |(version, damage): (SceneVersion, DamageRegion)| {
        let scenes = [
            Scene::from_version(version.clone()),
            Scene::of_popup(version, view),
        ];
        let [on_window, on_popup] = &mut captures;
        // The damage of a publication is its window's.
        let owed = [damage, DamageRegion::Unchanged];
        let drawn = [
            (on_window, &scenes[0], owed[0]),
            (on_popup, &scenes[1], owed[1]),
        ];
        drawn.map(|(capture, scene, damage)| {
            capture.apply_damage(damage);
            capture.render_scene(scene).expect("the frame renders");
            capture.last_plan() == Some(FramePlan::Skip)
        })
    };
    assert_eq!(skips(window.publish(Color::RED)), [false, false], "first");
    assert_eq!(skips(window.publish(Color::BLUE)), [true, false], "a page");
    window.ground = None;
    assert_eq!(
        skips(window.publish(Color::BLUE)),
        [false, true],
        "the ground"
    );
}

/// A page that moves by a track is drawn at each time of it, and not again once it rests.
///
/// Red-check: owe a popup nothing for the time its last frame was drawn at, or a
/// frame for any other time.
/// ```diff
/// src/frame/protocol.rs
/// -        let moved = || scene.version().popup_moved(popup, from, at);
/// +        let moved = || false;
/// ```
/// ```diff
/// src/frame/protocol.rs
/// -        let moved = || scene.version().popup_moved(popup, from, at);
/// +        let moved = || from != at;
/// ```
#[test]
fn a_page_on_a_track_is_drawn_as_it_moves() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let start = TrackTime::from_nanos(5_000_000);
    let whole = Duration::from_millis(100);
    let slide = |to| {
        CubicBezierTrack::try_new(CubicBezier::EASE_IN_OUT, start, whole, 0.0, to)
            .expect("a curve track")
            .into()
    };
    let mut window = Window::new();
    window.moves = Some(TransformTrack::translation(slide(10.0), slide(0.0)));
    let (version, damage) = window.publish(Color::RED);
    let view = PopupView::new(window.popup, DevicePixelRatio::ONE);
    let mut capture = renderer.retained_capture((SIDE, SIDE)).expect("capture");
    capture.apply_damage(damage);
    for (at, x) in [(start, 0.0), (start.saturating_add(whole), 10.0)] {
        capture.painter_mut().sample_tracks_at(at);
        capture
            .render_scene(&Scene::of_popup(version.clone(), view))
            .expect("the frame renders");
        let pixels = capture.read_rgba().expect("the pixels read back");
        holds(&pixels, Rect::from_xywh(x, 0.0, 6.0, 5.0), RED, NOTHING);
    }
    capture
        .painter_mut()
        .sample_tracks_at(start.saturating_add(whole * 2));
    capture
        .render_scene(&Scene::of_popup(version, view))
        .expect("the frame renders");
    assert_eq!(capture.last_plan(), Some(FramePlan::Skip), "at rest");
}

/// What is drawn over the popups of a window is on the surface of one over its page, at its place
/// in the window, cut to the page and by nothing above it, and in the window too.
///
/// Red-check: leave out `Recorder::record_over_page`, its clip, or the corner of
/// the surface; draw it under the page.
/// ```diff
/// src/layers/recorder.rs
/// -        recorder.record_over_page(scene, view, *page, &mut scratch);
/// ```
/// ```diff
/// src/layers/recorder.rs
/// -                Layer::from(ClipRectLayer::new(shown, Clip::HardEdge)),
/// +                Layer::from(ClipRectLayer::new(shown, Clip::None)),
/// ```
/// ```diff
/// src/layers/recorder.rs
/// -                Layer::from(TransformLayer::at_rest(view.page_to_surface() * to_page)),
/// +                Layer::from(TransformLayer::at_rest(to_page)),
/// ```
/// ```diff
/// src/layers/recorder.rs
/// -    if let Some((_, placed, _)) = &page {
/// -        recorder.backend.enter_layer(placed);
/// +    if let (Some(view), Some((_, placed, page))) = (popup, &page) {
/// +        recorder.record_over_page(scene, view, *page, &mut scratch);
/// +        recorder.backend.enter_layer(placed);
///      }
/// @@
///      if let (Some(view), Some((_, _, page))) = (popup, &page) {
/// -        recorder.record_over_page(scene, view, *page, &mut scratch);
/// ```
#[test]
fn what_is_over_a_popup_is_drawn_on_its_page() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let mut window = Window::new();
    // The page is laid out from (3, 2) of the window: this is over its last 4 columns and its
    // first 3 rows, and past it on both sides.
    window.over = Some(Rect::from_xywh(9.0, 3.0, 12.0, 6.0));
    let view = PopupView::new(window.popup, DevicePixelRatio::ONE).corner(Point::new(1.0, 3.0));
    let (version, damage) = window.publish(Color::RED);
    let mut capture = renderer.retained_capture((SIDE, SIDE)).expect("capture");
    let mut draw = |scene| {
        capture.apply_damage(damage);
        capture.render_scene(&scene).expect("the frame renders");
        capture.read_rgba().expect("the pixels read back")
    };
    let color = |pixels: &[u8], x: u32, y: u32| {
        let at = ((y * SIDE + x) * 4) as usize;
        pixels[at..at + 4].to_vec()
    };

    // The page is at (7, 6) of the window and at (1, 3) of the surface, 6 by 5.
    let pixels = draw(Scene::of_popup(version.clone(), view));
    for (x, y, expected) in [
        (1, 3, RED),
        (2, 3, RED),
        (3, 3, BLUE),
        (6, 5, BLUE),
        (6, 6, RED),
        (7, 4, NOTHING),
        (4, 2, NOTHING),
    ] {
        assert_eq!(color(&pixels, x, y), expected, "{x} {y} of the page");
    }

    // In the window a clip above it leaves its first 5 columns.
    let pixels = draw(Scene::from_version(version));
    holds(&pixels, Rect::from_xywh(9.0, 3.0, 5.0, 6.0), BLUE, GREEN);
}

/// On a surface of two pixels to one, whose page stands in from its corner, what is over the popup
/// keeps to the page.
///
/// Red-check: leave the scale out of the corner in `PopupView::page_to_surface`.
/// ```diff
/// /crates/flui-layer/src/scene/view.rs
/// -        Matrix4::translation(left, top, 0.0)
/// +        Matrix4::translation(left / self.scale.get(), top / self.scale.get(), 0.0)
/// ```
#[test]
fn what_is_over_a_popup_keeps_to_a_page_in_from_the_corner() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let mut window = Window::new();
    window.over = Some(Rect::from_xywh(0.0, 0.0, 9.0, 8.0));
    let scale = DevicePixelRatio::try_new(2.0).expect("a ratio");
    let view = PopupView::new(window.popup, scale).corner(Point::new(1.0, 3.0));
    let (version, damage) = window.publish(Color::RED);
    let mut capture = renderer.retained_capture((SIDE, SIDE)).expect("capture");
    capture.apply_damage(damage);
    capture
        .render_scene(&Scene::of_popup(version, view))
        .expect("the frame renders");
    let pixels = capture.read_rgba().expect("the pixels read back");
    // The scene is in device pixels: the page is at (7, 6) of it, and at (2, 6) of the surface.
    let page = Rect::from_xywh(2.0, 6.0, 12.0, 10.0);
    let over = Rect::from_xywh(2.0, 6.0, 2.0, 2.0);
    for (at, pixel) in (0_u32..).zip(pixels.chunks(4)) {
        let (x, y) = (f64::from(at % SIDE) + 0.5, f64::from(at / SIDE) + 0.5);
        let expected = match Point::new(x, y) {
            at if over.contains(at) => BLUE,
            at if page.contains(at) => RED,
            _ => NOTHING,
        };
        assert_eq!(pixel, expected, "at {x} {y}");
    }
}
