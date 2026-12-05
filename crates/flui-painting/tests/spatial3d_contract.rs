//! Contract tests for 3D meshes, Khronos `.glb` loading, SAH BVH raycasting,
//! and `DrawOp::Spatial` recording, bounds, finiteness, and fingerprinting.

use flui_foundation::geometry::{Matrix4, Point, Rect};
use flui_painting::{
    Canvas,
    paint::Paint,
    spatial3d::{
        Camera3d, GlbError, Mesh3d, MeshInstance3d, PbrMaterial, ProjectedCard2d, Ray3d, Scene3d,
        SpatialScene2d, Vertex3d,
    },
    styling::Color,
};

pub fn glb_roundtrip_and_malformed_chunk_rejection() {
    let source_mesh = Mesh3d::uv_sphere(1.25, 12, 8);
    let source_mat = PbrMaterial::from_color(Color::rgb(204, 102, 51), 0.4).with_metallic(0.25);
    let glb_bytes = Scene3d::encode_single_mesh_glb(&source_mesh, &source_mat, Matrix4::IDENTITY);

    let parsed_mesh = Mesh3d::from_glb_bytes(&glb_bytes).expect("encoded .glb parses as a Mesh3d");
    assert_eq!(parsed_mesh.vertices().len(), source_mesh.vertices().len());
    assert_eq!(parsed_mesh.indices(), source_mesh.indices());

    let parsed_scene = Scene3d::from_glb_bytes(&glb_bytes).expect("encoded .glb parses");
    assert_eq!(parsed_scene.instances().len(), 1);
    let mat = &parsed_scene.instances()[0].material;
    assert!((mat.metallic - 0.25).abs() < 1e-6);
    assert!((mat.roughness - 0.4).abs() < 1e-6);

    // Reject wrong magic bytes.
    let mut bad_magic = glb_bytes.clone();
    bad_magic[0..4].copy_from_slice(b"NOPE");
    assert!(matches!(
        Scene3d::from_glb_bytes(&bad_magic),
        Err(GlbError::InvalidHeader)
    ));

    // Reject truncated container length.
    let truncated = &glb_bytes[..glb_bytes.len() - 8];
    assert!(Scene3d::from_glb_bytes(truncated).is_err());

    // Reject out-of-bounds bufferView byteLength in JSON chunk.
    let bad_json = br#"{"asset":{"version":"2.0"},"buffers":[{"byteLength":12}],"bufferViews":[{"buffer":0,"byteOffset":0,"byteLength":4096}],"accessors":[{"bufferView":0,"componentType":5126,"count":3,"type":"VEC3"}],"meshes":[{"primitives":[{"attributes":{"POSITION":0}}]}]}"#;
    let mut padded_json = bad_json.to_vec();
    while !padded_json.len().is_multiple_of(4) {
        padded_json.push(b' ');
    }
    let total_len = 12 + 8 + padded_json.len() + 8 + 12;
    let mut forged = Vec::with_capacity(total_len);
    forged.extend_from_slice(&0x4654_6C67_u32.to_le_bytes());
    forged.extend_from_slice(&2_u32.to_le_bytes());
    forged.extend_from_slice(&(total_len as u32).to_le_bytes());
    forged.extend_from_slice(&(padded_json.len() as u32).to_le_bytes());
    forged.extend_from_slice(&0x4E4F_534A_u32.to_le_bytes());
    forged.extend_from_slice(&padded_json);
    forged.extend_from_slice(&12_u32.to_le_bytes());
    forged.extend_from_slice(&0x004E_4942_u32.to_le_bytes());
    forged.extend_from_slice(&[0_u8; 12]);
    assert!(Scene3d::from_glb_bytes(&forged).is_err());
}

pub fn bvh_sah_split_and_watertight_raycast() {
    // Build an 8x8 grid (128 triangles) on z = 0 spanning [-4, 4] x [-4, 4] so
    // the SAH builder exercises multi-level internal node splits.
    let cols = 8_u32;
    let rows = 8_u32;
    let mut vertices = Vec::new();
    let mut indices = Vec::new();
    for y in 0..=rows {
        for x in 0..=cols {
            let u = x as f32 / cols as f32;
            let v = y as f32 / rows as f32;
            let px = -4.0 + u * 8.0;
            let py = -4.0 + v * 8.0;
            vertices.push(Vertex3d {
                position: [px, py, 0.0],
                normal: [0.0, 0.0, 1.0],
                tangent: [1.0, 0.0, 0.0, 1.0],
                uv: [u, v],
            });
        }
    }
    let stride = cols + 1;
    for y in 0..rows {
        for x in 0..cols {
            let i0 = y * stride + x;
            let i1 = i0 + 1;
            let i2 = i0 + stride;
            let i3 = i2 + 1;
            indices.extend_from_slice(&[i0, i1, i3, i0, i3, i2]);
        }
    }
    let grid = Mesh3d::try_new(vertices, indices).expect("valid 128-triangle grid");
    assert!(
        grid.bvh().node_count() > 3,
        "128 triangles split across multiple SAH BVH nodes"
    );

    let ray = Ray3d::new([1.5, -2.0, 5.0], [0.0, 0.0, -1.0]).expect("valid downward ray");
    let hit = grid
        .raycast(ray, false)
        .expect("downward ray hits the z = 0 grid");
    assert!((hit.distance - 5.0).abs() < 1e-9);
    let hit_pt = ray.at(hit.distance);
    assert!((hit_pt[0] - 1.5).abs() < 1e-6);
    assert!((hit_pt[1] - -2.0).abs() < 1e-6);
    assert!((hit.uv[0] - (1.5 + 4.0) / 8.0).abs() < 1e-5);
    assert!((hit.uv[1] - (-2.0 + 4.0) / 8.0).abs() < 1e-5);

    let miss_ray = Ray3d::new([6.0, 0.0, 5.0], [0.0, 0.0, -1.0]).expect("valid miss ray");
    assert!(
        grid.raycast(miss_ray, false).is_none(),
        "ray outside [-4, 4] misses"
    );
}

pub fn spatial_draw_ops_bounds_finiteness_and_fingerprint() {
    let viewport = Rect::from_xywh(12.0, 24.0, 160.0, 120.0);
    let scene_a = Scene3d::new(Camera3d::default()).with_instance(MeshInstance3d::new(
        Mesh3d::cube(1.0),
        PbrMaterial::from_color(Color::rgb(220, 60, 40), 0.5),
        Matrix4::IDENTITY,
    ));
    let scene_b = Scene3d::new(Camera3d::default()).with_instance(MeshInstance3d::new(
        Mesh3d::cube(1.0),
        PbrMaterial::from_color(Color::rgb(40, 180, 220), 0.5),
        Matrix4::IDENTITY,
    ));

    let mut canvas_a = Canvas::new();
    canvas_a.translate(10.0, 5.0);
    canvas_a.draw_scene_3d(viewport, scene_a.clone());
    let list_a = canvas_a.finish();
    assert_eq!(list_a.len(), 1);
    assert_eq!(
        list_a.bounds(),
        Some(Rect::from_xywh(22.0, 29.0, 160.0, 120.0))
    );

    let mut canvas_b = Canvas::new();
    canvas_b.translate(10.0, 5.0);
    canvas_b.draw_scene_3d(viewport, scene_b);
    let list_b = canvas_b.finish();
    assert_ne!(
        list_a.fingerprint(),
        list_b.fingerprint(),
        "scene change updates DisplayList fingerprint"
    );

    // Non-finite viewport bounds are refused without recording an op.
    let mut bad_canvas = Canvas::new();
    bad_canvas.draw_scene_3d(Rect::from_xywh(f64::NAN, 0.0, 100.0, 100.0), scene_a);
    assert!(bad_canvas.finish().is_empty());

    // SpatialScene2d raycast and fingerprint sensitivity.
    let mut card_canvas = Canvas::new();
    card_canvas.draw_rect(
        Rect::from_xywh(0.0, 0.0, 80.0, 60.0),
        &Paint::fill(Color::WHITE),
    );
    let card_pic = std::sync::Arc::new(card_canvas.finish());

    let spatial_1 = SpatialScene2d::new().with_card(ProjectedCard2d::from_picture(
        std::sync::Arc::clone(&card_pic),
        80.0,
        60.0,
        Matrix4::IDENTITY,
    ));
    let hit = spatial_1
        .raycast(
            Point::new(100.0, 100.0),
            Rect::from_xywh(0.0, 0.0, 200.0, 200.0),
        )
        .expect("viewport center hits the centered identity-projected card");
    assert_eq!(hit.card_index, 0);
    assert!((hit.local_point.x - 40.0).abs() < 1e-2);
    assert!((hit.local_point.y - 30.0).abs() < 1e-2);

    let spatial_2 = spatial_1.clone().with_wboit(false);

    let mut c1 = Canvas::new();
    c1.draw_spatial_2d(Rect::from_xywh(0.0, 0.0, 200.0, 200.0), spatial_1);
    let l1 = c1.finish();

    let mut c2 = Canvas::new();
    c2.draw_spatial_2d(Rect::from_xywh(0.0, 0.0, 200.0, 200.0), spatial_2);
    let l2 = c2.finish();
    assert_ne!(l1.fingerprint(), l2.fingerprint());
}
