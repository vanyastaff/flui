//! A display list or an effect layer whose recording meets a fault of its
//! own is left out of its frame, on the GPU (ADR-0463): the frame presents,
//! its siblings draw where they stand, and the frame's report counts what
//! it left out and names the first.

use flui_foundation::geometry::{Matrix4, Offset, Point, Rect};
use flui_foundation::{LayerFault, LeftOut};
use flui_layer::{
    BackdropFilterLayer, Layer, LayerTree, OffsetLayer, PictureLayer, Scene, SceneBuilder,
    TransformLayer,
};
use flui_painting::{
    Canvas, DisplayList,
    paint::{
        BlendMode, FilterLength, FilterQuality, ImageFilter, ImageSampling, ImageTransform, Paint,
        Shader, TextureId, TileMode,
    },
    styling::Color,
};

use crate::frame::region_cost::RegionShape;
use crate::tests::retained_capture::RetainedCapture;

const SIDE: u32 = 64;
const BLACK: [u8; 4] = [0, 0, 0, 255];
const GREEN: [u8; 4] = [0, 255, 0, 255];
/// Where the faulting list is drawn.
const AT: Offset<f64> = Offset::new(4.0, 4.0);

fn rect_list(rect: Rect<f64>, color: Color) -> DisplayList {
    let mut canvas = Canvas::new();
    canvas.draw_rect(rect, &Paint::fill(color).with_anti_alias(false));
    canvas.finish()
}

fn paint_text(canvas: &mut Canvas, word: &str, at: Offset<f64>) {
    use flui_foundation::TextDirection;
    use flui_painting::TextPainter;
    use flui_painting::typography::{TextSpan, TextStyle};

    let mut painter = TextPainter::new()
        .with_text(
            TextSpan::new(word.to_owned())
                .with_style(TextStyle::new().with_font_size(12.0).with_color(Color::RED)),
        )
        .with_text_direction(TextDirection::Ltr);
    painter
        .layout(
            &mut flui_painting::TextContext::new(&flui_painting::FontCollection::new()),
            0.0,
            64.0,
        )
        .expect("the fixture's text lays out");
    painter.paint(canvas, at);
}

/// A list that draws a rect, a circle and glyphs, then meets a fault of
/// `kind`, then draws one more rect.
fn faulting_list(kind: LayerFault) -> DisplayList {
    let mut canvas = Canvas::new();
    let red = Paint::fill(Color::RED).with_anti_alias(false);
    canvas.draw_rect(Rect::from_xywh(0.0, 0.0, 24.0, 24.0), &red);
    canvas.draw_circle(Point::new(12.0, 36.0), 6.0, &red);
    paint_text(&mut canvas, "Ag", Offset::new(28.0, 0.0));
    match kind {
        LayerFault::Geometry => {
            let mut paint = Paint::fill(Color::WHITE).with_anti_alias(false);
            paint.shader = Some(Shader::radial_gradient(
                Offset::new(16.0, 16.0),
                1e100,
                [Color::RED, Color::BLUE],
                TileMode::Clamp,
                None,
                None,
            ));
            canvas.draw_rect(Rect::from_xywh(0.0, 0.0, 32.0, 32.0), &paint);
        }
        LayerFault::External => canvas.draw_texture(
            TextureId::new(99_999),
            Rect::from_xywh(0.0, 0.0, 32.0, 32.0),
            None,
            FilterQuality::None,
            1.0,
        ),
        _ => unreachable!("BUG: a list fixture names a kind a list can raise"),
    }
    canvas.draw_rect(Rect::from_xywh(0.0, 44.0, 8.0, 8.0), &red);
    canvas.finish()
}

/// The whole device pixels `local` covers drawn at `at`, cut by the surface.
fn covered(local: Rect<f64>, at: Offset<f64>) -> Rect<i32> {
    let edge = |value: f64, round: fn(f64) -> f64| round(value).clamp(0.0, f64::from(SIDE)) as i32;
    Rect::from_min_max(
        Point::new(
            edge(local.left() + at.dx, f64::floor),
            edge(local.top() + at.dy, f64::floor),
        ),
        Point::new(
            edge(local.right() + at.dx, f64::ceil),
            edge(local.bottom() + at.dy, f64::ceil),
        ),
    )
}

fn px(pixels: &[u8], x: u32, y: u32) -> [u8; 4] {
    let at = ((y * SIDE + x) * 4) as usize;
    [pixels[at], pixels[at + 1], pixels[at + 2], pixels[at + 3]]
}

fn capture() -> Option<RetainedCapture> {
    let renderer = crate::tests::support::renderer_or_skip()?;
    let mut capture = renderer.retained_capture((SIDE, SIDE)).expect("capture");
    capture.mark_full_repaint();
    Some(capture)
}

/// A black backdrop, `faulting` at [`AT`], and a green sibling over the
/// bottom-right quarter after it.
fn scene_around(faulting: impl FnOnce(&mut SceneBuilder)) -> Scene {
    let mut builder = SceneBuilder::new();
    builder.add_picture(rect_list(
        Rect::from_xywh(0.0, 0.0, f64::from(SIDE), f64::from(SIDE)),
        Color::BLACK,
    ));
    faulting(&mut builder);
    builder.add_picture(rect_list(
        Rect::from_xywh(40.0, 40.0, 24.0, 24.0),
        Color::GREEN,
    ));
    builder.build()
}

/// What the last frame of `capture` left out: its count and its first.
fn left_out_of(capture: &RetainedCapture) -> (u64, Option<LeftOut>) {
    let counters = capture.counters();
    (counters.chunks_left_out, counters.first_left_out)
}

/// A list that faults after it drew a rect, a circle and glyphs is left out
/// whole, for each kind a list can raise: nothing of it is drawn, the
/// sibling after it draws at its own position, the frame presents, and the
/// report counts one list left out and names its kind and the device pixels
/// it would have covered. The next frame without the fault reports nothing
/// left out: the count keeps no state across frames.
///
/// Red-check: let `ChunkScope::finish` skip the rewind and the list's rect
/// draws; let the budget latch the fault and the frame fails.
/// ```diff
/// src/painter/chunk_scope.rs
/// -            painter.rewind_to(&entry);
/// ```
/// ```diff
/// src/record/budget.rs
/// -        self.faults = FaultSlot::Open;
/// ```
#[test]
fn a_list_that_faults_is_left_out_and_its_sibling_draws_at_its_position() {
    for kind in [LayerFault::Geometry, LayerFault::External] {
        let Some(mut capture) = capture() else {
            return;
        };
        let list = faulting_list(kind);
        let bounds = list.bounds().expect("the list draws");
        let scene = scene_around(|builder| {
            builder.push_offset(AT);
            builder.add_picture(list);
            builder.pop();
        });
        capture
            .render_scene(&scene)
            .unwrap_or_else(|error| panic!("{kind:?}: the frame presents: {error:?}"));
        let pixels = capture.read_rgba().expect("readback");
        for (x, y) in [(12, 12), (16, 40), (8, 52)] {
            assert_eq!(px(&pixels, x, y), BLACK, "{kind:?}: ({x}, {y}) left out");
        }
        assert_eq!(
            px(&pixels, 41, 41),
            GREEN,
            "{kind:?}: the sibling where it stands"
        );
        assert_eq!(
            left_out_of(&capture),
            (1, Some(LeftOut::new(kind, covered(bounds, AT)))),
            "{kind:?}"
        );

        capture.mark_full_repaint();
        capture
            .render_scene(&scene_around(|_| {}))
            .expect("the next frame presents");
        assert_eq!(left_out_of(&capture), (0, None), "{kind:?}");
    }
}

/// A picture layer of a layer tree records in a scope of its own, as a
/// scene's chunk does: a picture that faults is left out and its sibling
/// draws.
#[test]
fn a_picture_layer_that_faults_is_left_out() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    for kind in [LayerFault::Geometry, LayerFault::External] {
        let mut tree = LayerTree::new(Layer::from(OffsetLayer::zero()));
        tree.push_child(
            tree.root(),
            Layer::from(PictureLayer::new(rect_list(
                Rect::from_xywh(0.0, 0.0, 64.0, 64.0),
                Color::BLACK,
            ))),
        );
        let moved = tree.push_child(tree.root(), Layer::from(OffsetLayer::new(AT)));
        tree.push_child(moved, Layer::from(PictureLayer::new(faulting_list(kind))));
        tree.push_child(
            tree.root(),
            Layer::from(PictureLayer::new(rect_list(
                Rect::from_xywh(40.0, 40.0, 24.0, 24.0),
                Color::GREEN,
            ))),
        );
        let pixels = renderer
            .render_layer_tree(&tree, (SIDE, SIDE))
            .unwrap_or_else(|error| panic!("{kind:?}: the frame presents: {error:?}"));
        assert_eq!(px(&pixels, 12, 12), BLACK, "{kind:?}");
        assert_eq!(px(&pixels, 41, 41), GREEN, "{kind:?}");
    }
}

/// An effect layer whose own input is refused is refused where the walk
/// enters it: its subtree is not entered, nothing it would have opened
/// stays open, its parent and its sibling draw, and it is counted with its
/// kind.
///
/// Red-check: answer `Step::Descend` for a refused entry and the red child
/// draws; skip the entry scope's rewind and the transform's save stays open.
/// ```diff
/// src/layers/recorder.rs
///             self.leave_out(site, kind, local);
/// -            return Step::SkipSubtree;
/// +            return Step::Descend;
/// ```
/// ```diff
/// src/painter/chunk_scope.rs
/// -            painter.rewind_to(&entry);
/// ```
#[test]
fn an_effect_whose_input_is_refused_is_not_entered() {
    let nan = Matrix4::translation(f64::NAN, 0.0, 0.0);
    let cases: [(&str, Layer, LayerFault); 3] = [
        (
            "non-finite transform",
            Layer::from(TransformLayer::at_rest(nan)),
            LayerFault::Geometry,
        ),
        (
            "image filter lengths past the finite range",
            Layer::from(flui_layer::ImageFilterLayer::new(ImageFilter::Compose(
                vec![
                    ImageFilter::Transform {
                        transform: ImageTransform::try_new(1e150, 0.0, 0.0, 1e150, 0.0, 0.0)
                            .expect("a finite transform"),
                        sampling: ImageSampling::Linear,
                    };
                    3
                ],
            ))),
            LayerFault::Geometry,
        ),
        (
            "backdrop chain past its step bound",
            Layer::from(BackdropFilterLayer::new(
                ImageFilter::Compose(vec![
                    ImageFilter::blur(FilterLength::new(1.0));
                    crate::record::filter_chain::MAX_STEPS + 1
                ]),
                BlendMode::SrcOver,
                Rect::from_xywh(0.0, 0.0, 32.0, 32.0),
            )),
            LayerFault::Backdrop,
        ),
    ];
    for (case, effect, kind) in cases {
        let Some(mut capture) = capture() else {
            return;
        };
        let scene = scene_around(|builder| {
            builder.push(effect);
            builder.add_picture(rect_list(Rect::from_xywh(0.0, 0.0, 32.0, 32.0), Color::RED));
            builder.pop();
        });
        capture
            .render_scene(&scene)
            .unwrap_or_else(|error| panic!("{case}: the frame presents: {error:?}"));
        let pixels = capture.read_rgba().expect("readback");
        assert_eq!(
            px(&pixels, 16, 16),
            BLACK,
            "{case}: the subtree is not entered"
        );
        assert_eq!(px(&pixels, 41, 41), GREEN, "{case}: the sibling draws");
        let (count, first) = left_out_of(&capture);
        assert_eq!(count, 1, "{case}");
        assert_eq!(first.map(|left| left.kind), Some(kind), "{case}");
    }
}

/// A full frame is culled by the surface as a partial frame is by its
/// damage: a list wholly outside the window is not recorded.
///
/// Red-check: walk a full frame with no cull and the list outside records.
/// ```diff
/// src/layers/recorder.rs
/// -        None => Some(cull.unwrap_or_else(|| backend.painter().viewport_bounds())),
/// +        None => cull,
/// ```
#[test]
fn a_full_frame_does_not_enter_a_node_outside_the_window() {
    let Some(mut capture) = capture() else {
        return;
    };
    let scene = scene_around(|builder| {
        builder.push_offset(Offset::new(1000.0, 0.0));
        builder.add_picture(rect_list(Rect::from_xywh(0.0, 0.0, 8.0, 8.0), Color::RED));
        builder.pop();
    });
    capture.render_scene(&scene).expect("the frame presents");
    let counters = capture.counters();
    assert_eq!(
        counters.chunks_recorded, 2,
        "the backdrop and the sibling alone"
    );
    assert!(
        counters.cull_tests >= 3,
        "every chunk is asked: {counters:?}"
    );
}

/// A partial frame whose two damage rects both reach one faulting list
/// leaves it out once: the count is one, and the region named is the union
/// of what each pass left out of it.
///
/// Red-check: count each pass's leave-out, and the frame reports two; keep
/// the first pass's region alone, and it stops at the first rect.
/// ```diff
/// src/layers/recorder.rs
/// -        if site.is_none_or(|at| self.sites.insert(at)) {
/// +        if true {
/// ```
/// ```diff
/// src/layers/recorder.rs
/// -                left_out.bounds = union_of_pixels(left_out.bounds, bounds());
/// ```
#[test]
fn a_list_two_damage_rects_reach_is_left_out_once() {
    let Some(mut capture) = capture() else {
        return;
    };
    // A list over the whole frame, its corners drawn, then a texture fault.
    let mut canvas = Canvas::new();
    let red = Paint::fill(Color::RED).with_anti_alias(false);
    canvas.draw_rect(Rect::from_xywh(0.0, 0.0, 8.0, 8.0), &red);
    canvas.draw_rect(Rect::from_xywh(56.0, 56.0, 8.0, 8.0), &red);
    canvas.draw_texture(
        TextureId::new(99_999),
        Rect::from_xywh(0.0, 0.0, 8.0, 8.0),
        None,
        FilterQuality::None,
        1.0,
    );
    let list = canvas.finish();
    let scene = scene_around(|builder| {
        builder.add_picture(list);
    });
    capture
        .render_scene(&scene)
        .expect("the full frame presents");
    // The frame after the first keeps the retained target: the next can be
    // partial.
    capture.mark_dirty(Rect::from_ltrb(0.0, 0.0, 1.0, 1.0));
    capture
        .render_scene(&scene)
        .expect("the retained frame presents");
    // A pass for each corner, whatever their box would cost.
    capture.pin_region_shape(Some(RegionShape::Rects));
    capture.mark_dirty(Rect::from_xywh(0.0, 0.0, 8.0, 8.0));
    capture.mark_dirty(Rect::from_xywh(56.0, 56.0, 8.0, 8.0));
    capture
        .render_scene(&scene)
        .expect("the partial frame presents");
    let counters = capture.counters();
    assert_eq!(counters.region_passes, 2, "precondition: one pass per rect");
    assert_eq!(counters.chunks_left_out, 1, "one list, however many passes");
    let first = counters.first_left_out.expect("the list is named");
    assert_eq!(first.kind, LayerFault::External);
    assert!(
        first.bounds.top() <= 0 && first.bounds.bottom() >= 64,
        "both passes' shares: {first:?}"
    );
}

/// A list that faulted records nothing more: a command after the fault that
/// would fail the frame (a clip path past the command allowance, a limit the
/// frame owns) is never reached, and the frame presents with the list left
/// out.
///
/// Red-check: drop the `break` after a fault in `dispatch_commands`, and the
/// clip path fails the frame.
/// ```diff
/// src/layers/routing.rs
/// -        if dispatcher.painter().scope_faulted() {
/// -            break;
/// -        }
/// ```
#[test]
fn a_list_records_nothing_after_its_fault() {
    use flui_painting::paint::Path;

    let Some(mut capture) = capture() else {
        return;
    };
    let mut canvas = Canvas::new();
    canvas.draw_texture(
        TextureId::new(99_999),
        Rect::from_xywh(0.0, 0.0, 32.0, 32.0),
        None,
        FilterQuality::None,
        1.0,
    );
    let mut path = Path::new();
    path.move_to(Point::new(0.0, 0.0));
    for step in 0..=crate::record::clip_chain::MAX_PATH_COMMANDS {
        path.line_to(Point::new((step % 32) as f64, (step % 7) as f64));
    }
    canvas.clip_path(&path);
    canvas.draw_rect(
        Rect::from_xywh(0.0, 0.0, 32.0, 32.0),
        &Paint::fill(Color::RED).with_anti_alias(false),
    );
    let list = canvas.finish();
    let scene = scene_around(|builder| {
        builder.add_picture(list);
    });
    capture
        .render_scene(&scene)
        .expect("the clip path after the fault is never recorded");
    let pixels = capture.read_rgba().expect("readback");
    assert_eq!(px(&pixels, 16, 16), BLACK);
    assert_eq!(px(&pixels, 41, 41), GREEN);
    assert_eq!(left_out_of(&capture).0, 1, "the list is left out");
}

/// The frame content path the headless capture and a window's present share
/// warns once for a frame that left anything out, and says nothing for one
/// that did not.
///
/// Red-check: drop `report_left_out` from `record_frame_content`, and no
/// warning is counted.
/// ```diff
/// src/frame/protocol.rs
/// -    crate::layers::recorder::report_left_out(&recorded);
/// ```
#[test]
fn a_frame_that_left_a_list_out_warns_once() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    let Some(mut capture) = capture() else {
        return;
    };
    let warnings = Arc::new(AtomicUsize::new(0));
    let subscriber =
        crate::tests::support::EventCounter::new("frame_left_out", Arc::clone(&warnings));
    tracing::subscriber::with_default(subscriber, || {
        let scene = scene_around(|builder| {
            builder.add_picture(faulting_list(LayerFault::External));
            builder.add_picture(faulting_list(LayerFault::Geometry));
        });
        capture.render_scene(&scene).expect("the frame presents");
        assert_eq!(left_out_of(&capture).0, 2);
        assert_eq!(warnings.load(Ordering::Relaxed), 1, "one warning a frame");
        capture.mark_full_repaint();
        capture
            .render_scene(&scene_around(|_| {}))
            .expect("the next frame presents");
        assert_eq!(warnings.load(Ordering::Relaxed), 1, "none without a fault");
    });
}

/// Registering an external texture that an earlier frame left out marks that
/// chunk's bounds owed on the slot's `DamageTracker` so the next frame redraws
/// the previously blank region with no scene change, and never loops
/// (ADR-0463 §3).
///
/// Red-check: queue no damage in `promote_owed_on_register`, and the frame
/// after registering answers `NoDamage` while the region stays black.
/// ```diff
/// src/resources/external_textures.rs
/// -                push_bounded_damage(self.ready_damage.entry(slot).or_default(), bounds);
/// ```
#[test]
fn registering_a_missing_external_texture_redraws_its_owed_bounds() {
    use crate::executor::PresentOutcome;
    use crate::frame::damage::FramePlan;

    let Some(mut capture) = capture() else {
        return;
    };
    capture.require_intermediate();
    let missing_id = TextureId::new(77_001);
    let mut canvas = Canvas::new();
    canvas.draw_texture(
        missing_id,
        Rect::from_xywh(8.0, 8.0, 24.0, 24.0),
        None,
        FilterQuality::None,
        1.0,
    );
    let scene = scene_around(|builder| {
        builder.add_picture(canvas.finish());
    });
    assert_eq!(
        capture
            .render_scene(&scene)
            .expect("frame 1 presents with missing texture left out"),
        PresentOutcome::Presented
    );
    let pixels = capture.read_rgba().expect("readback 1");
    assert_eq!(
        px(&pixels, 16, 16),
        BLACK,
        "missing texture region is blank"
    );
    assert_eq!(px(&pixels, 41, 41), GREEN, "sibling draws");
    let (count, first) = left_out_of(&capture);
    assert_eq!(count, 1);
    assert_eq!(first.map(|left| left.kind), Some(LayerFault::External));

    // Register the texture with no scene change and no manual damage mark.
    capture.set_solid_texture(missing_id, [255, 0, 0, 255]);
    assert_eq!(
        capture
            .render_scene(&scene)
            .expect("frame 2 redraws the owed bounds"),
        PresentOutcome::Presented
    );
    assert!(
        matches!(capture.last_plan(), Some(FramePlan::RetainedPartial(_))),
        "only the owed bounds repaint: {:?}",
        capture.last_plan()
    );
    assert_eq!(left_out_of(&capture).0, 0, "no longer left out");
    let pixels = capture.read_rgba().expect("readback 2");
    assert_eq!(px(&pixels, 16, 16), [255, 0, 0, 255], "texture now draws");
    assert_eq!(px(&pixels, 41, 41), GREEN, "sibling kept");

    // A third frame with nothing changed skips (no repaint loop).
    assert_eq!(
        capture
            .render_scene(&scene)
            .expect("frame 3 skips when clean"),
        PresentOutcome::NoDamage
    );
}
