//! A moving scene drawn tick by tick over its retained image (ADR-0530): each tick redraws
//! where its tracks had a layer and where they have it, and leaves the picture a full frame of
//! the same time draws.

use std::sync::Arc;
use std::time::Duration;

use flui_foundation::RenderId;
use flui_foundation::geometry::{
    Corners, DevicePixelRatio, Edges, Matrix4, Offset, Point, RRect, RSuperellipse, Rect,
};
use flui_layer::{
    BackdropFilterLayer, BlurTrack, BoundaryContent, Chunk, ClipMotion, ClipRRectLayer,
    ClipSuperellipseLayer, ClipTrack, ColorFilterLayer, ColorTrack, ContentBuilder, CubicBezier,
    CubicBezierTrack, DamageRegion, DecorationTrack, EffectLayer, FullReason, ImageFilterLayer,
    LayerClip, LayerFilter, LensTrack, LineFigure, LineTrack, LitLine, LitPart, MeshMotionLayer,
    MeshTrack, MotionTrack, OpacityLayer, PhaseKeys, PhaseLeg, PictureMotionLayer, RepeatTrack,
    RoundedShape, Scene, SceneNodeId, SceneOp, SceneOwner, SceneWriter, Spring, SpringTrack,
    SurfaceKey, TrackTime, TransformLayer, TransformTrack,
};
use flui_painting::paint::{
    BlendMode, Clip, FilterLength, GlassLens, ImageFilter, Paint, TileMode,
};
use flui_painting::typography::{TextSpan, TextStyle};
use flui_painting::{
    Canvas,
    styling::{
        Border, BorderRadius, BorderRadiusExt, BorderSide, BorderStyle, BoxDecoration, BoxShadow,
        Color, DecorationPaintOptions, Gradient, LinearGradient, MeshGradient,
    },
};

use crate::frame::damage::FramePlan;
use crate::tests::retained_capture::RetainedCapture;
use crate::tests::support::shaped_paragraph;
use crate::tests::text_stripes_readback::roboto;

/// Wide enough that a pass for each place costs less than one over all of them
/// (`region_cost`): the ground between two places is then not drawn again, and a place left out shows.
const SIDE: u32 = 1000;
const SURFACE: SurfaceKey = SurfaceKey::new((SIDE, SIDE), flui_foundation::SurfaceGeneration::ZERO);
const START: TrackTime = TrackTime::from_nanos(5_000_000);

fn after(millis: u64) -> TrackTime {
    START.saturating_add(Duration::from_millis(millis))
}

fn curve(from: f64, to: f64) -> MotionTrack {
    let whole = Duration::from_millis(100);
    CubicBezierTrack::try_new(CubicBezier::EASE_IN_OUT, START, whole, from, to)
        .expect("a curve track")
        .into()
}

/// A slide that swings past its rest.
fn spring(from: f64) -> MotionTrack {
    sprung(from, 0.5)
}

fn sprung(from: f64, near: f64) -> MotionTrack {
    let spring = Spring::try_with_damping_ratio(1.0, 2_500.0, 0.4).expect("a spring");
    SpringTrack::try_new(spring, START, from, 0.0, near)
        .expect("a spring track")
        .into()
}

fn slide(x: MotionTrack, y: MotionTrack, base: Matrix4) -> EffectLayer {
    EffectLayer::from(TransformLayer::tracked(
        base,
        TransformTrack::translation(x, y),
    ))
}

/// A box of its own recording. A content version names one, and the engine keeps it by that name.
fn fill(owner: usize, writer: &mut SceneWriter<'_>, rect: Rect<f64>, color: Color) -> Arc<Chunk> {
    let mut canvas = Canvas::new();
    canvas.draw_rect(rect, &Paint::fill(color));
    Arc::new(Chunk::new(
        RenderId::new(owner),
        0,
        writer.next_content_version().expect("a content version"),
        canvas.finish(),
    ))
}

/// Writes `node`: a background of bars, a turned card on a spring, a blurred one on a curve, a
/// fade to nothing, a sheet of glass that lies over the way of the first and one that slides itself. The
/// first card is `color`.
fn write(content: &mut ContentBuilder, writer: &mut SceneWriter<'_>, color: Color) {
    for bar in 0..8_u32 {
        let shade = Color::rgba(40 + 25 * bar as u8, 120, 220 - 20 * bar as u8, 255);
        let rect = Rect::from_xywh(f64::from(bar) * 125.0, 0.0, 125.0, f64::from(SIDE));
        content.chunk(fill(10 + bar as usize, writer, rect, shade));
    }
    let turned = Matrix4::translation(900.0, 100.0, 0.0) * Matrix4::rotation_z(0.4);
    content.push_effect(
        slide(spring(-700.0), curve(0.0, 0.0), turned),
        RenderId::new(1),
        0,
    );
    content.chunk(fill(
        20,
        writer,
        Rect::from_xywh(0.0, 0.0, 24.0, 24.0),
        color,
    ));
    content.pop_effect();

    let blur = ImageFilter::blur(FilterLength::new(2.0));
    content.push_effect(
        slide(curve(0.0, 700.0), curve(0.0, 60.0), Matrix4::IDENTITY),
        RenderId::new(2),
        0,
    );
    content.push_effect(
        EffectLayer::from(ImageFilterLayer::new(blur.clone())),
        RenderId::new(3),
        0,
    );
    let card = Rect::from_xywh(40.0, 400.0, 30.0, 20.0);
    content.chunk(fill(21, writer, card, Color::rgba(255, 240, 0, 255)));
    content.pop_effect();
    content.pop_effect();

    let fade = OpacityLayer::tracked(curve(1.0, 0.0), Offset::ZERO);
    content.push_effect(EffectLayer::from(fade), RenderId::new(4), 0);
    let faded = Rect::from_xywh(940.0, 940.0, 20.0, 20.0);
    content.chunk(fill(22, writer, faded, Color::WHITE));
    content.pop_effect();

    let glass = |rect| {
        EffectLayer::from(BackdropFilterLayer::new(
            blur.clone(),
            BlendMode::SrcOver,
            rect,
        ))
    };
    content.push_effect(
        glass(Rect::from_xywh(600.0, 90.0, 40.0, 50.0)),
        RenderId::new(5),
        0,
    );
    content.pop_effect();
    content.push_effect(
        slide(curve(0.0, 0.0), spring(200.0), Matrix4::IDENTITY),
        RenderId::new(6),
        0,
    );
    content.push_effect(
        glass(Rect::from_xywh(110.0, 700.0, 40.0, 30.0)),
        RenderId::new(7),
        0,
    );
}

/// Writes `node` as [`write`] does: a card that grows and turns inside out through a scale of
/// nothing, one that turns past its rest, a frame that turns inside another that shrinks, and
/// one that shrinks to nothing, each off its own middle on a ground of bars.
fn write_turning(content: &mut ContentBuilder, writer: &mut SceneWriter<'_>, color: Color) {
    for bar in 0..8_u32 {
        let shade = Color::rgba(220 - 20 * bar as u8, 120, 40 + 25 * bar as u8, 255);
        let rect = Rect::from_xywh(0.0, f64::from(bar) * 125.0, f64::from(SIDE), 125.0);
        content.chunk(fill(10 + bar as usize, writer, rect, shade));
    }
    let about = |x: f64, y: f64, track: TransformTrack| {
        EffectLayer::from(TransformLayer::tracked(
            Matrix4::translation(x, y, 0.0),
            track,
        ))
    };
    let scale = |track, x, y| TransformTrack::scale(track, Point::new(x, y));
    let turn = |track, x, y| TransformTrack::rotation(track, Point::new(x, y));
    let card = Rect::from_xywh(0.0, 0.0, 60.0, 30.0);

    let inside_out = about(100.0, 100.0, scale(curve(1.3, -0.7), 20.0, 10.0));
    content.push_effect(inside_out, RenderId::new(1), 0);
    content.chunk(fill(20, writer, card, color));
    content.pop_effect();

    content.push_effect(
        about(800.0, 150.0, turn(sprung(0.4, 1e-3), 30.0, 15.0)),
        RenderId::new(2),
        0,
    );
    content.chunk(fill(21, writer, card, Color::rgba(255, 240, 0, 160)));
    content.pop_effect();

    content.push_effect(
        about(150.0, 800.0, scale(curve(1.5, 0.5), 0.0, 0.0)),
        RenderId::new(3),
        0,
    );
    content.push_effect(
        about(10.0, 10.0, turn(curve(0.0, -0.75), 90.0, 0.0)),
        RenderId::new(4),
        0,
    );
    content.chunk(fill(22, writer, card, Color::WHITE));
    content.pop_effect();
    content.pop_effect();

    content.push_effect(
        about(800.0, 800.0, scale(curve(1.0, 0.0), 30.0, 15.0)),
        RenderId::new(5),
        0,
    );
    content.chunk(fill(23, writer, card, Color::BLACK));
}

fn publish(
    owner: &mut SceneOwner,
    node: SceneNodeId,
    write: impl Fn(&mut ContentBuilder, &mut SceneWriter<'_>),
) -> DamageRegion {
    let mut writer = owner.writer();
    let mut content = BoundaryContent::builder();
    write(&mut content, &mut writer);
    writer.push(SceneOp::Publish {
        node,
        content: Arc::new(content.finish()),
    });
    owner.apply(SURFACE).expect("the scene applies");
    owner.patch_damage()
}

fn draw(capture: &mut RetainedCapture, scene: &Scene, damage: DamageRegion, at: TrackTime) {
    capture.apply_damage(damage);
    capture.painter_mut().sample_tracks_at(at);
    capture.render_scene(scene).expect("the frame renders");
}

/// Asserts that the picture drawn tick by tick is the full frame's at `at`, and answers it.
#[track_caller]
fn alike(ticked: &RetainedCapture, whole: &RetainedCapture, at: u64) -> Vec<u8> {
    let (part, full) = (
        ticked.read_rgba().expect("readback"),
        whole.read_rgba().expect("readback"),
    );
    let unlike: Vec<_> = std::iter::zip(part.as_chunks::<4>().0, full.as_chunks::<4>().0)
        .enumerate()
        .filter(|(_, (part, full))| part != full)
        .map(|(at, (part, full))| (at % SIDE as usize, at / SIDE as usize, part, full))
        .collect();
    assert!(
        unlike.is_empty(),
        "at {at} ms, drawn by {:?}: {} pixels unlike the full frame's, of which {:?}",
        ticked.last_plan(),
        unlike.len(),
        &unlike[..12.min(unlike.len())]
    );
    part
}

/// Ticks a refresh apart, one late, over a change of the scene midway and on to rest: each is a
/// partial frame, and its picture is the one a full frame draws at that time. A tick at rest
/// after that owes nothing.
///
/// Red-check: leave out the call of `include_tracks`, and the first tick is
/// skipped; count every tick from a time that never moves on, or damage a slide
/// only where it stands now, and a card stays where it was.
/// ```diff
/// src/frame/protocol.rs
/// -        self.include_tracks(scene, size, at);
/// ```
/// ```diff
/// src/frame/protocol.rs
/// -        let from = std::mem::replace(&mut self.tracks_at, at);
/// +        let from = self.tracks_at;
///          if self.damage.owes_full() {
///              return;
///          }
///          let moved = scene
/// ```
/// ```diff
/// /crates/flui-layer/src/scene/footprint.rs
/// -                footprints.add(before.entry_reach(key, entry));
/// ```
#[test]
fn a_tick_over_the_retained_image_draws_what_a_full_frame_does() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let mut ticked = renderer.retained_capture((SIDE, SIDE)).expect("capture");
    let mut whole = renderer.retained_capture((SIDE, SIDE)).expect("capture");
    let first = DamageRegion::Full(FullReason::FirstFrame);

    let mut owner = SceneOwner::new();
    let root = owner.current().root();
    let _first = publish(&mut owner, root, |content, writer| {
        write(content, writer, Color::RED);
    });
    let mut scene = Scene::from_version(owner.current().clone());
    draw(&mut ticked, &scene, first, START);
    // The first partial frame moves the capture onto the retained image.
    draw(&mut ticked, &scene, DamageRegion::Unchanged, after(4));
    assert_eq!(ticked.last_plan(), Some(FramePlan::RetainedFull));

    let mut pictures = Vec::new();
    for (tick, at) in [12, 20, 28, 60, 68, 76, 100, 108, 250, 900]
        .into_iter()
        .enumerate()
    {
        let damage = if tick == 4 {
            let damage = publish(&mut owner, root, |content, writer| {
                write(content, writer, Color::GREEN);
            });
            scene = Scene::from_version(owner.current().clone());
            damage
        } else {
            DamageRegion::Unchanged
        };
        draw(&mut ticked, &scene, damage, after(at));
        let Some(FramePlan::RetainedPartial(redrawn)) = ticked.last_plan() else {
            panic!("at {at} ms: {:?}", ticked.last_plan());
        };
        assert!(
            tick == 4 || redrawn.rects().len() > 1,
            "at {at} ms: {redrawn:?}"
        );
        draw(&mut whole, &scene, first, after(at));
        pictures.push(alike(&ticked, &whole, at));
    }
    for pair in pictures.windows(2) {
        assert!(pair[0] != pair[1], "every tick shows something new");
    }

    draw(
        &mut ticked,
        &scene,
        DamageRegion::Unchanged,
        TrackTime::REST,
    );
    assert_eq!(ticked.last_plan(), Some(FramePlan::Skip));
}

/// Scales and turns ticked a refresh apart to rest, through a scale of nothing on the way: each
/// tick is a partial frame whose picture is the one a full frame draws at that time.
///
/// Red-check: damage a moving scale or turn where it rests instead of where it
/// stands at the time, and a pixel of an earlier place stays.
/// ```diff
/// /crates/flui-layer/src/scene/geometry/links.rs
/// -            (None, Some(transform.sample(at).0))
/// +            (None, None)
/// ```
#[test]
fn a_tick_of_a_scale_or_a_turn_draws_what_a_full_frame_does() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let mut ticked = renderer.retained_capture((SIDE, SIDE)).expect("capture");
    let mut whole = renderer.retained_capture((SIDE, SIDE)).expect("capture");
    let first = DamageRegion::Full(FullReason::FirstFrame);

    let mut owner = SceneOwner::new();
    let root = owner.current().root();
    let _first = publish(&mut owner, root, |content, writer| {
        write_turning(content, writer, Color::RED);
    });
    let scene = Scene::from_version(owner.current().clone());
    draw(&mut ticked, &scene, first, START);
    draw(&mut ticked, &scene, DamageRegion::Unchanged, after(4));

    let mut before = None;
    for at in [12, 28, 44, 60, 61, 76, 92, 108, 250, 900] {
        draw(&mut ticked, &scene, DamageRegion::Unchanged, after(at));
        assert!(
            matches!(ticked.last_plan(), Some(FramePlan::RetainedPartial(_))),
            "at {at} ms: {:?}",
            ticked.last_plan()
        );
        draw(&mut whole, &scene, first, after(at));
        let picture = Some(alike(&ticked, &whole, at));
        assert!(before != picture, "at {at} ms: nothing moved");
        before = picture;
    }
}

/// Ticks the scene `write` makes to rest: each tick is a partial frame of `places` rectangles whose
/// picture is the one a full frame draws at that time, and on the way unlike the one before it.
fn tick_to_rest(places: usize, write: impl Fn(&mut ContentBuilder, &mut SceneWriter<'_>)) {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let mut ticked = renderer.retained_capture((SIDE, SIDE)).expect("capture");
    let mut whole = renderer.retained_capture((SIDE, SIDE)).expect("capture");
    let first = DamageRegion::Full(FullReason::FirstFrame);

    let mut owner = SceneOwner::new();
    let root = owner.current().root();
    let _first = publish(&mut owner, root, |content, writer| {
        let ground = Rect::from_xywh(0.0, 0.0, f64::from(SIDE), f64::from(SIDE));
        content.chunk(fill(10, writer, ground, Color::BLACK));
        write(content, writer);
    });
    let scene = Scene::from_version(owner.current().clone());
    draw(&mut ticked, &scene, first, START);
    draw(&mut ticked, &scene, DamageRegion::Unchanged, after(4));

    let mut before = None;
    for at in [12, 28, 60, 92, 250] {
        draw(&mut ticked, &scene, DamageRegion::Unchanged, after(at));
        let Some(FramePlan::RetainedPartial(redrawn)) = ticked.last_plan() else {
            panic!("at {at} ms: {:?}", ticked.last_plan());
        };
        assert_eq!(redrawn.rects().len(), places, "at {at} ms: {redrawn:?}");
        draw(&mut whole, &scene, first, after(at));
        let picture = Some(alike(&ticked, &whole, at));
        // What is left of the way at the last tick can be under a level of colour.
        assert!(at == 250 || before != picture, "at {at} ms: nothing moved");
        before = picture;
    }
}

/// A blur that clears and one that sets in.
///
/// Red-check: read `filter()` in place of `filter_at` where the dispatcher enters
/// the layer, and nothing moves.
/// ```diff
/// src/layers/dispatcher/layer_scope.rs
/// -        let filter = layer.filter_at(self.track_time());
/// +        let filter = layer.filter();
/// ```
#[test]
fn a_tick_of_a_blur_draws_what_a_full_frame_does() {
    tick_to_rest(2, |content, writer| {
        for (owner, sigma, x) in [(1, curve(9.0, 0.0), 100.0), (2, curve(0.0, 5.0), 800.0)] {
            let blur = ImageFilterLayer::new(BlurTrack::new(sigma));
            content.push_effect(EffectLayer::from(blur), RenderId::new(owner), 0);
            let card = Rect::from_xywh(x, x, 60.0, 30.0);
            content.chunk(fill(10 + owner, writer, card, Color::WHITE));
            content.pop_effect();
        }
    });
}

/// The way from one colour to another.
fn between(from: Color, to: Color) -> ColorTrack {
    let [from, to] = [from, to].map(Color::to_premultiplied_oklab);
    let way = |from: f32, to: f32| curve(f64::from(from), f64::from(to));
    ColorTrack::new([
        way(from.l, to.l),
        way(from.a, to.a),
        way(from.b, to.b),
        way(from.alpha, to.alpha),
    ])
}

/// What takes a colour that moves: a round card between pixels, one a map turns, a disc
/// and, where no part of `color` shows through, a word whose letters touch.
fn inked(writer: &mut SceneWriter<'_>, color: Color, word: bool) -> Arc<Chunk> {
    let mut canvas = Canvas::new();
    let ink = Paint::fill(color);
    canvas.draw_rrect(
        RRect::from_rect_circular(Rect::from_xywh(100.3, 100.6, 80.0, 40.0), 9.0),
        &ink,
    );
    canvas.save();
    canvas.translate(300.0, 120.0);
    canvas.rotate(0.3);
    canvas.draw_rect(Rect::from_xywh(0.0, 0.0, 60.0, 30.0), &ink);
    canvas.restore();
    canvas.draw_circle(Point::new(150.0, 260.5), 30.0, &ink);
    if word {
        let style = TextStyle::new().with_font_size(28.0);
        let word = shaped_paragraph(&roboto(), TextSpan::styled("Lisbon", style));
        canvas.draw_paragraph(&word, Offset::new(300.0, 240.0), color);
    }
    Arc::new(Chunk::new(
        RenderId::new(12),
        0,
        writer.next_content_version().expect("a content version"),
        canvas.finish(),
    ))
}

/// A colour that moves, over a ground and to nothing, in ink that takes no target of its own: each tick
/// is the frame that draws the same ink in the colour of that time, to the pixel.
///
/// Red-check: read `color_filter()` in place of `color_filter_at` where the
/// dispatcher enters the layer, and nothing moves; leave the ink its own colour in
/// `fade`, and it is white.
/// ```diff
/// src/layers/dispatcher/layer_scope.rs
/// -                let filter = layer.color_filter_at(self.track_time());
/// +                let filter = layer.color_filter();
/// ```
/// ```diff
/// src/painter/opacity_elision.rs
/// -        Some([r, g, b, tint]) => [r, g, b, a * tint * opacity],
/// +        Some([_, _, _, tint]) => [r, g, b, a * tint * opacity],
/// ```
#[test]
fn a_tick_of_a_colour_draws_its_ink_in_that_colour() {
    for (from, to) in [
        (Color::rgb(30, 90, 200), Color::rgb(250, 180, 40)),
        (Color::rgba(200, 40, 90, 230), Color::rgba(200, 40, 90, 0)),
    ] {
        let color = between(from, to);
        let word = to.is_opaque();
        tick_to_rest(1, |content, writer| {
            let tint = ColorFilterLayer::tint(color.clone());
            content.push_effect(EffectLayer::from(tint), RenderId::new(1), 0);
            content.chunk(inked(writer, Color::WHITE, word));
            content.pop_effect();
        });

        let Some(renderer) = crate::tests::support::renderer_or_skip() else {
            return;
        };
        let shown = |write: &dyn Fn(&mut ContentBuilder, &mut SceneWriter<'_>), at| {
            let mut owner = SceneOwner::new();
            let root = owner.current().root();
            let _first = publish(&mut owner, root, write);
            let scene = Scene::from_version(owner.current().clone());
            let mut capture = renderer.retained_capture((SIDE, SIDE)).expect("capture");
            draw(
                &mut capture,
                &scene,
                DamageRegion::Full(FullReason::FirstFrame),
                at,
            );
            capture.read_rgba().expect("readback")
        };
        for at in [0, 40, 250].map(after) {
            let tinted = shown(
                &|content, writer| {
                    let tint = ColorFilterLayer::tint(color.clone());
                    content.push_effect(EffectLayer::from(tint), RenderId::new(1), 0);
                    content.chunk(inked(writer, Color::WHITE, word));
                    content.pop_effect();
                },
                at,
            );
            let drawn = shown(
                &|content, writer| {
                    let _ = content.chunk(inked(writer, color.color_at(at), word));
                },
                at,
            );
            assert!(tinted == drawn, "{at:?} from {from:?}");
        }
    }
}

/// A disc that grows and sets in or lets go under a round clip, as an ink wave does: each tick is one
/// rectangle no larger than the clip, and takes no target of its own.
///
/// Red-check: never fold a fade into the ink under it, and the disc takes a
/// target.
/// ```diff
/// src/painter/opacity_elision.rs
/// -    if composite.is_isolated()
/// +    if true
/// ```
#[test]
fn a_tick_of_a_wave_takes_no_target() {
    let shape = RRect::from_rect_circular(Rect::from_xywh(100.0, 100.0, 160.0, 60.0), 30.0);
    let wave = |content: &mut ContentBuilder, writer: &mut SceneWriter<'_>| {
        for (owner, alpha) in [(1, curve(0.0, 1.0)), (2, curve(1.0, 0.4))] {
            let fade = OpacityLayer::tracked(Arc::new(alpha), Offset::ZERO);
            content.push_effect(EffectLayer::from(fade), RenderId::new(owner), 0);
        }
        let clip = ClipRRectLayer::new(shape, Clip::AntiAlias);
        content.push_effect(EffectLayer::from(clip), RenderId::new(3), 0);
        let grows = TransformTrack::scale(curve(0.3, 1.0), Point::new(140.0, 130.0));
        let grows = TransformLayer::tracked(Matrix4::IDENTITY, Arc::new(grows));
        content.push_effect(EffectLayer::from(grows), RenderId::new(4), 0);
        let mut canvas = Canvas::new();
        canvas.draw_circle(
            Point::new(140.0, 130.0),
            140.0,
            &Paint::fill(Color::WHITE.with_opacity(0.5)),
        );
        content.chunk(Arc::new(Chunk::new(
            RenderId::new(12),
            0,
            writer.next_content_version().expect("a content version"),
            canvas.finish(),
        )));
        for _ in 0..4 {
            content.pop_effect();
        }
    };
    tick_to_rest(1, wave);

    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let passes = |write: &dyn Fn(&mut ContentBuilder, &mut SceneWriter<'_>)| {
        let mut owner = SceneOwner::new();
        let root = owner.current().root();
        let _first = publish(&mut owner, root, write);
        let scene = Scene::from_version(owner.current().clone());
        let mut capture = renderer.retained_capture((SIDE, SIDE)).expect("capture");
        let first = DamageRegion::Full(FullReason::FirstFrame);
        draw(&mut capture, &scene, first, after(40));
        capture.counters().gpu.render_passes
    };
    let plain = passes(&|content, writer| {
        let card = Rect::from_xywh(100.0, 100.0, 160.0, 60.0);
        content.chunk(fill(10, writer, card, Color::WHITE));
    });
    assert_eq!(passes(&wave), plain);
}

/// A pane of glass over bars that clears or frosts, alone in its scene, one at the edge of the
/// surface.
///
/// Red-check: read `filter()` in place of `filter_at` where the walk records the
/// backdrop, and nothing moves.
/// ```diff
/// src/layers/recorder.rs
/// -                let (filter, lens) = (layer.filter_at(at), layer.lens_at(at));
/// +                let (filter, lens) = (layer.filter(), layer.lens_at(at));
/// ```
#[test]
fn a_tick_of_glass_draws_what_a_full_frame_does() {
    for (from, to, x) in [(6.0, 0.0, 300.0), (0.0, 6.0, 0.0)] {
        tick_to_rest(1, |content, writer| {
            for bar in 0..4 {
                let bar = Rect::from_xywh(x + 20.0 * f64::from(bar), 400.0, 10.0, 60.0);
                content.chunk(fill(11, writer, bar, Color::WHITE));
            }
            let blur = BlurTrack::with_tile_mode(curve(from, to), TileMode::Mirror);
            let pane = Rect::from_xywh(x, 410.0, 50.0, 40.0);
            let glass = BackdropFilterLayer::new(blur, BlendMode::SrcOver, pane);
            content.push_effect(EffectLayer::from(glass), RenderId::new(1), 0);
            content.pop_effect();
        });
    }
}

/// A pane whose corners, bevel and light move, over a blur that stands still and over one that moves
/// and settles before it.
///
/// Red-check: leave the lens out of `BackdropFilterLayer::moves_between`, or show
/// it at rest in `lens_at`.
/// ```diff
/// /crates/flui-layer/src/layer/backdrop_filter.rs
/// -        (self.lens.as_ref()).is_some_and(|lens| lens.moves_between(from, to))
/// -            || self.filter_at(from) != self.filter_at(to)
/// +        self.filter_at(from) != self.filter_at(to)
/// ```
/// ```diff
/// /crates/flui-layer/src/layer/backdrop_filter.rs
/// -        Some(self.lens.as_ref()?.mix_at(at).over(self.bounds))
/// +        Some(self.lens.as_ref()?.mix_at(TrackTime::REST).over(self.bounds))
/// ```
#[test]
fn a_tick_of_a_lens_draws_what_a_full_frame_does() {
    let still = GlassLens::new(4.0).bevel(FilterLength::new(4.0));
    let lens = LensTrack::still(still)
        .try_sent(GlassLens::new(f64::INFINITY), START, curve(1.0, 0.0))
        .expect("a run");
    let clear = LayerFilter::from(ImageFilter::blur(FilterLength::ZERO));
    let brief = Duration::from_millis(40);
    let brief = CubicBezierTrack::try_new(CubicBezier::LINEAR, START, brief, 6.0, 0.0)
        .expect("a curve track");
    for filter in [
        clear,
        BlurTrack::with_tile_mode(brief.into(), TileMode::Mirror).into(),
    ] {
        tick_to_rest(1, |content, writer| {
            for bar in 0..6 {
                let bar = Rect::from_xywh(300.0 + 20.0 * f64::from(bar), 400.0, 10.0, 80.0);
                content.chunk(fill(11, writer, bar, Color::WHITE));
            }
            let pane = Rect::from_xywh(300.0, 410.0, 110.0, 60.0);
            let glass = BackdropFilterLayer::new(filter.clone(), BlendMode::SrcOver, pane)
                .with_lens(Some(lens.clone()));
            content.push_effect(EffectLayer::from(glass), RenderId::new(1), 0);
            content.pop_effect();
        });
    }
}

/// `card` with its sides `insets` inside it, from the top clockwise, and corners of `radii`, from the
/// top left clockwise, each a pair of where the motion starts and where it rests.
fn cut(card: Rect, insets: [(f64, f64); 4], radii: [(f64, f64); 4]) -> ClipTrack {
    let [top, right, bottom, left] = insets.map(|(from, to)| curve(from, to));
    let insets = Edges::new(top, right, bottom, left);
    let [tl, tr, br, bl] = radii.map(|(from, to)| curve(from, to));
    let radii = Corners::new(tl, tr, br, bl);
    ClipTrack::new(card, ClipMotion::new(insets, radii))
}

/// Ticks `clip` under `map` to rest, cut by arcs and by a superellipse.
fn tick_a_clip(places: usize, map: Matrix4, card: Rect, clip: &ClipTrack) {
    let clip = LayerClip::from(clip.clone());
    tick_clips(places, map, card, &[clip], Clip::AntiAlias);
}

/// Ticks `clips`, one inside the other, under `map` to rest, all cut by arcs and then all by a
/// superellipse, their edges drawn as `behavior` says. They hold a sheet and a translucent group of
/// two that overlap.
fn tick_clips(places: usize, map: Matrix4, card: Rect, clips: &[LayerClip<RRect>], behavior: Clip) {
    for arcs in [true, false] {
        tick_to_rest(places, |content, writer| {
            let above = EffectLayer::from(TransformLayer::at_rest(map));
            content.push_effect(above, RenderId::new(1), 0);
            for (at, clip) in clips.iter().enumerate() {
                let clip = if arcs {
                    EffectLayer::from(ClipRRectLayer::new(clip.clone(), behavior))
                } else if let Some(track) = clip.track() {
                    EffectLayer::from(ClipSuperellipseLayer::new(track.clone(), behavior))
                } else {
                    let shape = RSuperellipse::like(clip.at_rest());
                    EffectLayer::from(ClipSuperellipseLayer::new(shape, behavior))
                };
                content.push_effect(clip, RenderId::new(20 + at), 0);
            }
            content.chunk(fill(11, writer, card.inflate(5.0, 5.0), Color::WHITE));
            content.push_effect(
                EffectLayer::from(OpacityLayer::new(0.6)),
                RenderId::new(30),
                0,
            );
            let (left, right) = (
                card.inflate(-3.0, -6.0),
                card.translate_offset(Offset::new(30.0, 9.0)),
            );
            content.chunk(fill(31, writer, left, Color::RED));
            content.chunk(fill(32, writer, right, Color::BLUE));
            content.pop_effect();
            for _ in clips {
                content.pop_effect();
            }
            content.pop_effect();
        });
    }
}

/// A turn over a scale that draws one axis out.
fn turned() -> Matrix4 {
    Matrix4::translation(500.0, 500.0, 0.0)
        * Matrix4::rotation_z(0.4)
        * Matrix4::scaling(3.0, 1.0, 1.0)
}

/// Corners of a page that close, and corners that open, by arcs and by a superellipse: a tick draws
/// the four corners again and nothing between them. So does the whole of a small card whose corners
/// come under a pixel, and of one a map stretches as it turns, where the renderer changes how it
/// cuts the clip on the way and every edge with it.
///
/// Red-check: read the shape at rest where the dispatcher enters the layer, and
/// nothing moves; take the smaller radius in `difference`, and the corner of the
/// earlier tick stays; damage the corners whatever the map, and the sides of the
/// turned card stay.
/// ```diff
/// src/layers/dispatcher/layer_scope.rs
/// -                    let shape = layer.clip_rrect_at(self.track_time());
/// +                    let shape = layer.clip_rrect_at(flui_layer::TrackTime::REST);
/// ```
/// ```diff
/// /crates/flui-layer/src/track/clip.rs
/// -    let widest = |corner: usize| ones[corner].max(others[corner]);
/// +    let widest = |corner: usize| ones[corner].min(others[corner]);
/// ```
/// ```diff
/// /crates/flui-layer/src/scene/footprint.rs
///      let Some(scale) = scale else {
/// -        return false;
/// +        return true;
/// ```
#[test]
fn a_tick_of_corners_draws_what_a_full_frame_does() {
    let page = Rect::from_xywh(10.0, 10.0, 980.0, 980.0);
    let small = Rect::from_xywh(300.0, 200.0, 20.0, 20.0);
    // So wide that its corners alone would be a pass each.
    let wide = Rect::from_xywh(-100.2, -220.3, 200.0, 440.0);
    for (map, card, radius, places) in [
        (Matrix4::IDENTITY, page, (120.0, 8.0), 4),
        (Matrix4::IDENTITY, page, (4.0, 90.0), 4),
        (Matrix4::IDENTITY, small, (4.0, 0.0), 1),
        (turned(), wide, (4.0, 0.5), 1),
    ] {
        tick_a_clip(places, map, card, &cut(card, [(0.0, 0.0); 4], [radius; 4]));
    }
}

/// Sides of a page that move in on every side, whose strips meet at the corners and are drawn as
/// four; a row that opens downwards; a square box under a map that turns it; one that comes out of
/// nothing. Their edges stand between the pixels.
///
/// Red-check: leave the radius out of the depth of a strip in `difference`, and an
/// arc of an earlier tick stays; let `beside` take a pixel more, and a line of the
/// page stays between two strips.
/// ```diff
/// /crates/flui-layer/src/track/clip.rs
/// -            (from - to).abs() + widest(corners[0]).max(widest(corners[1]))
/// +            (from - to).abs()
/// ```
/// ```diff
/// /crates/flui-layer/src/scene/footprint.rs
/// -    const MARGINS: f64 = 2.0 * DamageRect::AA_MARGIN as f64;
/// +    const MARGINS: f64 = 2.0 * DamageRect::AA_MARGIN as f64 + 1.0;
/// ```
#[test]
fn a_tick_of_sides_draws_what_a_full_frame_does() {
    let page = Rect::from_xywh(10.3, 10.6, 980.2, 979.7);
    let still = (0.0, 0.0);
    let closes = [(0.0, 40.0), (0.0, 70.0), (0.0, 25.0), (0.0, 90.0)];
    let opens = [still, still, (800.0, 300.0), still];
    let appears = [(300.0, 300.0), still, (680.0, 300.0), still];
    for (radius, places, insets) in [
        ((24.0, 24.0), 4, closes),
        ((60.0, 10.0), 4, closes),
        ((0.0, 0.0), 4, closes),
        ((24.0, 24.0), 1, opens),
        ((0.0, 0.0), 1, appears),
    ] {
        let clip = cut(page, insets, [radius; 4]);
        tick_a_clip(places, Matrix4::IDENTITY, page, &clip);
    }
    let card = Rect::from_xywh(-60.2, -90.3, 120.0, 180.0);
    let clip = cut(card, [(0.0, 30.0), still, still, (20.0, 0.0)], [still; 4]);
    tick_a_clip(1, turned(), card, &clip);
}

/// Sides that move with corners of four radii, by a hard edge, through a layer and on a screen of a
/// fractional scale, where a side goes over the line between two pixels as it moves; a row that closes
/// to a pill, whose corners fill the side that is left; and a row that opens into a card of its own
/// shape, above it and below it.
///
/// Red-check: let radii that fill a side pass `cut_alike`, and the upper corners
/// of the pill stay from the tick before; leave the hold on a moving clip's links
/// out, and those of the card stay as a mask cut them.
/// ```diff
/// /crates/flui-layer/src/scene/footprint.rs
/// -        taken == 0.0 || taken + 1.0 / scale <= side
/// +        true
/// ```
/// ```diff
/// src/record/state_stack.rs
/// -        self.clip_moves = true;
/// ```
#[test]
fn a_tick_of_sides_holds_the_corners_that_stand() {
    let page = Rect::from_xywh(10.3, 10.6, 780.2, 779.7);
    let scaled = Matrix4::scaling(1.25, 1.25, 1.0);
    let still = (0.0, 0.0);
    let differ = [(0.0, 0.0), (12.0, 12.0), (30.0, 30.0), (55.0, 20.0)];
    let opens = [still, still, (500.0, 0.0), still];
    for behavior in [
        Clip::AntiAlias,
        Clip::HardEdge,
        Clip::AntiAliasWithSaveLayer,
    ] {
        let sides = [(0.0, 31.0), still, (400.0, 370.0), (0.0, 17.0)];
        let clip = LayerClip::from(cut(page, sides, differ));
        tick_clips(3, scaled, page, &[clip], behavior);
    }

    let row = Rect::from_xywh(10.0, 10.0, 600.0, 140.0);
    let closes = [still, still, (0.0, 39.55), still];
    let pill = LayerClip::from(cut(row, closes, [(50.2, 50.2); 4]));
    tick_clips(1, Matrix4::IDENTITY, row, &[pill], Clip::AntiAlias);

    let opens = LayerClip::from(cut(page, opens, [(16.0, 16.0); 4]));
    let card = LayerClip::from(opens.at_rest());
    for clips in [[card.clone(), opens.clone()], [opens, card]] {
        tick_clips(1, Matrix4::IDENTITY, page, &clips, Clip::AntiAlias);
    }
}

/// Boxes whose decoration moves: a fill that becomes a gradient under a border and a shadow, on its
/// way back from a change of mind, and one that goes to nothing at all.
///
/// Red-check: record the decoration at rest in place of the one at the tick, and
/// nothing moves; bound the layer by its box, and what is left of the shadow of
/// the tick before stays.
/// ```diff
/// src/layers/recorder.rs
/// -                self.record_list(site, &layer.picture_at(at));
/// +                self.record_list(site, &layer.picture_at(flui_layer::TrackTime::REST));
/// ```
/// ```diff
/// /crates/flui-layer/src/layer/picture_motion.rs
/// -        drawn.fold(self.rect.expand(border).union(&shadow), |reach, bounds| {
/// -            reach.union(&bounds)
/// -        })
/// +        let _ = (drawn, border, shadow);
/// +        self.rect
/// ```
#[test]
fn a_tick_of_a_decoration_draws_what_a_full_frame_does() {
    let plain = BoxDecoration::with_color(Color::WHITE);
    let shadow = |across| BoxShadow::new(Color::RED, Offset::new(across, 20.0), 8.0, 4.0);
    let side = BorderSide::new(Color::GREEN, 9.0, BorderStyle::Solid).with_stroke_align(1.0);
    let ramp = [Color::BLUE, Color::GREEN];
    let lit = BoxDecoration::with_gradient(Gradient::Linear(LinearGradient::diagonal(ramp)))
        .set_border(Some(Border::all(side)))
        .set_border_radius(Some(BorderRadius::circular(24.0)))
        .set_box_shadow(Some(vec![shadow(40.0)]));
    let sent = |from: &BoxDecoration, to: &BoxDecoration| {
        DecorationTrack::still(from.clone())
            .try_sent(to.clone(), START, curve(1.0, 0.0))
            .expect("a fade")
    };
    // Half of its way is over at the start.
    let (zero, whole) = (TrackTime::ZERO, Duration::from_millis(10));
    let there = CubicBezierTrack::try_new(CubicBezier::LINEAR, zero, whole, 1.0, 0.0);
    let turned = DecorationTrack::still(plain.clone())
        .try_sent(lit.clone(), zero, there.expect("a curve track"))
        .expect("a fade")
        .try_sent(
            plain.set_box_shadow(Some(vec![shadow(-40.0)])),
            START,
            curve(1.0, 0.0),
        )
        .expect("a fade");
    let midway = turned.decoration_at(START);
    assert!(midway.border.is_some() && midway.gradient.is_some());
    let boxes = [
        (turned, Rect::from_xywh(150.0, 100.0, 160.0, 120.0)),
        (
            sent(&lit, &BoxDecoration::new()),
            Rect::from_xywh(700.0, 800.0, 100.0, 60.0),
        ),
    ];
    let ratio = DevicePixelRatio::ONE;
    let moving = |content: &mut ContentBuilder, writer: &mut SceneWriter<'_>| {
        for (owner, (track, rect)) in (1..).zip(&boxes) {
            let layer = PictureMotionLayer::decoration(track.clone(), *rect, ratio);
            let reach = layer.reach();
            content.push_effect(EffectLayer::from(layer), RenderId::new(owner), 0);
            content.chunk(fill(10 + owner, writer, reach, Color::TRANSPARENT));
            content.pop_effect();
        }
    };
    tick_to_rest(2, moving);

    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let picture = |write: &dyn Fn(&mut ContentBuilder, &mut SceneWriter<'_>), at| {
        let mut owner = SceneOwner::new();
        let root = owner.current().root();
        let _first = publish(&mut owner, root, write);
        let scene = Scene::from_version(owner.current().clone());
        let mut capture = renderer.retained_capture((SIDE, SIDE)).expect("capture");
        let first = DamageRegion::Full(FullReason::FirstFrame);
        draw(&mut capture, &scene, first, at);
        capture.read_rgba().expect("readback")
    };
    for at in [after(40), TrackTime::REST] {
        let still = picture(
            &|content, writer| {
                for (owner, (track, rect)) in (1..).zip(&boxes) {
                    let mut canvas = Canvas::new();
                    let options = DecorationPaintOptions::default();
                    let shown = track.decoration_at(at);
                    shown.paint(&mut canvas, *rect, ratio, options);
                    content.chunk(Arc::new(Chunk::new(
                        RenderId::new(10 + owner),
                        0,
                        writer.next_content_version().expect("a content version"),
                        canvas.finish(),
                    )));
                }
            },
            at,
        );
        assert!(
            picture(&moving, at) == still,
            "at {at:?}: another decoration"
        );
    }
}

/// A bar with a gap at both ends in a line, between pixels, and the arc of a spinner, its ends round.
///
/// Red-check: record the line at phase 0 in place of the one at the tick, and nothing moves; bound the
/// layer by the middle of the line, and the outer half of the tick before stays.
/// ```diff
/// src/layers/recorder.rs
/// -                self.record_list(site, &layer.picture_at(at));
/// +                self.record_list(site, &layer.picture_at(flui_layer::TrackTime::REST));
/// ```
/// ```diff
/// /crates/flui-layer/src/track/line.rs
/// -                let side = 2.0 * (radius + half);
/// +                let half = 0.0;
/// +                let side = 2.0 * (radius + half);
/// ```
#[test]
fn a_tick_of_a_line_draws_what_a_full_frame_does() {
    let keys =
        |start, legs: &[PhaseLeg]| PhaseKeys::try_new(start, legs.iter().copied()).expect("keys");
    let to = |until, value| PhaseLeg::to(until, value, CubicBezier::EASE);
    let part = LitPart::new(
        keys(0.1, &[to(1.0, 0.7)]),
        keys(0.15, &[to(0.8, 0.9), PhaseLeg::rest(1.0)]),
    );
    let level = LineFigure::Level {
        y: 7.3,
        from: 160.4,
        to: 0.0,
    };
    let bar = LitLine::try_new(level, 9.5, Color::GREEN, [part.clone()])
        .and_then(|bar| bar.try_with_rest(Color::BLUE, 6.0))
        .expect("a bar");
    let circle = LineFigure::Circle {
        center: Point::new(40.0, 40.0),
        radius: 30.0,
        angle: -1.0,
    };
    let turn = keys(0.0, &[]).try_with_even(1.0).expect("a turn");
    let arc = LitLine::try_new(circle, 9.0, Color::WHITE, [part])
        .expect("an arc")
        .shifted(turn);
    let round = RepeatTrack::try_new(START, Duration::from_millis(400), 0.0, 1.0).expect("a round");
    let lines = [
        (bar, Offset::new(150.3, 100.6)),
        (arc, Offset::new(700.0, 800.4)),
    ];
    tick_to_rest(2, |content, writer| {
        for (owner, (line, at)) in (1..).zip(&lines) {
            let layer =
                PictureMotionLayer::line(LineTrack::new(line.clone(), round)).translated(*at);
            let reach = layer.reach();
            content.push_effect(EffectLayer::from(layer), RenderId::new(owner), 0);
            content.chunk(fill(10 + owner, writer, reach, Color::TRANSPARENT));
            content.pop_effect();
        }
    });
}

/// Two boxes of a mesh gradient, one of whose points goes across and whose colours turn over, one
/// on its way back from a change of mind.
///
/// Red-check: draw the mesh a command names where a layer moves it, or keep the
/// recording of a chunk under such a layer, and nothing moves.
/// ```diff
/// src/layers/dispatcher/commands.rs
/// -        let mesh = moving.as_ref().unwrap_or(mesh);
/// ```
/// ```diff
/// src/painter/chunk_scope.rs
/// -            || self.moving_mesh().is_some()
/// ```
#[test]
fn a_tick_of_a_mesh_draws_what_a_full_frame_does() {
    let mesh = |color, x| {
        MeshGradient::try_even(3, [Color::BLUE, color, Color::WHITE].repeat(3))
            .expect("three rows of three")
            .with_point_at(1, 1, Point::new(x, 0.5))
    };
    let track = MeshTrack::still(mesh(Color::RED, 0.1))
        .try_sent(mesh(Color::GREEN, 0.9), START, curve(1.0, 0.0))
        .and_then(|track| track.try_sent(mesh(Color::RED, 0.4), START, curve(1.0, 0.0)))
        .expect("one grid");
    let boxes = [
        Rect::from_xywh(100.0, 100.0, 160.0, 120.0),
        Rect::from_xywh(700.0, 800.0, 200.0, 60.0),
    ];
    let gradient = |owner, writer: &mut SceneWriter<'_>, mesh: &MeshGradient, rect| {
        let mut canvas = Canvas::new();
        canvas.draw_mesh_gradient(mesh, rect, &Paint::fill(Color::WHITE));
        Arc::new(Chunk::new(
            RenderId::new(owner),
            0,
            writer.next_content_version().expect("a content version"),
            canvas.finish(),
        ))
    };
    let stand_in = MeshGradient::try_even(2, [Color::BLACK; 4]).expect("two rows of two");
    let moving = |content: &mut ContentBuilder, writer: &mut SceneWriter<'_>| {
        for (owner, rect) in (1..).zip(boxes) {
            let layer = EffectLayer::from(MeshMotionLayer::new(track.clone()));
            content.push_effect(layer, RenderId::new(owner), 0);
            content.chunk(gradient(10 + owner, writer, &stand_in, rect));
            content.pop_effect();
        }
    };
    tick_to_rest(2, moving);

    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let picture = |write: &dyn Fn(&mut ContentBuilder, &mut SceneWriter<'_>), at| {
        let mut owner = SceneOwner::new();
        let root = owner.current().root();
        let _first = publish(&mut owner, root, write);
        let scene = Scene::from_version(owner.current().clone());
        let mut capture = renderer.retained_capture((SIDE, SIDE)).expect("capture");
        let first = DamageRegion::Full(FullReason::FirstFrame);
        draw(&mut capture, &scene, first, at);
        capture.read_rgba().expect("readback")
    };
    for at in [after(40), TrackTime::REST] {
        let still = picture(
            &|content, writer| {
                for (owner, rect) in (1..).zip(boxes) {
                    content.chunk(gradient(10 + owner, writer, &track.mesh_at(at), rect));
                }
            },
            at,
        );
        assert!(picture(&moving, at) == still, "at {at:?}: another mesh");
    }
}
