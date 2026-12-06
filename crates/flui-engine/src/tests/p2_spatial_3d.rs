//! GPU readback, SAH BVH raycasting, `.glb` PBR, `Depth32Float` 2D-in-3D card
//! intersection, `WBOIT`, live 2D-on-3D surface, `PassTiming`, and `GoldenDiff` tests.

use std::sync::Arc;

use flui_foundation::geometry::{Matrix4, Point, RRect, Rect};
use flui_layer::SceneBuilder;
use flui_painting::{
    Canvas,
    paint::{Clip, FragmentProgram, Paint},
    spatial3d::{
        Camera3d, DirectionalLight3d, GlbError, Mesh3d, MeshInstance3d, PbrMaterial,
        ProjectedCard2d, Scene3d, SpatialScene2d,
    },
    styling::Color,
};

use crate::testing::compare_rgba8_golden;

fn pixel_at(bytes: &[u8], width: u32, x: u32, y: u32) -> [u8; 4] {
    let idx = ((y * width + x) * 4) as usize;
    [bytes[idx], bytes[idx + 1], bytes[idx + 2], bytes[idx + 3]]
}

#[test]
fn intersecting_2d_in_3d_cards_depth_test_wboit_custom_shader_and_raycast() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };

    // 1. Two opaque 2D `DisplayList` UI cards intersecting along `x = 0, z = 0`:
    //    - Card 0 (Red):  rotated +38 deg around Y -> left half (-X) comes forward (+Z) toward camera!
    //    - Card 1 (Blue): rotated -38 deg around Y -> right half (+X) comes forward (+Z) toward camera!
    let make_solid_card_dl = |color: Color| -> Arc<flui_painting::DisplayList> {
        let mut c = Canvas::new();
        c.draw_rect(Rect::from_xywh(0.0, 0.0, 72.0, 56.0), &Paint::fill(color));
        Arc::new(c.finish())
    };

    let red_card = ProjectedCard2d::from_picture(
        make_solid_card_dl(Color::rgb(255, 20, 20)),
        72.0,
        56.0,
        Matrix4::rotation_y(38.0_f64.to_radians()),
    );
    let blue_card = ProjectedCard2d::from_picture(
        make_solid_card_dl(Color::rgb(20, 60, 255)),
        72.0,
        56.0,
        Matrix4::rotation_y((-38.0_f64).to_radians()),
    );

    let viewport = Rect::from_xywh(0.0, 0.0, 96.0, 96.0);
    let spatial = SpatialScene2d::new()
        .with_perspective_distance(220.0)
        .with_card(red_card)
        .with_card(blue_card);

    // Verify analytical 3D raycast agrees with hardware `Depth32Float` occlusion!
    let hit_left = spatial
        .raycast(Point::new(34.0, 48.0), viewport)
        .expect("left side hits intersecting cards");
    let hit_right = spatial
        .raycast(Point::new(62.0, 48.0), viewport)
        .expect("right side hits intersecting cards");
    assert_eq!(hit_left.card_index, 0, "left side hits forward Red card");
    assert_eq!(hit_right.card_index, 1, "right side hits forward Blue card");
    assert!(hit_left.local_point.x < 36.0 && hit_right.local_point.x > 36.0);

    let mut builder = SceneBuilder::new();
    let mut canvas = Canvas::new();
    canvas.draw_rect(viewport, &Paint::fill(Color::BLACK));
    canvas.draw_spatial_2d(viewport, spatial);
    builder.add_picture(canvas.finish());

    let bytes = renderer
        .render_scene(&builder.build(), (96, 96))
        .expect("render intersecting 2D-in-3D cards");
    let left_px = pixel_at(&bytes, 96, 34, 48);
    let right_px = pixel_at(&bytes, 96, 62, 48);
    assert!(
        left_px[0] > 220 && left_px[2] < 40,
        "Depth32Float Z-test: Red card wins on left side of intersection: {left_px:?}"
    );
    assert!(
        right_px[2] > 220 && right_px[0] < 40,
        "Depth32Float Z-test: Blue card wins on right side of intersection: {right_px:?}"
    );

    // 2. Weighted Blended OIT (`WBOIT`): swapping submission order of two overlapping
    //    translucent 3D cards produces order-independent blended pixels!
    let trans_red = ProjectedCard2d::from_picture(
        make_solid_card_dl(Color::rgb(255, 0, 0)),
        64.0,
        64.0,
        Matrix4::translation(0.0, 0.0, 12.0),
    )
    .opacity(0.5);
    let trans_green = ProjectedCard2d::from_picture(
        make_solid_card_dl(Color::rgb(0, 255, 0)),
        64.0,
        64.0,
        Matrix4::translation(0.0, 0.0, -12.0),
    )
    .opacity(0.5);

    let render_order = |first: ProjectedCard2d, second: ProjectedCard2d| -> Vec<u8> {
        let group = SpatialScene2d::new()
            .with_perspective_distance(240.0)
            .with_wboit(true)
            .with_card(first)
            .with_card(second);
        let mut sb = SceneBuilder::new();
        let mut cv = Canvas::new();
        cv.draw_rect(
            Rect::from_xywh(0.0, 0.0, 64.0, 64.0),
            &Paint::fill(Color::BLACK),
        );
        cv.draw_spatial_2d(Rect::from_xywh(0.0, 0.0, 64.0, 64.0), group);
        sb.add_picture(cv.finish());
        renderer
            .render_scene(&sb.build(), (64, 64))
            .expect("render WBOIT cards")
    };

    let order_ab = render_order(trans_red.clone(), trans_green.clone());
    let order_ba = render_order(trans_green, trans_red);
    let diff = compare_rgba8_golden(&order_ab, &order_ba, 64, 64, 2);
    assert!(
        diff.is_within(0),
        "WBOIT must be submission-order independent (max_diff={})",
        diff.max_channel_diff
    );
    let center_wboit = pixel_at(&order_ab, 64, 32, 32);
    // Closer Red card (`z = +12`) has higher WBOIT depth weight than farther Green (`z = -12`)!
    assert!(
        center_wboit[0] > center_wboit[1] && center_wboit[1] > 40,
        "WBOIT depth-weights closer Red card above farther Green card while blending both: {center_wboit:?}"
    );

    // 3. Custom `FragmentProgram` shading a 3D-tilted 2D card (`zero` mid-frame shader builds).
    let holo_prog = FragmentProgram::try_new(
        "card_holo",
        "fn flui_fragment(_fc: vec2<f32>, uv: vec2<f32>) -> vec4<f32> {
            let c = flui_uniform(0u);
            return vec4<f32>(uv.x * c.r, (1.0 - uv.y) * c.g, c.b, 1.0);
        }",
        16,
    )
    .expect("valid custom card fragment program");
    renderer
        .precompile_fragment_program(&holo_prog)
        .expect("AOT precompile custom card shader");

    let custom_card = ProjectedCard2d::from_picture(
        Arc::new(Canvas::new().finish()),
        56.0,
        56.0,
        Matrix4::rotation_x(20.0_f64.to_radians()),
    )
    .custom_shader(holo_prog.shader().with_vec4(0, [1.0, 1.0, 0.8, 1.0]));

    let mut sb_custom = SceneBuilder::new();
    let mut cv_custom = Canvas::new();
    cv_custom.draw_rect(
        Rect::from_xywh(0.0, 0.0, 64.0, 64.0),
        &Paint::fill(Color::BLACK),
    );
    cv_custom.draw_spatial_2d(
        Rect::from_xywh(0.0, 0.0, 64.0, 64.0),
        SpatialScene2d::new().with_card(custom_card),
    );
    sb_custom.add_picture(cv_custom.finish());
    let custom_bytes = renderer
        .render_scene(&sb_custom.build(), (64, 64))
        .expect("render custom-shaded 3D card");
    let custom_center = pixel_at(&custom_bytes, 64, 32, 32);
    assert!(
        custom_center[2] > 170 && custom_center[0] > 80 && custom_center[1] > 80,
        "custom FragmentShader shades projected 3D card: {custom_center:?}"
    );
}

#[test]
fn scene3d_glb_pbr_shadow_msaa_live_2d_texture_and_bvh_raycast() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };

    // 1. Corrupt `.glb` rejected cleanly before allocation.
    assert_eq!(
        Scene3d::from_glb_bytes(b"bad_glb"),
        Err(GlbError::InvalidHeader)
    );

    // 2. Encode a UV sphere + gold metallic PBR material into binary `.glb` and parse back.
    let sphere = Mesh3d::uv_sphere(0.85, 32, 24);
    let gold = PbrMaterial::from_color(Color::rgb(245, 195, 70), 0.28).metallic(0.85);
    let glb_bytes =
        Scene3d::encode_single_mesh_glb(&sphere, &gold, Matrix4::translation(0.0, 0.25, 0.0));
    let parsed = Scene3d::from_glb_bytes(&glb_bytes).expect("parse encoded .glb sphere");
    assert_eq!(parsed.instances().len(), 1);

    // Add a ground receiver quad below/behind the sphere to catch directional PCF shadows,
    // plus a 3D panel displaying a live 2D `DisplayList` (left Red, right Cyan)!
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
    let panel_mat =
        PbrMaterial::default()
            .roughness(0.85)
            .live_2d_surface(live_dl, 128, 128, Color::WHITE);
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

    // 3. SAH BVH raycast hits the front live-2D panel (`instance_index == 2`) and maps
    //    screen rays straight into the 2D `DisplayList` coordinates (`x < 64` vs `x > 64`)!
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

    // 4. Render `Scene3d` inside a 2D `ClipRRect` (`radius = 18.0`) to verify direct
    //    3D-in-2D rounded clipping + MSAA 4x + live 2D-on-3D + deterministic Golden repeatability!
    let build_scene = || {
        let mut sb = SceneBuilder::new();
        sb.push_clip_rrect(RRect::from_rect_circular(vp, 18.0), Clip::AntiAlias);
        let mut cv = Canvas::new();
        cv.draw_scene_3d(vp, full_3d.clone());
        sb.add_picture(cv.finish());
        sb.pop();
        sb.build()
    };

    let frame_1 = renderer
        .render_scene(&build_scene(), (96, 96))
        .expect("render 3D-in-2D PBR scene frame 1");
    let frame_2 = renderer
        .render_scene(&build_scene(), (96, 96))
        .expect("render 3D-in-2D PBR scene frame 2");

    // Corner outside the `18px` rounded 2D clip stays pure white (`HeadlessRenderer` backdrop).
    assert_eq!(pixel_at(&frame_1, 96, 2, 2), [255, 255, 255, 255]);

    // Live 2D DisplayList mapped onto the 3D PBR quad reads lit Red on left and lit Cyan on right!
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

    // Deterministic bit-exact Golden comparison across warm cached frames!
    let golden = compare_rgba8_golden(&frame_2, &frame_1, 96, 96, 0);
    assert_eq!(golden.mismatched_pixels, 0);
    assert_eq!(golden.max_channel_diff, 0);

    // Drain per-pass GPU profiler (`TIMESTAMP_QUERY` or structural pass records).
    let timings = renderer.take_pass_timings().expect("take pass timings");
    for timing in &timings {
        assert_ne!(timing.label, "");
        if let Some(ns) = timing.duration_ns {
            assert!(ns.is_finite() && ns >= 0.0);
        }
    }
}

#[test]
fn custom_fragment_shader_renders_exact_path_mesh_under_clip_path_and_advanced_blend() {
    use flui_painting::paint::{BlendMode, Path, Shader};

    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };

    let prog = FragmentProgram::try_new(
        "solid_green",
        "fn flui_fragment(_fc: vec2<f32>, _uv: vec2<f32>) -> vec4<f32> {
            return vec4<f32>(0.0, 1.0, 0.0, 1.0);
        }",
        0,
    )
    .expect("valid custom fragment shader");

    // Right-triangle filling the bottom-left half of `[8..56, 8..56]`:
    // `(16, 48)` is strictly inside the triangle; `(48, 16)` is inside the bounding box
    // `[8..56, 8..56]` but strictly OUTSIDE the triangle!
    let mut tri = Path::new();
    tri.move_to(Point::new(8.0, 8.0));
    tri.line_to(Point::new(8.0, 56.0));
    tri.line_to(Point::new(56.0, 56.0));
    tri.close();

    // Clip path restricting drawing to `x <= 40.0`: `(44, 52)` is inside the triangle
    // but clipped out by `ClipPath`!
    let mut clip = Path::new();
    clip.add_rect(Rect::from_ltrb(0.0, 0.0, 40.0, 64.0));

    let mut sb = SceneBuilder::new();
    let mut cv = Canvas::new();
    cv.draw_rect(
        Rect::from_xywh(0.0, 0.0, 64.0, 64.0),
        &Paint::fill(Color::rgb(255, 255, 255)),
    );
    cv.save();
    cv.clip_path(&clip);
    let paint = Paint::fill(Color::WHITE)
        .with_shader(Shader::fragment(prog.shader()))
        .with_blend_mode(BlendMode::Difference);
    cv.draw_path(&tri, &paint);
    cv.restore();
    sb.add_picture(cv.finish());

    let pixels = renderer
        .render_scene(&sb.build(), (64, 64))
        .expect("render custom-shaded triangle path with ClipPath + Difference blend");

    // Inside triangle AND inside clip (`(16, 48)`): `Difference(White=[1,1,1], Green=[0,1,0]) = Magenta [255, 0, 255]`!
    let inside = pixel_at(&pixels, 64, 16, 48);
    assert!(
        inside[0] > 230 && inside[1] < 25 && inside[2] > 230,
        "inside triangle + ClipPath under Difference blend must be Magenta: {inside:?}"
    );
    // Inside bounding box, inside clip, OUTSIDE triangle (`(24, 14)`): untouched White!
    assert_eq!(
        pixel_at(&pixels, 64, 24, 14),
        [255, 255, 255, 255],
        "ShaderGeometry::Mesh must not fill outside the tessellated triangle"
    );
    // Inside triangle, OUTSIDE `ClipPath` (`(46, 52)`): untouched White!
    assert_eq!(
        pixel_at(&pixels, 64, 46, 52),
        [255, 255, 255, 255],
        "ClipPath must clip CustomShaderOp"
    );
}
