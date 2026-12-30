//! A still 3D scene keeps its resolved image in its window slot's cache, and the frames
//! after its second render composite that image with no 3D pass (ADR-0473).
//!
//! The slots run on wgpu's no-op backend, whose device draws 3D: a test counts the 3D
//! passes the painter prepared and the images each slot keeps.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use flui_foundation::geometry::{Matrix4, Rect};
use flui_foundation::memory::MemoryPressureLevel;
use flui_foundation::{FrameStamp, GpuFault, MemoryHolderKind};
use flui_layer::{DamageRegion, FullReason, Scene, SceneBuilder, TrackTime};
use flui_painting::{
    Canvas,
    paint::{Image, Ktx2Format, Ktx2Image, Paint},
    scene3d::{
        Camera3d, Card3d, CardScene3d, DirectionalLight3d, Mesh3d, MeshInstance3d, PbrMaterial,
        Scene3d, SurfaceContent,
    },
    styling::Color,
};

use super::tests::{drawn_frame, frame_after, noop_context, noop_context_with_a_scripted_window};
use super::{GpuContext, scene_images};
use crate::device::domain::SubmissionSerial;
use crate::executor::{RasterBackend, SlotId, SlotMint};
use crate::replay::scene3d::UnlentCaches;
use crate::resources::memory::{MemoryClass, MemoryHolder};
use crate::resources::texture_pool::IDLE_EVICTION_DRAWS;
use crate::testing::ScriptedAcquire;
use crate::tests::support::EventCounter;

const FULL: DamageRegion = DamageRegion::Full(FullReason::DamageOff);

fn camera(eye_x: f64) -> Camera3d {
    Camera3d::orthographic([eye_x, 0.0, 2.5], [0.0, 0.0, 0.0], 1.0).with_clip_planes(0.1, 10.0)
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
    let before = context.scene3d_passes_prepared();
    *frame = frame_after(*frame);
    context
        .render(slot, *frame, scene, damage, TrackTime::REST)
        .expect("the frame renders");
    let _counters = context.take_last_counters(slot);
    context.scene3d_passes_prepared() - before
}

/// Three full frames of one scene on one slot: the passes each prepared.
fn three_frames(scenes: [&Scene; 3]) -> ([u64; 3], usize) {
    let (mut context, [slot]) = offscreen_slots();
    let mut frame = drawn_frame();
    let drawn = scenes.map(|scene| draw(&mut context, slot, &mut frame, scene, FULL));
    (drawn, context.kept_scene_images(slot))
}

/// A still scene renders on its first two frames and is admitted by the second; a
/// full frame a track that moves most of the window forces runs no 3D pass over it.
///
/// Red-check: drop the lookup in `prepare_scene3d` and the third frame renders.
/// ```diff
/// src/replay/scene3d/pbr.rs
/// -                .look_up(key, scene)
/// +                .look_up(key, scene).filter(|_| false)
/// ```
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
        DamageRegion::Full(FullReason::AboveThreshold),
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
/// ```diff
/// src/replay/scene3d/kept.rs
/// -        if std::mem::take(&mut self.walked) {
/// +        if std::mem::take(&mut self.walked) | true {
/// ```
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
        let before = context.scene3d_passes_prepared();
        frame = frame_after(frame);
        context
            .render(slot, frame, &scene, damage, TrackTime::REST)
            .expect("the frame renders");
        context.scene3d_passes_prepared() - before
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
/// Red-check: compare the kept scene by pointer alone, and the rebuilt scene never
/// hits.
/// ```diff
/// src/replay/scene3d/kept.rs
/// -        std::ptr::eq(Arc::as_ptr(&self.scene), scene) || *self.scene == *scene
/// +        std::ptr::eq(Arc::as_ptr(&self.scene), scene)
/// ```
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
/// ```diff
/// src/replay/scene3d/kept.rs
/// -        if let Some(image) = self.kept.get_mut(key)
/// -            && image.shows(scene)
/// -        {
/// +        if let Some(image) = self.kept.values_mut().next() {
/// ```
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
/// ```diff
/// src/replay/scene3d/kept.rs
/// -            logical: (viewport.logical.0.to_bits(), viewport.logical.1.to_bits()),
/// +            logical: (0, 0),
/// ```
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
/// ```diff
/// src/replay/scene3d/kept.rs
/// -        if !self.previous.contains(&key) {
/// +        if false {
/// ```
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
/// admits, and the one after hits.
///
/// Red-check: keep an image when it is admitted rather than at the commit and the
/// failed frame leaves one keyed.
/// ```diff
/// src/replay/scene3d/kept.rs
/// -        self.admitted.push((key, image));
/// +        self.kept.insert(key, image);
/// ```
#[test]
fn a_failed_frame_keys_nothing() {
    let (mut context, [slot]) = offscreen_slots();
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
}

/// A frame that unwinds keeps none of what it admitted, and the slot gets its cache
/// back: the render the frame before it noted still admits on the next frame, which is
/// kept, and the one after hits.
///
/// Red-check: leave the open frame's admissions in place when it unwinds, and the next
/// frame finds the unwound one's image and keys it without a render; leave the lent
/// cache with the torn painter, and the slot forgets the noted render and keeps nothing.
/// ```diff
/// src/painter.rs
/// -            .discard();
/// +            ;
/// ```
/// ```diff
/// src/gpu_context/draw.rs
/// -        scene_images::take_back(&mut self.slots, &mut painter);
/// +        if drawn.is_some() {
/// +            scene_images::take_back(&mut self.slots, &mut painter);
/// +        }
///          #[cfg(all(feature = "testing", not(target_arch = "wasm32")))]
/// ```
#[test]
fn an_unwound_frame_keys_nothing() {
    let (mut context, [slot]) = offscreen_slots();
    let scene = drawing(&quad_scene(0.0));
    let mut frame = drawn_frame();
    assert!(draw(&mut context, slot, &mut frame, &scene, FULL) > 0);
    context.panic_in_next_frame();
    frame = frame_after(frame);
    let unwound = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        context.render(slot, frame, &scene, FULL, TrackTime::REST)
    }));
    assert!(unwound.is_err(), "the injected panic unwinds the frame");
    assert_eq!(
        context.kept_scene_images(slot),
        0,
        "an unwound frame keys nothing"
    );
    assert!(
        draw(&mut context, slot, &mut frame, &scene, FULL) > 0,
        "the frame after renders"
    );
    assert_eq!(context.kept_scene_images(slot), 1, "and admits");
    assert_eq!(draw(&mut context, slot, &mut frame, &scene, FULL), 0);
}

/// A scene whose render left something out is never kept: a material image that could
/// not be loaded, of any of its three maps, or instances past what the frame buffer
/// holds. Each renders on every frame.
///
/// Red-check: take a material map that did not load, or instances cut to the frame
/// buffer, as complete, and the scene is kept by the second frame.
/// ```diff
/// src/replay/scene3d/materials.rs
/// -                complete &= loaded.is_some();
/// +                let _ = loaded.is_some();
/// ```
/// ```diff
/// src/replay/scene3d/materials.rs
/// -            complete &= image.is_none() || view.is_some();
/// ```
/// ```diff
/// src/replay/scene3d/pbr.rs
/// -        let complete = drawn.len() == scene.instances().len()
/// +        let complete = true
/// ```
#[test]
fn an_incomplete_render_is_never_kept() {
    let (mut context, _factory) = noop_context();
    // A frame buffer of one mebibyte holds fewer than 16 385 instances of 64 bytes.
    // A `KTX2` file is at most 8192 texels wide, more than a texture here.
    let adapter = context.adapter.clone();
    let limits = wgpu::Limits {
        max_buffer_size: 1 << 20,
        max_texture_dimension_2d: 2048,
        ..wgpu::Limits::default()
    };
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        required_limits: limits,
        ..wgpu::DeviceDescriptor::default()
    }))
    .expect("the no-op adapter gives a device of smaller buffers");
    let _refused = context.install(adapter, device, queue);
    let mut mint = SlotMint::default();

    // Of one level, which no texture of the device holds.
    let side = context.domain.device().limits().max_texture_dimension_2d + 1;
    let texels = vec![255; side as usize * 4];
    let oversized =
        Ktx2Image::encode(Ktx2Format::Rgba8Unorm, side, 1, &[&texels]).expect("a level encodes");
    let oversized = Image::from_ktx2_bytes(&oversized).expect("the file parses");
    let material = || PbrMaterial::from_color(Color::WHITE, 0.4);
    let mesh = Mesh3d::quad(1.5, 1.5);
    let too_many = (0..=(1 << 20) / 64).fold(Scene3d::new(camera(0.0)), |scene, _| {
        scene.with_instance(MeshInstance3d::new(
            mesh.clone(),
            material(),
            Matrix4::IDENTITY,
        ))
    });
    let rows = [
        (
            "base colour image",
            quad_scene_with(0.0, material().base_color_image(oversized.clone())),
        ),
        (
            "metallic-roughness map",
            quad_scene_with(0.0, material().metallic_roughness_map(oversized.clone())),
        ),
        (
            "normal map",
            quad_scene_with(0.0, material().normal_map(oversized)),
        ),
        ("instances past the frame buffer", too_many),
    ];
    for (label, scene) in rows {
        let slot = mint.mint().expect("a slot id");
        context
            .attach_offscreen(slot, (32, 32), wgpu::TextureFormat::Rgba8Unorm)
            .expect("an offscreen slot attaches");
        let scene = drawing(&scene);
        let mut frame = drawn_frame();
        for step in 0..3 {
            assert!(
                draw(&mut context, slot, &mut frame, &scene, FULL) > 0,
                "{label}: frame {step} renders"
            );
        }
        assert_eq!(context.kept_scene_images(slot), 0, "{label}: nothing kept");
    }
}

/// A scene with a 2D display-list surface renders every frame and is never kept: an
/// external texture in that list fingerprints by its id alone, so no key could see
/// the frame it shows change.
///
/// Red-check: let every scene take part and the surface scene is kept.
/// ```diff
/// src/replay/scene3d/kept.rs
/// -                    _ => false,
/// +                    _ => true,
/// ```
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
/// ```diff
/// src/gpu_context/draw.rs
/// -        scene_images::lend(&mut self.slots, painter, Some(slot));
/// +        scene_images::lend(&mut self.slots, painter, None);
/// ```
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
/// ```diff
/// src/replay/scene3d/kept.rs
/// -        while released < need {
/// +        while released < 0 {
///              let Some(oldest) = self
/// ```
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

/// A scene's viewport, a card's surface and a material's live picture surface past the
/// size limit count in each frame's report, and the slot warns of the first alone.
///
/// Red-check: drop the count in `note_clamped` and the reports count none; drop the
/// slot's warned flag and every frame warns; drop the material surface's count in
/// `record_spatial_draw` and each frame counts two.
/// ```diff
/// src/replay/scene3d.rs
/// -        .count_viewports_clamped(u64::from(textures));
/// +        ;
/// ```
/// ```diff
/// src/replay/scene3d/kept.rs
/// -        !std::mem::replace(&mut self.clamp_warned, true)
/// +        !self.clamp_warned
/// ```
/// ```diff
/// src/painter/scene3d.rs
/// -            clamped = clamped.saturating_add(smaller);
/// +            let _ = smaller;
/// ```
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
    let surface = Arc::new(surface.finish());
    // A floor from under the camera to far off: its near edge asks for more texels
    // than the box's share.
    let floor = Matrix4::translation(0.0, -1.0, 0.0) * Matrix4::rotation_x(-1.55);
    let cards = CardScene3d::new().with_card(
        Card3d::try_from_picture(Arc::clone(&surface), 4000.0, 4000.0, floor)
            .expect("a shallow surface"),
    );
    let surfaced = quad_scene_with(
        0.0,
        PbrMaterial::from_color(Color::WHITE, 0.4)
            .try_live_2d_surface(surface, 5000, 1, Color::TRANSPARENT)
            .expect("a shallow surface"),
    );
    let scene = picture(|canvas| {
        canvas.draw_scene3d(Rect::from_xywh(0.0, 0.0, 5000.0, 4.0), scene3d.clone());
        canvas.draw_card_scene3d(Rect::from_xywh(0.0, 8.0, 16.0, 16.0), cards.clone());
        canvas.draw_scene3d(Rect::from_xywh(16.0, 8.0, 16.0, 16.0), surfaced.clone());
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
    assert_eq!(
        counted,
        [3, 3, 3],
        "the viewport, the card and the material surface, each frame"
    );
    assert_eq!(warnings.load(Ordering::Relaxed), 1);
}

/// The bytes of one kept image: the 16 × 16 square [`drawing`] draws, in the
/// offscreen slots' four-byte format.
const IMAGE_BYTES: u64 = 16 * 16 * 4;

/// Draws `scene` on `slot` until its image is kept.
fn keep(context: &mut GpuContext, slot: SlotId, frame: &mut FrameStamp, scene: &Scene) {
    for _ in 0..2 {
        let _ = draw(context, slot, frame, scene, FULL);
    }
    assert_eq!(
        context.kept_scene_images(slot),
        1,
        "the second frame keeps it"
    );
}

/// The bytes the ledger counts under the scene images' holder now.
fn counted_bytes(context: &mut GpuContext) -> u64 {
    context.memory().holder(MemoryHolderKind::SceneImages)
}

/// The ledger reads each slot's kept images under their holder, at their size.
///
/// Red-check: report a cache's kept bytes as none, or size the key's image wrong, and
/// the holder reads another count.
/// ```diff
/// src/replay/scene3d/kept.rs
/// -        report.held(kind, MemoryClass::Cache, cache.kept_bytes);
/// +        report.held(kind, MemoryClass::Cache, 0);
/// ```
/// ```diff
/// src/replay/scene3d/kept.rs
/// -        u64::from(self.px.0) * u64::from(self.px.1) * texel
/// +        u64::from(self.px.0) * u64::from(self.px.1)
/// ```
#[test]
fn the_ledger_counts_the_kept_images_under_their_holder() {
    let (mut context, slots) = offscreen_slots::<2>();
    let scenes = [drawing(&quad_scene(0.0)), drawing(&quad_scene(0.5))];
    let mut frames = [drawn_frame(); 2];
    keep(&mut context, slots[0], &mut frames[0], &scenes[0]);
    assert_eq!(counted_bytes(&mut context), IMAGE_BYTES);
    keep(&mut context, slots[1], &mut frames[1], &scenes[1]);
    assert_eq!(counted_bytes(&mut context), 2 * IMAGE_BYTES);
    assert!(context.memory().cache >= 2 * IMAGE_BYTES, "as cache bytes");
}

/// After a frame that faulted or unwound the painter is gone and the slot still keeps
/// its image: the ledger the torn painter left counts it, an out-of-memory fault gives
/// it back as a critical notice does, and so does a critical notice that arrives while
/// no painter exists.
///
/// Red-check: answer `memory()` and the give-back through a painter alone, and the
/// slot's image is neither counted nor released.
/// ```diff
/// src/gpu_context.rs
/// -        self.reclaim_unlent_scene_images(level);
/// ```
/// ```diff
/// src/gpu_context/scene_images.rs
/// -        self.with_unlent_scene_images(|ledger, caches| ledger.measure(&mut [caches]))
/// +        None
/// ```
#[test]
fn a_torn_painter_leaves_the_kept_images_counted_and_reclaimable() {
    let scene = drawing(&quad_scene(0.0));

    let (mut context, [slot]) = offscreen_slots();
    let mut frame = drawn_frame();
    keep(&mut context, slot, &mut frame, &scene);
    context.fault_next_frame(GpuFault::OutOfMemory);
    frame = frame_after(frame);
    let faulted = context.render(slot, frame, &scene, FULL, TrackTime::REST);
    assert!(faulted.is_err(), "the frame faults: {faulted:?}");
    assert!(context.painter.is_none(), "the fault tore the painter");
    assert_eq!(
        context.kept_scene_images(slot),
        0,
        "out of memory gives the image back"
    );
    assert_eq!(counted_bytes(&mut context), 0);

    let (mut context, [slot]) = offscreen_slots();
    let mut frame = drawn_frame();
    keep(&mut context, slot, &mut frame, &scene);
    context.panic_in_next_frame();
    frame = frame_after(frame);
    let unwound = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        context.render(slot, frame, &scene, FULL, TrackTime::REST)
    }));
    assert!(unwound.is_err(), "the injected panic unwinds the frame");
    assert!(context.painter.is_none(), "the unwind tore the painter");
    assert_eq!(
        context.kept_scene_images(slot),
        1,
        "the slot keeps its image"
    );
    assert_eq!(
        counted_bytes(&mut context),
        IMAGE_BYTES,
        "the torn painter's ledger counts it"
    );
    RasterBackend::reclaim(&mut context, MemoryPressureLevel::Critical);
    assert_eq!(
        context.kept_scene_images(slot),
        0,
        "a critical notice gives it back"
    );
    assert_eq!(counted_bytes(&mut context), 0);
}

/// Evicts the one image the ledger's order takes first across every slot.
fn evict_oldest_image(context: &mut GpuContext) {
    let now = context
        .painter
        .as_mut()
        .expect("a frame built the painter")
        .memory_mut()
        .tick()
        .next();
    let mut caches: UnlentCaches<'_> = context
        .slots
        .iter_mut()
        .map(|(_, record)| &mut record.scene_images)
        .collect();
    let evicted = caches.evict_oldest(MemoryClass::Cache, now, 1);
    assert_eq!(evicted.bytes, IMAGE_BYTES, "one image goes");
}

/// The ledger's order evicts the image the oldest draw used first, across every slot,
/// and a hit counts as a use: a slot that keeps its image first and then hits it
/// outlives a slot that kept its image in between.
///
/// Red-check: take the newest image in `evict_oldest_in`, and the image kept last goes
/// first; leave a hit's use tick or the cache's draw tick unstamped, and the image hit
/// last goes first.
/// ```diff
/// src/replay/scene3d/kept.rs
/// -            .min();
/// +            .max();
/// ```
/// ```diff
/// src/replay/scene3d/kept.rs
/// -            image.used = self.now;
/// ```
/// ```diff
/// src/replay/scene3d/kept.rs
/// -            cache.now = now;
/// +            let _ = (cache, now);
/// ```
#[test]
fn eviction_takes_the_image_used_longest_ago_across_slots() {
    let scenes = [drawing(&quad_scene(0.0)), drawing(&quad_scene(0.5))];
    let kept_after = |hit_first: bool| {
        let (mut context, slots) = offscreen_slots::<2>();
        let mut frames = [drawn_frame(); 2];
        keep(&mut context, slots[0], &mut frames[0], &scenes[0]);
        keep(&mut context, slots[1], &mut frames[1], &scenes[1]);
        if hit_first {
            assert_eq!(
                draw(&mut context, slots[0], &mut frames[0], &scenes[0], FULL),
                0
            );
        }
        evict_oldest_image(&mut context);
        slots.map(|slot| context.kept_scene_images(slot))
    };
    assert_eq!(kept_after(false), [0, 1], "the image kept first goes first");
    assert_eq!(kept_after(true), [1, 0], "the image hit last stays");
}

/// An image hit on every frame stays past the ledger's idle age, and one no frame uses
/// goes once it passes that age.
///
/// Red-check: leave a hit's use tick unstamped and the image in use ages out and
/// renders again; give the cache no idle age and the unused image stays.
/// ```diff
/// src/replay/scene3d/kept.rs
/// -            image.used = self.now;
/// ```
/// ```diff
/// src/replay/scene3d/kept.rs
/// -    (class == MemoryClass::Cache).then_some(IDLE_EVICTION_DRAWS)
/// +    None
/// ```
#[test]
fn an_idle_image_ages_out_and_one_in_use_stays() {
    let (mut context, [slot]) = offscreen_slots();
    let scene = drawing(&quad_scene(0.0));
    let empty = picture(|canvas| {
        canvas.draw_rect(
            Rect::from_xywh(0.0, 0.0, 4.0, 4.0),
            &Paint::fill(Color::BLUE),
        );
    });
    let mut frame = drawn_frame();
    keep(&mut context, slot, &mut frame, &scene);
    let draws = IDLE_EVICTION_DRAWS + 5;
    let rendered: u64 = (0..draws)
        .map(|_| draw(&mut context, slot, &mut frame, &scene, FULL))
        .sum();
    assert_eq!(rendered, 0, "an image hit every frame stays");
    for _ in 0..draws {
        let _ = draw(&mut context, slot, &mut frame, &empty, FULL);
    }
    assert_eq!(
        context.kept_scene_images(slot),
        0,
        "an image no frame used ages out"
    );
}

/// The images of a slot that detaches retire through the ledger, whether the slot goes
/// between frames, while its cache is lent to the painter, or while no painter exists.
///
/// Red-check: drop a detached cache without handing its bytes to the ledger, in
/// `detach`, in the take-back or in `retire_unlent_cache`, and nothing retires.
/// ```diff
/// src/gpu_context.rs
/// -                painter.scene_images_mut().drop_detached(scene_images);
/// +                drop(scene_images);
/// ```
/// ```diff
/// src/gpu_context/scene_images.rs
/// -            None => painter.scene_images_mut().drop_detached(cache),
/// +            None => drop(cache),
/// ```
/// ```diff
/// src/gpu_context/scene_images.rs
/// -            Some(ledger) => cache.retire_on(ledger),
/// +            Some(_) => drop(cache),
/// ```
#[test]
fn a_detached_slots_images_retire_through_the_ledger() {
    let (mut context, slots) = offscreen_slots::<2>();
    let scenes = [drawing(&quad_scene(0.0)), drawing(&quad_scene(0.5))];
    let mut frames = [drawn_frame(); 2];
    keep(&mut context, slots[0], &mut frames[0], &scenes[0]);
    keep(&mut context, slots[1], &mut frames[1], &scenes[1]);
    let unreported = |context: &mut GpuContext| {
        context
            .painter
            .as_mut()
            .expect("a frame built the painter")
            .scene_images_mut()
            .unreported_detached_bytes()
    };

    assert!(context.detach(slots[0]), "the slot was attached");
    assert_eq!(unreported(&mut context), IMAGE_BYTES, "between frames");
    assert_eq!(counted_bytes(&mut context), IMAGE_BYTES, "the other slot's");
    assert_eq!(unreported(&mut context), 0, "the report retired them");

    {
        let GpuContext {
            painter,
            slots: table,
            ..
        } = &mut context;
        let painter = painter.as_deref_mut().expect("a frame built the painter");
        scene_images::lend(table, painter, None);
        let _detached = table.remove(slots[1]).expect("the slot was attached");
        scene_images::take_back(table, painter);
    }
    assert_eq!(unreported(&mut context), IMAGE_BYTES, "while lent");

    let (mut context, [slot]) = offscreen_slots();
    let mut frame = drawn_frame();
    keep(&mut context, slot, &mut frame, &scenes[0]);
    context.panic_in_next_frame();
    frame = frame_after(frame);
    let unwound = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        context.render(slot, frame, &scenes[0], FULL, TrackTime::REST)
    }));
    assert!(unwound.is_err(), "the injected panic unwinds the frame");
    // Work the device has not finished may still read the image.
    context
        .kept_memory
        .as_mut()
        .expect("the unwind kept the torn painter's ledger")
        .sweep(SubmissionSerial::new(0), SubmissionSerial::new(1 << 40));
    assert!(context.detach(slot), "the slot was attached");
    assert_eq!(
        counted_bytes(&mut context),
        IMAGE_BYTES,
        "with no painter, retiring until that work completes"
    );
}

/// A new device drops every kept image: a texture of the device that was replaced is
/// never composited, and the scene renders again on the new one.
///
/// Red-check: keep a slot's scene images when it leaves its device, and the image of
/// the old device stays kept.
/// ```diff
/// src/gpu_context/slots.rs
/// -        self.scene_images = SceneImageCache::default();
/// ```
#[test]
fn a_new_device_drops_the_kept_images() {
    let (mut context, [slot]) = offscreen_slots();
    let scene = drawing(&quad_scene(0.0));
    let mut frame = drawn_frame();
    keep(&mut context, slot, &mut frame, &scene);
    let adapter = context.adapter.clone();
    let (device, queue) =
        pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default()))
            .expect("the no-op adapter gives a second device");
    let _refused = context.install(adapter, device, queue);
    assert_eq!(context.kept_scene_images(slot), 0);
    assert!(
        draw(&mut context, slot, &mut frame, &scene, FULL) > 0,
        "the scene renders on the new device"
    );
}

/// Reconfiguring an HDR window slot to a new display headroom drops its kept
/// 3D scene images, retires their bytes from the memory ledger, and re-renders
/// a gain-mapped `Scene3d` for the new headroom on the full frame the
/// reconfigure owes (ADR-0477 §3).
///
/// Red-check: drop `record.scene_images.clear()` from
/// `GpuContext::set_display_color`, and the slot keeps the old headroom's image
/// after the headroom changed.
/// ```diff
/// src/gpu_context.rs
/// -                    record.scene_images.clear();
///                  }
///                  configured
/// ```
#[test]
fn a_change_of_headroom_drops_kept_scene3d_images() {
    use flui_painting::paint::{
        GainMap, GainMapChannels, GainMapMetadata, GainMapPixels, ImageRange,
    };
    use flui_platform::{ColorGamut, DisplayColor, Headroom};

    use crate::{
        SurfaceColor,
        surface::{configuration::SurfaceOffer, slot::WindowSlot},
    };

    let pairs = [
        (
            wgpu::TextureFormat::Bgra8Unorm,
            wgpu::SurfaceColorSpaces::SRGB,
        ),
        (
            wgpu::TextureFormat::Rgba16Float,
            wgpu::SurfaceColorSpaces::EXTENDED_SRGB_LINEAR,
        ),
    ];
    let offered = wgpu::SurfaceCapabilities {
        formats: pairs.map(|(format, _)| format).to_vec(),
        format_capabilities: pairs
            .map(|(format, color_spaces)| wgpu::SurfaceFormatCapabilities {
                format,
                color_spaces,
            })
            .to_vec(),
        present_modes: vec![wgpu::PresentMode::Fifo],
        alpha_modes: vec![wgpu::CompositeAlphaMode::Opaque],
        usages: wgpu::TextureUsages::RENDER_ATTACHMENT,
    };
    let (mut context, slot, _shown, _refused) =
        super::tests::noop_context_with_a_window(|surface| {
            let mut window = WindowSlot::configured_without_capabilities(
                surface,
                (32, 32),
                ScriptedAcquire::Success,
            );
            window.doubles.offered = Some(Arc::new(SurfaceOffer {
                capabilities: offered,
                hdr: wgpu::DisplayHdrInfo::default(),
                working_renderable: true,
            }));
            window.set_surface_color(SurfaceColor::Hdr);
            window
        });
    let display = |headroom: f32| {
        DisplayColor::High(
            ColorGamut::Rec2020,
            Ok(Headroom::from_luminance(200.0 * headroom, 200.0).expect("positive headroom")),
        )
    };

    let map = GainMapPixels::try_new(8, 8, GainMapChannels::One, vec![200; 64]).expect("a map");
    let gained = Image::solid_color(16, 16, Color::rgb(100, 150, 200))
        .try_with_range(ImageRange::GainMapped(
            GainMap::try_new(map, GainMapMetadata::new(0.0, 2.0)).expect("metadata"),
        ))
        .expect("fits base");
    let scene3d = quad_scene_with(
        0.0,
        PbrMaterial::from_color(Color::WHITE, 0.5).base_color_image(gained),
    );
    let scene = drawing(&scene3d);

    RasterBackend::set_display_color(&mut context, slot, display(2.0)).expect("HDR pair");
    let mut frame = drawn_frame();
    let p1 = draw(&mut context, slot, &mut frame, &scene, FULL);
    let p2 = draw(&mut context, slot, &mut frame, &scene, FULL);
    let p3 = draw(&mut context, slot, &mut frame, &scene, FULL);
    assert!(
        p1 > 0 && p2 > 0 && p3 == 0,
        "admitted and hit at h = 2: {:?}",
        [p1, p2, p3]
    );
    assert_eq!(context.kept_scene_images(slot), 1);
    assert_eq!(context.sampled_image_headroom(), Some(2.0));
    // 16 x 16 x 8 bytes (`Rgba16Float` working format).
    assert_eq!(counted_bytes(&mut context), 16 * 16 * 8);

    RasterBackend::set_display_color(&mut context, slot, display(4.0)).expect("HDR pair");
    assert_eq!(
        context.kept_scene_images(slot),
        0,
        "changing headroom drops the slot's kept 3D images"
    );
    assert_eq!(
        counted_bytes(&mut context),
        16 * 16 * 8,
        "dropped scene image bytes stay retiring until the last frame's submission completes"
    );
    context.domain.poll();
    assert_eq!(
        counted_bytes(&mut context),
        0,
        "dropped scene image bytes retire from the memory ledger once polled"
    );

    let after_reconfigure = draw(
        &mut context,
        slot,
        &mut frame,
        &scene,
        DamageRegion::Unchanged,
    );
    assert!(
        after_reconfigure > 0,
        "the full frame owed by the reconfigure re-renders the 3D scene for h = 4"
    );
    assert_eq!(context.sampled_image_headroom(), Some(4.0));
    let admitted_at_four = draw(&mut context, slot, &mut frame, &scene, FULL);
    let hit_at_four = draw(&mut context, slot, &mut frame, &scene, FULL);
    assert!(admitted_at_four > 0 && hit_at_four == 0);
    assert_eq!(context.kept_scene_images(slot), 1);
}

/// Releasing a window slot, updating its display headroom while released, and
/// restoring the surface drops its kept 3D scene images, retires their bytes
/// from the memory ledger, and re-renders for the new headroom.
///
/// Red-check: leave `record.scene_images` intact on `release` and guard
/// `restore`'s clear with `before.is_some_and(...)`, and the kept `h = 2`
/// image survives `release -> set_display_color(4.0) -> restore`.
/// ```diff
/// src/gpu_context.rs
///              window.release();
/// -            record.scene_images.clear();
/// @@
/// -        let headroom_changed = before != window.headroom();
/// +        let headroom_changed = before.is_some_and(|prev| window.headroom() != Some(prev));
/// ```
#[test]
fn release_and_restore_with_new_headroom_drops_kept_scene3d_images() {
    use flui_painting::paint::{
        GainMap, GainMapChannels, GainMapMetadata, GainMapPixels, ImageRange,
    };
    use flui_platform::{ColorGamut, DisplayColor, Headroom};

    use crate::{
        SurfaceColor,
        surface::{configuration::SurfaceOffer, slot::WindowSlot},
        testing::FakeWindow,
    };

    let pairs = [
        (
            wgpu::TextureFormat::Bgra8Unorm,
            wgpu::SurfaceColorSpaces::SRGB,
        ),
        (
            wgpu::TextureFormat::Rgba16Float,
            wgpu::SurfaceColorSpaces::EXTENDED_SRGB_LINEAR,
        ),
    ];
    let offered = wgpu::SurfaceCapabilities {
        formats: pairs.map(|(format, _)| format).to_vec(),
        format_capabilities: pairs
            .map(|(format, color_spaces)| wgpu::SurfaceFormatCapabilities {
                format,
                color_spaces,
            })
            .to_vec(),
        present_modes: vec![wgpu::PresentMode::Fifo],
        alpha_modes: vec![wgpu::CompositeAlphaMode::Opaque],
        usages: wgpu::TextureUsages::RENDER_ATTACHMENT,
    };
    let (mut context, factory) = noop_context();
    context.faults.any_surface = true;
    let shown = Arc::new(FakeWindow::new(9));
    let surface = factory
        .create(Arc::<FakeWindow>::clone(&shown))
        .expect("the no-op backend makes a surface");
    let slot = SlotMint::default().mint().expect("a slot id");
    let mut window =
        WindowSlot::configured_without_capabilities(surface, (32, 32), ScriptedAcquire::Success);
    window.doubles.offered = Some(Arc::new(SurfaceOffer {
        capabilities: offered,
        hdr: wgpu::DisplayHdrInfo::default(),
        working_renderable: true,
    }));
    window.set_surface_color(SurfaceColor::Hdr);
    context
        .insert(slot, super::ContextSlot::Window(Box::new(window)))
        .expect("the slot's index is free");

    let display = |headroom: f32| {
        DisplayColor::High(
            ColorGamut::Rec2020,
            Ok(Headroom::from_luminance(200.0 * headroom, 200.0).expect("positive headroom")),
        )
    };
    let map = GainMapPixels::try_new(8, 8, GainMapChannels::One, vec![200; 64]).expect("a map");
    let gained = Image::solid_color(16, 16, Color::rgb(100, 150, 200))
        .try_with_range(ImageRange::GainMapped(
            GainMap::try_new(map, GainMapMetadata::new(0.0, 2.0)).expect("metadata"),
        ))
        .expect("fits base");
    let scene3d = quad_scene_with(
        0.0,
        PbrMaterial::from_color(Color::WHITE, 0.5).base_color_image(gained),
    );
    let scene = drawing(&scene3d);

    RasterBackend::set_display_color(&mut context, slot, display(2.0)).expect("HDR pair");
    let mut frame = drawn_frame();
    let p1 = draw(&mut context, slot, &mut frame, &scene, FULL);
    let p2 = draw(&mut context, slot, &mut frame, &scene, FULL);
    let p3 = draw(&mut context, slot, &mut frame, &scene, FULL);
    assert!(p1 > 0 && p2 > 0 && p3 == 0, "admitted and hit at h = 2");
    assert_eq!(context.kept_scene_images(slot), 1);
    assert_eq!(counted_bytes(&mut context), 16 * 16 * 8);

    RasterBackend::release(&mut context, slot);
    assert_eq!(
        context.kept_scene_images(slot),
        0,
        "releasing the slot drops its kept 3D images"
    );
    assert_eq!(
        counted_bytes(&mut context),
        0,
        "released 3D scene image bytes retire from the memory ledger"
    );

    RasterBackend::set_display_color(&mut context, slot, display(4.0))
        .expect("display colour stored while released");
    let restored_surface = factory
        .create(Arc::<FakeWindow>::clone(&shown))
        .expect("second surface for restore");
    RasterBackend::restore(&mut context, slot, restored_surface)
        .expect("surface restores at h = 4");
    assert_eq!(context.kept_scene_images(slot), 0);

    let after_restore = draw(
        &mut context,
        slot,
        &mut frame,
        &scene,
        DamageRegion::Unchanged,
    );
    assert!(
        after_restore > 0,
        "the restored slot re-renders the 3D scene for h = 4"
    );
    assert_eq!(context.sampled_image_headroom(), Some(4.0));
}
