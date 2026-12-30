//! A `Scene3d` draws the instances of one mesh and one material as one
//! instanced draw per pass, from bind groups it keeps across frames
//! (ADR-0434).

use std::sync::Arc;

use flui_engine::{
    testing::{FrameEncoder, FramePainter, record_scene_version},
    wgpu,
};
use flui_foundation::{
    GpuWork,
    geometry::{Matrix4, Rect},
};
use flui_layer::SceneBuilder;
use flui_painting::{
    Canvas,
    paint::Image,
    scene3d::{
        AlphaMode, Camera3d, Card3d, CardScene3d, DirectionalLight3d, EnvironmentLight3d,
        EnvironmentMap, Mesh3d, MeshInstance3d, PbrMaterial, PointLight3d, Scene3d, SpotLight3d,
    },
    styling::Color,
};

use super::parallel_encoding::{Gpu, gpu_or_skip, painter};

/// `count` copies of one cube on a 40-wide grid, lit by a sun that casts
/// shadows, every copy with the same material.
fn identical_cubes(count: usize) -> flui_layer::Scene {
    let camera = Camera3d::perspective([0.0, 3.0, 4.0], [0.0, 0.0, 0.0], 50.0_f64.to_radians());
    let sun = DirectionalLight3d::new([-0.3, -0.9, -0.3], [1.0, 1.0, 1.0], 3.0).shadows(true);
    let cube = Mesh3d::cube(0.04);
    let material = PbrMaterial::from_color(Color::rgb(200, 140, 60), 0.5);
    let mut scene = Scene3d::new(camera).with_lights(vec![sun]);
    for index in 0..count {
        #[expect(
            clippy::cast_precision_loss,
            reason = "a grid index far below f64's integer range"
        )]
        let (x, z) = (
            (index % 40) as f64 * 0.06 - 1.2,
            (index / 40) as f64 * 0.06 - 0.75,
        );
        scene = scene.with_instance(MeshInstance3d::new(
            cube.clone(),
            material.clone(),
            Matrix4::translation(x, 0.0, z),
        ));
    }
    let mut canvas = Canvas::new();
    canvas.draw_scene3d(Rect::from_xywh(0.0, 0.0, 256.0, 256.0), scene);
    let mut builder = SceneBuilder::new();
    builder.add_picture(canvas.finish());
    builder.build()
}

/// The work one frame of `scene` encodes, and the bind groups its scenes
/// created.
fn frame(gpu: &Gpu, painter: &mut FramePainter, scene: &flui_layer::Scene) -> (GpuWork, u64) {
    let groups_before = painter.scene3d_bind_groups_created();
    painter.begin_frame().expect("frame begins");
    record_scene_version(painter, scene.version()).expect("scene records");
    let mut encoder = FrameEncoder::new(&gpu.device, Some("instancing frame"));
    painter
        .render_to_view(&gpu.view, &mut encoder)
        .expect("frame encodes");
    let work = encoder.work();
    gpu.queue.submit(encoder.finish());
    let _ = gpu.device.poll(wgpu::PollType::wait_indefinitely());
    painter.finish_frame();
    (work, painter.scene3d_bind_groups_created() - groups_before)
}

/// A thousand copies of one cube draw in one call in the shadow pass and one
/// in the colour pass: the frame draws two calls more than a frame of the
/// same scene with no instance, and as many as a frame of one copy. The
/// first frame creates the shadow, scene and material groups; a warm frame
/// creates none.
///
/// Red-check: give every instance a batch of its own in `InstanceBatcher::push` and the
/// thousand-cube frame draws about 2 000 calls more.
/// ```diff
/// src/replay/scene3d/batches.rs
/// - let index = *self.batch_index.entry(key).or_insert(next);
/// + let index = next;
/// ```
/// Red-check: drop the cache lookup in `BindGroupCache::material` and the warm frame creates a
/// group.
/// ```diff
/// src/replay/scene3d/bindings.rs
/// - if let Some(cached) = self.materials.get_mut(material) {
/// + if let Some(cached) = self.materials.get_mut(material).filter(|_| false) {
/// ```
#[test]
fn a_thousand_identical_meshes_draw_once_per_pass_from_kept_bind_groups() {
    let Some(gpu) = gpu_or_skip() else {
        return;
    };
    let mut thousand_painter = painter(&gpu);
    let thousand = identical_cubes(1000);
    let (_, cold_groups) = frame(&gpu, &mut thousand_painter, &thousand);
    assert_eq!(
        cold_groups, 3,
        "a cold frame creates the shadow, scene and material groups"
    );
    let (thousand_work, warm_groups) = frame(&gpu, &mut thousand_painter, &thousand);
    assert_eq!(warm_groups, 0, "a warm frame creates no bind group");

    let mut one_painter = painter(&gpu);
    let one = identical_cubes(1);
    let _ = frame(&gpu, &mut one_painter, &one);
    let (one_work, _) = frame(&gpu, &mut one_painter, &one);

    let mut empty_painter = painter(&gpu);
    let empty = identical_cubes(0);
    let _ = frame(&gpu, &mut empty_painter, &empty);
    let (empty_work, _) = frame(&gpu, &mut empty_painter, &empty);

    assert_eq!(
        thousand_work, one_work,
        "a thousand copies encode what one copy encodes"
    );
    assert_eq!(
        thousand_work.draws,
        empty_work.draws + 2,
        "one shadow draw and one colour draw for every copy: {thousand_work:?} against {empty_work:?}"
    );
    assert_eq!(
        thousand_work.render_passes,
        empty_work.render_passes + 1,
        "the shadow pass is the one pass a scene with instances adds"
    );
}

/// A frame of ten scenes, two for each of five environment maps, one with a sun that casts and one
/// without, makes its groups once: a warm frame creates none, however many maps it shows.
///
/// Red-check: bind the stand-in for every map and the cold frame makes eight groups fewer.
/// ```diff
/// src/replay/scene3d/pbr.rs
/// - environment: environment.unwrap_or(fallbacks.no_environment),
/// + environment: fallbacks.no_environment,
/// ```
/// Red-check: keep four scene groups and the warm frame makes ten anew.
/// ```diff
/// src/replay/scene3d/bindings.rs
/// + if self.scene.len() >= 4 {
/// +     self.scene.clear();
/// + }
///   self.scene.insert(
/// ```
#[test]
fn a_warm_frame_of_five_environments_creates_no_bind_group() {
    let Some(gpu) = gpu_or_skip() else {
        return;
    };
    let cube = Mesh3d::cube(0.5);
    let mut canvas = Canvas::new();
    let mut left = 0.0;
    for blue in [0, 50, 100, 150, 200] {
        let pixel = Image::from_rgba8(1, 1, vec![90, 90, blue, 255]);
        let map = EnvironmentMap::try_from_equirect(&pixel).expect("a pixel is a panorama");
        for casts in [false, true] {
            let sun = DirectionalLight3d::new([-0.3, -0.9, -0.3], [1.0; 3], 3.0).shadows(casts);
            let scene = Scene3d::new(Camera3d::default())
                .with_lights(vec![sun])
                .with_environment(EnvironmentLight3d::from_map(map.clone(), 1.0))
                .with_instance(MeshInstance3d::new(
                    cube.clone(),
                    PbrMaterial::from_color(Color::WHITE, 0.2).metallic(1.0),
                    Matrix4::IDENTITY,
                ));
            canvas.draw_scene3d(Rect::from_xywh(left, 0.0, 24.0, 24.0), scene);
            left += 24.0;
        }
    }
    let mut builder = SceneBuilder::new();
    builder.add_picture(canvas.finish());
    let scene = builder.build();
    let mut painter = painter(&gpu);
    let (_, cold) = frame(&gpu, &mut painter, &scene);
    assert_eq!(
        cold, 12,
        "ten scene groups, a shadow group and a material group"
    );
    let (_, warm) = frame(&gpu, &mut painter, &scene);
    assert_eq!(warm, 0, "a warm frame creates no bind group");
}

/// `count` copies of one quad on a 40-wide grid, alternate copies
/// translucent, lit by a point light and a spot light and no sun.
fn lit_quads(count: usize) -> flui_layer::Scene {
    let camera = Camera3d::perspective([0.0, 0.0, 3.0], [0.0, 0.0, 0.0], 50.0_f64.to_radians());
    let quad = Mesh3d::quad(0.05, 0.05);
    let opaque = PbrMaterial::from_color(Color::WHITE, 0.8);
    let mut translucent = opaque.clone().alpha_mode(AlphaMode::Blend);
    translucent.base_color[3] = 0.5;
    let mut scene = Scene3d::new(camera)
        .with_lights(Vec::new())
        .punctual_light(PointLight3d::new([-0.8, 0.3, 0.6], [1.0; 3], 0.4))
        .punctual_light(SpotLight3d::new(
            [0.7, -0.2, 0.9],
            [0.0, 0.0, -1.0],
            [1.0; 3],
            1.2,
        ));
    for index in 0..count {
        #[expect(
            clippy::cast_precision_loss,
            reason = "a grid index far below f64's integer range"
        )]
        let (x, y) = (
            (index % 40) as f64 * 0.08 - 1.6,
            (index / 40) as f64 * 0.08 - 1.0,
        );
        let material = if index % 2 == 1 {
            &translucent
        } else {
            &opaque
        };
        scene = scene.with_instance(MeshInstance3d::new(
            quad.clone(),
            material.clone(),
            Matrix4::translation(x, y, 0.0),
        ));
    }
    let mut canvas = Canvas::new();
    canvas.draw_scene3d(Rect::from_xywh(0.0, 0.0, 256.0, 256.0), scene);
    let mut builder = SceneBuilder::new();
    builder.add_picture(canvas.finish());
    builder.build()
}

/// A thousand quads lit by point and spot lights, half of them translucent,
/// encode what two quads encode, one of each: one opaque draw, one WBOIT
/// accumulation draw and the resolve, whatever the count. Point and spot
/// lights add no pass and no draw.
///
/// Red-check: give every instance a batch of its own in `InstanceBatcher::push` and the
/// thousand-quad frame draws about 1 000 calls more.
/// ```diff
/// src/replay/scene3d/batches.rs
/// - let index = *self.batch_index.entry(key).or_insert(next);
/// + let index = next;
/// ```
#[test]
fn a_thousand_lit_half_translucent_instances_draw_once_per_batch_per_pass() {
    let Some(gpu) = gpu_or_skip() else {
        return;
    };
    let mut thousand_painter = painter(&gpu);
    let thousand = lit_quads(1000);
    let _ = frame(&gpu, &mut thousand_painter, &thousand);
    let (thousand_work, warm_groups) = frame(&gpu, &mut thousand_painter, &thousand);
    assert_eq!(warm_groups, 0, "a warm frame creates no bind group");

    let mut two_painter = painter(&gpu);
    let two = lit_quads(2);
    let _ = frame(&gpu, &mut two_painter, &two);
    let (two_work, _) = frame(&gpu, &mut two_painter, &two);

    let mut empty_painter = painter(&gpu);
    let empty = lit_quads(0);
    let _ = frame(&gpu, &mut empty_painter, &empty);
    let (empty_work, _) = frame(&gpu, &mut empty_painter, &empty);

    assert_eq!(
        thousand_work, two_work,
        "a thousand quads encode what one opaque and one translucent quad encode"
    );
    assert_eq!(
        thousand_work.draws,
        empty_work.draws + 3,
        "one opaque draw, one accumulation draw and the resolve: {thousand_work:?} against {empty_work:?}"
    );
}

/// Six opaque viewports of six sizes at four samples, seen from `eye_x`: a
/// camera that moves every frame, so no frame shows a kept image (ADR-0473).
fn viewports_of_six_sizes(eye_x: f64) -> flui_layer::Scene {
    let mut canvas = Canvas::new();
    for index in 0..6_u32 {
        let camera =
            Camera3d::perspective([eye_x, 1.0, 3.0], [0.0, 0.0, 0.0], 50.0_f64.to_radians());
        let scene = Scene3d::new(camera)
            .with_msaa_samples(4)
            .with_instance(MeshInstance3d::new(
                Mesh3d::cube(0.5),
                PbrMaterial::from_color(Color::rgb(200, 140, 60), 0.5),
                Matrix4::IDENTITY,
            ));
        let side = f64::from(24 + 8 * index);
        let left = f64::from(index % 3) * 80.0;
        let top = f64::from(index / 3) * 80.0;
        canvas.draw_scene3d(Rect::from_xywh(left, top, side, side), scene);
    }
    let mut builder = SceneBuilder::new();
    builder.add_picture(canvas.finish());
    builder.build()
}

/// A frame of 3D viewports of any number of sizes draws them into the textures
/// the frame before it drew them into (ADR-0542 §2).
///
/// Red-check: bound the attachments the passes share at four entries and every frame creates them
/// anew.
/// ```diff
/// src/resources/pass_attachments.rs
/// + if self.entries.len() >= 4 {
/// +     let gone = self.entries.remove(0);
/// +     self.held_bytes = self.held_bytes.saturating_sub(gone.bytes);
/// + }
///   self.entries.push(Entry {
/// ```
#[test]
fn a_warm_frame_of_many_viewport_sizes_creates_no_texture() {
    let Some(gpu) = gpu_or_skip() else {
        return;
    };
    let mut painter = painter(&gpu);
    let (cold, _) = frame(&gpu, &mut painter, &viewports_of_six_sizes(0.0));
    assert!(
        cold.texture_creations >= 12,
        "a colour and a depth for each size: {cold:?}"
    );
    for step in 1..4 {
        let (warm, _) = frame(
            &gpu,
            &mut painter,
            &viewports_of_six_sizes(f64::from(step) * 0.1),
        );
        assert_eq!(warm.render_passes, cold.render_passes, "frame {step}");
        assert_eq!(warm.texture_creations, 0, "frame {step}: {warm:?}");
    }
}

/// A live surface costs its passes, one at least for each of its six levels, only where its face may
/// be seen: of the six faces of a cube looked at square, one; with double-sided faces, all.
///
/// Red-check: answer `true` for every surface in `surfaces_seen`.
/// ```diff
/// src/replay/scene3d/visibility.rs
/// - *seen = *seen || scene.may_show(instance, aspect);
/// + *seen = true;
/// ```
#[test]
fn a_face_turned_away_from_the_camera_draws_no_surface() {
    let Some(gpu) = gpu_or_skip() else {
        return;
    };
    let cube =
        |faces: usize, double_sided: bool| {
            let camera = Camera3d::perspective([0.0, 0.0, 4.0], [0.0, 0.0, 0.0], 0.8);
            let turns = [0.0, 90.0, 180.0, 270.0].map(|y: f64| Matrix4::rotation_y(y.to_radians()));
            let tips = [90.0, -90.0].map(|x: f64| Matrix4::rotation_x(x.to_radians()));
            let scene = turns.into_iter().chain(tips).take(faces).fold(
                Scene3d::new(camera),
                |scene, turn| {
                    let mut face = Canvas::new();
                    face.draw_rect(
                        Rect::from_xywh(0.0, 0.0, 32.0, 64.0),
                        &flui_painting::paint::Paint::fill(Color::RED),
                    );
                    let material = PbrMaterial::from_color(Color::WHITE, 0.5)
                        .double_sided(double_sided)
                        .try_live_2d_surface(Arc::new(face.finish()), 64, 64, Color::BLACK)
                        .expect("a surface of one depth");
                    scene.with_instance(MeshInstance3d::new(
                        Mesh3d::quad(1.0, 1.0),
                        material,
                        turn * Matrix4::translation(0.0, 0.0, 0.5),
                    ))
                },
            );
            let mut canvas = Canvas::new();
            canvas.draw_scene3d(Rect::from_xywh(0.0, 0.0, 256.0, 256.0), scene);
            let mut builder = SceneBuilder::new();
            builder.add_picture(canvas.finish());
            let (work, _) = frame(&gpu, &mut painter(&gpu), &builder.build());
            work.render_passes
        };
    let (none, one) = (cube(0, false), cube(1, false));
    assert!(
        one >= none + 6,
        "a surface has a pass for each level: {none} and {one}"
    );
    assert_eq!(cube(6, false), one, "one face is towards the camera");
    assert_eq!(
        cube(6, true),
        one + 5 * 6,
        "each further face adds its six levels"
    );
}

/// A lamp above a cube casts its shadows in one pass, whatever its number of tiles, and draws the
/// cube only into the face that looks down at it; a warm frame creates no bind group.
///
/// Red-check: draw every mesh into every view, five calls more.
/// ```diff
/// src/replay/scene3d/shadows.rs
/// -        !outside.contains(&true)
/// +        true
/// ```
#[test]
fn a_lamp_draws_its_shadows_in_one_pass_and_a_mesh_in_the_faces_that_see_it() {
    let Some(gpu) = gpu_or_skip() else {
        return;
    };
    let lit = |casts: bool| {
        let lamp = PointLight3d::new([0.0, 3.0, 0.0], [1.0; 3], 9.0).shadows(casts);
        let scene = Scene3d::new(Camera3d::default())
            .with_lights(Vec::new())
            .punctual_light(lamp)
            .with_instance(MeshInstance3d::new(
                Mesh3d::cube(1.0),
                PbrMaterial::from_color(Color::WHITE, 0.5),
                Matrix4::IDENTITY,
            ));
        let mut canvas = Canvas::new();
        canvas.draw_scene3d(Rect::from_xywh(0.0, 0.0, 64.0, 64.0), scene);
        let mut builder = SceneBuilder::new();
        builder.add_picture(canvas.finish());
        let scene = builder.build();
        let mut painter = painter(&gpu);
        let _ = frame(&gpu, &mut painter, &scene);
        let (work, warm_groups) = frame(&gpu, &mut painter, &scene);
        assert_eq!(warm_groups, 0, "a warm frame creates no bind group");
        work
    };
    let (without, with) = (lit(false), lit(true));
    assert_eq!(with.render_passes, without.render_passes + 1, "{with:?}");
    assert_eq!(with.draws, without.draws + 1, "{with:?}");
}

/// `count` cards side by side; those of one picture draw in one call. The picture of card `n` is
/// `pictures[n % pictures.len()]`.
fn card_row(count: usize, pictures: &[Image]) -> flui_layer::Scene {
    let mut cards = CardScene3d::new();
    for index in 0..count {
        #[expect(clippy::cast_precision_loss, reason = "a few cards")]
        let place = Matrix4::translation(index as f64 * 10.0 - 100.0, 0.0, 0.0);
        let picture = pictures[index % pictures.len()].clone();
        cards = cards.with_card(Card3d::from_image(picture, 8.0, 8.0, place));
    }
    let mut canvas = Canvas::new();
    canvas.draw_card_scene3d(Rect::from_xywh(0.0, 0.0, 256.0, 256.0), cards);
    let mut builder = SceneBuilder::new();
    builder.add_picture(canvas.finish());
    builder.build()
}

/// Twenty cards that show one picture draw in the call one card draws in and bind the group it
/// binds, and a warm frame of them creates no bind group. Cards that take turns between two
/// pictures draw one by one, from the two groups kept for them.
///
/// Red-check: make a group for every card, or give each a run of its own.
/// ```diff
/// src/replay/scene3d/bindings.rs
/// -        if let Some(cached) = self.cards.get_mut(card) {
/// +        if let Some(cached) = self.cards.get_mut(card).filter(|_| false) {
/// ```
/// ```diff
/// src/replay/scene3d/card_batches.rs
/// -            Some(run) if run.group == group && run.double_sided == double_sided => {
/// +            Some(run) if run.group == group && run.double_sided != double_sided => {
/// ```
#[test]
fn cards_of_one_picture_draw_in_one_call_from_a_kept_bind_group() {
    let Some(gpu) = gpu_or_skip() else {
        return;
    };
    let pictures = [90, 200].map(|level| Image::from_rgba8(2, 2, vec![level; 16]));
    let frames = |count: usize, pictures: &[Image]| {
        let mut painter = painter(&gpu);
        let row = card_row(count, pictures);
        let (_, cold) = frame(&gpu, &mut painter, &row);
        let (work, warm) = frame(&gpu, &mut painter, &row);
        (work, cold, warm)
    };
    let (one, cold, warm) = frames(1, &pictures[..1]);
    assert_eq!((cold, warm), (1, 0), "groups of one card");
    let (twenty, cold, warm) = frames(20, &pictures[..1]);
    assert_eq!(
        (cold, warm),
        (1, 0),
        "groups of twenty cards of one picture"
    );
    assert_eq!(twenty.draws, one.draws);
    assert_eq!(twenty.bind_group_binds, one.bind_group_binds);
    assert_eq!(twenty.bind_group_creations, one.bind_group_creations);

    let (turns, cold, warm) = frames(20, &pictures);
    assert_eq!((cold, warm), (2, 0), "groups of cards of two pictures");
    assert_eq!(turns.draws, one.draws + 19);
}
