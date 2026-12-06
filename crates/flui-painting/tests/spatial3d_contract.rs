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
    let source_mat = PbrMaterial::from_color(Color::rgb(204, 102, 51), 0.4).metallic(0.25);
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

    // Reject diamond DAG / re-visited node ("billion laughs" exponential traversal).
    let dag_json = br#"{"asset":{"version":"2.0"},"scenes":[{"nodes":[0]}],"nodes":[{"children":[1,1]},{"mesh":0}],"buffers":[{"byteLength":36}],"bufferViews":[{"buffer":0,"byteOffset":0,"byteLength":36}],"accessors":[{"bufferView":0,"componentType":5126,"count":3,"type":"VEC3"}],"meshes":[{"primitives":[{"attributes":{"POSITION":0}}]}]}"#;
    let mut dag_padded = dag_json.to_vec();
    while !dag_padded.len().is_multiple_of(4) {
        dag_padded.push(b' ');
    }
    let mut tri_bin = Vec::with_capacity(36);
    for c in [0.0_f32, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0] {
        tri_bin.extend_from_slice(&c.to_le_bytes());
    }
    let dag_total = 12 + 8 + dag_padded.len() + 8 + tri_bin.len();
    let mut dag_glb = Vec::with_capacity(dag_total);
    dag_glb.extend_from_slice(&0x4654_6C67_u32.to_le_bytes());
    dag_glb.extend_from_slice(&2_u32.to_le_bytes());
    dag_glb.extend_from_slice(&(dag_total as u32).to_le_bytes());
    dag_glb.extend_from_slice(&(dag_padded.len() as u32).to_le_bytes());
    dag_glb.extend_from_slice(&0x4E4F_534A_u32.to_le_bytes());
    dag_glb.extend_from_slice(&dag_padded);
    dag_glb.extend_from_slice(&(tri_bin.len() as u32).to_le_bytes());
    dag_glb.extend_from_slice(&0x004E_4942_u32.to_le_bytes());
    dag_glb.extend_from_slice(&tri_bin);
    assert!(matches!(
        Scene3d::from_glb_bytes(&dag_glb),
        Err(GlbError::NodeHierarchyCycle)
    ));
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

    let ray = Ray3d::try_new([1.5, -2.0, 5.0], [0.0, 0.0, -1.0]).expect("valid downward ray");
    let hit = grid
        .raycast(ray, false)
        .expect("downward ray hits the z = 0 grid");
    assert!((hit.distance - 5.0).abs() < 1e-9);
    let hit_pt = ray.at(hit.distance);
    assert!((hit_pt[0] - 1.5).abs() < 1e-6);
    assert!((hit_pt[1] - -2.0).abs() < 1e-6);
    assert!((hit.uv[0] - (1.5 + 4.0) / 8.0).abs() < 1e-5);
    assert!((hit.uv[1] - (-2.0 + 4.0) / 8.0).abs() < 1e-5);

    let miss_ray = Ray3d::try_new([6.0, 0.0, 5.0], [0.0, 0.0, -1.0]).expect("valid miss ray");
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

    // Two freshly constructed identical Scene3d instances compare equal and produce identical fingerprints.
    let fresh_scene_1 = Scene3d::new(Camera3d::default()).with_instance(MeshInstance3d::new(
        Mesh3d::cube(1.0),
        PbrMaterial::from_color(Color::rgb(220, 60, 40), 0.5),
        Matrix4::IDENTITY,
    ));
    let fresh_scene_2 = Scene3d::new(Camera3d::default()).with_instance(MeshInstance3d::new(
        Mesh3d::cube(1.0),
        PbrMaterial::from_color(Color::rgb(220, 60, 40), 0.5),
        Matrix4::IDENTITY,
    ));
    assert_eq!(fresh_scene_1, fresh_scene_2);
    let mut cf1 = Canvas::new();
    cf1.draw_scene_3d(viewport, fresh_scene_1);
    let mut cf2 = Canvas::new();
    cf2.draw_scene_3d(viewport, fresh_scene_2);
    assert_eq!(cf1.finish().fingerprint(), cf2.finish().fingerprint());

    // Degenerate Matrix4 camera/projection constructors never publish NaN/Inf.
    assert!(
        Matrix4::perspective_rh(0.0, 0.0, 1.0, 1.0)
            .m
            .iter()
            .all(|v| v.is_finite())
    );
    assert!(
        Matrix4::orthographic_rh(1.0, 1.0, 2.0, 2.0, 5.0, 5.0)
            .m
            .iter()
            .all(|v| v.is_finite())
    );
    assert!(
        Matrix4::look_at_rh([0.0, 0.0, 0.0], [0.0, 0.0, 0.0], [0.0, 0.0, 0.0])
            .m
            .iter()
            .all(|v| v.is_finite())
    );
}

pub fn security_and_validator_hardening() {
    use flui_painting::paint::{FragmentProgram, Ktx2Error, Ktx2Image};

    use std::fmt::Write as _;

    // 1. Diamond-DAG `.glb` node hierarchy (`0 -> [1, 1] -> [2, 2] ...`) is refused
    //    on first revisit (`NodeHierarchyCycle`) instead of exponentially expanding.
    let mut nodes_json = String::from("[");
    for i in 0..24 {
        if i > 0 {
            nodes_json.push(',');
        }
        if i < 23 {
            let next = i + 1;
            let _ = write!(nodes_json, "{{\"children\":[{next},{next}]}}");
        } else {
            nodes_json.push_str("{\"mesh\":0}");
        }
    }
    nodes_json.push(']');
    let gltf_json = format!(
        "{{\"asset\":{{\"version\":\"2.0\"}},\"scene\":0,\"scenes\":[{{\"nodes\":[0]}}],\"nodes\":{nodes_json},\
         \"meshes\":[{{\"primitives\":[{{\"attributes\":{{\"POSITION\":0}}}}]}}],\
         \"accessors\":[{{\"bufferView\":0,\"componentType\":5126,\"count\":3,\"type\":\"VEC3\"}}],\
         \"bufferViews\":[{{\"buffer\":0,\"byteOffset\":0,\"byteLength\":36}}],\
         \"buffers\":[{{\"byteLength\":36}}]}}"
    );
    let mut json_bytes = gltf_json.into_bytes();
    while !json_bytes.len().is_multiple_of(4) {
        json_bytes.push(b' ');
    }
    let bin_bytes: Vec<u8> = [
        0.0_f32, 0.0, 0.0, //
        1.0, 0.0, 0.0, //
        0.0, 1.0, 0.0,
    ]
    .into_iter()
    .flat_map(f32::to_le_bytes)
    .collect();
    let total_len = (12 + 8 + json_bytes.len() + 8 + bin_bytes.len()) as u32;
    let mut dag_glb = Vec::with_capacity(total_len as usize);
    dag_glb.extend_from_slice(&0x4654_6C67_u32.to_le_bytes());
    dag_glb.extend_from_slice(&2_u32.to_le_bytes());
    dag_glb.extend_from_slice(&total_len.to_le_bytes());
    dag_glb.extend_from_slice(&(json_bytes.len() as u32).to_le_bytes());
    dag_glb.extend_from_slice(&0x4E4F_534A_u32.to_le_bytes());
    dag_glb.extend_from_slice(&json_bytes);
    dag_glb.extend_from_slice(&(bin_bytes.len() as u32).to_le_bytes());
    dag_glb.extend_from_slice(&0x004E_4942_u32.to_le_bytes());
    dag_glb.extend_from_slice(&bin_bytes);
    assert_eq!(
        Scene3d::from_glb_bytes(&dag_glb),
        Err(GlbError::NodeHierarchyCycle)
    );

    // 2. ZLIB decompression bomb in KTX2 (`supercompressionScheme = 2` declaring 16 bytes
    //    uncompressed while the ZLIB stream expands to 64 KiB) is bounded and rejected.
    let bomb_raw = vec![0xAA_u8; 65_536];
    let compressed = yazi::compress(
        &bomb_raw,
        yazi::Format::Zlib,
        yazi::CompressionLevel::BestSpeed,
    )
    .expect("compress synthetic zlib stream");
    let level_offset = 104_usize;
    let mut ktx2 = vec![0_u8; level_offset + compressed.len()];
    ktx2[0..12].copy_from_slice(&[
        0xAB, 0x4B, 0x54, 0x58, 0x20, 0x32, 0x30, 0xBB, 0x0D, 0x0A, 0x1A, 0x0A,
    ]);
    ktx2[12..16].copy_from_slice(&37_u32.to_le_bytes()); // VK_FORMAT_R8G8B8A8_UNORM
    ktx2[16..20].copy_from_slice(&1_u32.to_le_bytes()); // typeSize
    ktx2[20..24].copy_from_slice(&2_u32.to_le_bytes()); // pixelWidth = 2
    ktx2[24..28].copy_from_slice(&2_u32.to_le_bytes()); // pixelHeight = 2
    ktx2[28..32].copy_from_slice(&0_u32.to_le_bytes()); // pixelDepth = 0
    ktx2[32..36].copy_from_slice(&0_u32.to_le_bytes()); // layerCount = 0
    ktx2[36..40].copy_from_slice(&1_u32.to_le_bytes()); // faceCount = 1
    ktx2[40..44].copy_from_slice(&1_u32.to_le_bytes()); // levelCount = 1
    ktx2[44..48].copy_from_slice(&2_u32.to_le_bytes()); // ZLIB supercompression
    ktx2[80..88].copy_from_slice(&(level_offset as u64).to_le_bytes());
    ktx2[88..96].copy_from_slice(&(compressed.len() as u64).to_le_bytes());
    ktx2[96..104].copy_from_slice(&16_u64.to_le_bytes()); // claims 16 bytes uncompressed
    ktx2[level_offset..].copy_from_slice(&compressed);
    assert_eq!(
        Ktx2Image::parse(&ktx2),
        Err(Ktx2Error::CorruptLevel { level: 0 })
    );

    // 3. Lexical WGSL validator rejects comment-split `@ /*x*/ group(0)`, loops, and `discard`
    //    while allowing identifiers inside comments on valid pure fragment bodies.
    for malicious in [
        "@ /* comment */ group(0) @binding(0) var<uniform> u: vec4<f32>; fn flui_fragment(p: vec2<f32>, uv: vec2<f32>) -> vec4<f32> { return u; }",
        "fn flui_fragment(p: vec2<f32>, uv: vec2<f32>) -> vec4<f32> { while (true) {} return vec4<f32>(1.0); }",
        "fn flui_fragment(p: vec2<f32>, uv: vec2<f32>) -> vec4<f32> { for (var i = 0; i < 1000000; i = i + 1) {} return vec4<f32>(1.0); }",
        "fn flui_fragment(p: vec2<f32>, uv: vec2<f32>) -> vec4<f32> { discard; return vec4<f32>(1.0); }",
    ] {
        assert!(
            FragmentProgram::try_new("bad", malicious, 0).is_err(),
            "must reject unsafe WGSL: {malicious}"
        );
    }
    assert!(
        FragmentProgram::try_new(
            "comment_safe",
            "// @group(0) while loop discard inside a comment is harmless\n\
             fn flui_fragment(_p: vec2<f32>, uv: vec2<f32>) -> vec4<f32> { return vec4<f32>(uv, 0.5, 1.0); }",
            0,
        )
        .is_ok()
    );

    // 4. Mirrored (`det < 0`) single-sided mesh instance still raycasts cleanly when its
    //    flipped face faces the camera.
    let quad = Mesh3d::quad(2.0, 2.0);
    let mirrored_scene = Scene3d::new(Camera3d::perspective(
        [0.0, 0.0, 3.0],
        [0.0, 0.0, 0.0],
        45.0_f64.to_radians(),
    ))
    .with_instance(MeshInstance3d::new(
        quad,
        PbrMaterial::default(),
        Matrix4::scaling(1.0, 1.0, -1.0), // det = -1 (Z-mirror): world CCW face points +Z
    ));
    let hit = mirrored_scene
        .raycast(
            Point::new(50.0, 50.0),
            Rect::from_xywh(0.0, 0.0, 100.0, 100.0),
        )
        .expect("mirrored front-facing quad hits");
    assert!(
        hit.world_normal[2] > 0.9,
        "world normal points +Z: {:?}",
        hit.world_normal
    );
}
