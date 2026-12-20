//! Partial frames on the GPU: the damage a `LayerDiffer` produces, rendered
//! through the retained target, read back.
//!
//! Every test drives [`RetainedCapture`](crate::headless::RetainedCapture),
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
use flui_painting::paint::{BlendMode, ImageFilter, Path};
use flui_painting::styling::Color;
use flui_painting::typography::{TextSpan, TextStyle};
use flui_painting::{Canvas, TextPainter, paint::Paint};

use crate::frame::damage::FramePlan;
use crate::headless::RetainedCapture;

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
        backdrop.map(|bounds| (bounds, ImageFilter::blur(3.0))),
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
                ImageFilter::blur_with_tile_mode(3.0, 3.0, flui_painting::paint::TileMode::Clamp),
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

// Private quota seam is necessary: public capture uses the default profile.
// Assertions observe rendered pixels and admission, never slot/texture identity.
#[cfg(feature = "testing")]
fn bounded_reused_targets_preserve_pixels() {
    use crate::device::domain::{DeviceDomain, PreparedCost, PreparedIrLimits};
    use crate::frame::retained_target::RetainedTarget;
    use std::sync::Arc;
    let (device, queue) = crate::tests::support::test_device_and_queue("Bounded retained reuse");
    let domain = DeviceDomain::with_limits(
        Arc::clone(&device),
        queue,
        PreparedIrLimits {
            // Two slots of two objects each.
            cost: PreparedCost::objects(5),
            submissions: 64,
            frame_submissions: 64,
        },
    );
    missing_partial_source_preserves_both_targets(&device, domain.queue());
    let mut target = RetainedTarget::default();
    let ledger = &mut crate::resources::memory::MemoryLedger::default();
    for (size, fail, red) in [
        ((8, 8), false, false),
        ((8, 8), false, true),
        ((8, 8), false, false),
        ((8, 8), true, true),
        ((8, 8), false, true),
        ((4, 4), false, false),
    ] {
        let candidate = target
            .begin(
                &domain,
                size,
                wgpu::TextureFormat::Rgba8Unorm,
                false,
                ledger,
            )
            .expect("two-slot quota admits reused candidate");
        let mut encoder = crate::frame::encoder::FrameEncoder::new(&device, None);
        {
            let _pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: candidate.view(),
                    resolve_target: None,
                    depth_slice: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(if red {
                            wgpu::Color::RED
                        } else {
                            wgpu::Color::GREEN
                        }),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                ..Default::default()
            });
        }
        domain
            .submit(
                domain
                    .prepare(encoder.finish(), vec![])
                    .expect("prepare clear"),
            )
            .expect("candidate clear submits");
        if fail {
            drop(candidate);
        } else {
            target.commit(candidate);
        }
        let expected = if red && !fail {
            [255, 0, 0, 255]
        } else {
            [0, 255, 0, 255]
        };
        let pixels = crate::tests::support::readback_bytes(
            &device,
            domain.queue(),
            target.texture().expect("committed image"),
            size.0,
            size.1,
        );
        assert_eq!(
            &pixels[0..4],
            &expected,
            "failed clear must not replace committed pixels"
        );
    }
}

#[cfg(feature = "testing")]
fn missing_partial_source_preserves_both_targets(
    device: &std::sync::Arc<wgpu::Device>,
    queue: &std::sync::Arc<wgpu::Queue>,
) {
    use crate::device::domain::{DeviceDomain, DomainError, PreparedCost, PreparedIrLimits};
    use crate::error::Error;
    use crate::frame::retained_target::RetainedTarget;
    use std::sync::Arc;
    let limits = PreparedIrLimits {
        // Two slots of two objects each.
        cost: PreparedCost::objects(5),
        submissions: 64,
        frame_submissions: 64,
    };
    let domain = DeviceDomain::with_limits(Arc::clone(device), Arc::clone(queue), limits);
    let foreign = DeviceDomain::new(Arc::clone(device), Arc::clone(queue));
    let format = wgpu::TextureFormat::Rgba8Unorm;
    let mut target = RetainedTarget::default();
    let ledger = &mut crate::resources::memory::MemoryLedger::default();
    let Err(missing) = target.begin(&domain, (8, 8), format, true, ledger) else {
        panic!("partial preparation requires a committed source");
    };
    assert!(matches!(missing, Error::MissingRetainedSource));
    for color in [wgpu::Color::GREEN, wgpu::Color::RED] {
        let candidate = target
            .begin(&domain, (8, 8), format, false, ledger)
            .expect("bounded candidate");
        crate::tests::support::clear_target(device, queue, candidate.view(), color);
        target.commit(candidate);
    }
    for (owner, size, expected_missing) in [(&foreign, (8, 8), false), (&domain, (4, 4), true)] {
        let Err(error) = target.begin(owner, size, format, true, ledger) else {
            panic!("incompatible partial source must fail");
        };
        if expected_missing {
            assert!(matches!(error, Error::MissingRetainedSource));
        } else {
            assert!(matches!(error, Error::DeviceDomainMismatch));
        }
    }
    // Acquire/reconfigure can invalidate the source after planning a partial.
    target.invalidate();
    assert!(matches!(
        target.begin(&domain, (8, 8), format, true, ledger),
        Err(Error::MissingRetainedSource)
    ));
    let pixels = crate::tests::support::readback_bytes(
        device,
        queue,
        target.texture().expect("previous committed image"),
        8,
        8,
    );
    assert_eq!(&pixels[0..4], &[255, 0, 0, 255]);
    domain
        .poll()
        .expect("retirement progress after rejected preparation");
    // Both allocations must remain owned: polling must not free a spare that
    // failed source validation never had authority to consume.
    assert!(matches!(
        domain.reserve(PreparedCost::objects(2)),
        Err(DomainError::Budget { .. })
    ));
    let candidate = target
        .begin(&domain, (8, 8), format, false, ledger)
        .expect("full retry reuses spare within two-target quota");
    crate::tests::support::clear_target(device, queue, candidate.view(), wgpu::Color::GREEN);
    target.commit(candidate);
    let pixels = crate::tests::support::readback_bytes(
        device,
        queue,
        target.texture().expect("retried committed image"),
        8,
        8,
    );
    assert_eq!(&pixels[0..4], &[0, 255, 0, 255]);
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
                ImageFilter::blur(1.0),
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
/// trusted after resize. A failed candidate preserves the committed image
/// and leaves a full retry owed; the retry then overwrites stale pixels.
#[test]
fn an_invalid_target_promotes_to_full() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    #[cfg(feature = "testing")]
    bounded_reused_targets_preserve_pixels();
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
    // Alternate candidates repeatedly: reuse must seed from the latest committed
    // image rather than exposing stale contents from the spare slot.
    for _ in 0..4 {
        capture.mark_dirty(small);
        capture
            .render_scene(&still)
            .expect("reused partial candidate");
        let pixels = capture.read_rgba().expect("reused candidate readback");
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

/// A removed boundary's shadow leaves no penumbra behind: the damage its
/// display list reports reaches as far as the GPU shadow's ink, which the
/// analytic rounded-rect shadow spreads three sigma past a rect offset half
/// a sigma down (sigma = elevation), so 3.5 x elevation below the shape.
///
/// The removed boundary is the only change, so the damage is its old
/// extent alone and any ink outside it survives the partial frame. The
/// comparison is exact: both frames paint only background there.
#[test]
fn a_removed_shadow_leaves_no_penumbra() {
    use flui_foundation::geometry::RRect;

    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let (root, card) = (ContentToken::mint(), ContentToken::mint());
    let shadowed = |canvas: &mut Canvas| {
        let shape = Path::from_rrect(RRect::from_rect_circular(
            Rect::from_xywh(0.0, 0.0, 32.0, 16.0),
            4.0,
        ));
        assert!(shape.rrect_hint().is_some(), "precondition: analytic path");
        canvas.draw_shadow(&shape, Color::BLACK, 8.0);
    };
    let before = scene(
        &root,
        &[Boundary {
            id: 2,
            token: &card,
            at: Offset::new(40.0, 40.0),
            paint: &shadowed,
        }],
        None,
    );
    let after = scene(&root, &[], None);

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
    frame(&mut partial, &after, region, |plan| {
        matches!(plan, FramePlan::RetainedPartial(_))
    });
    let partial_pixels = partial.read_rgba().expect("readback");
    let full_pixels = full_frame_pixels(&renderer, &after);

    let stale = mismatches(&partial_pixels, &full_pixels, 0);
    assert!(
        stale.is_empty(),
        "the old shadow's penumbra survived outside the damage at \
         (x, y, partial, full): {stale:?}"
    );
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

/// A partial frame whose damage cuts through destination-reading blends (a
/// Multiply rect, a ColorBurn circle, a Screen save-layer) presents the same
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
            &Paint::fill(Color::rgba(128, 128, 128, 255)).with_blend_mode(BlendMode::Multiply),
        );
        canvas.draw_circle(
            flui_foundation::geometry::Point::new(24.0, 24.0),
            14.0,
            &Paint::fill(Color::rgba(40, 90, 200, 200)).with_blend_mode(BlendMode::ColorBurn),
        );
        canvas.save_layer_blend(
            Some(Rect::from_xywh(4.0, 14.0, 10.0, 30.0)),
            BlendMode::Screen,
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
    let multiply = Rect::from_xywh(48.0, 48.0, 32.0, 32.0);
    assert!(
        damage.to_rect().intersects(&multiply) && !damage.to_rect().contains_rect(&multiply),
        "precondition: the damage {damage:?} cuts through the multiply {multiply:?}"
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
        near(px(&full_pixels, 79, 79), [128, 80, 0, 255], 3),
        "precondition: the multiply painted, got {:?}",
        px(&full_pixels, 79, 79)
    );
}

/// A removed shadow under `scale(4, 0.25)` leaves no penumbra on the axis
/// the scale compresses: the renderer blurs with one sigma from the largest
/// scale (4 x elevation) on both axes, so the damage reaches that far
/// vertically too, not a quarter of it.
#[test]
fn a_removed_shadow_under_a_non_uniform_scale_leaves_no_penumbra() {
    use flui_foundation::geometry::RRect;

    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let (root, card) = (ContentToken::mint(), ContentToken::mint());
    let shadowed = |canvas: &mut Canvas| {
        let shape = Path::from_rrect(RRect::from_rect_circular(
            Rect::from_xywh(0.0, 0.0, 8.0, 64.0),
            1.0,
        ));
        canvas.scale(4.0, 0.25);
        canvas.draw_shadow(&shape, Color::BLACK, 2.0);
    };
    let before = scene(
        &root,
        &[Boundary {
            id: 2,
            token: &card,
            at: Offset::new(40.0, 40.0),
            paint: &shadowed,
        }],
        None,
    );
    let after = scene(&root, &[], None);

    let mut partial = renderer
        .retained_capture((SIDE, SIDE))
        .expect("capture target");
    let mut differ = LayerDiffer::default();
    let region = differ.diff(&before.tree, (SIDE, SIDE));
    frame(&mut partial, &before, region, |plan| {
        plan == FramePlan::Direct
    });
    warm(&mut partial, &before);
    assert_ne!(
        px(&partial.read_rgba().expect("readback"), 56, 62),
        WHITE,
        "precondition: the penumbra reaches below the shape on the compressed axis"
    );
    let region = differ.diff(&after.tree, (SIDE, SIDE));
    frame(&mut partial, &after, region, |plan| {
        matches!(plan, FramePlan::RetainedPartial(_))
    });
    let partial_pixels = partial.read_rgba().expect("readback");
    let full_pixels = full_frame_pixels(&renderer, &after);

    let stale = mismatches(&partial_pixels, &full_pixels, 0);
    assert!(
        stale.is_empty(),
        "the old shadow's penumbra survived outside the damage at \
         (x, y, partial, full): {stale:?}"
    );
}

#[test]
fn a_removed_hairline_square_cap_under_a_non_uniform_scale_leaves_no_ink() {
    use flui_foundation::geometry::Point;
    use flui_painting::paint::StrokeCap;

    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let (root, card) = (ContentToken::mint(), ContentToken::mint());
    let hairline = |canvas: &mut Canvas| {
        canvas.scale(4.0, 0.125);
        canvas.draw_line(
            Point::new(10.0, 164.0),
            Point::new(20.0, 164.0),
            &Paint::stroke(Color::BLACK, 0.0).with_stroke_cap(StrokeCap::Square),
        );
    };
    let before = scene(
        &root,
        &[Boundary {
            id: 2,
            token: &card,
            at: Offset::new(0.0, 20.0),
            paint: &hairline,
        }],
        None,
    );
    let after = scene(&root, &[], None);

    let mut partial = renderer
        .retained_capture((SIDE, SIDE))
        .expect("capture target");
    let mut differ = LayerDiffer::default();
    let region = differ.diff(&before.tree, (SIDE, SIDE));
    frame(&mut partial, &before, region, |plan| {
        plan == FramePlan::Direct
    });
    warm(&mut partial, &before);
    assert_ne!(
        px(&partial.read_rgba().expect("readback"), 60, 40),
        WHITE,
        "precondition: hairline paints at (60, 40)"
    );
    let region = differ.diff(&after.tree, (SIDE, SIDE));
    frame(&mut partial, &after, region, |plan| {
        matches!(plan, FramePlan::RetainedPartial(_))
    });
    let partial_pixels = partial.read_rgba().expect("readback");
    let full_pixels = full_frame_pixels(&renderer, &after);

    let stale = mismatches(&partial_pixels, &full_pixels, 0);
    assert!(
        stale.is_empty(),
        "stale square-cap hairline pixels survived outside partial damage: {stale:?}"
    );
}

/// Removed text leaves no ink behind when its glyphs stand far outside its
/// line box: under a line height a third of the font size, ascenders and
/// descenders reach well past half a line.
#[test]
fn removed_text_under_a_tight_line_height_leaves_no_ink() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let (root, card) = (ContentToken::mint(), ContentToken::mint());
    let text = |canvas: &mut Canvas| {
        let mut painter = TextPainter::new()
            .with_text(
                TextSpan::new("Hgjy").with_style(
                    TextStyle::new()
                        .with_font_size(24.0)
                        .with_height(0.3)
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
        painter.paint(canvas, Offset::ZERO);
    };
    let before = scene(
        &root,
        &[Boundary {
            id: 2,
            token: &card,
            at: Offset::new(30.0, 50.0),
            paint: &text,
        }],
        None,
    );
    let after = scene(&root, &[], None);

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
    frame(&mut partial, &after, region, |plan| {
        matches!(plan, FramePlan::RetainedPartial(_))
    });
    let partial_pixels = partial.read_rgba().expect("readback");
    let full_pixels = full_frame_pixels(&renderer, &after);

    let stale = mismatches(&partial_pixels, &full_pixels, 0);
    assert!(
        stale.is_empty(),
        "the old glyphs' ink survived outside the damage at \
         (x, y, partial, full): {stale:?}"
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
    // The warm-up seeds the retained target, unless `before` holds a filter
    // that paints transparent black: its version closes every damage to the
    // whole surface (`SceneVersion::close_damage`), so the frame renders in
    // full and direct, as a pipeline's version with that filter does.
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

/// A removed atlas sprite leaves nothing where the renderer placed it: the
/// sprite's size at its transform's translation, far from the source rect's
/// position in the image.
#[test]
fn a_removed_atlas_sprite_leaves_nothing_at_its_destination() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let (root, card) = (ContentToken::mint(), ContentToken::mint());
    let sprites = |canvas: &mut Canvas| {
        canvas.draw_atlas(
            flui_painting::paint::Image::solid_color(64, 64, Color::RED),
            vec![Rect::from_ltrb(40.0, 40.0, 56.0, 56.0)],
            vec![Matrix4::translation(8.0, 8.0, 0.0)],
            None,
            BlendMode::SrcOver,
            None,
        );
    };
    let before = scene(
        &root,
        &[Boundary {
            id: 2,
            token: &card,
            at: Offset::ZERO,
            paint: &sprites,
        }],
        None,
    );
    let after = scene(&root, &[], None);
    let (partial, full) = partial_and_full(&renderer, &before, &after);
    assert_eq!(px(&full, 16, 16), WHITE);
    assert_eq!(px(&partial, 16, 16), WHITE, "the sprite is gone");
    let stale = mismatches(&partial, &full, 0);
    assert!(stale.is_empty(), "stale pixels at {stale:?}");
}

/// A removed fill-style line and point leave nothing behind: the renderer
/// strokes both at the paint's raw `stroke_width` whatever its style.
#[test]
fn removed_fill_style_lines_and_points_leave_nothing() {
    use flui_foundation::geometry::Point;
    use flui_painting::paint::PointMode;

    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let (root, card) = (ContentToken::mint(), ContentToken::mint());
    let strokes = |canvas: &mut Canvas| {
        let mut paint = Paint::fill(Color::BLACK);
        paint.stroke_width = 6.0;
        canvas.draw_line(Point::new(10.0, 20.0), Point::new(90.0, 20.0), &paint);
        canvas.draw_points_with_mode(PointMode::Points, vec![Point::new(60.0, 60.0)], &paint);
    };
    let before = scene(
        &root,
        &[Boundary {
            id: 2,
            token: &card,
            at: Offset::ZERO,
            paint: &strokes,
        }],
        None,
    );
    let drawn = full_frame_pixels(&renderer, &before);
    assert_ne!(px(&drawn, 50, 22), WHITE, "precondition: the line is drawn");
    assert_ne!(
        px(&drawn, 60, 62),
        WHITE,
        "precondition: the point is drawn"
    );

    let after = scene(&root, &[], None);
    let (partial, full) = partial_and_full(&renderer, &before, &after);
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
                    let filter =
                        tree.push_child(root, Layer::from(flui_layer::ImageFilterLayer::blur(1.0)));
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

/// A save layer recorded under a transform leaves nothing behind when
/// removed. While present it composites its whole bounds, mapped through the
/// transform, the pixels its content left transparent included, and nothing
/// outside them, the corners of a rotated layer's bounding box included; the
/// damage, which covers the mapped bounds, covers every pixel it changed.
#[test]
fn a_removed_translated_src_save_layer_leaves_nothing_behind() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let (root, background, card) = (
        ContentToken::mint(),
        ContentToken::mint(),
        ContentToken::mint(),
    );
    // Name, the boundary's picture, what the full frame must read.
    type Row = (
        &'static str,
        fn(&mut Canvas),
        &'static [((u32, u32), [u8; 4])],
    );
    let rows: [Row; 4] = [
        (
            "translated Src",
            translated_src_layer,
            TRANSLATED_LAYER_SAMPLES,
        ),
        (
            "translated and scaled Src",
            translated_scaled_src_layer,
            TRANSLATED_LAYER_SAMPLES,
        ),
        (
            "empty Clear",
            translated_empty_clear_layer,
            &[
                ((70, 66), [0, 0, 0, 0]),
                ((42, 50), GREEN),
                ((10, 10), GREEN),
                ((78, 74), GREEN),
                ((100, 100), GREEN),
                ((50, 46), [0, 0, 0, 0]),
            ],
        ),
        (
            "rotated opaque SrcOver",
            rotated_opaque_layer_with_oversized_ink,
            // The centre, then a bounding-box corner the ink covers but the
            // diamond does not, then a point past the bounding box.
            &[((60, 60), RED), ((46, 46), GREEN), ((40, 60), GREEN)],
        ),
    ];
    let mut failed = Vec::new();
    for (name, layered, expected) in rows {
        let backdrop = Boundary {
            id: 3,
            token: &background,
            at: Offset::ZERO,
            paint: &green_background,
        };
        let before = scene(
            &root,
            &[
                backdrop,
                Boundary {
                    id: 2,
                    token: &card,
                    at: Offset::new(40.0, 40.0),
                    paint: &layered,
                },
            ],
            None,
        );
        let after = scene(&root, &[backdrop], None);

        let drawn = full_frame_pixels(&renderer, &before);
        for &((x, y), want) in expected {
            let got = px(&drawn, x, y);
            if got != want {
                failed.push(format!(
                    "{name}: ({x}, {y}) drawn {got:?}, expected {want:?}"
                ));
            }
        }

        let (partial, full) = partial_and_full(&renderer, &before, &after);
        let stale = mismatches(&partial, &full, 0);
        if !stale.is_empty() {
            failed.push(format!("{name}: stale pixels at {stale:?}"));
        }
    }
    assert!(failed.is_empty(), "{failed:#?}");
}

/// A removed shader mask leaves nothing behind: the boundary's damage covers
/// the mask's whole bounds, which contain every pixel its composite writes.
/// White `Modulate` preserves the child inside the isolated group. Its result
/// composites SrcOver (ADR-0099 §4), keeping the surrounding backdrop intact.
#[test]
fn a_removed_shader_mask_leaves_nothing_behind() {
    use flui_layer::ShaderMaskLayer;
    use flui_painting::paint::Shader;

    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };

    many_backdrops_and_mask_render_with_default_profile(&renderer);
    let (root, background, card) = (
        ContentToken::mint(),
        ContentToken::mint(),
        ContentToken::mint(),
    );
    let build = |masked: bool| {
        let mut tree = StampedTree::new(
            LayerNode::new(Layer::from(TransformLayer::at_rest(Matrix4::IDENTITY)))
                .with_boundary(id(1), root.clone()),
        );
        let root_id = tree.root();
        let backdrop = tree.push_child(
            root_id,
            LayerNode::new(Layer::from(OffsetLayer::new(Offset::ZERO)))
                .with_boundary(id(3), background.clone()),
        );
        let mut canvas = Canvas::new();
        green_background(&mut canvas);
        tree.push_child(backdrop, Layer::from(PictureLayer::new(canvas.finish())));
        if masked {
            let boundary = tree.push_child(
                root_id,
                LayerNode::new(Layer::from(OffsetLayer::new(Offset::new(20.0, 20.0))))
                    .with_boundary(id(2), card.clone()),
            );
            let mask = tree.push_child(
                boundary,
                Layer::from(ShaderMaskLayer::new(
                    Shader::solid(Color::WHITE),
                    BlendMode::Modulate,
                    Rect::from_xywh(0.0, 0.0, 60.0, 60.0),
                )),
            );
            let mut canvas = Canvas::new();
            canvas.draw_rect(
                Rect::from_xywh(0.0, 0.0, 16.0, 16.0),
                &Paint::fill(Color::RED),
            );
            tree.push_child(mask, Layer::from(PictureLayer::new(canvas.finish())));
        }
        Authored::new(tree)
    };
    let before = build(true);
    let after = build(false);

    let drawn = full_frame_pixels(&renderer, &before);
    assert_eq!(
        (px(&drawn, 24, 24), px(&drawn, 45, 45)),
        (RED, GREEN),
        "precondition: the mask composited its child over the backdrop"
    );

    let (partial, full) = partial_and_full(&renderer, &before, &after);
    let stale = mismatches(&partial, &full, 0);
    assert!(stale.is_empty(), "stale pixels at {stale:?}");
}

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

/// Removing an effect that draws through an offscreen (a shader mask, a
/// backdrop filter) under an ancestor clip smaller than its bounds leaves
/// nothing behind, wherever the offscreen composite lands.
#[test]
fn a_removed_offscreen_effect_under_a_clip_leaves_nothing_behind() {
    use flui_layer::{ClipRectLayer, ShaderMaskLayer};
    use flui_painting::paint::Shader;

    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let (root, background, card) = (
        ContentToken::mint(),
        ContentToken::mint(),
        ContentToken::mint(),
    );
    let clip = Rect::from_xywh(30.0, 30.0, 20.0, 20.0);
    for backdrop_filter in [false, true] {
        let build = |present: bool| {
            backdrop_scene(&root, &background, &striped_backdrop, &|tree, root_id| {
                if !present {
                    return;
                }
                let boundary = tree.push_child(
                    root_id,
                    LayerNode::new(Layer::from(OffsetLayer::new(Offset::ZERO)))
                        .with_boundary(id(2), card.clone()),
                );
                let clipped =
                    tree.push_child(boundary, Layer::from(ClipRectLayer::hard_edge(clip)));
                let effect_bounds = Rect::from_xywh(10.0, 10.0, 80.0, 80.0);
                if backdrop_filter {
                    tree.push_child(
                        clipped,
                        Layer::from(BackdropFilterLayer::new(
                            ImageFilter::blur(4.0),
                            BlendMode::SrcOver,
                            effect_bounds,
                        )),
                    );
                } else {
                    let mask = tree.push_child(
                        clipped,
                        Layer::from(ShaderMaskLayer::new(
                            Shader::solid(Color::WHITE),
                            BlendMode::SrcOver,
                            effect_bounds,
                        )),
                    );
                    tree.push_child(mask, rect_picture(effect_bounds, Color::RED));
                }
            })
        };
        let (before, after) = (build(true), build(false));
        let (partial, full) = partial_and_full(&renderer, &before, &after);
        let stale = mismatches(&partial, &full, 0);
        assert!(
            stale.is_empty(),
            "backdrop filter {backdrop_filter}: stale pixels at {stale:?}"
        );
    }
}

/// A small change next to an unchanged foreground blur (an image-filter
/// layer) presents the same pixels as a full frame: the blur reads its input
/// past the damage and writes past it, so damage that meets it takes it in.
#[test]
fn a_change_beside_a_foreground_blur_matches_a_full_frame() {
    use flui_layer::ImageFilterLayer;

    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let (root, background, blurred, moving) = (
        ContentToken::mint(),
        ContentToken::mint(),
        ContentToken::mint(),
        ContentToken::mint(),
    );
    let build = |at: Offset<f64>| {
        backdrop_scene(&root, &background, &green_background, &|tree, root_id| {
            let boundary = tree.push_child(
                root_id,
                LayerNode::new(Layer::from(OffsetLayer::new(Offset::ZERO)))
                    .with_boundary(id(4), blurred.clone()),
            );
            let filter = tree.push_child(boundary, Layer::from(ImageFilterLayer::blur(4.0)));
            tree.push_child(
                filter,
                rect_picture(Rect::from_xywh(40.0, 40.0, 30.0, 30.0), Color::RED),
            );
            let mover = tree.push_child(
                root_id,
                LayerNode::new(Layer::from(OffsetLayer::new(at)))
                    .with_boundary(id(2), moving.clone()),
            );
            tree.push_child(
                mover,
                rect_picture(Rect::from_xywh(0.0, 0.0, 6.0, 6.0), Color::BLUE),
            );
        })
    };
    let (before, after) = (
        build(Offset::new(66.0, 50.0)),
        build(Offset::new(66.0, 54.0)),
    );
    let (partial, full) = partial_and_full(&renderer, &before, &after);
    let stale = mismatches(&partial, &full, 2);
    assert!(stale.is_empty(), "stale pixels at {stale:?}");
}

/// Removing an opacity layer with a destination-replacing blend, or a colour
/// filter that paints transparent pixels, leaves nothing behind wherever
/// their composite reached, not only under their child.
#[test]
fn a_removed_destination_affecting_layer_leaves_nothing_behind() {
    use flui_layer::{ColorFilterLayer, OpacityLayer};
    use flui_painting::paint::ColorFilter;

    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let (root, background, card) = (
        ContentToken::mint(),
        ContentToken::mint(),
        ContentToken::mint(),
    );
    // The third field is what the drawn frame holds at (100, 100), far from
    // the child, when the composite is known to reach it: an unbounded
    // destination-replacing opacity layer replaces the whole viewport.
    let effects = [
        (
            "opacity Src",
            Layer::from(OpacityLayer::with_blend(1.0, Offset::ZERO, BlendMode::Src)),
            Some([0, 0, 0, 0]),
        ),
        (
            "opacity Clear",
            Layer::from(OpacityLayer::with_blend(
                1.0,
                Offset::ZERO,
                BlendMode::Clear,
            )),
            Some([0, 0, 0, 0]),
        ),
        (
            "color filter Src",
            Layer::from(ColorFilterLayer::new(ColorFilter::Mode {
                color: Color::rgba(255, 0, 255, 255),
                blend_mode: BlendMode::Src,
            })),
            None,
        ),
    ];
    for (name, effect, far_from_the_child) in effects {
        let build = |present: bool| {
            backdrop_scene(&root, &background, &green_background, &|tree, root_id| {
                if !present {
                    return;
                }
                let boundary = tree.push_child(
                    root_id,
                    LayerNode::new(Layer::from(OffsetLayer::new(Offset::new(40.0, 40.0))))
                        .with_boundary(id(2), card.clone()),
                );
                let layer = tree.push_child(boundary, effect.clone());
                tree.push_child(
                    layer,
                    rect_picture(Rect::from_xywh(0.0, 0.0, 16.0, 16.0), Color::RED),
                );
            })
        };
        let (before, after) = (build(true), build(false));
        let drawn = full_frame_pixels(&renderer, &before);
        if let Some(expected) = far_from_the_child {
            assert_eq!(
                px(&drawn, 100, 100),
                expected,
                "{name}: precondition: the composite replaced the viewport"
            );
        }
        let (partial, full) =
            damaged_and_full(&renderer, &before, &after, |plan| plan != FramePlan::Skip);
        let stale = mismatches(&partial, &full, 0);
        assert!(
            stale.is_empty(),
            "{name}: stale pixels at {stale:?}; the frame drawn had {:?} at (10, 10), \
             {:?} at (44, 44), {:?} at (100, 100)",
            px(&drawn, 10, 10),
            px(&drawn, 44, 44),
            px(&drawn, 100, 100)
        );
    }
}

/// An effect layer in the layer tree composites its whole region with the
/// mode it records, cut by its ancestors' clips.
///
/// - A half-opaque `Src` opacity layer replaces the viewport with half its
///   content: half-opaque red under the child, transparent elsewhere.
/// - An opaque `DstOver` opacity layer keeps the backdrop on top of its
///   child; an opacity layer that skipped the group would paint red.
/// - A shader mask in its default `Modulate` mode under a rect clip
///   composites its masked child `SrcOver`: the child shows unmultiplied by
///   the backdrop, the backdrop stays where the child left the mask's bounds
///   transparent, and nothing changes outside the clip. The mask's mode
///   belongs between its shader and its child; applied again at the
///   composite it would multiply the child by the backdrop and erase the
///   backdrop around it.
/// - A shader mask inside a translucent opacity layer composites under the
///   clip it was queued with, not over the opacity layer's whole region.
#[test]
fn an_effect_layer_composites_its_whole_region_with_its_mode() {
    use flui_layer::{ClipRectLayer, OpacityLayer, ShaderMaskLayer};
    use flui_painting::paint::Shader;

    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let (root, background, card) = (
        ContentToken::mint(),
        ContentToken::mint(),
        ContentToken::mint(),
    );
    let red_child = || rect_picture(Rect::from_xywh(0.0, 0.0, 16.0, 16.0), Color::RED);
    let boundary = |tree: &mut StampedTree, root_id, at: Offset<f64>| {
        tree.push_child(
            root_id,
            LayerNode::new(Layer::from(OffsetLayer::new(at))).with_boundary(id(2), card.clone()),
        )
    };
    let opacity = |alpha: f64, blend: BlendMode| {
        move |tree: &mut StampedTree, root_id| {
            let card = boundary(tree, root_id, Offset::new(40.0, 40.0));
            let layer = tree.push_child(
                card,
                Layer::from(OpacityLayer::with_blend(alpha, Offset::ZERO, blend)),
            );
            tree.push_child(layer, red_child());
        }
    };
    let src_opacity = opacity(0.5, BlendMode::Src);
    let dst_over_opacity = opacity(1.0, BlendMode::DstOver);
    // Device: the clip is (20, 20)-(50, 50), the mask (20, 20)-(80, 80), the
    // child (20, 20)-(36, 36).
    let clipped_mask = |tree: &mut StampedTree, root_id| {
        let card = boundary(tree, root_id, Offset::new(20.0, 20.0));
        let clipped = tree.push_child(
            card,
            Layer::from(ClipRectLayer::hard_edge(Rect::from_xywh(
                0.0, 0.0, 30.0, 30.0,
            ))),
        );
        let mask = tree.push_child(
            clipped,
            Layer::from(ShaderMaskLayer::new(
                Shader::solid(Color::WHITE),
                BlendMode::Modulate,
                Rect::from_xywh(0.0, 0.0, 60.0, 60.0),
            )),
        );
        tree.push_child(mask, red_child());
    };
    // Device: the opacity layer holds a clip of (20, 20)-(50, 50) and a mask
    // of (20, 20)-(80, 80) whose child fills it.
    let mask_in_opacity = |tree: &mut StampedTree, root_id| {
        let card = boundary(tree, root_id, Offset::new(20.0, 20.0));
        let faded = tree.push_child(card, Layer::from(OpacityLayer::new(0.5)));
        let clipped = tree.push_child(
            faded,
            Layer::from(ClipRectLayer::hard_edge(Rect::from_xywh(
                0.0, 0.0, 30.0, 30.0,
            ))),
        );
        let mask = tree.push_child(
            clipped,
            Layer::from(ShaderMaskLayer::new(
                Shader::solid(Color::WHITE),
                BlendMode::SrcOver,
                Rect::from_xywh(0.0, 0.0, 60.0, 60.0),
            )),
        );
        tree.push_child(
            mask,
            rect_picture(Rect::from_xywh(0.0, 0.0, 60.0, 60.0), Color::RED),
        );
    };
    // Name, the layers the row adds under the root, the samples it must read.
    type Row<'a> = (
        &'static str,
        &'a dyn Fn(&mut StampedTree, flui_layer::LayerId),
        &'static [((u32, u32), [u8; 4])],
    );
    let rows: [Row<'_>; 4] = [
        (
            "half-opaque Src opacity layer",
            &src_opacity,
            &[((44, 44), [128, 0, 0, 128]), ((100, 100), [0, 0, 0, 0])],
        ),
        (
            "opaque DstOver opacity layer",
            &dst_over_opacity,
            &[((44, 44), GREEN), ((100, 100), GREEN)],
        ),
        (
            "Modulate shader mask under a clip",
            &clipped_mask,
            &[
                ((24, 24), RED),
                ((45, 45), GREEN),
                ((70, 70), GREEN),
                ((10, 10), GREEN),
            ],
        ),
        (
            "shader mask under a clip inside an opacity layer",
            &mask_in_opacity,
            // Opaque white shader SrcOver replaces the red child, then the
            // enclosing group's 0.5 opacity blends white over green once.
            &[((30, 30), [128, 255, 128, 255]), ((70, 70), GREEN)],
        ),
    ];
    let mut failed = Vec::new();
    for (name, extra, samples) in rows {
        let drawn = full_frame_pixels(
            &renderer,
            &backdrop_scene(&root, &background, &green_background, extra),
        );
        for &((x, y), expected) in samples {
            let got = px(&drawn, x, y);
            if !near(got, expected, 2) {
                failed.push(format!(
                    "{name}: ({x}, {y}) is {got:?}, expected {expected:?}"
                ));
            }
        }
    }
    assert!(failed.is_empty(), "{failed:#?}");
}

/// A change in the halo of a foreground blur under a shrinking transform
/// presents the same pixels as a full frame. The renderer blurs with the
/// filter's sigma in physical pixels whatever the transform, so its halo
/// reaches three of `ImageFilter::blur_kernel_sigma(sigma)` pixels even where the transform shrinks
/// the content to a quarter, and damage there must take in the blur.
#[test]
fn a_change_in_a_shrunk_blurs_halo_matches_a_full_frame() {
    use flui_layer::ImageFilterLayer;

    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let (root, background, blurred, moving) = (
        ContentToken::mint(),
        ContentToken::mint(),
        ContentToken::mint(),
        ContentToken::mint(),
    );
    let build = |at: Offset<f64>| {
        backdrop_scene(&root, &background, &green_background, &|tree, root_id| {
            let boundary = tree.push_child(
                root_id,
                LayerNode::new(Layer::from(TransformLayer::at_rest(Matrix4::scaling(
                    0.25, 0.25, 1.0,
                ))))
                .with_boundary(id(4), blurred.clone()),
            );
            let filter = tree.push_child(boundary, Layer::from(ImageFilterLayer::blur(8.0)));
            // Device rect (40, 40)-(70, 70).
            tree.push_child(
                filter,
                rect_picture(Rect::from_xywh(160.0, 160.0, 120.0, 120.0), Color::RED),
            );
            let mover = tree.push_child(
                root_id,
                LayerNode::new(Layer::from(OffsetLayer::new(at)))
                    .with_boundary(id(2), moving.clone()),
            );
            tree.push_child(
                mover,
                rect_picture(Rect::from_xywh(0.0, 0.0, 4.0, 4.0), Color::BLUE),
            );
        })
    };
    // Beside the blur, 8 to 12 px past its edge: inside the 25 px the
    // renderer's kernel reaches, past the 7 px of a kernel scaled to a quarter.
    let (before, after) = (
        build(Offset::new(78.0, 50.0)),
        build(Offset::new(78.0, 56.0)),
    );
    let full_before = full_frame_pixels(&renderer, &before);
    assert_ne!(
        px(&full_before, 77, 62),
        GREEN,
        "precondition: the halo reaches past the quarter-scaled reach"
    );
    let (partial, full) = partial_and_full(&renderer, &before, &after);
    let stale = mismatches(&partial, &full, 2);
    assert!(stale.is_empty(), "stale pixels at {stale:?}");
}

/// An unchanged layer that composites over the whole viewport (an opacity
/// layer whose blend changes what a transparent source covers, a colour
/// filter or an image filter that paints transparent pixels, alone or inside
/// a composition) matches a full frame when an
/// unrelated boundary elsewhere changes. The layer's child is recorded under
/// the damage scissor but its result composites over the viewport, so a
/// partial frame would composite a truncated input over retained pixels
/// that already hold its result, and over a later sibling it would wipe.
///
/// A shader mask, which composites an offscreen of its own, keeps its
/// composite inside the damage scissor the same way: a translucent one
/// composited past it blends a second time over retained pixels that
/// already hold its result.
#[test]
fn a_change_beside_a_viewport_compositing_layer_matches_a_full_frame() {
    use flui_layer::{
        ClipRectLayer, ColorFilterLayer, ImageFilterLayer, OpacityLayer, ShaderMaskLayer,
    };
    use flui_painting::paint::{ColorAdjustment, ColorMatrix};
    use flui_painting::paint::{ColorFilter, Shader};

    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    // Identity plus an offset that turns transparent black into half-opaque
    // red.
    let mut offset = ColorMatrix::identity();
    offset.values[4] = 1.0;
    offset.values[19] = 0.5;
    let (root, background, card, later, moving) = (
        ContentToken::mint(),
        ContentToken::mint(),
        ContentToken::mint(),
        ContentToken::mint(),
        ContentToken::mint(),
    );
    let effects = [
        (
            "opacity Src",
            vec![Layer::from(OpacityLayer::with_blend(
                0.5,
                Offset::ZERO,
                BlendMode::Src,
            ))],
        ),
        (
            "opacity Clear",
            vec![Layer::from(OpacityLayer::with_blend(
                1.0,
                Offset::ZERO,
                BlendMode::Clear,
            ))],
        ),
        (
            "color filter SrcOver",
            vec![Layer::from(ColorFilterLayer::new(ColorFilter::Mode {
                color: Color::rgba(255, 0, 255, 128),
                blend_mode: BlendMode::SrcOver,
            }))],
        ),
        (
            "color filter Src",
            vec![Layer::from(ColorFilterLayer::new(ColorFilter::Mode {
                color: Color::rgba(255, 0, 255, 128),
                blend_mode: BlendMode::Src,
            }))],
        ),
        (
            "image filter matrix",
            vec![Layer::from(ImageFilterLayer::matrix(offset))],
        ),
        (
            "image filter colour adjustment",
            vec![Layer::from(ImageFilterLayer::new(
                ImageFilter::ColorAdjust(ColorAdjustment::Matrix(offset)),
            ))],
        ),
        (
            "image filter composing a matrix",
            vec![Layer::from(ImageFilterLayer::new(ImageFilter::Compose(
                vec![ImageFilter::blur(1.0), ImageFilter::Matrix(offset)],
            )))],
        ),
        (
            "Modulate shader mask under a clip",
            vec![
                Layer::from(ClipRectLayer::hard_edge(Rect::from_xywh(
                    0.0, 0.0, 30.0, 30.0,
                ))),
                Layer::from(ShaderMaskLayer::new(
                    Shader::solid(Color::WHITE),
                    BlendMode::Modulate,
                    Rect::from_xywh(-20.0, -20.0, 60.0, 60.0),
                )),
            ],
        ),
        (
            "translucent SrcOver shader mask",
            vec![Layer::from(ShaderMaskLayer::new(
                Shader::solid(Color::rgba(255, 255, 255, 128)),
                BlendMode::SrcOver,
                Rect::from_xywh(0.0, 0.0, 30.0, 30.0),
            ))],
        ),
    ];
    let mut failed = Vec::new();
    for (name, chain) in effects {
        let build = |at: Offset<f64>| {
            backdrop_scene(&root, &background, &green_background, &|tree, root_id| {
                let boundary = tree.push_child(
                    root_id,
                    LayerNode::new(Layer::from(OffsetLayer::new(Offset::new(40.0, 40.0))))
                        .with_boundary(id(2), card.clone()),
                );
                let layer = chain.iter().fold(boundary, |parent, effect| {
                    tree.push_child(parent, effect.clone())
                });
                tree.push_child(
                    layer,
                    rect_picture(Rect::from_xywh(0.0, 0.0, 16.0, 16.0), Color::RED),
                );
                let after = tree.push_child(
                    root_id,
                    LayerNode::new(Layer::from(OffsetLayer::new(Offset::new(90.0, 90.0))))
                        .with_boundary(id(5), later.clone()),
                );
                tree.push_child(
                    after,
                    rect_picture(Rect::from_xywh(0.0, 0.0, 16.0, 16.0), Color::BLUE),
                );
                let mover = tree.push_child(
                    root_id,
                    LayerNode::new(Layer::from(OffsetLayer::new(at)))
                        .with_boundary(id(4), moving.clone()),
                );
                tree.push_child(
                    mover,
                    rect_picture(Rect::from_xywh(0.0, 0.0, 4.0, 4.0), Color::BLUE),
                );
            })
        };
        let (before, after) = (
            build(Offset::new(10.0, 100.0)),
            build(Offset::new(10.0, 104.0)),
        );
        let (partial, full) =
            damaged_and_full(&renderer, &before, &after, |plan| plan != FramePlan::Skip);
        let stale = mismatches(&partial, &full, 0);
        if !stale.is_empty() {
            failed.push(format!("{name}: stale pixels at {stale:?}"));
        }
    }
    // Force a genuine partial replay of unchanged translucent filtered content.
    // A full-frame fallback would hide loss of the damage prefix at save-layer.
    for (name, effect) in [
        (
            "partial standalone colour matrix",
            Layer::from(ColorFilterLayer::new(ColorFilter::Matrix(
                ColorMatrix::identity(),
            ))),
        ),
        (
            "partial standalone blur",
            Layer::from(ImageFilterLayer::new(ImageFilter::blur(1.0))),
        ),
    ] {
        let mut tree = LayerTree::new(Layer::from(TransformLayer::at_rest(Matrix4::IDENTITY)));
        let root_id = tree.root();
        let filtered = tree.push_child(root_id, effect);
        tree.push_child(
            filtered,
            rect_picture(
                Rect::from_xywh(0.0, 0.0, f64::from(SIDE), f64::from(SIDE)),
                Color::rgba(255, 0, 0, 128),
            ),
        );
        let scene = Scene::new(tree);
        let mut capture = renderer
            .retained_capture((SIDE, SIDE))
            .expect("capture target");
        capture.mark_full_repaint();
        capture
            .render_scene(&scene)
            .expect("initial filtered frame");
        // A direct first frame has not seeded the retained target yet.
        warm(&mut capture, &scene);
        let before = capture.read_rgba().expect("initial readback");
        capture.mark_dirty(Rect::from_xywh(8.0, 8.0, 8.0, 8.0));
        capture
            .render_scene(&scene)
            .expect("partial filtered frame");
        let plan = capture.last_plan();
        let partial = capture.read_rgba().expect("partial readback");
        let full = full_frame_pixels(&renderer, &scene);
        let stale = mismatches(&partial, &full, 2);
        // This interior sample is far from blur and damage edges. Reapplying
        // half-opaque red outside damage changes pink to approximately (255,63,63).
        if !matches!(plan, Some(FramePlan::RetainedPartial(_)))
            || !near(px(&before, 80, 80), [255, 127, 127, 255], 2)
            || !near(px(&partial, 80, 80), px(&before, 80, 80), 2)
            || !stale.is_empty()
        {
            failed.push(format!(
                "{name}: plan {plan:?}, outside before {:?}, after {:?}, stale {stale:?}",
                px(&before, 80, 80),
                px(&partial, 80, 80),
            ));
        }
    }
    assert!(failed.is_empty(), "{failed:#?}");
}

/// A partial frame resolves a clip's coverage only over the pixels its draws
/// can write, which its damage bounds. The clip is a full-window rounded
/// rectangle repeated as 16 antialiased leaves: over the whole 1024² window
/// its mask is 1024² × 64 samples × 16 leaves, over the frame's work limit,
/// while over a 44 px corner of damage it is a few million.
///
/// Each row is one kind of draw that reads the mask. It repaints the damaged
/// corner of a green frame under the clip, and the corner must equal a full
/// frame of the same draw under one leaf of the clip, whose coverage is the
/// same (ADR-0102 §3), while the pixels outside the damage keep the green. A
/// footprint cut short reads no coverage inside the damage, a footprint left
/// at the whole window is refused, and a draw that ignores its scissor paints
/// outside the damage.
#[test]
fn a_partial_frame_resolves_clip_coverage_only_inside_its_damage() {
    use flui_foundation::geometry::{Point, RRect};
    use flui_painting::paint::{Clip, ClipOp, FilterQuality, Image, Shader, TextureId, TileMode};

    const WIDE: u32 = 1024;
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let window = Rect::from_xywh(0.0, 0.0, f64::from(WIDE), f64::from(WIDE));
    let damage = Rect::from_ltrb(980.0, 980.0, 1024.0, 1024.0);
    let at = |pixels: &[u8], x: u32, y: u32| {
        let i = ((y * WIDE + x) * 4) as usize;
        [pixels[i], pixels[i + 1], pixels[i + 2], pixels[i + 3]]
    };
    let texture = TextureId::new(77);
    let corner = Rect::from_xywh(960.0, 960.0, 64.0, 64.0);
    let card = || {
        Path::from_rrect(RRect::from_rect_circular(
            Rect::from_xywh(940.0, 940.0, 60.0, 60.0),
            8.0,
        ))
    };
    let triangle = || {
        let mut triangle = Path::new();
        triangle.move_to(Point::new(950.0, 1024.0));
        triangle.line_to(Point::new(1024.0, 950.0));
        triangle.line_to(Point::new(1024.0, 1024.0));
        triangle.close();
        triangle
    };
    let gradient = |shader: Shader| Paint::fill(Color::WHITE).with_shader(shader);
    let linear = || {
        Shader::linear_gradient(
            Offset::new(960.0, 960.0),
            Offset::new(1024.0, 1024.0),
            vec![Color::RED, Color::BLUE],
            None,
            TileMode::Clamp,
        )
    };

    type Draw = Box<dyn Fn(&mut Canvas)>;
    let rows: Vec<(&str, Draw)> = vec![
        (
            "rect",
            Box::new(move |canvas: &mut Canvas| {
                canvas.draw_rect(window, &Paint::fill(Color::BLUE));
            }),
        ),
        (
            "circle",
            Box::new(|canvas: &mut Canvas| {
                canvas.draw_circle(Point::new(1000.0, 1000.0), 40.0, &Paint::fill(Color::BLUE));
            }),
        ),
        (
            "arc",
            Box::new(move |canvas: &mut Canvas| {
                canvas.draw_arc(corner, 0.0, 1.5, true, &Paint::fill(Color::BLUE));
            }),
        ),
        (
            "stroked path (tessellated in the segment)",
            Box::new(move |canvas: &mut Canvas| {
                canvas.draw_path(&triangle(), &Paint::stroke(Color::BLUE, 6.0));
            }),
        ),
        (
            "filled path (tessellated in the segment)",
            Box::new(move |canvas: &mut Canvas| {
                canvas.draw_path(&triangle(), &Paint::fill(Color::BLUE));
            }),
        ),
        (
            "linear gradient",
            Box::new(move |canvas: &mut Canvas| canvas.draw_rect(window, &gradient(linear()))),
        ),
        (
            "radial gradient",
            Box::new(move |canvas: &mut Canvas| {
                let shader = Shader::radial_gradient(
                    Offset::new(1000.0, 1000.0),
                    40.0,
                    vec![Color::RED, Color::BLUE],
                    None,
                    TileMode::Clamp,
                    None,
                    None,
                );
                canvas.draw_rect(window, &gradient(shader));
            }),
        ),
        (
            "sweep gradient",
            Box::new(move |canvas: &mut Canvas| {
                let shader = Shader::sweep_gradient(
                    Offset::new(1000.0, 1000.0),
                    vec![Color::RED, Color::BLUE],
                    None,
                    TileMode::Clamp,
                    0.0,
                    std::f64::consts::TAU,
                );
                canvas.draw_rect(window, &gradient(shader));
            }),
        ),
        (
            "linear gradient added (the portable coverage route)",
            Box::new(move |canvas: &mut Canvas| {
                // Added onto the white clear it would saturate to white.
                canvas.draw_rect(window, &Paint::fill(Color::BLACK));
                canvas.draw_rect(window, &gradient(linear()).with_blend_mode(BlendMode::Plus));
            }),
        ),
        (
            "text",
            Box::new(|canvas: &mut Canvas| {
                let mut painter = TextPainter::new()
                    .with_text(
                        TextSpan::new("Wg").with_style(
                            TextStyle::new()
                                .with_font_size(24.0)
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
                painter.paint(canvas, Offset::new(978.0, 984.0));
            }),
        ),
        (
            "decoded image",
            Box::new(move |canvas: &mut Canvas| {
                let image = Image::from_rgba8(2, 2, [RED, BLUE, BLUE, RED].concat());
                canvas.draw_image(image, corner, None);
            }),
        ),
        (
            "external image",
            Box::new(move |canvas: &mut Canvas| {
                canvas.draw_texture(texture, corner, None, FilterQuality::None, 1.0);
            }),
        ),
        (
            "analytic shadow",
            Box::new(move |canvas: &mut Canvas| {
                let shape = card();
                assert!(shape.rrect_hint().is_some(), "precondition: analytic path");
                canvas.draw_shadow(&shape, Color::BLACK, 8.0);
            }),
        ),
        (
            "one clip read from two segments",
            Box::new(move |canvas: &mut Canvas| {
                canvas.draw_shadow(&card(), Color::BLACK, 8.0);
                let group = Rect::from_xywh(990.0, 990.0, 20.0, 20.0);
                canvas.save_layer_alpha(Some(group), 128);
                canvas.draw_rect(group, &Paint::fill(Color::RED));
                canvas.restore();
                canvas.draw_rect(window, &Paint::fill(Color::rgba(0, 0, 255, 100)));
            }),
        ),
    ];

    let root = ContentToken::mint();
    let clipped = |leaves: usize, draw: &Draw| {
        let paint = |canvas: &mut Canvas| {
            let rrect = RRect::from_rect_circular(window, 32.0);
            for _ in 0..leaves {
                canvas.clip_rrect_with(rrect, ClipOp::Intersect, Clip::AntiAlias);
            }
            draw(canvas);
        };
        scene(
            &root,
            &[Boundary {
                id: 2,
                token: &ContentToken::mint(),
                at: Offset::ZERO,
                paint: &paint,
            }],
            None,
        )
    };
    let background = |canvas: &mut Canvas| {
        canvas.draw_rect(window, &Paint::fill(Color::GREEN));
    };
    let green = scene(
        &root,
        &[Boundary {
            id: 2,
            token: &ContentToken::mint(),
            at: Offset::ZERO,
            paint: &background,
        }],
        None,
    );
    let covered = flui_foundation::geometry::cover(damage);
    let inside = |x: u32, y: u32| {
        f64::from(x) >= covered.left()
            && f64::from(x) < covered.right()
            && f64::from(y) >= covered.top()
            && f64::from(y) < covered.bottom()
    };

    let mut failures = Vec::new();
    for (row, draw) in &rows {
        let mut partial = renderer
            .retained_capture((WIDE, WIDE))
            .expect("capture target");
        partial.set_solid_texture(texture, RED);
        partial.mark_full_repaint();
        partial.render_scene(&green).expect("the green frame");
        warm(&mut partial, &green);
        partial.mark_dirty(damage);
        if let Err(error) = partial.render_scene(&clipped(16, draw)) {
            failures.push(format!("{row}: the partial frame is refused: {error}"));
            continue;
        }
        if !matches!(partial.last_plan(), Some(FramePlan::RetainedPartial(_))) {
            failures.push(format!("{row}: plan {:?}", partial.last_plan()));
            continue;
        }
        let pixels = partial.read_rgba().expect("readback");

        let mut full = renderer
            .retained_capture((WIDE, WIDE))
            .expect("capture target");
        full.set_solid_texture(texture, RED);
        full.mark_full_repaint();
        full.render_scene(&clipped(1, draw))
            .expect("one leaf over the whole window is admitted");
        let reference = full.read_rgba().expect("readback");

        let differing: Vec<_> = (0..WIDE)
            .flat_map(|y| (0..WIDE).map(move |x| (x, y)))
            .filter(|&(x, y)| inside(x, y))
            .filter_map(|(x, y)| {
                let (p, f) = (at(&pixels, x, y), at(&reference, x, y));
                (!near(p, f, 2)).then_some((x, y, p, f))
            })
            .take(4)
            .collect();
        if !differing.is_empty() {
            failures.push(format!(
                "{row}: inside the damage (x, y, partial, full): {differing:?}"
            ));
        }
        // The window's corner pixel lies outside the rounded clip: the clear.
        let painted = (0..WIDE)
            .flat_map(|y| (0..WIDE).map(move |x| (x, y)))
            .filter(|&(x, y)| inside(x, y))
            .any(|(x, y)| at(&reference, x, y) != at(&reference, 1023, 1023));
        if !painted {
            failures.push(format!("{row}: precondition: the draw reaches the damage"));
        }
        for (x, y) in [(979, 1000), (1000, 979), (512, 512)] {
            if at(&pixels, x, y) != GREEN {
                failures.push(format!(
                    "{row}: ({x}, {y}) outside the damage is {:?}",
                    at(&pixels, x, y)
                ));
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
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

/// Renders `before` in full, warms the retained target, marks `rects` and
/// renders `after`. Answers the capture, after that frame.
fn region_frame(
    renderer: &crate::headless::HeadlessRenderer,
    before: &Scene,
    after: &Scene,
    rects: &[Rect<f64>],
) -> RetainedCapture {
    region_frame_over(renderer, before, after, rects).0
}

/// [`region_frame`], answering also the retained pixels the region frame
/// started from.
fn region_frame_over(
    renderer: &crate::headless::HeadlessRenderer,
    before: &Scene,
    after: &Scene,
    rects: &[Rect<f64>],
) -> (RetainedCapture, Vec<u8>) {
    let mut capture = renderer
        .retained_capture((SIDE, SIDE))
        .expect("capture target");
    capture.mark_full_repaint();
    capture
        .render_scene(before)
        .expect("the first frame renders");
    warm(&mut capture, before);
    let retained = capture.read_retained_rgba().expect("readback");
    for &rect in rects {
        capture.mark_dirty(rect);
    }
    capture
        .render_scene(after)
        .expect("the region frame renders");
    (capture, retained)
}

/// How many pixels outside `rects` differ between `before` and `after`, in
/// any byte.
fn written_outside(before: &[u8], after: &[u8], rects: &[flui_layer::DamageRect]) -> usize {
    let inside = |x: u32, y: u32| {
        rects
            .iter()
            .any(|r| (r.left()..r.right()).contains(&x) && (r.top()..r.bottom()).contains(&y))
    };
    (0..SIDE)
        .flat_map(|y| (0..SIDE).map(move |x| (x, y)))
        .filter(|&(x, y)| !inside(x, y) && px(before, x, y) != px(after, x, y))
        .count()
}

/// The plan's rects, or `None` for a frame that was not partial.
fn planned_rects(capture: &RetainedCapture) -> Option<Vec<flui_layer::DamageRect>> {
    match capture.last_plan() {
        Some(FramePlan::RetainedPartial(plan)) => Some(plan.rects().to_vec()),
        _ => None,
    }
}

/// On a hand-built tree, a region of two distant rects is redrawn rect by
/// rect, and a backdrop filter in the gap between them, which neither rect
/// meets and whose backdrop did not change, is left as the last frame drew
/// it: the closure adds nothing and the frame draws as a full one. The
/// region's bounding box would redraw the gap, cutting the filter there.
#[test]
fn a_backdrop_reader_in_the_gap_between_a_regions_rects_is_left_alone() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let (root, background) = (ContentToken::mint(), ContentToken::mint());
    let build = |color: Color| {
        backdrop_scene(&root, &background, &striped_backdrop, &|tree, root_id| {
            tree.push_child(
                root_id,
                rect_picture(Rect::from_xywh(0.0, 0.0, 30.0, 100.0), color),
            );
            tree.push_child(
                root_id,
                rect_picture(Rect::from_xywh(70.0, 0.0, 30.0, 100.0), color),
            );
            tree.push_child(
                root_id,
                Layer::from(BackdropFilterLayer::new(
                    ImageFilter::blur(3.0),
                    BlendMode::SrcOver,
                    Rect::from_ltrb(45.0, 60.0, 55.0, 120.0),
                )),
            );
        })
    };
    let (before, after) = (build(Color::RED), build(Color::WHITE));
    let (partial, retained) = region_frame_over(
        &renderer,
        &before,
        &after,
        &[
            Rect::from_xywh(0.0, 0.0, 30.0, 100.0),
            Rect::from_xywh(70.0, 0.0, 30.0, 100.0),
        ],
    );
    let rects = planned_rects(&partial).expect("a partial frame");
    assert_eq!(rects.len(), 2, "one pass per rect: {rects:?}");
    assert_eq!(partial.counters().region_passes, 2, "one pass per rect");
    assert!(
        rects.iter().all(|rect| rect.bottom() <= 100),
        "the closure added nothing below the boxes: {rects:?}"
    );
    let pixels = partial.read_rgba().expect("readback");
    let stale = mismatches(&pixels, &full_frame_pixels(&renderer, &after), 2);
    assert!(stale.is_empty(), "stale pixels at {stale:?}");
    // The filter's gap, and every other pixel outside the rects, holds the
    // bytes the frame started from.
    let now = partial.read_retained_rgba().expect("readback");
    let rewritten = written_outside(&retained, &now, &rects);
    assert_eq!(rewritten, 0, "pixels outside the rects were rewritten");
}

/// Grouped backdrop filters damaged in two corners of a rect-by-rect frame
/// share one rect: the closure takes the rect over every member, so the one
/// pass that redraws them captures at the first, as a full frame does.
#[test]
fn a_backdrop_group_takes_one_rect_of_a_region_frame() {
    use flui_layer::BackdropGroupKey;
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let (root, background) = (ContentToken::mint(), ContentToken::mint());
    let group = BackdropGroupKey::new();
    let build = |color: Color| {
        backdrop_scene(&root, &background, &green_background, &|tree, root_id| {
            tree.push_child(
                root_id,
                rect_picture(Rect::from_xywh(4.0, 4.0, 24.0, 24.0), color),
            );
            tree.push_child(
                root_id,
                rect_picture(Rect::from_xywh(100.0, 100.0, 24.0, 24.0), color),
            );
            for bounds in [
                Rect::from_ltrb(8.0, 8.0, 24.0, 24.0),
                Rect::from_ltrb(104.0, 104.0, 120.0, 120.0),
            ] {
                tree.push_child(
                    root_id,
                    Layer::from(
                        BackdropFilterLayer::new(
                            ImageFilter::blur(3.0),
                            BlendMode::SrcOver,
                            bounds,
                        )
                        .with_group(Some(group.clone())),
                    ),
                );
            }
        })
    };
    let (before, after) = (build(Color::RED), build(Color::BLUE));
    let partial = region_frame(
        &renderer,
        &before,
        &after,
        &[
            Rect::from_xywh(4.0, 4.0, 24.0, 24.0),
            Rect::from_xywh(100.0, 100.0, 24.0, 24.0),
        ],
    );
    assert_eq!(
        planned_rects(&partial).map(|rects| rects.len()),
        Some(1),
        "both corners join the rect over the group"
    );
    assert_eq!(partial.counters().region_passes, 1);
    let pixels = partial.read_rgba().expect("readback");
    let full = full_frame_pixels(&renderer, &after);
    let stale = mismatches(&pixels, &full, 2);
    assert!(stale.is_empty(), "stale pixels at {stale:?}");
    for (x, y) in [(16, 16), (112, 112)] {
        assert!(
            px(&full, x, y)[2] > 200,
            "precondition: filter at ({x}, {y}) blurs the blue box"
        );
    }
}

/// On a hand-built tree, a backdrop group reads the backdrop as it stood at
/// its first member, in a partial frame as in a full one. Damage that meets
/// only the second member still makes the group capture at the first, so
/// the second does not blur a box painted between the two. Each row puts
/// the first member somewhere the damage does not reach, and each frame has
/// a second rect far from the group, redrawn in a pass of its own.
#[test]
fn a_backdrop_group_outside_the_damage_still_captures_at_its_first_member() {
    use flui_layer::BackdropGroupKey;
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let box_under = Rect::from_xywh(100.0, 4.0, 24.0, 24.0);
    // Over everything the second member reads and writes.
    let box_over = Rect::from_xywh(90.0, 0.0, 38.0, 36.0);
    let far = Rect::from_xywh(50.0, 100.0, 10.0, 10.0);
    // (case, the damaged box, the first member in its own boundary)
    for (case, near, first_alone) in [
        ("first member under the root", box_under, false),
        ("first member in its own boundary", box_under, true),
        ("damage over the whole second member", box_over, true),
    ] {
        let (root, background, holder) = (
            ContentToken::mint(),
            ContentToken::mint(),
            ContentToken::mint(),
        );
        let group = BackdropGroupKey::new();
        let grouped = |bounds: Rect<f64>| {
            Layer::from(
                BackdropFilterLayer::new(ImageFilter::blur(3.0), BlendMode::SrcOver, bounds)
                    .with_group(Some(group.clone())),
            )
        };
        let build = |color: Color| {
            backdrop_scene(&root, &background, &striped_backdrop, &|tree, root_id| {
                tree.push_child(root_id, rect_picture(near, color));
                tree.push_child(root_id, rect_picture(far, color));
                let first = grouped(Rect::from_ltrb(8.0, 8.0, 24.0, 24.0));
                if first_alone {
                    let alone = tree.push_child(
                        root_id,
                        LayerNode::new(Layer::from(OffsetLayer::new(Offset::ZERO)))
                            .with_boundary(id(5), holder.clone()),
                    );
                    tree.push_child(alone, first);
                } else {
                    tree.push_child(root_id, first);
                }
                // Painted after the group's capture: the second member must
                // not see it.
                tree.push_child(
                    root_id,
                    rect_picture(Rect::from_xywh(106.0, 10.0, 12.0, 12.0), Color::WHITE),
                );
                tree.push_child(root_id, grouped(Rect::from_ltrb(104.0, 8.0, 120.0, 24.0)));
            })
        };
        let (before, after) = (build(Color::RED), build(Color::BLUE));
        let full = full_frame_pixels(&renderer, &after);
        assert!(
            px(&full, 112, 16)[0] < 200,
            "{case}: precondition: the second member blurs the backdrop without the white box"
        );
        let partial = region_frame(&renderer, &before, &after, &[near, far]);
        assert!(
            matches!(partial.last_plan(), Some(FramePlan::RetainedPartial(_))),
            "{case}: the frame is partial: {:?}",
            partial.last_plan()
        );
        // The group's members share one rect, the far box has its own.
        assert_eq!(partial.counters().region_passes, 2, "{case}: two passes");
        let pixels = partial.read_rgba().expect("readback");
        let stale = mismatches(&pixels, &full, 2);
        assert!(stale.is_empty(), "{case}: stale pixels at {stale:?}");
    }
}

/// On a hand-built scene, an advanced-blend shape across a rect of a
/// rect-by-rect frame is redrawn whole: the damage is closed over the chunk
/// that reads the destination (ADR-0304 §6), so the frame matches a full
/// render and the next one stays partial, whether the shape crosses the
/// first rect, the second or lies inside one.
#[test]
fn a_destination_reading_shape_across_a_region_pass_is_redrawn_whole() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let (root, background) = (ContentToken::mint(), ContentToken::mint());
    let rects = [
        Rect::from_xywh(4.0, 4.0, 20.0, 20.0),
        Rect::from_xywh(100.0, 100.0, 20.0, 20.0),
    ];
    // (case, the Multiply shape)
    let cases = [
        (
            "across the first rect",
            Rect::from_xywh(14.0, 14.0, 20.0, 20.0),
        ),
        (
            "across the second rect",
            Rect::from_xywh(90.0, 90.0, 20.0, 20.0),
        ),
        (
            "inside the second rect",
            Rect::from_xywh(104.0, 104.0, 12.0, 12.0),
        ),
    ];
    for (case, shape) in cases {
        let build = |color: Color| {
            backdrop_scene(&root, &background, &striped_backdrop, &|tree, root_id| {
                for rect in rects {
                    tree.push_child(root_id, rect_picture(rect, color));
                }
                let mut canvas = Canvas::new();
                canvas.draw_rect(
                    shape,
                    &Paint::fill(Color::rgba(128, 128, 255, 255))
                        .with_blend_mode(BlendMode::Multiply),
                );
                tree.push_child(root_id, Layer::from(PictureLayer::new(canvas.finish())));
            })
        };
        let (before, after) = (build(Color::RED), build(Color::BLUE));
        let full = full_frame_pixels(&renderer, &after);
        let mut capture = region_frame(&renderer, &before, &after, &rects);
        assert!(
            matches!(capture.last_plan(), Some(FramePlan::RetainedPartial(_))),
            "{case}: the frame is partial: {:?}",
            capture.last_plan()
        );
        let pixels = capture.read_rgba().expect("readback");
        let stale = mismatches(&pixels, &full, 2);
        assert!(stale.is_empty(), "{case}: stale pixels at {stale:?}");

        capture.mark_dirty(Rect::from_xywh(4.0, 4.0, 1.0, 1.0));
        capture
            .render_scene(&after)
            .expect("the next frame renders");
        assert!(
            matches!(capture.last_plan(), Some(FramePlan::RetainedPartial(_))),
            "{case}: the next frame stays partial: {:?}",
            capture.last_plan()
        );
    }
}

/// A boundary holding a `DrawOp::Points` point with `MaskFilter::blur`
/// (`stroke_width = 3.0` and `stroke_width = 0.0` hairline) damages its full
/// `3 * sigma + 1` blur halo when moved on a partial frame: the old halo is
/// cleared, the new halo renders unclipped to match a full frame, and a
/// sentinel outside the damage stays intact.
///
/// Red-check: drop `mask_blurred` from the `DrawOp::Points` arm of
/// `DrawOp::damage_bounds` and the partial scissor clips the new blur halo
/// while leaving the old halo stained around `(32, 32)`.
#[test]
fn a_blurred_point_repaints_its_full_halo_on_partial_damage() {
    use flui_foundation::geometry::Point;
    use flui_painting::paint::{BlurStyle, MaskFilter, PointMode, StrokeCap};

    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let bg_rect = Rect::from_xywh(0.0, 0.0, f64::from(SIDE), f64::from(SIDE));
    let wide_points: Vec<Point<f64>> = (-2..=2)
        .map(|i| Point::new(0.0, f64::from(i) * 3.0))
        .collect();
    let hairline_points: Vec<Point<f64>> = (-8..=8)
        .map(|i| Point::new(0.5, f64::from(i) + 0.5))
        .collect();

    // Unblurred X reach is `2 * width.max(1)` plus `DamageRect`'s 1 px AA
    // margin: `[25, 39)` for width 3 at `x = 32.0` and `[29, 36)` for width 0
    // at `x = 32.5`. `halo_dx` samples strictly past that unblurred damage box:
    // `x = 39` (`dx = 7`) and `x = 36` (`dx = 4`).
    for (label, width, sigma, points, halo_dx) in [
        ("width 3", 3.0, 5.0, &wide_points, 7_u32),
        ("hairline width 0", 0.0, 3.0, &hairline_points, 4_u32),
    ] {
        let filter = MaskFilter::blur(BlurStyle::Normal, sigma).expect("positive sigma");
        let mut capture = renderer
            .retained_capture((SIDE, SIDE))
            .expect("capture target");
        let (root, backdrop_tok, moving) = (
            ContentToken::mint(),
            ContentToken::mint(),
            ContentToken::mint(),
        );
        let paint = Paint::stroke(Color::RED, width)
            .with_stroke_cap(StrokeCap::Round)
            .with_mask_filter(filter);
        let build = |at: Offset<f64>| {
            scene(
                &root,
                &[
                    Boundary {
                        id: 2,
                        token: &backdrop_tok,
                        at: Offset::ZERO,
                        paint: &|canvas: &mut Canvas| {
                            canvas.draw_rect(bg_rect, &Paint::fill(Color::WHITE));
                        },
                    },
                    Boundary {
                        id: 3,
                        token: &moving,
                        at,
                        paint: &|canvas: &mut Canvas| {
                            canvas.draw_points_with_mode(PointMode::Points, points.clone(), &paint);
                        },
                    },
                ],
                None,
            )
        };

        let (a, a_moved) = (Offset::new(32.0, 32.0), Offset::new(32.0, 92.0));
        let mut differ = LayerDiffer::default();
        let first = build(a);
        let region = differ.diff(&first.tree, (SIDE, SIDE));
        frame(&mut capture, &first, region, |plan| {
            plan == FramePlan::Direct
        });
        warm(&mut capture, &first);

        let initial = capture.read_rgba().expect("initial readback");
        assert!(
            px(&initial, 32 + halo_dx, 32)[1] < 248,
            "{label}: precondition: blur halo is visible past unblurred reach at ({}, 32), got {:?}",
            32 + halo_dx,
            px(&initial, 32 + halo_dx, 32)
        );

        let sentinel = (96, 8, 8, 8);
        capture.paint_retained(sentinel, GREEN);

        let second = build(a_moved);
        let region = differ.diff(&second.tree, (SIDE, SIDE));
        assert!(
            matches!(region, DamageRegion::Region(_)),
            "{label}: {region:?}"
        );
        frame(&mut capture, &second, region, |plan| {
            matches!(plan, FramePlan::RetainedPartial(_))
        });

        let partial = capture.read_rgba().expect("partial readback");
        assert_eq!(
            px(&partial, 100, 12),
            GREEN,
            "{label}: sentinel outside damage stays untouched"
        );
        assert_eq!(
            px(&partial, 32 + halo_dx, 32),
            WHITE,
            "{label}: old blur halo at ({}, 32) is cleared",
            32 + halo_dx
        );
        assert!(
            px(&partial, 32 + halo_dx, 92)[1] < 248,
            "{label}: new blur halo at ({}, 92) is painted unclipped, got {:?}",
            32 + halo_dx,
            px(&partial, 32 + halo_dx, 92)
        );

        // Compare every non-sentinel pixel against a full render of `second`.
        let full = full_frame_pixels(&renderer, &second);
        for y in 0..SIDE {
            for x in 0..SIDE {
                if (96..104).contains(&x) && (8..16).contains(&y) {
                    continue;
                }
                assert!(
                    near(px(&partial, x, y), px(&full, x, y), 2),
                    "{label}: partial pixel ({x}, {y}) {:?} != full {:?}",
                    px(&partial, x, y),
                    px(&full, x, y)
                );
            }
        }
    }
}
