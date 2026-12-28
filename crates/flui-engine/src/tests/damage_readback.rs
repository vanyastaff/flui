//! Partial frames on the GPU: the damage a `LayerDiffer` produces, rendered
//! through the retained target, read back.
//!
//! Every test drives [`RetainedCapture`](crate::tests::retained_capture::RetainedCapture),
//! which runs each frame through the windowed renderer's own
//! `FrameProtocol` (plan, target selection, clear, commit, the unmanaged
//! frame's bookkeeping) and `record_frame_content`. The sample points are chosen so
//! a broken implementation fails: a pixel outside the damage that a full
//! repaint would overwrite, a pixel the old position left behind, a pixel
//! whose colour depends on whether the partial clear ran first.

use flui_foundation::RenderId;
use flui_foundation::TextDirection;
use flui_foundation::geometry::{Matrix4, Offset, Rect};
use flui_layer::{
    BackdropFilterLayer, ContentToken, DamageRegion, Layer, LayerDiffer, LayerNode, LayerTree,
    OffsetLayer, PictureLayer, Scene, StampedTree, TransformLayer,
};
use flui_painting::paint::{BlendMode, FilterLength, ImageFilter, Path};
use flui_painting::styling::Color;
use flui_painting::typography::{TextSpan, TextStyle};
use flui_painting::{Canvas, TextPainter, paint::Paint};

use crate::frame::damage::FramePlan;
use crate::frame::region_cost::RegionShape;
use crate::tests::retained_capture::RetainedCapture;

mod layer_effects;
mod region_frames;
mod removed_content;

const SIDE: u32 = 128;

#[test]
fn retained_frame_submits_once_and_recovers_without_changing_committed_pixels() {
    use crate::device::domain::PreparedIrLimits;
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let mut capture = renderer
        .retained_capture_with_limits(
            (SIDE, SIDE),
            PreparedIrLimits {
                frame_submissions: 1,
                ..PreparedIrLimits::default()
            },
        )
        .expect("capture");
    let root = ContentToken::mint();
    let token = ContentToken::mint();
    let build = |color| {
        scene(
            &root,
            &[Boundary {
                id: 2,
                token: &token,
                at: Offset::ZERO,
                paint: &|canvas: &mut Canvas| {
                    canvas.draw_rect(
                        Rect::from_xywh(0.0, 0.0, f64::from(SIDE), f64::from(SIDE)),
                        &Paint::fill(color),
                    );
                },
            }],
            None,
        )
    };
    let green = build(Color::GREEN);
    capture.mark_full_repaint();
    capture
        .render_scene(&green)
        .expect("direct clear and content share one submission");
    capture.require_intermediate();
    warm(&mut capture, &green);
    let before = capture.read_retained_rgba().expect("committed green");
    let damage = Rect::from_xywh(8.0, 8.0, 16.0, 16.0);
    capture.mark_dirty(damage);
    capture.fail_next_frame_after_begin();
    assert!(capture.render_scene(&build(Color::RED)).is_err());
    assert_eq!(
        capture.read_retained_rgba().expect("previous image"),
        before
    );
    capture
        .render_scene(&green)
        .expect("full retry after failed encoding");
    capture.mark_dirty(damage);
    capture
        .render_scene(&build(Color::RED))
        .expect("seed, content and presentation share one submission");
    assert!(matches!(
        capture.last_plan(),
        Some(FramePlan::RetainedPartial(_))
    ));
    let pixels = capture.read_rgba().expect("presented image");
    assert_eq!(px(&pixels, 12, 12), [255, 0, 0, 255]);
    assert_eq!(px(&pixels, 80, 80), [0, 255, 0, 255]);
}

fn id(raw: usize) -> RenderId {
    RenderId::new(raw)
}

/// One boundary of a test scene: a stamped `OffsetLayer` at `at` holding the
/// picture `paint` records at its origin.
#[derive(Clone, Copy)]
struct Boundary<'a> {
    id: usize,
    token: &'a ContentToken,
    at: Offset<f64>,
    paint: &'a dyn Fn(&mut Canvas),
}

/// A root stamped as the paint pass stamps a `RenderView`, over the given
/// boundaries and, when set, a backdrop filter drawn after them.
fn scene(
    root: &ContentToken,
    boundaries: &[Boundary<'_>],
    backdrop: Option<Rect<f64>>,
) -> Authored {
    scene_with_backdrop(
        root,
        boundaries,
        backdrop.map(|bounds| (bounds, ImageFilter::blur(FilterLength::new(3.0)))),
    )
}

/// [`scene`] with the backdrop's filter named.
fn scene_with_backdrop(
    root: &ContentToken,
    boundaries: &[Boundary<'_>],
    backdrop: Option<(Rect<f64>, ImageFilter)>,
) -> Authored {
    let mut tree = StampedTree::new(
        LayerNode::new(Layer::from(TransformLayer::at_rest(Matrix4::IDENTITY)))
            .with_boundary(id(1), root.clone()),
    );
    let root_id = tree.root();
    for boundary in boundaries {
        let layer = tree.push_child(
            root_id,
            LayerNode::new(Layer::from(OffsetLayer::new(boundary.at)))
                .with_boundary(id(boundary.id), boundary.token.clone()),
        );
        let mut canvas = Canvas::new();
        (boundary.paint)(&mut canvas);
        tree.push_child(layer, Layer::from(PictureLayer::new(canvas.finish())));
    }
    if let Some((bounds, filter)) = backdrop {
        tree.push_child(
            root_id,
            Layer::from(BackdropFilterLayer::new(filter, BlendMode::SrcOver, bounds)),
        );
    }
    Authored::new(tree)
}

/// A hand-built scene with the stamped tree it was made from: the differ
/// reads the tree's boundary stamps, which the scene's version does not keep.
struct Authored {
    tree: StampedTree,
    scene: Scene,
}

impl Authored {
    fn new(tree: StampedTree) -> Self {
        let scene = Scene::new(flui_layer::LayerTree::clone(&tree));
        Self { tree, scene }
    }
}

impl std::ops::Deref for Authored {
    type Target = Scene;

    fn deref(&self) -> &Scene {
        &self.scene
    }
}

/// Hands `region` to the capture the way the raster executor hands it to a
/// backend.
fn apply(capture: &mut RetainedCapture, region: DamageRegion) {
    capture.apply_damage(region);
}

/// Renders `scene` after applying `region`, asserting the plan it ran.
fn frame(
    capture: &mut RetainedCapture,
    scene: &Scene,
    region: DamageRegion,
    plan: fn(FramePlan) -> bool,
) {
    apply(capture, region);
    capture.render_scene(scene).expect("the frame renders");
    let ran = capture.last_plan();
    assert!(
        ran.is_some_and(plan),
        "unexpected plan {ran:?} for {region:?}"
    );
}

/// Re-renders `scene` with a one-pixel damage, which a capture whose target
/// is not valid renders in full into the target: the warm-up every partial
/// frame after a direct one pays.
fn warm(capture: &mut RetainedCapture, scene: &Scene) {
    capture.mark_dirty(Rect::from_ltrb(0.0, 0.0, 1.0, 1.0));
    capture.render_scene(scene).expect("the warm-up renders");
    assert_eq!(capture.last_plan(), Some(FramePlan::RetainedFull));
}

fn px(pixels: &[u8], x: u32, y: u32) -> [u8; 4] {
    let i = ((y * SIDE + x) * 4) as usize;
    [pixels[i], pixels[i + 1], pixels[i + 2], pixels[i + 3]]
}

fn near(actual: [u8; 4], expected: [u8; 4], tolerance: u8) -> bool {
    actual
        .iter()
        .zip(expected)
        .all(|(&a, e)| a.abs_diff(e) <= tolerance)
}

const WHITE: [u8; 4] = [255, 255, 255, 255];
const RED: [u8; 4] = [255, 0, 0, 255];
const BLUE: [u8; 4] = [0, 0, 255, 255];
const GREEN: [u8; 4] = [0, 255, 0, 255];

fn square(color: Color) -> impl Fn(&mut Canvas) {
    move |canvas: &mut Canvas| {
        canvas.draw_rect(Rect::from_xywh(0.0, 0.0, 16.0, 16.0), &Paint::fill(color));
    }
}

/// A box moves from A to A′ with another box B standing still, and a
/// sentinel painted into the retained target at C, outside the damage,
/// stands for the previous frame's pixels there.
///
/// - Old A reads white: damage computed from the new bounds only leaves the
///   box's last frame there.
/// - A′ reads red.
/// - C still reads the sentinel: a full repaint, or a scissor that is
///   ignored, overwrites it.
/// - B still reads blue.
#[test]
fn a_moved_box_repaints_its_old_and_new_positions_only() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let mut capture = renderer
        .retained_capture((SIDE, SIDE))
        .expect("capture target");
    let (root, moving, still) = (
        ContentToken::mint(),
        ContentToken::mint(),
        ContentToken::mint(),
    );
    let red = square(Color::RED);
    let blue = square(Color::BLUE);
    let build = |at: Offset<f64>| {
        scene(
            &root,
            &[
                Boundary {
                    id: 2,
                    token: &moving,
                    at,
                    paint: &red,
                },
                Boundary {
                    id: 3,
                    token: &still,
                    at: Offset::new(80.0, 80.0),
                    paint: &blue,
                },
            ],
            None,
        )
    };
    let (a, a_moved) = (Offset::new(8.0, 8.0), Offset::new(8.0, 48.0));
    let mut differ = LayerDiffer::default();

    let first = build(a);
    let region = differ.diff(&first.tree, (SIDE, SIDE));
    frame(&mut capture, &first, region, |plan| {
        plan == FramePlan::Direct
    });
    warm(&mut capture, &first);

    let sentinel = (80, 8, 8, 8);
    capture.paint_retained(sentinel, GREEN);

    let second = build(a_moved);
    let region = differ.diff(&second.tree, (SIDE, SIDE));
    assert!(matches!(region, DamageRegion::Region(_)), "{region:?}");
    frame(&mut capture, &second, region, |plan| {
        matches!(plan, FramePlan::RetainedPartial(_))
    });

    let pixels = capture.read_rgba().expect("readback");
    assert_eq!(
        px(&pixels, 16, 16),
        WHITE,
        "the box's old position is cleared"
    );
    assert_eq!(
        px(&pixels, 16, 56),
        RED,
        "the box's new position is painted"
    );
    assert_eq!(
        px(&pixels, 84, 12),
        GREEN,
        "pixels outside the damage are the previous frame's, untouched"
    );
    assert_eq!(px(&pixels, 88, 88), BLUE, "the still box is untouched");
}

/// A backdrop blur whose tile mode is `Clamp` reads the backdrop only its
/// kernel's reach around its bounds, so a box moving far from it repaints a
/// partial frame equal to a full one, with the backdrop's pixels kept.
#[test]
fn a_clamp_backdrop_blur_with_damage_outside_its_reach_gives_a_partial_frame() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let (root, moving, still) = (
        ContentToken::mint(),
        ContentToken::mint(),
        ContentToken::mint(),
    );
    let red = square(Color::RED);
    let blue = square(Color::BLUE);
    let glass = Rect::from_xywh(4.0, 4.0, 24.0, 24.0);
    let build = |at: Offset<f64>| {
        scene_with_backdrop(
            &root,
            &[
                Boundary {
                    id: 2,
                    token: &still,
                    at: Offset::new(8.0, 8.0),
                    paint: &blue,
                },
                Boundary {
                    id: 3,
                    token: &moving,
                    at,
                    paint: &red,
                },
            ],
            Some((
                glass,
                ImageFilter::blur_with_tile_mode(
                    FilterLength::new(3.0),
                    FilterLength::new(3.0),
                    flui_painting::paint::TileMode::Clamp,
                ),
            )),
        )
    };
    let before = build(Offset::new(96.0, 64.0));
    let after = build(Offset::new(96.0, 100.0));
    let mut differ = LayerDiffer::default();
    let _ = differ.diff(&before.tree, (SIDE, SIDE));
    let DamageRegion::Region(damage) = differ.diff(&after.tree, (SIDE, SIDE)) else {
        panic!("a box moving far from a Clamp backdrop damages a region");
    };
    let damage = damage.bounds();
    assert!(
        damage.left() >= 64,
        "the damage stays away from the backdrop's reach: {damage:?}"
    );

    let (partial, full) = partial_and_full(&renderer, &before, &after);
    let mismatches = mismatches(&partial, &full, 2);
    assert!(
        mismatches.is_empty(),
        "partial and full frames differ at (x, y, partial, full): {mismatches:?}"
    );
    assert_ne!(
        px(&full, 16, 16),
        WHITE,
        "precondition: the backdrop blurs the still box under it"
    );
}

/// Content inside the damage blends over the background, not over what the
/// previous frame left there: 50% blue over the partial clear reads light
/// blue, where 50% blue over the old opaque red would read purple.
#[test]
fn the_partial_clear_runs_before_content() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let mut capture = renderer
        .retained_capture((SIDE, SIDE))
        .expect("capture target");
    let root = ContentToken::mint();
    let red = square(Color::RED);
    let translucent_blue = square(Color::rgba(0, 0, 255, 128));
    let build = |token: &ContentToken, paint: &dyn Fn(&mut Canvas)| {
        scene(
            &root,
            &[Boundary {
                id: 2,
                token,
                at: Offset::new(40.0, 40.0),
                paint,
            }],
            None,
        )
    };
    let mut differ = LayerDiffer::default();
    let first = build(&ContentToken::mint(), &red);
    let region = differ.diff(&first.tree, (SIDE, SIDE));
    frame(&mut capture, &first, region, |plan| {
        plan == FramePlan::Direct
    });
    warm(&mut capture, &first);

    let second = build(&ContentToken::mint(), &translucent_blue);
    let region = differ.diff(&second.tree, (SIDE, SIDE));
    frame(&mut capture, &second, region, |plan| {
        matches!(plan, FramePlan::RetainedPartial(_))
    });

    let pixels = capture.read_rgba().expect("readback");
    let center = px(&pixels, 48, 48);
    assert!(
        near(center, [127, 127, 255, 255], 3),
        "50% blue over the cleared background, got {center:?} (purple means the \
         partial frame blended over the previous frame's red)"
    );
}

fn many_backdrops_and_mask_render_with_default_profile(renderer: &crate::HeadlessRenderer) {
    use flui_layer::ShaderMaskLayer;
    use flui_painting::paint::Shader;
    let mut tree = LayerTree::new(Layer::from(TransformLayer::at_rest(Matrix4::IDENTITY)));
    let root = tree.root();
    let mut background = Canvas::new();
    background.draw_rect(
        Rect::from_xywh(0.0, 0.0, f64::from(SIDE), f64::from(SIDE)),
        &Paint::fill(Color::rgb(0, 255, 0)),
    );
    tree.push_child(root, Layer::from(PictureLayer::new(background.finish())));
    for _ in 0..40 {
        tree.push_child(
            root,
            Layer::from(BackdropFilterLayer::new(
                ImageFilter::blur(FilterLength::new(1.0)),
                BlendMode::SrcOver,
                Rect::from_xywh(8.0, 8.0, 16.0, 16.0),
            )),
        );
    }
    let mask = tree.push_child(
        root,
        Layer::from(ShaderMaskLayer::new(
            Shader::solid(Color::WHITE),
            BlendMode::Modulate,
            Rect::from_xywh(64.0, 64.0, 16.0, 16.0),
        )),
    );
    let mut child = Canvas::new();
    child.draw_rect(
        Rect::from_xywh(64.0, 64.0, 16.0, 16.0),
        &Paint::fill(Color::RED),
    );
    tree.push_child(mask, Layer::from(PictureLayer::new(child.finish())));
    let scene = Scene::new(tree);
    let mut capture = renderer
        .retained_capture((SIDE, SIDE))
        .expect("many-effects capture");
    capture.require_intermediate();
    capture
        .render_scene(&scene)
        .expect("default profile admits forty backdrop cards plus mask");
    let pixels = capture.read_rgba().expect("many-effects readback");
    assert_eq!(
        px(&pixels, 40, 40),
        [0, 255, 0, 255],
        "backdrop processing preserves exterior"
    );
    assert_eq!(
        px(&pixels, 72, 72),
        [255, 0, 0, 255],
        "last shader mask is actually rendered"
    );
}

/// A retained target that is not known to hold the last frame is never
/// trusted after resize. A failed frame before submission preserves the
/// retained image and leaves a full retry owed; the retry then overwrites
/// stale pixels.
#[test]
fn an_invalid_target_promotes_to_full() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let root = ContentToken::mint();
    let token = ContentToken::mint();
    let red = square(Color::RED);
    let still = scene(
        &root,
        &[Boundary {
            id: 2,
            token: &token,
            at: Offset::new(8.0, 8.0),
            paint: &red,
        }],
        None,
    );
    let sentinel = (80, 80, 8, 8);
    let small = Rect::from_ltrb(0.0, 0.0, 2.0, 2.0);

    // A frame that fails after beginning the target.
    let mut capture = renderer
        .retained_capture((SIDE, SIDE))
        .expect("capture target");
    capture.mark_full_repaint();
    capture.render_scene(&still).expect("first frame");
    warm(&mut capture, &still);
    capture.paint_retained(sentinel, GREEN);
    // Repeat partial frames in place: each frame must preserve untouched
    // retained pixels outside the damage rect.
    for _ in 0..4 {
        capture.mark_dirty(small);
        capture
            .render_scene(&still)
            .expect("reused partial retained frame");
        let pixels = capture.read_rgba().expect("reused retained readback");
        assert_eq!(
            px(&pixels, 84, 84),
            GREEN,
            "copy preserves undamaged pixels across slot swaps"
        );
        assert_eq!(px(&pixels, 16, 16), [255, 0, 0, 255]);
    }
    capture.fail_next_frame_after_begin();
    capture.mark_dirty(small);
    assert!(
        capture.render_scene(&still).is_err(),
        "the injected failure"
    );
    let committed = capture
        .read_retained_rgba()
        .expect("committed readback after failure");
    assert_eq!(
        px(&committed, 84, 84),
        GREEN,
        "failed candidate must preserve the previous committed pixels"
    );
    capture.mark_dirty(small);
    capture.render_scene(&still).expect("the retry renders");
    assert_eq!(
        capture.last_plan(),
        Some(FramePlan::Direct),
        "full retry uses the direct surface when no intermediate is required"
    );
    let pixels = capture.read_rgba().expect("readback");
    assert_eq!(
        px(&pixels, 84, 84),
        WHITE,
        "the stale sentinel is repainted"
    );
    capture.mark_dirty(small);
    capture
        .render_scene(&still)
        .expect("retained target is rewarmed after direct retry");
    assert_eq!(capture.last_plan(), Some(FramePlan::RetainedFull));
    let committed = capture
        .read_retained_rgba()
        .expect("committed retry readback");
    assert_eq!(px(&committed, 84, 84), WHITE);
    capture.mark_dirty(small);
    capture
        .render_scene(&still)
        .expect("next partial frame progresses");
    assert!(matches!(
        capture.last_plan(),
        Some(FramePlan::RetainedPartial(_))
    ));

    // A resize.
    let mut capture = renderer
        .retained_capture((SIDE, SIDE))
        .expect("capture target");
    capture.mark_full_repaint();
    capture.render_scene(&still).expect("first frame");
    warm(&mut capture, &still);
    capture.paint_retained(sentinel, GREEN);
    capture.resize(SIDE, SIDE);
    capture
        .render_scene(&still)
        .expect("the frame after the resize");
    assert_eq!(capture.last_plan(), Some(FramePlan::Direct));
    capture.mark_dirty(small);
    capture
        .render_scene(&still)
        .expect("the next partial frame");
    assert_eq!(
        capture.last_plan(),
        Some(FramePlan::RetainedFull),
        "the target missed the direct frame, so the partial one renders in full"
    );
    let pixels = capture.read_rgba().expect("readback");
    assert_eq!(
        px(&pixels, 84, 84),
        WHITE,
        "the stale sentinel is repainted"
    );

    // A full frame rendered straight into the surface, with no resize: the
    // target did not see it, so it no longer holds the last frame.
    let mut capture = renderer
        .retained_capture((SIDE, SIDE))
        .expect("capture target");
    capture.mark_full_repaint();
    capture.render_scene(&still).expect("first frame");
    warm(&mut capture, &still);
    capture.paint_retained(sentinel, GREEN);
    capture.mark_full_repaint();
    capture.render_scene(&still).expect("the direct frame");
    assert_eq!(capture.last_plan(), Some(FramePlan::Direct));
    capture.mark_dirty(small);
    capture
        .render_scene(&still)
        .expect("the next partial frame");
    assert_eq!(
        capture.last_plan(),
        Some(FramePlan::RetainedFull),
        "a direct frame invalidates the target"
    );
    let pixels = capture.read_rgba().expect("readback");
    assert_eq!(
        px(&pixels, 84, 84),
        WHITE,
        "the stale sentinel is repainted"
    );
}

/// A frame rendered outside the damage protocol (a hot-reload plugin's
/// scene lent to its window slot) is followed by a full frame, on
/// a surface that renders every frame through the retained target: the
/// producer diffs against the last scene IT submitted, which is no longer
/// what the target and the screen hold.
///
/// Both a partial region and an unchanged one must repaint everything; a
/// pixel far from the damage reads the app's background, not the plugin's
/// green.
#[test]
fn a_frame_outside_the_protocol_is_followed_by_a_full_one() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let (root, card, plugin_root, plugin) = (
        ContentToken::mint(),
        ContentToken::mint(),
        ContentToken::mint(),
        ContentToken::mint(),
    );
    let red = square(Color::RED);
    let flood = |canvas: &mut Canvas| {
        canvas.draw_rect(
            Rect::from_xywh(0.0, 0.0, 128.0, 128.0),
            &Paint::fill(Color::rgba(0, 255, 0, 255)),
        );
    };
    let app = |at: Offset<f64>| {
        scene(
            &root,
            &[Boundary {
                id: 2,
                token: &card,
                at,
                paint: &red,
            }],
            None,
        )
    };
    let plugin_scene = scene(
        &plugin_root,
        &[Boundary {
            id: 2,
            token: &plugin,
            at: Offset::ZERO,
            paint: &flood,
        }],
        None,
    );

    for resume_with_change in [true, false] {
        let mut capture = renderer
            .retained_capture((SIDE, SIDE))
            .expect("capture target");
        capture.require_intermediate();
        let mut differ = LayerDiffer::default();
        let first = app(Offset::new(8.0, 8.0));
        let region = differ.diff(&first.tree, (SIDE, SIDE));
        frame(&mut capture, &first, region, |plan| {
            plan == FramePlan::RetainedFull
        });

        capture
            .render_unmanaged(&plugin_scene)
            .expect("the plugin frame");
        assert_eq!(capture.last_plan(), Some(FramePlan::RetainedFull));
        assert_eq!(
            px(&capture.read_rgba().expect("readback"), 100, 100),
            GREEN,
            "precondition: the plugin frame is on screen"
        );

        let resumed = if resume_with_change {
            app(Offset::new(8.0, 12.0))
        } else {
            app(Offset::new(8.0, 8.0))
        };
        let region = differ.diff(&resumed.tree, (SIDE, SIDE));
        assert_eq!(
            matches!(region, DamageRegion::Region(_)),
            resume_with_change,
            "precondition: the producer sees only its own scenes: {region:?}"
        );
        frame(&mut capture, &resumed, region, |plan| {
            plan == FramePlan::RetainedFull
        });
        let pixels = capture.read_rgba().expect("readback");
        assert_eq!(
            px(&pixels, 100, 100),
            WHITE,
            "the plugin's pixels are gone (resumed with a change: {resume_with_change})"
        );
        assert_eq!(px(&pixels, 14, 18), RED, "the app's box is painted");
    }
}

/// Renders `after` in full on a fresh capture and returns its pixels.
fn full_frame_pixels(renderer: &crate::headless::HeadlessRenderer, after: &Scene) -> Vec<u8> {
    let mut full = renderer
        .retained_capture((SIDE, SIDE))
        .expect("capture target");
    full.mark_full_repaint();
    full.render_scene(after).expect("full frame");
    full.read_rgba().expect("readback")
}

/// The first few pixels where `partial` and `full` differ by more than
/// `tolerance` in any channel, as `(x, y, partial, full)`.
fn mismatches(partial: &[u8], full: &[u8], tolerance: u8) -> Vec<(u32, u32, [u8; 4], [u8; 4])> {
    (0..SIDE)
        .flat_map(|y| (0..SIDE).map(move |x| (x, y)))
        .filter_map(|(x, y)| {
            let (p, f) = (px(partial, x, y), px(full, x, y));
            (!near(p, f, tolerance)).then_some((x, y, p, f))
        })
        .take(8)
        .collect()
}

/// Axis-aligned reflections and half-turns preserve the analytical shadow's
/// silhouette and soft penumbra, rather than feeding a negative width or
/// height to its distance field. Each row places the same device-space card
/// through a different transform and compares it with the untransformed one.
#[test]
fn reflected_shadow_matches_its_untransformed_shape() {
    use flui_foundation::geometry::RRect;

    /// A transform and the local card origin it maps onto the reference's
    /// device rectangle, `(40, 20)..(80, 60)`.
    type Placement = fn(&mut Canvas) -> (f64, f64);
    fn untransformed(_: &mut Canvas) -> (f64, f64) {
        (40.0, 20.0)
    }
    fn horizontal_reflection(canvas: &mut Canvas) -> (f64, f64) {
        canvas.translate(100.0, 0.0);
        canvas.scale(-1.0, 1.0);
        (20.0, 20.0)
    }
    fn vertical_reflection(canvas: &mut Canvas) -> (f64, f64) {
        canvas.translate(0.0, 80.0);
        canvas.scale(1.0, -1.0);
        (40.0, 20.0)
    }
    fn half_turn(canvas: &mut Canvas) -> (f64, f64) {
        canvas.translate(120.0, 80.0);
        canvas.rotate(std::f64::consts::PI);
        (40.0, 20.0)
    }

    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let (root, card) = (ContentToken::mint(), ContentToken::mint());
    let capture = |place: Placement| {
        let paint = move |canvas: &mut Canvas| {
            canvas.draw_rect(
                Rect::from_xywh(0.0, 0.0, f64::from(SIDE), f64::from(SIDE)),
                &Paint::fill(Color::WHITE),
            );
            let (left, top) = place(canvas);
            let shape = Path::from_rrect(RRect::from_rect_circular(
                Rect::from_xywh(left, top, 40.0, 40.0),
                8.0,
            ));
            canvas.draw_shadow(&shape, Color::BLACK, 2.0);
        };
        let scene = scene(
            &root,
            &[Boundary {
                id: 2,
                token: &card,
                at: Offset::ZERO,
                paint: &paint,
            }],
            None,
        );
        full_frame_pixels(&renderer, &scene)
    };
    let reference = capture(untransformed);
    let samples = [
        ("center", 60, 40),
        ("upper penumbra", 60, 18),
        ("lower penumbra", 60, 63),
        ("left penumbra", 38, 40),
        ("right penumbra", 82, 40),
    ];
    for (name, x, y) in samples {
        assert_ne!(
            px(&reference, x, y),
            WHITE,
            "precondition: {name} contains shadow ink"
        );
    }
    assert_eq!(px(&reference, 20, 40), WHITE, "reference exterior");

    let rows: [(&str, Placement); 3] = [
        ("horizontal reflection", horizontal_reflection),
        ("vertical reflection", vertical_reflection),
        ("half turn", half_turn),
    ];
    let mut failures = Vec::new();
    for (row, place) in rows {
        let transformed = capture(place);
        for (name, x, y) in samples {
            let (expected, actual) = (px(&reference, x, y), px(&transformed, x, y));
            if !near(actual, expected, 2) {
                failures.push(format!("{row}, {name}: {actual:?}, reference {expected:?}"));
            }
        }
        let exterior = px(&transformed, 20, 40);
        if exterior != WHITE {
            failures.push(format!("{row}, exterior: {exterior:?}"));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// A frame rendered partially over its predecessor equals the same frame
/// rendered in full, everywhere: inside the damage (text with its glyph
/// overflow, a shadow, a dst-reading blend), where a backdrop filter reads
/// across the damage edge, and outside it.
#[test]
fn partial_equals_full_inside_damage() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let text = |word: &'static str| {
        move |canvas: &mut Canvas| {
            let mut painter = TextPainter::new()
                .with_text(
                    TextSpan::new(word).with_style(
                        TextStyle::new()
                            .with_font_size(14.0)
                            .with_color(Color::BLACK),
                    ),
                )
                .with_text_direction(TextDirection::Ltr);
            painter
                .layout(
                    &mut flui_painting::TextContext::new(&flui_painting::FontCollection::new()),
                    0.0,
                    100.0,
                )
                .expect("readback fixture has valid layout inputs");
            let shadow = Path::rectangle(Rect::from_xywh(0.0, 20.0, 30.0, 8.0));
            canvas.draw_shadow(&shadow, Color::BLACK, 3.0);
            painter.paint(canvas, Offset::ZERO);
            canvas.draw_rect(
                Rect::from_xywh(4.0, 4.0, 12.0, 12.0),
                &Paint::fill(Color::rgba(0, 128, 255, 255)).with_blend_mode(BlendMode::Multiply),
            );
        }
    };
    let static_art = |canvas: &mut Canvas| {
        canvas.draw_rect(
            Rect::from_xywh(0.0, 0.0, 30.0, 30.0),
            &Paint::fill(Color::rgba(255, 160, 0, 255)),
        );
        canvas.draw_rect(
            Rect::from_xywh(8.0, 8.0, 14.0, 14.0),
            &Paint::fill(Color::rgba(0, 0, 255, 255)).with_blend_mode(BlendMode::Multiply),
        );
    };
    let (root, fixed) = (ContentToken::mint(), ContentToken::mint());
    let hello = text("Hello");
    let world = text("World");
    let build = |token: &ContentToken, paint: &dyn Fn(&mut Canvas)| {
        scene(
            &root,
            &[
                Boundary {
                    id: 2,
                    token,
                    at: Offset::new(10.0, 10.0),
                    paint,
                },
                Boundary {
                    id: 3,
                    token: &fixed,
                    at: Offset::new(90.0, 90.0),
                    paint: &static_art,
                },
            ],
            Some(Rect::from_xywh(30.0, 30.0, 40.0, 30.0)),
        )
    };
    let before = build(&ContentToken::mint(), &hello);
    let after = build(&ContentToken::mint(), &world);

    // Partial: the previous frame, then the new one over it.
    let mut partial = renderer
        .retained_capture((SIDE, SIDE))
        .expect("capture target");
    let mut differ = LayerDiffer::default();
    let region = differ.diff(&before.tree, (SIDE, SIDE));
    frame(&mut partial, &before, region, |plan| {
        plan == FramePlan::Direct
    });
    warm(&mut partial, &before);
    let region = differ.diff(&after.tree, (SIDE, SIDE));
    let DamageRegion::Region(damage) = region else {
        panic!("the text change is a partial region, got {region:?}");
    };
    let damage = damage.bounds();
    assert!(
        damage.right() >= 70 && damage.bottom() >= 60,
        "the damage reaches the backdrop and joins it: {damage:?}"
    );
    frame(&mut partial, &after, region, |plan| {
        matches!(plan, FramePlan::RetainedPartial(_))
    });
    let partial_pixels = partial.read_rgba().expect("readback");

    // Full: the new frame alone.
    let mut full = renderer
        .retained_capture((SIDE, SIDE))
        .expect("capture target");
    full.mark_full_repaint();
    full.render_scene(&after).expect("full frame");
    let full_pixels = full.read_rgba().expect("readback");

    let mismatches: Vec<(u32, u32, [u8; 4], [u8; 4])> = (0..SIDE)
        .flat_map(|y| (0..SIDE).map(move |x| (x, y)))
        .filter_map(|(x, y)| {
            let (p, f) = (px(&partial_pixels, x, y), px(&full_pixels, x, y));
            (!near(p, f, 2)).then_some((x, y, p, f))
        })
        .take(8)
        .collect();
    assert!(
        mismatches.is_empty(),
        "partial and full frames differ at (x, y, partial, full): {mismatches:?}"
    );
    assert_ne!(
        px(&full_pixels, 100, 100),
        WHITE,
        "precondition: the static art painted"
    );
}

/// A picture that draws an external texture keeps its boundary's token when
/// the texture's producer hands over a new frame behind the same id, as a
/// video decoder or a camera does: the next frame repaints the texture's
/// rect and shows the new content, rather than finding the scene unchanged
/// and presenting the old frame.
#[test]
fn an_updated_texture_repaints_under_an_unchanged_picture() {
    use flui_painting::paint::{FilterQuality, TextureId};

    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let mut capture = renderer
        .retained_capture((SIDE, SIDE))
        .expect("capture target");
    let texture = TextureId::new(41);
    capture.set_solid_texture(texture, RED);
    let (root, card) = (ContentToken::mint(), ContentToken::mint());
    let video = move |canvas: &mut Canvas| {
        canvas.draw_texture(
            texture,
            Rect::from_xywh(0.0, 0.0, 32.0, 32.0),
            None,
            FilterQuality::None,
            1.0,
        );
    };
    let build = || {
        scene(
            &root,
            &[Boundary {
                id: 2,
                token: &card,
                at: Offset::new(40.0, 40.0),
                paint: &video,
            }],
            None,
        )
    };
    let mut differ = LayerDiffer::default();
    let first = build();
    let region = differ.diff(&first.tree, (SIDE, SIDE));
    frame(&mut capture, &first, region, |plan| {
        plan == FramePlan::Direct
    });
    warm(&mut capture, &first);
    assert!(
        near(px(&capture.read_rgba().expect("readback"), 56, 56), RED, 2),
        "precondition: the texture's first frame is on screen"
    );

    capture.set_solid_texture(texture, BLUE);
    let second = build();
    let region = differ.diff(&second.tree, (SIDE, SIDE));
    apply(&mut capture, region);
    capture.render_scene(&second).expect("the frame renders");
    let shown = px(&capture.read_rgba().expect("readback"), 56, 56);
    assert!(
        near(shown, BLUE, 2),
        "the texture's new content is shown, got {shown:?} (red is the frozen \
         previous frame; region {region:?}, plan {:?})",
        capture.last_plan()
    );
}

/// A registered texture's frames reach the screen through the backend's
/// update: a same-size frame replaces the allocation, a resized one
/// re-registers it, and a dropped registration leaves nothing to draw.
#[test]
fn registry_frames_upload_replace_resize_and_retire() {
    use flui_layer::TextureRegistry;
    use flui_painting::paint::{FilterQuality, Image};

    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let mut capture = renderer
        .retained_capture((SIDE, SIDE))
        .expect("capture target");
    let registry = TextureRegistry::new(std::sync::Arc::new(|| {}));
    let registration = registry.register().expect("id");
    let texture = registration.id();
    let root = ContentToken::mint();
    let draw = |canvas: &mut Canvas| {
        canvas.draw_texture(
            texture,
            Rect::from_xywh(0.0, 0.0, 32.0, 32.0),
            None,
            FilterQuality::None,
            1.0,
        );
    };
    let solid = |side: u32, rgba: [u8; 4]| {
        Image::from_rgba8(side, side, rgba.repeat((side * side) as usize))
    };
    for (side, rgba) in [(2, RED), (2, BLUE), (4, GREEN)] {
        registration.submit_frame(solid(side, rgba));
        capture
            .apply_texture_updates(registry.take_updates())
            .expect("the frame uploads");
        let card = ContentToken::mint();
        let tree = scene(
            &root,
            &[Boundary {
                id: 2,
                token: &card,
                at: Offset::new(40.0, 40.0),
                paint: &draw,
            }],
            None,
        );
        capture.mark_full_repaint();
        capture.render_scene(&tree).expect("the frame renders");
        let shown = px(&capture.read_rgba().expect("readback"), 56, 56);
        assert!(near(shown, rgba, 2), "{side}x{side} frame shows {shown:?}");
    }
    drop(registration);
    capture
        .apply_texture_updates(registry.take_updates())
        .expect("retirement applies");
    let card = ContentToken::mint();
    let tree = scene(
        &root,
        &[Boundary {
            id: 2,
            token: &card,
            at: Offset::new(40.0, 40.0),
            paint: &draw,
        }],
        None,
    );
    capture.mark_full_repaint();
    // A retired texture is no longer drawable: the list that samples it is
    // left out of the frame, and the frame counts it (ADR-0463 §1).
    capture
        .render_scene(&tree)
        .expect("a list sampling a retired texture is left out");
    let counters = capture.counters();
    assert_eq!(counters.chunks_left_out, 1);
    assert_eq!(
        counters.first_left_out.map(|left_out| left_out.kind),
        Some(flui_foundation::LayerFault::External)
    );
    let shown = px(&capture.read_rgba().expect("readback"), 56, 56);
    assert!(
        !near(shown, GREEN, 2),
        "the retired texture's last frame is not drawn: {shown:?}"
    );
}

/// A partial frame whose damage cuts through blends that mix with a copy of what is under them
/// (a Darken rect, a ColorBurn circle, an Overlay save-layer) presents the same
/// pixels as the frame rendered in full, everywhere. Such a shape composites
/// over its whole device bounds with no scissor, but its foreground was
/// recorded under the damage scissor: outside the damage it is transparent,
/// and a blend of a transparent source leaves the retained pixels (which
/// already hold the shape's result) as they were.
#[test]
fn a_damage_edge_through_an_advanced_blend_matches_a_full_frame() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let art = |canvas: &mut Canvas| {
        canvas.draw_rect(
            Rect::from_xywh(0.0, 0.0, 48.0, 48.0),
            &Paint::fill(Color::rgba(255, 160, 0, 255)),
        );
        canvas.draw_rect(
            Rect::from_xywh(8.0, 8.0, 32.0, 32.0),
            &Paint::fill(Color::rgba(128, 128, 128, 255)).with_blend_mode(BlendMode::Darken),
        );
        canvas.draw_circle(
            flui_foundation::geometry::Point::new(24.0, 24.0),
            14.0,
            &Paint::fill(Color::rgba(40, 90, 200, 200)).with_blend_mode(BlendMode::ColorBurn),
        );
        canvas.save_layer_blend(
            Some(Rect::from_xywh(4.0, 14.0, 10.0, 30.0)),
            BlendMode::Overlay,
        );
        canvas.draw_rect(
            Rect::from_xywh(4.0, 14.0, 10.0, 30.0),
            &Paint::fill(Color::rgba(0, 120, 255, 160)),
        );
        canvas.restore();
    };
    let marker = square(Color::rgba(0, 160, 0, 255));
    let (root, fixed, moving) = (
        ContentToken::mint(),
        ContentToken::mint(),
        ContentToken::mint(),
    );
    let build = |at: Offset<f64>| {
        scene(
            &root,
            &[
                Boundary {
                    id: 3,
                    token: &fixed,
                    at: Offset::new(40.0, 40.0),
                    paint: &art,
                },
                Boundary {
                    id: 2,
                    token: &moving,
                    at,
                    paint: &marker,
                },
            ],
            None,
        )
    };
    let before = build(Offset::new(36.0, 36.0));
    let after = build(Offset::new(36.0, 40.0));

    let mut partial = renderer
        .retained_capture((SIDE, SIDE))
        .expect("capture target");
    let mut differ = LayerDiffer::default();
    let region = differ.diff(&before.tree, (SIDE, SIDE));
    frame(&mut partial, &before, region, |plan| {
        plan == FramePlan::Direct
    });
    warm(&mut partial, &before);
    let region = differ.diff(&after.tree, (SIDE, SIDE));
    let DamageRegion::Region(damage) = region else {
        panic!("the moved marker is a partial region, got {region:?}");
    };
    let damage = damage.bounds();
    let darkened = Rect::from_xywh(48.0, 48.0, 32.0, 32.0);
    assert!(
        damage.to_rect().intersects(&darkened) && !damage.to_rect().contains_rect(&darkened),
        "precondition: the damage {damage:?} cuts through the darkened square {darkened:?}"
    );
    frame(&mut partial, &after, region, |plan| {
        matches!(plan, FramePlan::RetainedPartial(_))
    });
    let partial_pixels = partial.read_rgba().expect("readback");
    let full_pixels = full_frame_pixels(&renderer, &after);

    let wrong = mismatches(&partial_pixels, &full_pixels, 2);
    assert!(
        wrong.is_empty(),
        "the presented frame differs from the full frame at (x, y, partial, full): {wrong:?}"
    );
    assert!(
        near(px(&full_pixels, 79, 79), [128, 128, 0, 255], 3),
        "precondition: the darkening painted, got {:?}",
        px(&full_pixels, 79, 79)
    );
}

/// Renders `before` in full, then `after` as the partial frame its diff
/// produces, and returns the partial frame's pixels beside `after` rendered
/// in full on a fresh capture.
fn partial_and_full(
    renderer: &crate::headless::HeadlessRenderer,
    before: &Authored,
    after: &Authored,
) -> (Vec<u8>, Vec<u8>) {
    damaged_and_full(renderer, before, after, |plan| {
        matches!(plan, FramePlan::RetainedPartial(_))
    })
}

/// [`partial_and_full`] for a second frame whose plan `plan` accepts.
fn damaged_and_full(
    renderer: &crate::headless::HeadlessRenderer,
    before: &Authored,
    after: &Authored,
    plan: fn(FramePlan) -> bool,
) -> (Vec<u8>, Vec<u8>) {
    let mut partial = renderer
        .retained_capture((SIDE, SIDE))
        .expect("capture target");
    let mut differ = LayerDiffer::default();
    let region = differ.diff(&before.tree, (SIDE, SIDE));
    frame(&mut partial, before, region, |plan| {
        plan == FramePlan::Direct
    });
    // The warm-up seeds the retained target, unless a filter of `before`
    // takes even this pixel to the whole surface (`SceneVersion::close_damage`):
    // then the frame renders in full and direct, as a pipeline's version with
    // that filter does.
    partial.mark_dirty(Rect::from_ltrb(0.0, 0.0, 1.0, 1.0));
    partial.render_scene(before).expect("the warm-up renders");
    assert!(
        matches!(
            partial.last_plan(),
            Some(FramePlan::RetainedFull | FramePlan::Direct)
        ),
        "{:?}",
        partial.last_plan()
    );
    let region = differ.diff(&after.tree, (SIDE, SIDE));
    frame(&mut partial, after, region, plan);
    (
        partial.read_rgba().expect("readback"),
        full_frame_pixels(renderer, after),
    )
}

/// Two overlapping boundaries that swap paint order, keeping their tokens and
/// positions: where they overlap, the one now on top shows.
#[test]
fn overlapping_boundaries_that_swap_order_repaint_the_overlap() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let (root, red_token, blue_token) = (
        ContentToken::mint(),
        ContentToken::mint(),
        ContentToken::mint(),
    );
    let red = square(Color::RED);
    let blue = square(Color::BLUE);
    let red_box = Boundary {
        id: 2,
        token: &red_token,
        at: Offset::new(40.0, 40.0),
        paint: &red,
    };
    let blue_box = Boundary {
        id: 3,
        token: &blue_token,
        at: Offset::new(48.0, 48.0),
        paint: &blue,
    };
    let red_on_top = scene(&root, &[blue_box, red_box], None);
    let blue_on_top = scene(&root, &[red_box, blue_box], None);

    let mut capture = renderer
        .retained_capture((SIDE, SIDE))
        .expect("capture target");
    let mut differ = LayerDiffer::default();
    let region = differ.diff(&red_on_top.tree, (SIDE, SIDE));
    frame(&mut capture, &red_on_top, region, |plan| {
        plan == FramePlan::Direct
    });
    warm(&mut capture, &red_on_top);
    assert_eq!(
        px(&capture.read_rgba().expect("readback"), 52, 52),
        RED,
        "precondition: red is on top"
    );
    let region = differ.diff(&blue_on_top.tree, (SIDE, SIDE));
    apply(&mut capture, region);
    capture
        .render_scene(&blue_on_top)
        .expect("the frame renders");
    let partial = capture.read_rgba().expect("readback");
    let full = full_frame_pixels(&renderer, &blue_on_top);
    assert_eq!(px(&full, 52, 52), BLUE, "precondition: blue is on top");
    assert_eq!(
        px(&partial, 52, 52),
        BLUE,
        "the overlap shows the boundary now on top (region {region:?})"
    );
    let stale = mismatches(&partial, &full, 0);
    assert!(stale.is_empty(), "stale pixels at {stale:?}");
}

/// A full-surface green picture, standing for whatever a frame paints under
/// the content a test adds and removes.
fn green_background(canvas: &mut Canvas) {
    canvas.draw_rect(
        Rect::from_xywh(0.0, 0.0, f64::from(SIDE), f64::from(SIDE)),
        &Paint::fill(GREEN_COLOR),
    );
}

const GREEN_COLOR: Color = Color::rgba(0, 255, 0, 255);

/// A damage scissor belongs to the group's output, even when recording the
/// group's input temporarily clears it. A list whose clip is invalid is left
/// out of the frame, and the same capture accepts the following valid frame.
#[test]
fn save_layer_output_preserves_damage_and_recovers_after_invalid_clip() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let mut failures = Vec::new();
    // Each row compares a partial frame with a full one byte for byte, and the
    // partial frame redraws its region in a pass of its own. The translucent
    // rows use an opacity whose blend lands off a half step of a unorm channel:
    // at 0.5 green is 255 × 0.5 = 127.5, and how float-to-unorm conversion
    // rounds an exact tie is the implementation's choice (Windows WARP read 127
    // in one frame and 128 in the other). At 0.4 the channels land on 102 and 153.
    for (name, opacity, blur_prefix) in [
        ("opaque SrcOver", 1.0, false),
        ("translucent SrcOver", 0.4, false),
        ("translucent SrcOver after blur", 0.4, true),
    ] {
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let build = |invalid: bool| {
                let mut tree = LayerTree::new(LayerNode::new(Layer::from(
                    TransformLayer::at_rest(Matrix4::IDENTITY),
                )));
                let root = tree.root();
                if blur_prefix {
                    let filter = tree.push_child(
                        root,
                        Layer::from(flui_layer::ImageFilterLayer::new(ImageFilter::blur(
                            FilterLength::new(1.0),
                        ))),
                    );
                    tree.push_child(
                        filter,
                        rect_picture(Rect::from_xywh(8.0, 8.0, 12.0, 12.0), Color::BLUE),
                    );
                }
                let mut canvas = Canvas::new();
                green_background(&mut canvas);
                if invalid {
                    // Finite but inverted: the engine refuses it, a fault of
                    // the list.
                    canvas.clip_rect(Rect::from_xywh(20.0, 0.0, -20.0, 20.0));
                }
                canvas.save_layer(None, &Paint::fill(Color::WHITE).with_opacity(opacity));
                canvas.draw_rect(
                    Rect::from_xywh(0.0, 0.0, f64::from(SIDE), f64::from(SIDE)),
                    &Paint::fill(Color::RED),
                );
                canvas.restore();
                tree.push_child(root, Layer::from(PictureLayer::new(canvas.finish())));
                Scene::new(tree)
            };
            let valid = build(false);
            let mut capture = renderer.retained_capture((SIDE, SIDE)).expect("capture");
            capture.require_intermediate();
            capture
                .render_scene(&valid)
                .expect("initial committed frame");
            let mut full = renderer
                .retained_capture((SIDE, SIDE))
                .expect("full capture");
            full.require_intermediate();
            full.render_scene(&valid).expect("fresh full frame");
            let expected = full.read_rgba().expect("full readback");

            capture.paint_retained((96, 96, 8, 8), BLUE);
            capture.mark_dirty(Rect::from_xywh(40.0, 40.0, 16.0, 16.0));
            capture.render_scene(&valid).expect("partial group frame");
            assert!(matches!(
                capture.last_plan(),
                Some(FramePlan::RetainedPartial(_))
            ));
            let partial = capture.read_rgba().expect("partial readback");
            assert_eq!(px(&partial, 100, 100), BLUE, "outside damage is untouched");
            assert_eq!(px(&partial, 48, 48), px(&expected, 48, 48));
            assert_eq!(px(&partial, 20, 80), px(&expected, 20, 80));

            // The inverted clip is a fault of the background's list, which
            // the partial frame leaves out alone (ADR-0463 §1).
            capture.mark_dirty(Rect::from_xywh(40.0, 40.0, 16.0, 16.0));
            capture
                .render_scene(&build(true))
                .expect("a list with an inverted clip is left out");
            let left_out = capture.read_retained_rgba().expect("left-out readback");
            assert_eq!(px(&left_out, 100, 100), BLUE, "outside damage is untouched");
            assert_ne!(
                px(&left_out, 48, 48),
                px(&expected, 48, 48),
                "nothing of the left-out list is drawn"
            );
            capture.mark_full_repaint();
            capture.render_scene(&valid).expect("same painter recovers");
            assert_eq!(capture.read_rgba().expect("recovered readback"), expected);
        }));
        if result.is_err() {
            failures.push(name);
        }
    }
    assert!(failures.is_empty(), "failed rows: {failures:?}");
}

/// `translate(4, 0)`, a `Src` layer over local `(0, 0, 32, 32)`, red ink
/// over its first 16×16. At the boundary's `(40, 40)` the layer covers
/// device `(44, 40)-(76, 72)` and the ink `(44, 40)-(60, 56)`.
fn translated_src_layer(canvas: &mut Canvas) {
    canvas.translate(4.0, 0.0);
    canvas.save_layer(
        Some(Rect::from_xywh(0.0, 0.0, 32.0, 32.0)),
        &Paint::fill(Color::WHITE).with_blend_mode(BlendMode::Src),
    );
    canvas.draw_rect(
        Rect::from_xywh(0.0, 0.0, 16.0, 16.0),
        &Paint::fill(Color::RED),
    );
    canvas.restore();
}

/// The same device rectangles as [`translated_src_layer`], reached through
/// `translate(4, 0) scale(2)` over half-size local bounds and ink.
fn translated_scaled_src_layer(canvas: &mut Canvas) {
    canvas.translate(4.0, 0.0);
    canvas.scale(2.0, 2.0);
    canvas.save_layer(
        Some(Rect::from_xywh(0.0, 0.0, 16.0, 16.0)),
        &Paint::fill(Color::WHITE).with_blend_mode(BlendMode::Src),
    );
    canvas.draw_rect(
        Rect::from_xywh(0.0, 0.0, 8.0, 8.0),
        &Paint::fill(Color::RED),
    );
    canvas.restore();
}

/// An empty `Clear` layer over the same device rectangle as
/// [`translated_src_layer`].
fn translated_empty_clear_layer(canvas: &mut Canvas) {
    canvas.translate(4.0, 0.0);
    canvas.save_layer(
        Some(Rect::from_xywh(0.0, 0.0, 32.0, 32.0)),
        &Paint::fill(Color::WHITE).with_blend_mode(BlendMode::Clear),
    );
    canvas.restore();
}

/// An opaque `SrcOver` layer over local `(-12, -12, 24, 24)` rotated 45°
/// about the boundary's `(20, 20)`, device `(60, 60)`: a diamond whose
/// bounding box reaches `(43, 43)`. Its red ink, local `(-30, -30, 60, 60)`,
/// reaches far past the diamond, through the bounding box's corners.
fn rotated_opaque_layer_with_oversized_ink(canvas: &mut Canvas) {
    canvas.translate(20.0, 20.0);
    canvas.rotate(std::f64::consts::FRAC_PI_4);
    canvas.save_layer(
        Some(Rect::from_xywh(-12.0, -12.0, 24.0, 24.0)),
        &Paint::fill(Color::WHITE),
    );
    canvas.draw_rect(
        Rect::from_xywh(-30.0, -30.0, 60.0, 60.0),
        &Paint::fill(Color::RED),
    );
    canvas.restore();
}

/// The samples of the translated rows: the layer covers device
/// `(44, 40)-(76, 72)`, its ink `(44, 40)-(60, 56)`.
const TRANSLATED_LAYER_SAMPLES: &[((u32, u32), [u8; 4])] = &[
    ((70, 66), [0, 0, 0, 0]),
    ((42, 50), GREEN),
    ((10, 10), GREEN),
    ((78, 74), GREEN),
    ((100, 100), GREEN),
    ((50, 46), RED),
];

/// A frame's tree: a stamped root over a stamped full-surface backdrop
/// (boundary 3), then whatever `extra` adds under the root.
fn backdrop_scene(
    root: &ContentToken,
    backdrop: &ContentToken,
    paint_backdrop: &dyn Fn(&mut Canvas),
    extra: &dyn Fn(&mut StampedTree, flui_layer::LayerId),
) -> Authored {
    let mut tree = StampedTree::new(
        LayerNode::new(Layer::from(TransformLayer::at_rest(Matrix4::IDENTITY)))
            .with_boundary(id(1), root.clone()),
    );
    let root_id = tree.root();
    let layer = tree.push_child(
        root_id,
        LayerNode::new(Layer::from(OffsetLayer::new(Offset::ZERO)))
            .with_boundary(id(3), backdrop.clone()),
    );
    let mut canvas = Canvas::new();
    paint_backdrop(&mut canvas);
    tree.push_child(layer, Layer::from(PictureLayer::new(canvas.finish())));
    extra(&mut tree, root_id);
    Authored::new(tree)
}

/// A picture of one `color` rect.
fn rect_picture(rect: Rect<f64>, color: Color) -> Layer {
    let mut canvas = Canvas::new();
    canvas.draw_rect(rect, &Paint::fill(color));
    Layer::from(PictureLayer::new(canvas.finish()))
}

/// Vertical stripes, so a blur of the backdrop changes its pixels.
fn striped_backdrop(canvas: &mut Canvas) {
    green_background(canvas);
    for x in (0..SIDE).step_by(8) {
        canvas.draw_rect(
            Rect::from_xywh(f64::from(x), 0.0, 4.0, f64::from(SIDE)),
            &Paint::fill(Color::BLUE),
        );
    }
}

/// An analytic shadow outside a partial frame's damage keeps its pixels: the
/// shadow draws under the damage's scissor like every other draw, rather than
/// blending its penumbra a second time over the retained frame.
#[test]
fn a_static_shadow_outside_the_damage_is_not_repainted() {
    use flui_foundation::geometry::RRect;

    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let (root, card) = (ContentToken::mint(), ContentToken::mint());
    let shadowed = |canvas: &mut Canvas| {
        canvas.draw_rect(
            Rect::from_xywh(0.0, 0.0, f64::from(SIDE), f64::from(SIDE)),
            &Paint::fill(Color::WHITE),
        );
        let shape = Path::from_rrect(RRect::from_rect_circular(
            Rect::from_xywh(60.0, 60.0, 40.0, 40.0),
            6.0,
        ));
        assert!(shape.rrect_hint().is_some(), "precondition: analytic path");
        canvas.draw_shadow(&shape, Color::rgba(0, 0, 0, 160), 6.0);
    };
    let shadow = scene(
        &root,
        &[Boundary {
            id: 2,
            token: &card,
            at: Offset::ZERO,
            paint: &shadowed,
        }],
        None,
    );
    let mut capture = renderer
        .retained_capture((SIDE, SIDE))
        .expect("capture target");
    capture.mark_full_repaint();
    capture.render_scene(&shadow).expect("the first frame");
    warm(&mut capture, &shadow);
    let before = capture.read_retained_rgba().expect("readback");
    assert_ne!(
        px(&before, 80, 104),
        WHITE,
        "precondition: the penumbra is inked"
    );

    let damage = Rect::from_ltrb(0.0, 0.0, 8.0, 8.0);
    capture.mark_dirty(damage);
    capture.render_scene(&shadow).expect("the partial frame");
    assert!(matches!(
        capture.last_plan(),
        Some(FramePlan::RetainedPartial(_))
    ));
    let after = capture.read_retained_rgba().expect("readback");
    let changed: Vec<_> = (0..SIDE)
        .flat_map(|y| (0..SIDE).map(move |x| (x, y)))
        .filter(|&(x, y)| x >= 8 || y >= 8)
        .filter_map(|(x, y)| {
            let (now, then) = (px(&after, x, y), px(&before, x, y));
            (now != then).then_some((x, y, now, then))
        })
        .take(8)
        .collect();
    assert!(
        changed.is_empty(),
        "pixels outside the damage changed (x, y, now, before): {changed:?}"
    );
}
