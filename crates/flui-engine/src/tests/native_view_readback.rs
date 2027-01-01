//! The hole a native view shows through (ADR-0577 §2), read back.
//!
//! The oracle is the same scene with the view drawn as a picture of one opaque colour in its
//! place. What a window shows, the frame over that colour, is to be the same picture: at the edge of
//! a rounded clip, under a shape that lies over the view, and in groups that fade.

use std::sync::Arc;

use flui_foundation::geometry::{Matrix4, Offset, Point, RRect, Rect};
use flui_foundation::{IdMint, NativeViewId, RenderId};
use flui_layer::{
    BoundaryContent, Chunk, ClipRRectLayer, EffectLayer, Scene, SceneBackground, SceneBuilder,
    SceneOp, SceneOwner, SurfaceKey, TransformLayer,
};
use flui_painting::paint::{BlendMode, Clip, Paint};
use flui_painting::styling::{Color, OpaqueColor};
use flui_painting::{Canvas, DisplayList};

use crate::frame::damage::FramePlan;
use crate::headless::HeadlessRenderer;

const SIDE: u32 = 64;
const VIEW: Rect<f64> = Rect::from_ltrb(10.0, 12.0, 50.0, 52.0);
/// What the system's view shows.
const VIEWS_OWN: [u8; 3] = [200, 120, 40];

fn view_id() -> NativeViewId {
    IdMint::new().next().expect("a fresh mint issues")
}

/// How the view is in the scene.
#[derive(Clone, Copy)]
enum As {
    /// A view of the system.
    Native(NativeViewId),
    /// The oracle's: a picture of [`VIEWS_OWN`].
    Picture,
}

impl As {
    fn draw(self, canvas: &mut Canvas) {
        match self {
            Self::Native(view) => canvas.draw_native_view(view, VIEW),
            Self::Picture => {
                let [r, g, b] = VIEWS_OWN;
                canvas.draw_rect(VIEW, &Paint::fill(Color::rgb(r, g, b)));
            }
        }
    }
}

fn picture(draw: impl FnOnce(&mut Canvas)) -> DisplayList {
    let mut canvas = Canvas::new();
    draw(&mut canvas);
    canvas.finish()
}

/// A page with a colour of its own beneath and beside the view.
fn page(builder: &mut SceneBuilder) {
    builder.add_picture(picture(|canvas| {
        let whole = Rect::from_xywh(0.0, 0.0, f64::from(SIDE), f64::from(SIDE));
        canvas.draw_rect(whole, &Paint::fill(Color::rgb(20, 60, 180)));
        let half = Rect::from_xywh(0.0, 0.0, f64::from(SIDE), 30.0);
        canvas.draw_rect(half, &Paint::fill(Color::rgb(240, 240, 90)));
    }));
}

/// The view with a half transparent shape over a part of it and an opaque one over another.
fn view_and_what_is_over_it(view: As) -> DisplayList {
    picture(|canvas| {
        view.draw(canvas);
        let veil = Rect::from_ltrb(5.0, 20.0, 30.0, 40.0);
        canvas.draw_rect(veil, &Paint::fill(Color::rgba(0, 200, 0, 128)));
        let button = RRect::from_rect_circular(Rect::from_ltrb(35.0, 35.0, 60.0, 60.0), 9.0);
        canvas.draw_rrect(button, &Paint::fill(Color::rgb(90, 0, 90)));
    })
}

fn pixels(renderer: &HeadlessRenderer, scene: &Scene) -> Vec<[u8; 4]> {
    let bytes = renderer
        .render_scene(scene, (SIDE, SIDE))
        .expect("the scene draws");
    bytes.as_chunks::<4>().0.to_vec()
}

/// What the window shows: the frame, premultiplied, over the view.
fn over_the_view([r, g, b, a]: [u8; 4]) -> [u8; 3] {
    let through = 1.0 - f64::from(a) / 255.0;
    let [vr, vg, vb] = VIEWS_OWN;
    [(r, vr), (g, vg), (b, vb)]
        .map(|(own, view)| (f64::from(own) + through * f64::from(view)).round() as u8)
}

/// Asserts that the scene `build` makes shows the same with a native view as with a picture in its
/// place, and that the view shows somewhere in it.
fn assert_as_a_picture(name: &str, build: impl Fn(As) -> Scene) {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let native = pixels(&renderer, &build(As::Native(view_id())));
    let oracle = pixels(&renderer, &build(As::Picture));
    assert!(
        native.iter().any(|[.., alpha]| *alpha < 250),
        "{name}: the frame has a hole"
    );
    for (at, (&native, &[r, g, b, a])) in native.iter().zip(&oracle).enumerate() {
        let (x, y) = (at as u32 % SIDE, at as u32 / SIDE);
        assert_eq!(a, 255, "{name}: the oracle is opaque");
        let shown = over_the_view(native);
        let apart =
            (shown.iter().zip([r, g, b])).any(|(&shown, wanted)| shown.abs_diff(wanted) > 3);
        assert!(
            !apart,
            "{name}, at {x}, {y}: {native:?} over the view shows {shown:?}, not {:?}",
            [r, g, b]
        );
    }
}

fn rounded(clip: Clip) -> impl Fn(&mut SceneBuilder) {
    move |builder| {
        let shape = RRect::from_rect_circular(Rect::from_ltrb(8.0, 14.0, 49.0, 50.0), 12.0);
        builder.push_clip_rrect(shape, clip);
    }
}

/// What opens a layer around the view.
type Push<'a> = &'a dyn Fn(&mut SceneBuilder);

fn faded(alpha: f64) -> impl Fn(&mut SceneBuilder) {
    move |builder| {
        builder.push_opacity(alpha);
    }
}

#[test]
fn a_view_shows_as_a_picture_would_wherever_it_stands() {
    let anti = rounded(Clip::AntiAlias);
    let aside = rounded(Clip::AntiAliasWithSaveLayer);
    let (half, third) = (faded(0.5), faded(0.3));
    let cases: [(&str, &[Push<'_>]); 8] = [
        ("on the page", &[]),
        ("in a rounded clip", &[&anti]),
        ("in a rounded clip drawn aside", &[&aside]),
        ("in a group", &[&half]),
        ("in a rounded clip in a group", &[&half, &anti]),
        ("in a group in a rounded clip drawn aside", &[&aside, &half]),
        ("in a group in a group", &[&half, &third]),
        ("three deep", &[&half, &aside, &third]),
    ];
    for (name, around) in cases {
        assert_as_a_picture(name, |view| {
            let mut builder = SceneBuilder::new();
            page(&mut builder);
            for push in around {
                push(&mut builder);
                // Of its own in each group, under the view and beside it.
                builder.add_picture(picture(|canvas| {
                    let under = Rect::from_ltrb(4.0, 16.0, 40.0, 58.0);
                    canvas.draw_rect(under, &Paint::fill(Color::rgba(255, 0, 0, 160)));
                }));
            }
            builder.add_picture(view_and_what_is_over_it(view));
            for _ in around {
                builder.pop();
            }
            builder.add_picture(picture(|canvas| {
                let after = Rect::from_ltrb(20.0, 44.0, 34.0, 62.0);
                canvas.draw_rect(after, &Paint::fill(Color::rgba(0, 0, 0, 90)));
            }));
            builder.build()
        });
    }
}

/// A mode that reads what is under it finds nothing where the view is, in a group as on the page.
#[test]
fn a_multiply_over_a_view_is_the_same_in_a_group() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let view = view_id();
    let scene = |is_grouped: bool| {
        let mut builder = SceneBuilder::new();
        page(&mut builder);
        if is_grouped {
            let whole = Rect::from_xywh(0.0, 0.0, f64::from(SIDE), f64::from(SIDE));
            let shape = RRect::from_rect_circular(whole, 0.0);
            builder.push_clip_rrect(shape, Clip::AntiAliasWithSaveLayer);
        }
        builder.add_picture(picture(|canvas| {
            canvas.draw_native_view(view, VIEW);
            let over = Rect::from_ltrb(20.0, 20.0, 40.0, 40.0);
            let paint = Paint::fill(Color::rgb(90, 160, 220));
            canvas.draw_rect(over, &paint.with_blend_mode(BlendMode::Multiply));
        }));
        if is_grouped {
            builder.pop();
        }
        builder.build()
    };
    let (alone, grouped) = (
        pixels(&renderer, &scene(false)),
        pixels(&renderer, &scene(true)),
    );
    let at = (30 * SIDE + 30) as usize;
    assert_eq!(alone[at], [90, 160, 220, 255], "over the hole it is itself");
    for (at, (alone, grouped)) in alone.iter().zip(&grouped).enumerate() {
        let apart = alone.iter().zip(grouped).any(|(a, b)| a.abs_diff(*b) > 2);
        assert!(!apart, "at {at}: {grouped:?} in a group, {alone:?} alone");
    }
}

/// A view under a layer that changes its pixels leaves no hole: what was drawn there stays.
#[test]
fn a_view_that_is_not_shown_leaves_no_hole() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let view = view_id();
    let mut builder = SceneBuilder::new();
    page(&mut builder);
    builder.push_color_filter(flui_painting::paint::ColorFilter::Mode {
        color: Color::RED,
        blend_mode: BlendMode::SrcIn,
    });
    builder.add_picture(picture(|canvas| canvas.draw_native_view(view, VIEW)));
    builder.pop();
    let shown = pixels(&renderer, &builder.build());
    assert_eq!(shown[(40 * SIDE + 30) as usize], [20, 60, 180, 255]);
}

/// A window that shows its backdrop has no page to cut a corner out of: behind a view's rounded
/// corner stands the background's opaque colour, and the desktop shows past the view's box. A frame
/// that draws a part of it again draws the same, though another shape stands over the view.
#[test]
fn a_view_over_a_backdrop_shows_only_in_its_hole() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let view = view_id();
    let mut owner = SceneOwner::new();
    let mut version = |badge: Color| {
        let mut writer = owner.writer();
        let fallback = OpaqueColor::try_new(Color::rgb(30, 30, 40)).expect("an opaque colour");
        writer.set_background(SceneBackground::for_window(fallback, true));
        let mut content = BoundaryContent::builder();
        let clip = RRect::from_rect_circular(VIEW, 14.0);
        let clip = EffectLayer::from(ClipRRectLayer::new(clip, Clip::AntiAlias));
        content.push_effect(clip, RenderId::new(2), 0);
        let list = picture(|canvas| {
            canvas.draw_native_view(view, VIEW);
            canvas.draw_rect(Rect::from_ltrb(24.0, 24.0, 30.0, 30.0), &Paint::fill(badge));
        });
        let drawn = writer.next_content_version().expect("a content version");
        content.chunk(Arc::new(Chunk::new(RenderId::new(2), 0, drawn, list)));
        writer.push(SceneOp::Publish {
            node: writer.current().root(),
            content: Arc::new(content.finish()),
        });
        let surface = SurfaceKey::new((SIDE, SIDE), flui_foundation::SurfaceGeneration::ZERO);
        owner.apply(surface).expect("the scene applies");
        Scene::from_version(owner.current().clone())
    };
    let mut capture = (renderer.retained_capture((SIDE, SIDE))).expect("a capture");
    let mut draw = |scene: &Scene, damage: Option<Rect<f64>>| {
        match damage {
            Some(damage) => capture.mark_dirty(damage),
            None => capture.mark_full_repaint(),
        }
        capture.render_scene(scene).expect("the frame draws");
        let is_partial = matches!(capture.last_plan(), Some(FramePlan::RetainedPartial(_)));
        let bytes = capture.read_rgba().expect("a readback");
        (is_partial, bytes.as_chunks::<4>().0.to_vec())
    };
    let first = version(Color::RED);
    let _ = draw(&first, None);
    let _ = draw(&first, Some(Rect::from_ltrb(0.0, 0.0, 1.0, 1.0)));
    // A band across a corner of the view, its middle and the badge.
    let second = version(Color::GREEN);
    let (is_partial, partial) = draw(&second, Some(Rect::from_ltrb(0.0, 10.0, 32.0, 32.0)));
    assert!(is_partial, "the second frame draws a part");
    let (_, whole) = draw(&second, None);
    let at = |pixels: &[[u8; 4]], x: u32, y: u32| pixels[(y * SIDE + x) as usize];
    for pixels in [&partial, &whole] {
        assert_eq!(at(pixels, 4, 20), [0; 4], "past the view the desktop shows");
        assert_eq!(at(pixels, 11, 13), [30, 30, 40, 255], "behind the corner");
        assert_eq!(at(pixels, 20, 40), [0; 4], "the hole");
        assert_eq!(at(pixels, 27, 27), [0, 255, 0, 255], "over the view");
    }
    assert_eq!(
        partial, whole,
        "a part drawn again is what the whole frame draws"
    );
}

/// A scene whose view of [`VIEW`]'s box stands between pixels.
pub(crate) struct BetweenPixels {
    pub(crate) name: &'static str,
    pub(crate) scene: Scene,
    /// The pixels the view is brought onto.
    #[cfg_attr(
        not(feature = "testing"),
        expect(
            dead_code,
            reason = "read by the placement tests, which need `testing`"
        )
    )]
    pub(crate) stands: Rect<f64>,
    /// Those of them its hole takes.
    pub(crate) hole: Rect<f64>,
}

/// Such scenes: at rest, under a move that is carried in whole pixels of its own (ADR-0425 §3),
/// where the box is no whole number of pixels wide, and under clips whose edges are between pixels.
pub(crate) fn scenes_between_pixels(view: NativeViewId) -> Vec<BetweenPixels> {
    let scene = |around: &[Push<'_>]| {
        let mut builder = SceneBuilder::new();
        page(&mut builder);
        for push in around {
            push(&mut builder);
        }
        builder.add_picture(picture(|canvas| canvas.draw_native_view(view, VIEW)));
        for _ in around {
            builder.pop();
        }
        builder.build()
    };
    let by = |x, y| Matrix4::translation(x, y, 0.0);
    let rest = |matrix| {
        move |builder: &mut SceneBuilder| {
            builder.push_transform(TransformLayer::at_rest(matrix));
        }
    };
    let slide = |builder: &mut SceneBuilder| {
        builder.push_transform(TransformLayer::moving(by(0.6, 0.6)));
    };
    let clip = |builder: &mut SceneBuilder| {
        let cut = Rect::from_ltrb(20.6, 0.0, 40.4, 64.0);
        builder.push_clip_rect(cut, Clip::AntiAlias);
    };
    let edges = Rect::from_ltrb;
    let row = |name, around: &[Push<'_>], stands, hole| BetweenPixels {
        name,
        scene: scene(around),
        stands,
        hole,
    };
    let still = edges(10.0, 13.0, 50.0, 53.0);
    let slid = edges(12.0, 13.0, 52.0, 53.0);
    let stretched = edges(10.0, 12.0, 51.0, 53.0);
    vec![
        row("at rest", &[&rest(by(0.4, 0.6))], still, still),
        row("moving", &[&slide, &rest(by(0.6, 0.4))], slid, slid),
        row(
            "stretched",
            &[&rest(Matrix4::scaling(1.01, 1.01, 1.0))],
            stretched,
            stretched,
        ),
        row("clipped", &[&clip], VIEW, edges(21.0, 12.0, 40.0, 52.0)),
    ]
}

/// The hole takes whole pixels, those the window is told the view stands on
/// (`the_placement_is_on_the_pixels_of_the_hole`): no edge of the page shows through between them.
#[test]
fn the_hole_of_a_view_between_pixels_is_whole() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    for BetweenPixels {
        name, scene, hole, ..
    } in scenes_between_pixels(view_id())
    {
        for (at, [.., alpha]) in pixels(&renderer, &scene).iter().enumerate() {
            let (x, y) = (at as u32 % SIDE, at as u32 / SIDE);
            let is_in = hole.contains(Point::new(f64::from(x) + 0.5, f64::from(y) + 0.5));
            assert_eq!(*alpha, if is_in { 0 } else { 255 }, "{name}, at {x}, {y}");
        }
    }
}

/// A view drawn twice shows where it is painted last, and the page is whole where it was drawn
/// before: nothing of the view would stand behind a hole there.
#[test]
fn a_view_drawn_twice_leaves_one_hole() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let view = view_id();
    let mut builder = SceneBuilder::new();
    page(&mut builder);
    let before = Rect::from_ltrb(0.0, 0.0, 8.0, 8.0);
    builder.add_picture(picture(|canvas| canvas.draw_native_view(view, before)));
    builder.push_offset(Offset::new(1.0, 0.0));
    builder.add_picture(picture(|canvas| canvas.draw_native_view(view, VIEW)));
    builder.pop();
    let shown = pixels(&renderer, &builder.build());
    let alpha = |x: u32, y: u32| shown[(y * SIDE + x) as usize][3];
    assert_eq!((alpha(4, 4), alpha(30, 30)), (255, 0));
}
