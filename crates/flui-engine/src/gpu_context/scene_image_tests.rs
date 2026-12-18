//! A still 3D scene keeps its resolved image in its window slot's cache, and the frames
//! after its second render composite that image with no 3D pass (ADR-0473).
//!
//! The slots run on wgpu's no-op backend, whose device draws 3D: a test counts the 3D
//! passes the painter prepared and the images each slot keeps.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use flui_foundation::FrameStamp;
use flui_foundation::geometry::{Matrix4, Rect};
use flui_layer::{DamageRegion, FullReason, Scene, SceneBuilder, TrackTime};
use flui_painting::{
    Canvas,
    paint::{Image, Paint},
    scene3d::{
        Camera3d, Card3d, CardScene3d, DirectionalLight3d, Mesh3d, MeshInstance3d, PbrMaterial,
        Projection3d, Scene3d, SurfaceContent,
    },
    styling::Color,
};

use super::GpuContext;
use super::tests::{drawn_frame, frame_after, noop_context, noop_context_with_a_scripted_window};
use crate::executor::{RasterBackend, SlotId, SlotMint};
use crate::testing::ScriptedAcquire;
use crate::tests::support::EventCounter;

const FULL: DamageRegion = DamageRegion::Full(FullReason::DamageOff);

fn camera(eye_x: f64) -> Camera3d {
    Camera3d {
        eye: [eye_x, 0.0, 2.5],
        target: [0.0, 0.0, 0.0],
        up: [0.0, 1.0, 0.0],
        projection: Projection3d::Orthographic {
            half_height: 1.0,
            z_near: 0.1,
            z_far: 10.0,
        },
    }
}

/// A lit red quad seen from `eye_x`, built anew on each call.
fn quad_scene(eye_x: f64) -> Scene3d {
    quad_scene_with(eye_x, PbrMaterial::from_color(Color::RED, 0.4))
}

fn quad_scene_with(eye_x: f64, material: PbrMaterial) -> Scene3d {
    Scene3d::new(camera(eye_x))
        .with_lights(vec![DirectionalLight3d::new(
            [0.0, -0.5, -1.0],
            [1.0, 1.0, 1.0],
            2.5,
        )])
        .with_instance(MeshInstance3d::new(
            Mesh3d::quad(1.5, 1.5),
            material,
            Matrix4::IDENTITY,
        ))
}

/// A frame whose one picture draws what `draw` records.
fn picture(draw: impl FnOnce(&mut Canvas)) -> Scene {
    let mut canvas = Canvas::new();
    draw(&mut canvas);
    let mut builder = SceneBuilder::new();
    builder.add_picture(canvas.finish());
    builder.build()
}

/// A frame drawing `scene` into the 16 × 16 square at the origin.
fn drawing(scene: &Scene3d) -> Scene {
    picture(|canvas| canvas.draw_scene3d(Rect::from_xywh(0.0, 0.0, 16.0, 16.0), scene.clone()))
}

/// The 3D passes `context`'s painter prepared so far.
fn passes(context: &mut GpuContext) -> u64 {
    context
        .painter
        .as_mut()
        .expect("a frame built the painter")
        .resources_mut()
        .scene3d()
        .passes_prepared()
}

/// [`passes`], or none before the first frame built the painter.
fn passes_so_far(context: &mut GpuContext) -> u64 {
    if context.painter.is_some() {
        passes(context)
    } else {
        0
    }
}

/// A no-op context with `N` offscreen slots of 32 × 32 pixels.
fn offscreen_slots<const N: usize>() -> (GpuContext, [SlotId; N]) {
    let (mut context, _factory) = noop_context();
    let mut mint = SlotMint::default();
    let slots = std::array::from_fn(|_| {
        let slot = mint.mint().expect("a slot id");
        context
            .attach_offscreen(slot, (32, 32), wgpu::TextureFormat::Rgba8Unorm)
            .expect("an offscreen slot attaches");
        slot
    });
    (context, slots)
}

/// Draws `scene` on `slot` as the frame after `frame` and answers the 3D passes the
/// frame prepared.
fn draw(
    context: &mut GpuContext,
    slot: SlotId,
    frame: &mut FrameStamp,
    scene: &Scene,
    damage: DamageRegion,
) -> u64 {
    let before = passes_so_far(context);
    *frame = frame_after(*frame);
    context
        .render(slot, *frame, scene, damage, TrackTime::REST)
        .expect("the frame renders");
    let _counters = context.take_last_counters(slot);
    passes(context) - before
}

/// Three full frames of one scene on one slot: the passes each prepared.
fn three_frames(scenes: [&Scene; 3]) -> ([u64; 3], usize) {
    let (mut context, [slot]) = offscreen_slots();
    let mut frame = drawn_frame();
    let drawn = scenes.map(|scene| draw(&mut context, slot, &mut frame, scene, FULL));
    (drawn, context.kept_scene_images(slot))
}

/// A still scene renders on its first two frames and is admitted by the second; a
/// full frame a sampled track elsewhere forces runs no 3D pass over it.
///
/// Red-check: drop the lookup in `prepare_scene3d` and the third frame renders.
#[test]
fn a_still_scene_runs_no_pass_on_a_track_frame() {
    let (mut context, [slot]) = offscreen_slots();
    let scene = drawing(&quad_scene(0.0));
    let mut frame = drawn_frame();
    let first = draw(&mut context, slot, &mut frame, &scene, FULL);
    let second = draw(&mut context, slot, &mut frame, &scene, FULL);
    let tracked = draw(
        &mut context,
        slot,
        &mut frame,
        &scene,
        DamageRegion::Full(FullReason::TrackSampled),
    );
    assert!(first > 0 && second > 0, "the first two frames render");
    assert_eq!(tracked, 0, "the track frame composites the kept image");
    assert_eq!(context.kept_scene_images(slot), 1);
}

/// A partial frame whose damage misses the scene does not walk it: the slot's last
/// walking frame stays the one that rendered it, and the image stays kept. The
/// partial frames that overlap it render on the second walk and hit on the third.
///
/// Red-check: note the open frame's renders as the previous ones on every commit,
/// walked or not, and the third walk renders again.
#[test]
fn a_still_scene_runs_no_pass_under_overlapping_damage() {
    let (mut context, slot, _window, _refused) =
        noop_context_with_a_scripted_window(ScriptedAcquire::Success);
    let scene3d = quad_scene(0.0);
    // Two pictures, so a region that misses the scene's culls its picture.
    let scene = {
        let mut builder = SceneBuilder::new();
        let mut canvas = Canvas::new();
        canvas.draw_scene3d(Rect::from_xywh(0.0, 0.0, 12.0, 16.0), scene3d);
        builder.add_picture(canvas.finish());
        let mut canvas = Canvas::new();
        canvas.draw_rect(
            Rect::from_xywh(24.0, 0.0, 8.0, 16.0),
            &Paint::fill(Color::BLUE),
        );
        builder.add_picture(canvas.finish());
        builder.build()
    };
    let region = |left: f64, right: f64| {
        let rect = flui_layer::DamageRect::try_enclosing(
            Rect::from_ltrb(left, 0.0, right, 16.0),
            (32, 16),
        )
        .expect("a finite rect")
        .expect("a rect on its surface");
        DamageRegion::Region(flui_layer::Region::new(rect))
    };
    let mut frame = drawn_frame();
    let mut passes_of = |damage| {
        let before = passes_so_far(&mut context);
        frame = frame_after(frame);
        context
            .render(slot, frame, &scene, damage, TrackTime::REST)
            .expect("the frame renders");
        passes(&mut context) - before
    };
    let first = passes_of(DamageRegion::Full(FullReason::FirstFrame));
    let missed = passes_of(region(24.0, 32.0));
    let second = passes_of(region(8.0, 20.0));
    let missed_again = passes_of(region(24.0, 32.0));
    let third = passes_of(region(8.0, 20.0));
    let walks = [first, missed, second, missed_again, third];
    assert!(
        first > 0 && second > 0,
        "the first two walks render: {walks:?}"
    );
    assert_eq!(
        (missed, missed_again),
        (0, 0),
        "a missed scene is not walked"
    );
    assert_eq!(third, 0, "the third walk composites the kept image");
    assert_eq!(context.kept_scene_images(slot), 1);
}

/// A scene built again each frame with the same content keys alike and hits: the key
/// holds the content hash, and a hit compares the scenes by `PartialEq`, not by id.
///
/// Red-check: key the image by the scene's id, or compare the kept scene by pointer,
/// and the rebuilt scene never hits.
#[test]
fn an_equal_rebuilt_scene_hits() {
    let scenes = [0, 1, 2].map(|_| drawing(&quad_scene(0.0)));
    let (drawn, kept) = three_frames([&scenes[0], &scenes[1], &scenes[2]]);
    assert!(drawn[0] > 0 && drawn[1] > 0, "{drawn:?}");
    assert_eq!(drawn[2], 0, "the rebuilt scene hits: {drawn:?}");
    assert_eq!(kept, 1);
}

/// A scene whose camera moved since it was kept misses and renders.
///
/// Red-check: answer any kept image whatever its key, and the moved camera hits.
#[test]
fn a_changed_camera_renders_again() {
    let still = drawing(&quad_scene(0.0));
    let moved = drawing(&quad_scene(0.5));
    let (drawn, _) = three_frames([&still, &still, &moved]);
    assert!(drawn[2] > 0, "the moved camera renders: {drawn:?}");
}

/// The same scene at the same pixel size and another logical size renders again: the
/// camera's aspect comes from the logical size.
///
/// Red-check: leave the logical size out of `SceneImageKey`, and the image of the old
/// logical size is handed back.
#[test]
fn a_new_logical_size_renders_again() {
    let scene3d = quad_scene(0.0);
    let at_one = drawing(&scene3d);
    let at_two = picture(|canvas| {
        canvas.scale(2.0, 2.0);
        canvas.draw_scene3d(Rect::from_xywh(0.0, 0.0, 8.0, 8.0), scene3d.clone());
    });
    let (drawn, _) = three_frames([&at_one, &at_one, &at_two]);
    assert!(drawn[0] > 0 && drawn[1] > 0, "{drawn:?}");
    assert!(drawn[2] > 0, "the new logical size renders: {drawn:?}");
}

/// A scene whose camera moves every frame renders every frame and keeps nothing.
///
/// Red-check: admit an image on its first render and the slot keeps one each frame.
#[test]
fn an_orbiting_scene_is_never_admitted() {
    let (mut context, [slot]) = offscreen_slots();
    let mut frame = drawn_frame();
    for step in 0..5_u32 {
        let scene = drawing(&quad_scene(f64::from(step) * 0.1));
        let drawn = draw(&mut context, slot, &mut frame, &scene, FULL);
        assert!(drawn > 0, "frame {step} renders");
    }
    assert_eq!(context.kept_scene_images(slot), 0);
}

/// A frame whose submission fails keeps none of what it admitted; the next frame
/// admits, and the one after hits. A scene whose material image could not be loaded is
/// drawn without it and never admitted.
///
/// Red-check: keep an image when it is admitted rather than at the commit and the
/// failed frame leaves one keyed; drop the material's part in `complete` and the scene
/// without its image is kept.
#[test]
fn a_failed_frame_keys_nothing() {
    let (mut context, [slot, skipped]) = offscreen_slots();
    let scene = drawing(&quad_scene(0.0));
    let mut frame = drawn_frame();
    let _ = draw(&mut context, slot, &mut frame, &scene, FULL);
    context.fail_next_frame();
    frame = frame_after(frame);
    let failed = context.render(slot, frame, &scene, FULL, TrackTime::REST);
    assert!(failed.is_err(), "the frame fails: {failed:?}");
    assert_eq!(
        context.kept_scene_images(slot),
        0,
        "a failed frame keys nothing"
    );
    assert!(draw(&mut context, slot, &mut frame, &scene, FULL) > 0);
    assert_eq!(context.kept_scene_images(slot), 1);
    assert_eq!(draw(&mut context, slot, &mut frame, &scene, FULL), 0);

    let side = context.domain.device().limits().max_texture_dimension_2d + 1;
    let oversized = Image::from_rgba8(side, 1, vec![255; side as usize * 4]);
    let unsampled = drawing(&quad_scene_with(
        0.0,
        PbrMaterial::from_color(Color::WHITE, 0.4).base_color_image(oversized),
    ));
    let mut frame = drawn_frame();
    for step in 0..3 {
        assert!(
            draw(&mut context, skipped, &mut frame, &unsampled, FULL) > 0,
            "frame {step} renders"
        );
    }
    assert_eq!(context.kept_scene_images(skipped), 0);
}

/// A scene with a 2D display-list surface renders every frame and is never kept: an
/// external texture in that list fingerprints by its id alone, so no key could see
/// the frame it shows change.
///
/// Red-check: let every scene take part and the surface scene is kept.
#[test]
fn a_scene_with_a_display_list_surface_is_never_kept() {
    let mut surface = Canvas::new();
    surface.draw_rect(
        Rect::from_xywh(0.0, 0.0, 8.0, 8.0),
        &Paint::fill(Color::GREEN),
    );
    let mut material = PbrMaterial::from_color(Color::WHITE, 0.4);
    material.base_color_texture = Some(
        SurfaceContent::try_picture(Arc::new(surface.finish()), Color::TRANSPARENT)
            .expect("a shallow surface"),
    );
    material.surface_size = (8, 8);
    let scene = drawing(&quad_scene_with(0.0, material));
    let (drawn, kept) = three_frames([&scene, &scene, &scene]);
    assert!(drawn.iter().all(|passes| *passes > 0), "{drawn:?}");
    assert_eq!(kept, 0);
}

/// Two slots drawing a scene each, turn by turn, keep their own images: the painter
/// they share holds no cache of its own between their frames.
///
/// Red-check: lend every slot's cache with none drawing, so frames draw with the
/// painter's own, and the slots' frames overwrite each other's renders: nothing is
/// admitted.
#[test]
fn two_windows_keep_their_own_images() {
    let (mut context, slots) = offscreen_slots::<2>();
    let scenes = [drawing(&quad_scene(0.0)), drawing(&quad_scene(0.5))];
    let mut frames = [drawn_frame(), drawn_frame()];
    let mut drawn = Vec::new();
    for _ in 0..3 {
        for index in 0..2 {
            drawn.push(draw(
                &mut context,
                slots[index],
                &mut frames[index],
                &scenes[index],
                FULL,
            ));
        }
    }
    assert!(drawn[..4].iter().all(|passes| *passes > 0), "{drawn:?}");
    assert_eq!(drawn[4..], [0, 0], "each slot hits its own image");
    assert_eq!(slots.map(|slot| context.kept_scene_images(slot)), [1, 1]);
}

/// A budget that leaves no room evicts the kept image once a later draw ran, and the
/// scene renders again.
///
/// Red-check: let the cache evict nothing and the scene hits after the eviction.
#[test]
fn a_budget_eviction_renders_the_scene_again() {
    let (mut context, [slot]) = offscreen_slots();
    let scene = drawing(&quad_scene(0.0));
    let empty = picture(|canvas| {
        canvas.draw_rect(
            Rect::from_xywh(0.0, 0.0, 4.0, 4.0),
            &Paint::fill(Color::BLUE),
        );
    });
    let mut frame = drawn_frame();
    let _ = draw(&mut context, slot, &mut frame, &scene, FULL);
    let _ = draw(&mut context, slot, &mut frame, &scene, FULL);
    assert_eq!(context.kept_scene_images(slot), 1);
    context.set_memory_budget(Some(0));
    let _ = draw(&mut context, slot, &mut frame, &empty, FULL);
    context.set_memory_budget(None);
    assert_eq!(context.kept_scene_images(slot), 0, "the budget evicted it");
    assert!(draw(&mut context, slot, &mut frame, &scene, FULL) > 0);
}

/// A scene's viewport and a card's surface past the size limit count in each frame's
/// report, and the slot warns of the first alone.
///
/// Red-check: drop the count in `note_clamped` and the reports count none; drop the
/// slot's warned flag and every frame warns.
#[test]
fn a_clamped_scene_is_counted_each_frame_and_warned_once() {
    let warnings = Arc::new(AtomicUsize::new(0));
    let subscriber = EventCounter::new("scene3d_viewport_clamped", Arc::clone(&warnings));
    let (mut context, [slot]) = offscreen_slots();
    let scene3d = quad_scene(0.0);
    let mut surface = Canvas::new();
    surface.draw_rect(
        Rect::from_xywh(0.0, 0.0, 1.0, 1.0),
        &Paint::fill(Color::RED),
    );
    let cards = CardScene3d::new().with_card(
        Card3d::try_from_picture(Arc::new(surface.finish()), 5000.0, 1.0, Matrix4::IDENTITY)
            .expect("a shallow surface"),
    );
    let scene = picture(|canvas| {
        canvas.draw_scene3d(Rect::from_xywh(0.0, 0.0, 5000.0, 4.0), scene3d.clone());
        canvas.draw_card_scene3d(Rect::from_xywh(0.0, 8.0, 16.0, 16.0), cards.clone());
    });
    let counted = tracing::subscriber::with_default(subscriber, || {
        let mut frame = drawn_frame();
        (0..3)
            .map(|_| {
                frame = frame_after(frame);
                context
                    .render(slot, frame, &scene, FULL, TrackTime::REST)
                    .expect("the frame renders");
                context
                    .take_last_counters(slot)
                    .expect("the frame reports")
                    .scene3d_viewports_clamped
            })
            .collect::<Vec<u64>>()
    });
    assert_eq!(counted, [2, 2, 2], "the viewport and the card, each frame");
    assert_eq!(warnings.load(Ordering::Relaxed), 1);
}
