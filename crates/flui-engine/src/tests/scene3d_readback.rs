//! GPU readback, `.glb` PBR, shadow map, MSAA, live 2D-on-3D surface, SAH BVH
//! raycasting, pass scopes, and single-frame >256-mesh overflow tests.

use std::sync::Arc;

use flui_foundation::geometry::{Matrix4, Point, RRect, Rect};
use flui_layer::SceneBuilder;
use flui_painting::{
    Canvas,
    paint::{Clip, Paint},
    scene3d::{
        AlphaMode, Camera3d, DirectionalLight3d, EnvironmentLight3d, GlbError, Mesh3d,
        MeshInstance3d, PbrMaterial, Scene3d,
    },
    styling::Color,
};

use flui_painting::pixels::compare_rgba8;

use crate::painter::FramePainter;

pub(super) fn pixel_at(bytes: &[u8], width: u32, x: u32, y: u32) -> [u8; 4] {
    let idx = ((y * width + x) * 4) as usize;
    [bytes[idx], bytes[idx + 1], bytes[idx + 2], bytes[idx + 3]]
}

#[test]
fn scene3d_glb_pbr_shadow_msaa_live_2d_surface_and_bvh_raycast() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };

    assert_eq!(
        Scene3d::from_glb_bytes(b"bad_glb"),
        Err(GlbError::InvalidHeader)
    );

    let sphere = Mesh3d::uv_sphere(0.85, 32, 24);
    let gold = PbrMaterial::from_color(Color::rgb(245, 195, 70), 0.28).metallic(0.85);
    let glb_bytes =
        Scene3d::encode_single_mesh_glb(&sphere, &gold, Matrix4::translation(0.0, 0.25, 0.0));
    let parsed = Scene3d::from_glb_bytes(&glb_bytes).expect("parse encoded .glb sphere");
    assert_eq!(parsed.instances().len(), 1);

    let mut live_2d_canvas = Canvas::new();
    live_2d_canvas.draw_rect(
        Rect::from_xywh(0.0, 0.0, 64.0, 128.0),
        &Paint::fill(Color::rgb(255, 0, 0)),
    );
    live_2d_canvas.draw_rect(
        Rect::from_xywh(64.0, 0.0, 64.0, 128.0),
        &Paint::fill(Color::rgb(0, 255, 255)),
    );
    let live_dl = Arc::new(live_2d_canvas.finish());

    let panel_mesh = Mesh3d::quad(1.6, 1.0);
    let panel_mat = PbrMaterial::default()
        .roughness(0.85)
        .try_live_2d_surface(live_dl, 128, 128, Color::WHITE)
        .expect("valid surface depth");
    let ground_mesh = Mesh3d::quad(4.0, 4.0);
    let ground_mat = PbrMaterial::from_color(Color::rgb(220, 220, 225), 0.9);

    let cam = Camera3d::perspective([0.0, 1.35, 3.6], [0.0, 0.1, 0.0], 45.0_f64.to_radians());
    let sun = DirectionalLight3d::new([-0.35, -0.85, -0.4], [1.0, 0.98, 0.94], 3.8).shadows(true);

    let full_3d = parsed
        .with_camera(cam)
        .with_lights(vec![sun])
        .with_msaa_samples(4)
        .with_clear_color(Color::rgb(18, 22, 30))
        .with_instance(MeshInstance3d::new(
            ground_mesh,
            ground_mat,
            Matrix4::translation(0.0, -0.75, 0.0) * Matrix4::rotation_x((-90.0_f64).to_radians()),
        ))
        .with_instance(MeshInstance3d::new(
            panel_mesh,
            panel_mat,
            Matrix4::translation(0.0, 0.25, 1.15),
        ));

    let vp = Rect::from_xywh(0.0, 0.0, 96.0, 96.0);

    let hit_panel_left = full_3d
        .raycast(Point::new(38.0, 48.0), vp)
        .expect("raycast hits front 2D-on-3D panel left");
    let hit_panel_right = full_3d
        .raycast(Point::new(58.0, 48.0), vp)
        .expect("raycast hits front 2D-on-3D panel right");
    assert_eq!(hit_panel_left.instance_index, 2);
    assert_eq!(hit_panel_right.instance_index, 2);
    let pt2d_l = hit_panel_left
        .surface_2d_point
        .expect("live 2D surface coordinates mapped");
    let pt2d_r = hit_panel_right
        .surface_2d_point
        .expect("live 2D surface coordinates mapped");
    assert!(
        pt2d_l.x < 64.0 && pt2d_r.x > 64.0,
        "SAH BVH UV interpolation maps into left/right halves of live 2D DisplayList: {pt2d_l:?} vs {pt2d_r:?}"
    );

    let build_scene = || {
        let mut sb = SceneBuilder::new();
        sb.push_clip_rrect(RRect::from_rect_circular(vp, 18.0), Clip::AntiAlias);
        let mut cv = Canvas::new();
        cv.draw_scene3d(vp, full_3d.clone());
        sb.add_picture(cv.finish());
        sb.pop();
        sb.build()
    };

    let frame_1 = renderer
        .render_scene(&build_scene(), (96, 96))
        .expect("render 3D-in-2D PBR scene frame 1");
    assert_eq!(
        crate::testing::take_pass_times(&renderer)
            .expect("idle timings")
            .as_slice(),
        &[],
        "disarmed pass scopes time nothing"
    );
    crate::testing::arm_pass_scopes(&renderer, true).expect("arm the pass scopes");
    let frame_2 = renderer
        .render_scene(&build_scene(), (96, 96))
        .expect("render 3D-in-2D PBR scene frame 2");

    assert_eq!(pixel_at(&frame_1, 96, 2, 2), [255, 255, 255, 255]);

    let lit_left = pixel_at(&frame_1, 96, 38, 48);
    let lit_right = pixel_at(&frame_1, 96, 58, 48);
    assert!(
        lit_left[0] > 130 && lit_left[2] < 50,
        "live 2D-on-3D panel left half shows lit PBR Red: {lit_left:?}"
    );
    assert!(
        lit_right[1] > 130 && lit_right[2] > 130 && lit_right[0] < 60,
        "live 2D-on-3D panel right half shows lit PBR Cyan: {lit_right:?}"
    );

    let diff = compare_rgba8(&frame_2, &frame_1, 96, 96, 0);
    assert_eq!(diff.mismatched_pixels(), 0);
    assert_eq!(diff.max_channel_diff(), 0);
    assert_eq!((diff.width(), diff.height()), (96, 96));

    let times = crate::testing::take_pass_times(&renderer).expect("take pass times");
    if timestamps_written(&renderer) {
        assert!(!times.is_empty(), "an armed frame's passes are timed");
    } else {
        assert!(
            times.is_empty(),
            "a device without timestamps times nothing"
        );
    }
    for time in &times {
        assert_ne!(time.label, "");
        assert!(time.spent() > std::time::Duration::ZERO);
    }
}

/// Whether `renderer`'s device writes timestamps, so an armed capture is
/// timed.
fn timestamps_written(renderer: &crate::HeadlessRenderer) -> bool {
    renderer
        .context()
        .domain()
        .device()
        .features()
        .contains(wgpu::Features::TIMESTAMP_QUERY)
}

/// A renderer armed before it drew anything, so before its capture slot and
/// its ring exist, times its first frame's passes: the context keeps the arm
/// and hands it to the ring it builds.
///
/// Red-check: drop `ring.arm_pass_scopes(armed)` from `slot_timestamps` and
/// the first frame records no pass time.
/// ```diff
/// src/gpu_context/draw.rs
/// -    ring.arm_pass_scopes(armed);
/// ```
#[test]
fn a_renderer_armed_before_its_first_frame_times_that_frame() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    crate::testing::arm_pass_scopes(&renderer, true).expect("arm the pass scopes");
    let camera =
        Camera3d::orthographic([0.0, 0.0, 2.5], [0.0, 0.0, 0.0], 1.0).with_clip_planes(0.1, 10.0);
    let scene3d = Scene3d::new(camera)
        .with_lights(vec![DirectionalLight3d::new(
            [0.0, -0.5, -1.0],
            [1.0, 1.0, 1.0],
            2.5,
        )])
        .with_instance(MeshInstance3d::new(
            Mesh3d::quad(1.5, 1.5),
            PbrMaterial::from_color(Color::RED, 0.4),
            Matrix4::IDENTITY,
        ));
    let mut canvas = Canvas::new();
    canvas.draw_scene3d(Rect::from_xywh(4.0, 4.0, 56.0, 56.0), scene3d);
    let mut builder = SceneBuilder::new();
    builder.add_picture(canvas.finish());
    let scene = builder.build();
    let _pixels = renderer
        .render_scene(&scene, (64, 64))
        .expect("the first frame renders");
    let times = crate::testing::take_pass_times(&renderer).expect("take pass times");
    if !timestamps_written(&renderer) {
        assert!(
            times.is_empty(),
            "a device without timestamps times nothing"
        );
        return;
    }
    assert!(
        !times.is_empty() && times.iter().all(|time| !time.label.is_empty()),
        "the first frame's passes are timed: {times:?}"
    );
    let scene_passes = times
        .iter()
        .filter(|time| time.label.starts_with("Scene3d PBR"));
    assert_eq!(scene_passes.count(), 1, "the scene's own pass: {times:?}");
    let _hdr = renderer
        .render_scene_rgba16f(&scene, (64, 64))
        .expect("an rgba16f capture renders");
    let hdr_times = crate::testing::take_pass_times(&renderer).expect("take rgba16f pass times");
    assert!(
        !hdr_times.is_empty() && hdr_times.iter().all(|time| !time.label.is_empty()),
        "an rgba16f capture's passes are timed from its own slot: {hdr_times:?}"
    );
}
#[test]
fn scene3d_exceeding_mesh_cache_cap_in_one_frame_keeps_earlier_meshes_alive() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };

    // 260 distinct `Mesh3d` allocations in a single frame (> `MAX_CACHED_MESHES = 256`).
    // Mesh #0 covers the left half (unlit emissive Red), meshes #1..259 sit offscreen,
    // and mesh #259 covers the right half (unlit emissive Blue).
    let cam =
        Camera3d::orthographic([0.0, 0.0, 2.0], [0.0, 0.0, 0.0], 1.0).with_clip_planes(0.1, 10.0);
    let mut scene = Scene3d::new(cam)
        .with_lights(Vec::new())
        .with_environment(EnvironmentLight3d::new([0.0; 3], [0.0; 3], 0.0))
        .with_clear_color(Color::BLACK);

    for i in 0..260usize {
        let mesh = Mesh3d::quad(1.0, 2.0);
        let (x, emissive) = if i == 0 {
            (-0.5, [1.0, 0.0, 0.0])
        } else if i == 259 {
            (0.5, [0.0, 0.0, 1.0])
        } else {
            (100.0, [0.0, 1.0, 0.0])
        };
        let mat = PbrMaterial::from_color(Color::BLACK, 1.0).emissive(emissive);
        scene = scene.with_instance(MeshInstance3d::new(
            mesh,
            mat,
            Matrix4::translation(x, 0.0, 0.0),
        ));
    }

    let vp = Rect::from_xywh(0.0, 0.0, 64.0, 64.0);
    let mut sb = SceneBuilder::new();
    let mut cv = Canvas::new();
    cv.draw_scene3d(vp, scene);
    sb.add_picture(cv.finish());
    let out = renderer
        .render_scene(&sb.build(), (64, 64))
        .expect("render 260-mesh Scene3d");

    let left = pixel_at(&out, 64, 16, 32);
    let right = pixel_at(&out, 64, 48, 32);
    assert!(
        left[0] > 230 && left[2] == 0,
        "mesh #0 must not be evicted before encoding by mesh #256: {left:?}"
    );
    assert!(
        right[2] > 230 && right[0] == 0,
        "overflow mesh #259 must also render in the same frame: {right:?}"
    );
}

/// An orthographic camera on the z axis whose view spans `[-1.6, 1.6]` by
/// `[-1, 1]` in a 160 by 100 viewport: 50 pixels per world unit.
pub(super) fn front_orthographic() -> Camera3d {
    Camera3d::orthographic([0.0, 0.0, 2.0], [0.0, 0.0, 0.0], 1.0).with_clip_planes(0.1, 10.0)
}

/// `scene` drawn over the whole of a 160 by 100 frame.
pub(super) fn render_160x100(
    renderer: &crate::headless::HeadlessRenderer,
    scene: Scene3d,
) -> Vec<u8> {
    let mut canvas = Canvas::new();
    canvas.draw_scene3d(Rect::from_xywh(0.0, 0.0, 160.0, 100.0), scene);
    let mut builder = SceneBuilder::new();
    builder.add_picture(canvas.finish());
    renderer
        .render_scene(&builder.build(), (160, 100))
        .expect("the scene renders")
}

/// `scene` drawn over the whole of a 16 by 16 target that encodes `sRGB` itself.
pub(super) fn render_16x16_on_srgb(scene: Scene3d) -> Vec<u8> {
    let format = wgpu::TextureFormat::Rgba8UnormSrgb;
    let (device, queue) = crate::tests::support::test_device_and_queue("Scene3d sRGB Device");
    let mut painter =
        FramePainter::with_shared_device(Arc::clone(&device), Arc::clone(&queue), format, (16, 16));
    let (target, view) = crate::tests::support::create_sampleable_target(
        &device,
        "Scene3d Rgba8UnormSrgb target",
        16,
        16,
        format,
    );
    let mut canvas = Canvas::new();
    canvas.draw_scene3d(Rect::from_xywh(0.0, 0.0, 16.0, 16.0), scene);
    let mut builder = SceneBuilder::new();
    builder.add_picture(canvas.finish());
    let scene = builder.build();

    crate::tests::support::clear_target(&device, &queue, &view, wgpu::Color::TRANSPARENT);
    painter.begin_frame().expect("begin sRGB frame");
    crate::layers::recorder::record_scene(
        scene.version(),
        None,
        crate::record::cache::CachePolicy::Enabled,
        &mut crate::layers::dispatcher::LayerDispatcher::new(&mut painter),
    )
    .expect("record sRGB Scene3d");
    let mut encoder = crate::device::encoder::FrameEncoder::new(&device, None);
    painter
        .render_to_texture(&target, &mut encoder)
        .expect("render Scene3d on Rgba8UnormSrgb");
    painter.submit_encoder(encoder).expect("submit sRGB");
    painter.finish_frame();
    crate::tests::support::readback_bytes(&device, &queue, &target, 16, 16)
}

/// A scene lit by nothing, so an instance shows its emissive radiance.
pub(super) fn unlit(camera: Camera3d) -> Scene3d {
    Scene3d::new(camera)
        .with_lights(Vec::new())
        .with_environment(EnvironmentLight3d::new([0.0; 3], [0.0; 3], 0.0))
        .with_clear_color(Color::BLACK)
}

/// The 8-bit channel the PBR shader writes to an `Rgba8Unorm` target for a
/// linear radiance: ACES filmic tone mapping, then the sRGB transfer.
pub(super) fn shaded_channel(radiance: f32) -> f32 {
    let v = radiance.max(0.0);
    let toned = ((v * (2.51 * v + 0.03)) / (v * (2.43 * v + 0.59) + 0.14)).clamp(0.0, 1.0);
    let encoded = if toned <= 0.003_130_8 {
        toned * 12.92
    } else {
        1.055 * toned.powf(1.0 / 2.4) - 0.055
    };
    encoded * 255.0
}

/// A thousand instances on a 40 by 25 grid, two batches interleaved (back
/// faces culled and drawn alternate), each instance's emissive colour set by
/// its column and row. Drawn from one shared mesh, the batches cover a
/// thousand instances each from their range of the instance buffer; drawn
/// from a thousand meshes, every batch is one instance. Both frames are equal
/// byte for byte, and every cell shows its own colour.
///
/// Red-check: bind the instance buffer from the region's first instance for
/// every batch in `Scene3dRecording::draw` (drop `positions.start` from
/// `start`) and the second batch draws the first batch's instances, so the
/// cells of odd parity show their neighbours' colours.
/// ```diff
/// src/replay/scene3d/recording.rs
/// -        let start = self.instance_offset + u64::from(positions.start) * MESH_INSTANCE_SIZE;
/// +        let start = self.instance_offset;
/// ```
#[test]
fn a_thousand_instances_of_one_mesh_draw_what_a_thousand_meshes_draw() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let grid = |shared: Option<&Mesh3d>| {
        let mut scene = unlit(front_orthographic());
        for row in 0..25_u16 {
            for column in 0..40_u16 {
                let mesh = shared.cloned().unwrap_or_else(|| Mesh3d::quad(0.05, 0.05));
                let material = PbrMaterial::from_color(Color::BLACK, 1.0)
                    .emissive([f32::from(column) / 39.0, f32::from(row) / 24.0, 0.25])
                    .double_sided((row + column) % 2 == 1);
                scene = scene.with_instance(MeshInstance3d::new(
                    mesh,
                    material,
                    Matrix4::translation(
                        -1.6 + 0.08 * (f64::from(column) + 0.5),
                        1.0 - 0.08 * (f64::from(row) + 0.5),
                        0.0,
                    ),
                ));
            }
        }
        scene
    };
    let shared_mesh = Mesh3d::quad(0.05, 0.05);
    let instanced = render_160x100(&renderer, grid(Some(&shared_mesh)));
    let separate = render_160x100(&renderer, grid(None));

    let diff = compare_rgba8(&instanced, &separate, 160, 100, 0);
    assert_eq!(
        diff.mismatched_pixels(),
        0,
        "one instanced mesh draws what a thousand meshes draw"
    );
    for row in 0..25_u16 {
        for column in 0..40_u16 {
            let pixel = pixel_at(
                &instanced,
                160,
                u32::from(column) * 4 + 2,
                u32::from(row) * 4 + 2,
            );
            let expected = [
                shaded_channel(f32::from(column) / 39.0),
                shaded_channel(f32::from(row) / 24.0),
                shaded_channel(0.25),
            ];
            for (channel, want) in expected.iter().enumerate() {
                assert!(
                    (f32::from(pixel[channel]) - want).abs() <= 2.0,
                    "cell ({column}, {row}) channel {channel}: {pixel:?} against {expected:?}"
                );
            }
        }
    }
    assert_eq!(
        pixel_at(&instanced, 160, 0, 0),
        [0, 0, 0, 255],
        "the gap between cells shows the clear colour"
    );
}

/// Two translucent quads overlap in front of nothing, and an opaque quad
/// stands in front of part of both. Drawn in either order, at 1x and at 4x,
/// the frames are equal byte for byte: WBOIT sums the translucent
/// contributions, so the order does not reach the result. Where the two
/// overlap at nearly one depth they weigh alike, so red and blue come out
/// within a few levels of each other, where back-to-front blending gives the
/// front one twice the weight of the one behind; where the opaque quad stands
/// in front, it hides both.
///
/// Red-check: route translucent batches into `painted_batches` in
/// `fill_batches` and the overlap takes one colour and the two orders
/// differ.
/// ```diff
/// src/replay/scene3d/recording.rs
/// -                SurfaceKind::Translucent => &mut self.translucent_batches,
/// +                SurfaceKind::Translucent => &mut self.painted_batches,
/// ```
/// Red-check: clear the depth in `TranslucentTargets::accumulation` and the
/// translucent quads show through the opaque one.
/// ```diff
/// src/replay/scene3d/passes.rs
///                  view: self.depth.clone(),
///                  ops: wgpu::Operations {
/// -                    load: wgpu::LoadOp::Load,
/// +                    load: DEPTH_CLEAR,
/// ```
#[test]
fn translucent_meshes_composite_through_wboit_whatever_their_order() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let translucent = |emissive: [f32; 3]| {
        let mut material = PbrMaterial::from_color(Color::BLACK, 1.0)
            .emissive(emissive)
            .alpha_mode(AlphaMode::Blend);
        material.base_color[3] = 0.5;
        material
    };
    let red = MeshInstance3d::new(
        Mesh3d::quad(1.2, 1.2),
        translucent([1.0, 0.0, 0.0]),
        Matrix4::translation(-0.3, 0.0, 0.02),
    );
    let blue = MeshInstance3d::new(
        Mesh3d::quad(1.2, 1.2),
        translucent([0.0, 0.0, 1.0]),
        Matrix4::translation(0.3, 0.0, 0.0),
    );
    let green = MeshInstance3d::new(
        Mesh3d::quad(0.6, 0.4),
        PbrMaterial::from_color(Color::BLACK, 1.0).emissive([0.0, 1.0, 0.0]),
        Matrix4::translation(0.0, -0.4, 0.1),
    );
    let scene = |order: [&MeshInstance3d; 3], samples: u32| {
        order
            .into_iter()
            .fold(unlit(front_orthographic()), |scene, instance| {
                scene.with_instance(instance.clone())
            })
            .with_msaa_samples(samples)
    };
    let full = shaded_channel(1.0);
    for samples in [1, 4] {
        let forward = render_160x100(&renderer, scene([&red, &blue, &green], samples));
        let backward = render_160x100(&renderer, scene([&green, &blue, &red], samples));
        let diff = compare_rgba8(&forward, &backward, 160, 100, 0);
        assert_eq!(
            diff.mismatched_pixels(),
            0,
            "{samples}x: the two orders draw the same pixels"
        );

        // The overlap, x in [-0.3, 0.3], above the opaque quad.
        let overlap = pixel_at(&forward, 160, 80, 30);
        assert!(
            (i16::from(overlap[0]) - i16::from(overlap[2])).abs() <= 4,
            "{samples}x: the overlap weighs red and blue alike: {overlap:?}"
        );
        // Each covers 0.75 of the pixel between them, half of it its own.
        let expected = full * 0.375;
        assert!(
            (f32::from(overlap[0]) - expected).abs() <= 4.0 && overlap[1] == 0,
            "{samples}x: the overlap holds half of each at 0.75 coverage, {expected}: {overlap:?}"
        );
        // Red alone, at half coverage.
        let red_only = pixel_at(&forward, 160, 45, 30);
        assert!(
            (f32::from(red_only[0]) - full * 0.5).abs() <= 3.0 && red_only[2] == 0,
            "{samples}x: red alone shows at half coverage: {red_only:?}"
        );
        // The opaque quad, in front of both.
        let occluded = pixel_at(&forward, 160, 80, 70);
        assert!(
            occluded[0] == 0 && occluded[2] == 0 && (f32::from(occluded[1]) - full).abs() <= 2.0,
            "{samples}x: the opaque quad hides the translucent ones behind it: {occluded:?}"
        );
    }
}
