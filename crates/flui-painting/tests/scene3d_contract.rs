//! Contract tests for 3D meshes, Khronos `.glb` loading, SAH BVH raycasting,
//! bounded `SurfacePicture` recursion, KTX2/WGSL security hardening, and
//! `DrawOp::Spatial` recording, bounds, finiteness, and fingerprinting.

use std::sync::Arc;

use flui_foundation::geometry::{Matrix4, Point, Rect};
use flui_painting::{
    Canvas,
    paint::Paint,
    scene3d::{
        AlphaMode, Camera3d, Card3d, CardScene3d, DirectionalLight3d, EnvironmentLight3d,
        EnvironmentMap, GlbError, MAX_SURFACE_DEPTH, Mesh3d, MeshInstance3d, PbrMaterial,
        PointLight3d, RadianceSh9, Ray3d, Scene3d, SecondMaps, SpotLight3d, SurfacePicture,
        Vertex3d,
    },
    styling::Color,
};

pub(crate) fn build_glb(json_str: &str, bin_bytes: &[u8]) -> Vec<u8> {
    let mut padded_json = json_str.as_bytes().to_vec();
    while !padded_json.len().is_multiple_of(4) {
        padded_json.push(b' ');
    }
    let mut padded_bin = bin_bytes.to_vec();
    while !padded_bin.len().is_multiple_of(4) {
        padded_bin.push(0);
    }
    let total_len = 12 + 8 + padded_json.len() + 8 + padded_bin.len();
    let mut out = Vec::with_capacity(total_len);
    out.extend_from_slice(&0x4654_6C67_u32.to_le_bytes());
    out.extend_from_slice(&2_u32.to_le_bytes());
    out.extend_from_slice(&(total_len as u32).to_le_bytes());
    out.extend_from_slice(&(padded_json.len() as u32).to_le_bytes());
    out.extend_from_slice(&0x4E4F_534A_u32.to_le_bytes());
    out.extend_from_slice(&padded_json);
    out.extend_from_slice(&(padded_bin.len() as u32).to_le_bytes());
    out.extend_from_slice(&0x004E_4942_u32.to_le_bytes());
    out.extend_from_slice(&padded_bin);
    out
}

#[test]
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

    // Reject out-of-bounds bufferView specifically (`byteOffset + byteLength > bin.len()`,
    // while `accessor.count * 12 == 12 <= byteLength`, so only the `bufferViews` bounds
    // check rejects it).
    let oob_view_json = r#"{"asset":{"version":"2.0"},"buffers":[{"byteLength":12}],"bufferViews":[{"buffer":0,"byteOffset":4,"byteLength":12}],"accessors":[{"bufferView":0,"componentType":5126,"count":1,"type":"VEC3"}],"meshes":[{"primitives":[{"attributes":{"POSITION":0}}]}]}"#;
    assert_eq!(
        Scene3d::from_glb_bytes(&build_glb(oob_view_json, &[0_u8; 12])),
        Err(GlbError::InvalidAccessor)
    );

    // Reject out-of-range triangle index BEFORE `compute_normals_and_tangents` indexes `vertices`!
    let mut oob_idx_bin = Vec::new();
    for c in [0.0_f32, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0] {
        oob_idx_bin.extend_from_slice(&c.to_le_bytes());
    }
    for idx in [0_u32, 1, 99] {
        oob_idx_bin.extend_from_slice(&idx.to_le_bytes());
    }
    let oob_idx_json = r#"{"asset":{"version":"2.0"},"buffers":[{"byteLength":48}],"bufferViews":[{"buffer":0,"byteOffset":0,"byteLength":36},{"buffer":0,"byteOffset":36,"byteLength":12}],"accessors":[{"bufferView":0,"componentType":5126,"count":3,"type":"VEC3"},{"bufferView":1,"componentType":5125,"count":3,"type":"SCALAR"}],"meshes":[{"primitives":[{"attributes":{"POSITION":0},"indices":1}]}]}"#;
    assert_eq!(
        Scene3d::from_glb_bytes(&build_glb(oob_idx_json, &oob_idx_bin)),
        Err(GlbError::InvalidAccessor),
        "out-of-range .glb index must return InvalidAccessor rather than panicking in normal generation"
    );

    // Reject excessive primitive count (`> MAX_GLB_PRIMITIVES = 1024`) before decoding vertices.
    let prim_list = vec![r#"{"attributes":{"POSITION":0}}"#; 1_025].join(",");
    let many_prims_json = format!(
        r#"{{"asset":{{"version":"2.0"}},"buffers":[{{"byteLength":36}}],"bufferViews":[{{"buffer":0,"byteOffset":0,"byteLength":36}}],"accessors":[{{"bufferView":0,"componentType":5126,"count":3,"type":"VEC3"}}],"meshes":[{{"primitives":[{prim_list}]}}]}}"#
    );
    let mut tri_bin = Vec::with_capacity(36);
    for c in [0.0_f32, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0] {
        tri_bin.extend_from_slice(&c.to_le_bytes());
    }
    assert_eq!(
        Scene3d::from_glb_bytes(&build_glb(&many_prims_json, &tri_bin)),
        Err(GlbError::MalformedChunk)
    );
}

#[test]
pub fn bvh_sah_split_and_watertight_raycast() {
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
    assert!(grid.raycast(miss_ray, false).is_none());
}

#[test]
pub fn scene3d_draw_ops_bounds_finiteness_and_fingerprint() {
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
    canvas_a.draw_scene3d(viewport, scene_a.clone());
    let list_a = canvas_a.finish();
    assert_eq!(list_a.len(), 1);
    assert_eq!(
        list_a.bounds(),
        Some(Rect::from_xywh(22.0, 29.0, 160.0, 120.0))
    );

    let mut canvas_b = Canvas::new();
    canvas_b.translate(10.0, 5.0);
    canvas_b.draw_scene3d(viewport, scene_b);
    let list_b = canvas_b.finish();
    assert_ne!(list_a.fingerprint(), list_b.fingerprint());

    let mut bad_canvas = Canvas::new();
    bad_canvas.draw_scene3d(Rect::from_xywh(f64::NAN, 0.0, 100.0, 100.0), scene_a);
    assert!(bad_canvas.finish().is_empty());

    // CardScene3d raycast, fingerprint sensitivity, and SurfacePicture depth seam.
    let mut card_canvas = Canvas::new();
    card_canvas.draw_rect(
        Rect::from_xywh(0.0, 0.0, 80.0, 60.0),
        &Paint::fill(Color::WHITE),
    );
    let card_pic = Arc::new(card_canvas.finish());

    let card_scene_1 = CardScene3d::new().with_card(
        Card3d::try_from_picture(Arc::clone(&card_pic), 80.0, 60.0, Matrix4::IDENTITY)
            .expect("depth 1 surface picture admitted"),
    );
    let hit = card_scene_1
        .raycast(
            Point::new(100.0, 100.0),
            Rect::from_xywh(0.0, 0.0, 200.0, 200.0),
        )
        .expect("viewport center hits the centered identity-projected card");
    assert_eq!(hit.card_index, 0);
    assert!((hit.local_point.x - 40.0).abs() < 1e-2);
    assert!((hit.local_point.y - 30.0).abs() < 1e-2);

    let card_scene_2 = card_scene_1.clone().with_wboit(false);

    let mut c1 = Canvas::new();
    c1.draw_card_scene3d(Rect::from_xywh(0.0, 0.0, 200.0, 200.0), card_scene_1);
    let l1 = c1.finish();

    let mut c2 = Canvas::new();
    c2.draw_card_scene3d(Rect::from_xywh(0.0, 0.0, 200.0, 200.0), card_scene_2);
    let l2 = c2.finish();
    assert_ne!(l1.fingerprint(), l2.fingerprint());
    assert_eq!(l1.surface_depth(), 1);

    // Nesting 2D-in-3D surfaces beyond `MAX_SURFACE_DEPTH` (8) is refused at `SurfacePicture::try_new`.
    let mut nested = Arc::clone(&card_pic);
    for expected_depth in 1..=MAX_SURFACE_DEPTH {
        assert_eq!(nested.surface_depth(), expected_depth - 1);
        let card = Card3d::try_from_picture(nested, 32.0, 32.0, Matrix4::IDENTITY)
            .expect("within MAX_SURFACE_DEPTH");
        let mut outer = Canvas::new();
        outer.draw_card_scene3d(
            Rect::from_xywh(0.0, 0.0, 32.0, 32.0),
            CardScene3d::new().with_card(card),
        );
        nested = Arc::new(outer.finish());
        assert_eq!(nested.surface_depth(), expected_depth);
    }
    assert_eq!(
        SurfacePicture::try_new(nested).map_err(|error| error.depth),
        Err(MAX_SURFACE_DEPTH + 1)
    );

    // Two freshly constructed identical Scene3d instances compare equal and hash identically.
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
    cf1.draw_scene3d(viewport, fresh_scene_1);
    let mut cf2 = Canvas::new();
    cf2.draw_scene3d(viewport, fresh_scene_2);
    assert_eq!(cf1.finish().fingerprint(), cf2.finish().fingerprint());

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

#[test]
pub fn security_and_validator_hardening() {
    use std::fmt::Write as _;

    use flui_foundation::testing::heap::HeapCounts;
    use flui_painting::paint::{FragmentProgram, Ktx2Error, Ktx2Image};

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
    let bin_bytes: Vec<u8> = [0.0_f32, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0]
        .into_iter()
        .flat_map(f32::to_le_bytes)
        .collect();
    assert_eq!(
        Scene3d::from_glb_bytes(&build_glb(&gltf_json, &bin_bytes)),
        Err(GlbError::NodeHierarchyCycle)
    );

    // 2. ZLIB decompression bomb in KTX2 (`supercompressionScheme = 3`, declaring 16 bytes
    //    uncompressed while the ZLIB stream expands to 1 MiB) is bounded at `16` bytes:
    //    `HeapCounts` proves total heap bytes allocated inside `Ktx2Image::parse` stay far
    //    below the 1 MiB payload (`< 64 KiB`, including `yazi::Decoder` window state).
    let bomb_raw = vec![0xAA_u8; 1_048_576];
    let compressed = yazi::compress(
        &bomb_raw,
        yazi::Format::Zlib,
        yazi::CompressionLevel::BestSpeed,
    )
    .expect("compress synthetic 1 MiB zlib stream");
    let level_offset = 104_usize;
    let mut ktx2 = vec![0_u8; level_offset + compressed.len()];
    ktx2[0..12].copy_from_slice(&[
        0xAB, 0x4B, 0x54, 0x58, 0x20, 0x32, 0x30, 0xBB, 0x0D, 0x0A, 0x1A, 0x0A,
    ]);
    ktx2[12..16].copy_from_slice(&37_u32.to_le_bytes()); // VK_FORMAT_R8G8B8A8_UNORM
    ktx2[16..20].copy_from_slice(&1_u32.to_le_bytes()); // typeSize
    ktx2[20..24].copy_from_slice(&2_u32.to_le_bytes()); // pixelWidth = 2
    ktx2[24..28].copy_from_slice(&2_u32.to_le_bytes()); // pixelHeight = 2
    ktx2[36..40].copy_from_slice(&1_u32.to_le_bytes()); // faceCount = 1
    ktx2[40..44].copy_from_slice(&1_u32.to_le_bytes()); // levelCount = 1
    ktx2[44..48].copy_from_slice(&3_u32.to_le_bytes()); // supercompressionScheme = 3 (ZLIB)
    ktx2[80..88].copy_from_slice(&(level_offset as u64).to_le_bytes());
    ktx2[88..96].copy_from_slice(&(compressed.len() as u64).to_le_bytes());
    ktx2[96..104].copy_from_slice(&16_u64.to_le_bytes()); // claims 16 bytes uncompressed
    ktx2[level_offset..].copy_from_slice(&compressed);

    let before_bomb = HeapCounts::now();
    let bomb_res = Ktx2Image::parse(&ktx2);
    let bomb_spent = HeapCounts::now().since(before_bomb);
    assert_eq!(bomb_res, Err(Ktx2Error::CorruptLevel { level: 0 }));
    assert!(
        bomb_spent.allocated_bytes < 131_072,
        "1 MiB ZLIB bomb allocated {} bytes instead of aborting at the 16-byte cap",
        bomb_spent.allocated_bytes
    );

    // 3. Naga AST allow-list validator rejects comment-split `@ /*x*/ group(0)`, unbounded
    //    `loop {}`, `while`, `discard`, and host identifier collisions (`vs_mesh`, `VertexOutput`),
    //    while allowing bounded `for` loops, helper functions, and comments.
    #[cfg(not(target_arch = "wasm32"))]
    {
        for malicious in [
            "@ /* comment */ group(0) @binding(0) var<uniform> u: vec4<f32>; fn flui_fragment(p: vec2<f32>, uv: vec2<f32>) -> vec4<f32> { return u; }",
            "fn flui_fragment(p: vec2<f32>, uv: vec2<f32>) -> vec4<f32> { while (true) {} return vec4<f32>(1.0); }",
            "fn flui_fragment(p: vec2<f32>, uv: vec2<f32>) -> vec4<f32> { loop { break; } return vec4<f32>(1.0); }",
            "fn flui_fragment(p: vec2<f32>, uv: vec2<f32>) -> vec4<f32> { discard; return vec4<f32>(1.0); }",
            "fn vs_mesh() {} fn flui_fragment(p: vec2<f32>, uv: vec2<f32>) -> vec4<f32> { return vec4<f32>(uv, 0.0, 1.0); }",
            "struct VertexOutput { x: f32 } fn flui_fragment(p: vec2<f32>, uv: vec2<f32>) -> vec4<f32> { return vec4<f32>(uv, 0.0, 1.0); }",
        ] {
            assert!(
                FragmentProgram::try_new("bad", malicious, 0).is_err(),
                "must reject unsafe WGSL: {malicious}"
            );
        }
        assert!(
            FragmentProgram::try_new(
                "for_and_helper_safe",
                "// @group(0) while loop discard inside a comment is harmless\n\
                 fn helper(v: f32) -> f32 { return v * 0.5; }\n\
                 fn flui_fragment(_p: vec2<f32>, uv: vec2<f32>) -> vec4<f32> {\n\
                     var acc: f32 = 0.0;\n\
                     for (var i: i32 = 0; i < 4; i = i + 1) { acc = acc + helper(uv.x); }\n\
                     return vec4<f32>(acc, uv.y, 0.5, 1.0);\n\
                 }",
                0,
            )
            .is_ok(),
            "bounded `for` loop and pure helper function must be accepted by Naga AST allow-list"
        );
    }

    // 4. A mirrored (`det < 0`) single-sided mesh is hit from its front, which stays the outside
    //    (glTF 2.0, a node whose determinant is negative).
    let quad = Mesh3d::quad(2.0, 2.0);
    let mirrored_scene = Scene3d::new(Camera3d::perspective(
        [0.0, 0.0, 3.0],
        [0.0, 0.0, 0.0],
        45.0_f64.to_radians(),
    ))
    .with_instance(MeshInstance3d::new(
        quad,
        PbrMaterial::default(),
        Matrix4::scaling(-1.0, 1.0, 1.0),
    ));
    let hit = mirrored_scene
        .raycast(
            Point::new(50.0, 50.0),
            Rect::from_xywh(0.0, 0.0, 100.0, 100.0),
        )
        .expect("mirrored front-facing quad hits");
    assert!(hit.world_normal[2] > 0.9);
}

/// A ray answers every instance it meets once, the nearest first whatever their order in the
/// scene, and the nearest alone is `raycast`'s; one beside the ray or behind its face is no hit.
#[test]
pub fn a_ray_answers_every_instance_nearest_first() {
    let quad =
        |transform| MeshInstance3d::new(Mesh3d::quad(1.0, 1.0), PbrMaterial::default(), transform);
    let scene = Scene3d::new(Camera3d::perspective(
        [0.0, 0.0, 4.0],
        [0.0, 0.0, 0.0],
        45.0_f64.to_radians(),
    ))
    .with_instance(quad(Matrix4::translation(0.0, 0.0, -1.0)))
    .with_instance(quad(Matrix4::translation(0.0, 0.0, 1.0)))
    .with_instance(quad(Matrix4::translation(3.0, 0.0, 0.0)))
    .with_instance(quad(Matrix4::rotation_y(std::f64::consts::PI)))
    .with_instance(quad(Matrix4::IDENTITY));
    let viewport = Rect::from_xywh(0.0, 0.0, 100.0, 100.0);
    let middle = Point::new(50.0, 50.0);
    let hits = scene.raycast_all(middle, viewport);
    let order: Vec<usize> = hits.iter().map(|hit| hit.instance_index).collect();
    assert_eq!(order, [1, 4, 0]);
    assert_eq!(scene.raycast(middle, viewport), hits.first().copied());
    assert_eq!(
        scene.raycast_all(Point::new(1.0, 1.0), viewport),
        Vec::new()
    );
}

/// Every mesh the crate makes faces outwards: its triangles wind counter-clockwise about their
/// normals, so none is culled for its far side, and across each the tangent follows `u` and the
/// bitangent goes against `v`, so a picture on it is not mirrored.
///
/// Red-check: let `u` run the other way about the sphere, which then shows its inside.
/// ```diff
/// src/scene3d/mesh.rs
/// -                let nz = -sin_phi * sin_theta;
/// -                let tangent = [-sin_theta, 0.0, -cos_theta, 1.0];
/// +                let nz = sin_phi * sin_theta;
/// +                let tangent = [-sin_theta, 0.0, cos_theta, 1.0];
/// ```
#[test]
pub fn the_made_meshes_face_outwards_and_carry_pictures_unmirrored() {
    let sub = |to: [f32; 3], from: [f32; 3]| -> [f32; 3] {
        std::array::from_fn(|axis| to[axis] - from[axis])
    };
    let dot = |a: [f32; 3], b: [f32; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    let cross = |a: [f32; 3], b: [f32; 3]| {
        [
            a[1] * b[2] - a[2] * b[1],
            a[2] * b[0] - a[0] * b[2],
            a[0] * b[1] - a[1] * b[0],
        ]
    };
    for (name, mesh) in [
        ("quad", Mesh3d::quad(2.0, 1.0)),
        ("cube", Mesh3d::cube(1.0)),
        ("sphere", Mesh3d::uv_sphere(1.0, 24, 12)),
    ] {
        for triangle in mesh.indices().as_chunks::<3>().0 {
            let [first, second, third] = triangle.map(|index| mesh.vertices()[index as usize]);
            let (along, up) = (
                sub(second.position, first.position),
                sub(third.position, first.position),
            );
            let facing = cross(along, up);
            for vertex in [first, second, third] {
                assert!(dot(facing, vertex.normal) > 0.0, "{name} {triangle:?}");
            }
            let [u1, v1] = [second.uv[0] - first.uv[0], second.uv[1] - first.uv[1]];
            let [u2, v2] = [third.uv[0] - first.uv[0], third.uv[1] - first.uv[1]];
            let area = u1 * v2 - u2 * v1;
            let toward_u: [f32; 3] =
                std::array::from_fn(|axis| (along[axis] * v2 - up[axis] * v1) / area);
            let toward_v: [f32; 3] =
                std::array::from_fn(|axis| (up[axis] * u1 - along[axis] * u2) / area);
            let [x, y, z, side] = first.tangent;
            let bitangent = cross(first.normal, [x, y, z]).map(|axis| axis * side);
            assert!(dot(toward_u, [x, y, z]) > 0.0, "{name} {triangle:?}");
            assert!(dot(toward_v, bitangent) < 0.0, "{name} {triangle:?}");
        }
    }
}

/// A scene's punctual lights and environment radiance reach its equality and
/// its display list's fingerprint, field by field, so a retained frame never
/// shows the lighting of the scene before; an invalid light makes the scene
/// non-finite.
#[test]
pub fn punctual_lights_and_radiance_reach_equality_and_fingerprint() {
    let viewport = Rect::from_xywh(0.0, 0.0, 100.0, 100.0);
    let fingerprint = |scene: &Scene3d| {
        let mut canvas = Canvas::new();
        canvas.draw_scene3d(viewport, scene.clone());
        canvas.finish().fingerprint()
    };
    let base = || Scene3d::new(Camera3d::default());
    let point = PointLight3d::new([0.0, 1.0, 0.0], [1.0; 3], 2.0);
    let spot = SpotLight3d::new([0.0, 1.0, 0.0], [0.0, -1.0, 0.0], [1.0; 3], 2.0);
    let mut coefficients = [[0.0_f32; 3]; 9];
    coefficients[3] = [0.5; 3];
    let variants = [
        base(),
        base().punctual_light(point),
        base().punctual_light(point.range(3.0)),
        base().punctual_light(PointLight3d::new([0.0, 2.0, 0.0], [1.0; 3], 2.0)),
        base().punctual_light(spot),
        base().punctual_light(spot.cone(0.1, 0.5)),
        base().punctual_light(spot).punctual_light(point),
        base().punctual_light(point.shadows(true)),
        base().punctual_light(spot.shadows(true)),
        base().with_environment(EnvironmentLight3d::from_radiance(
            RadianceSh9::new(coefficients),
            1.0,
        )),
    ];
    for (i, a) in variants.iter().enumerate() {
        assert!(a.is_finite(), "variant {i} is finite");
        for (j, b) in variants.iter().enumerate().skip(i + 1) {
            assert_ne!(a, b, "variants {i} and {j} differ");
            assert_ne!(
                fingerprint(a),
                fingerprint(b),
                "variants {i} and {j} fingerprint apart"
            );
        }
    }
    let rebuilt = base().punctual_light(spot).punctual_light(point);
    assert_eq!(rebuilt, variants[6]);
    assert_eq!(fingerprint(&rebuilt), fingerprint(&variants[6]));

    for invalid in [
        base().punctual_light(PointLight3d::new([f32::NAN, 0.0, 0.0], [1.0; 3], 1.0)),
        base().punctual_light(point.range(0.0)),
        base().punctual_light(spot.cone(0.5, 0.4)),
        base().punctual_light(SpotLight3d::new([0.0; 3], [0.0; 3], [1.0; 3], 1.0)),
        base().with_environment(EnvironmentLight3d::from_radiance(
            RadianceSh9::new([[f32::INFINITY; 3]; 9]),
            1.0,
        )),
    ] {
        assert!(!invalid.is_finite(), "{invalid:?} is not finite");
    }
}

/// Two scenes built apart from one mesh and one image hash alike and compare equal; a
/// scene that differs in any one value `PartialEq` compares, of its camera, lights,
/// materials, meshes or transforms, hashes apart from every other; and a builder
/// applied to a clone whose hash was computed hashes its new content, not the kept one.
#[test]
pub fn content_hash_follows_equality_and_every_builder() {
    use flui_foundation::geometry::Size;
    use flui_painting::{
        paint::Image,
        scene3d::{LayerSurface, MaterialMap, MeshSurfaceId, Projection3d, TextureWrap},
    };

    let mesh = Mesh3d::quad(1.0, 1.0);
    let image = Image::from_rgba8(1, 1, vec![255, 0, 0, 255]);
    let other_image = Image::from_rgba8(1, 1, vec![255, 0, 0, 255]);
    let light = DirectionalLight3d::new([0.0, -1.0, 0.0], [1.0; 3], 1.0);
    let material = || PbrMaterial::from_color(Color::RED, 0.5).base_color_image(image.clone());
    let instance = |mesh: &Mesh3d, material: PbrMaterial| {
        MeshInstance3d::new(mesh.clone(), material, Matrix4::IDENTITY)
    };
    let with_camera = |camera: Camera3d| {
        Scene3d::new(camera)
            .with_lights(vec![light])
            .with_instance(instance(&mesh, material()))
    };
    let build = || with_camera(Camera3d::default());
    let (first, rebuilt) = (build(), build());
    assert_ne!(first.id(), rebuilt.id(), "each build takes an identity");
    assert_eq!(first, rebuilt);
    assert_eq!(first.content_hash(), rebuilt.content_hash());

    let camera = Camera3d::default();
    let perspective = |fov_y_radians: f64, z_near: f64, z_far: f64| {
        with_camera(camera.with_projection(Projection3d::Perspective {
            fov_y_radians,
            z_near,
            z_far,
        }))
    };
    let orthographic = |half_height: f64, z_near: f64, z_far: f64| {
        with_camera(camera.with_projection(Projection3d::Orthographic {
            half_height,
            z_near,
            z_far,
        }))
    };
    let with_light = |change: fn(&mut DirectionalLight3d)| {
        let mut changed = light;
        change(&mut changed);
        first.clone().with_lights(vec![changed])
    };
    let with_material = |change: &dyn Fn(PbrMaterial) -> PbrMaterial| {
        Scene3d::new(Camera3d::default())
            .with_lights(vec![light])
            .with_instance(instance(&mesh, change(material())))
    };
    // One radiance, so the scenes differ in what they reflect alone.
    let reflecting = |halves: [u8; 8]| {
        let map = EnvironmentMap::try_from_equirect(&Image::from_rgba8(2, 1, halves.to_vec()))
            .expect("two pixels are a panorama");
        let mut light = EnvironmentLight3d::from_map(map, 0.75);
        light.radiance = EnvironmentLight3d::default().radiance;
        light
    };
    let mut variants = vec![
        (
            "camera eye",
            first.clone().with_camera(camera.with_eye([0.0, 0.0, 5.0])),
        ),
        (
            "camera target",
            first
                .clone()
                .with_camera(camera.with_target([0.0, 1.0, 0.0])),
        ),
        (
            "camera up",
            first.clone().with_camera(camera.with_up([1.0, 0.0, 0.0])),
        ),
        ("perspective field of view", perspective(0.5, 0.05, 200.0)),
        ("perspective near plane", perspective(0.785, 0.5, 200.0)),
        ("perspective far plane", perspective(0.785, 0.05, 50.0)),
        ("orthographic", orthographic(1.0, 0.05, 200.0)),
        ("orthographic half height", orthographic(2.0, 0.05, 200.0)),
        ("orthographic near plane", orthographic(1.0, 0.5, 200.0)),
        ("orthographic far plane", orthographic(1.0, 0.05, 50.0)),
        ("clear colour", first.clone().with_clear_color(Color::BLUE)),
        ("samples", first.clone().with_msaa_samples(1)),
        (
            "light direction",
            with_light(|light| light.direction = [1.0, 0.0, 0.0]),
        ),
        (
            "light colour",
            with_light(|light| light.color = [1.0, 0.0, 0.0]),
        ),
        ("light intensity", with_light(|light| light.intensity = 2.0)),
        (
            "light shadows",
            with_light(|light| light.casts_shadows = !light.casts_shadows),
        ),
        ("no light", first.clone().with_lights(Vec::new())),
        (
            "point light",
            first
                .clone()
                .punctual_light(PointLight3d::new([0.0, 1.0, 0.0], [1.0; 3], 2.0)),
        ),
        (
            "spot light",
            first.clone().punctual_light(SpotLight3d::new(
                [0.0, 1.0, 0.0],
                [0.0, -1.0, 0.0],
                [1.0; 3],
                2.0,
            )),
        ),
        (
            "spot light cone",
            first.clone().punctual_light(
                SpotLight3d::new([0.0, 1.0, 0.0], [0.0, -1.0, 0.0], [1.0; 3], 2.0).cone(0.1, 0.5),
            ),
        ),
        (
            "environment",
            first
                .clone()
                .with_environment(EnvironmentLight3d::new([1.0; 3], [0.0; 3], 0.5)),
        ),
        (
            "environment reflection",
            first
                .clone()
                .with_environment(reflecting([255, 0, 0, 255, 0, 0, 255, 255])),
        ),
        (
            "environment reflection turned round",
            first
                .clone()
                .with_environment(reflecting([0, 0, 255, 255, 255, 0, 0, 255])),
        ),
        (
            "base colour",
            with_material(&|mut m| {
                m.base_color = [0.0, 0.0, 1.0, 1.0];
                m
            }),
        ),
        ("metallic", with_material(&|m| m.metallic(1.0))),
        ("roughness", with_material(&|m| m.roughness(0.9))),
        ("emissive", with_material(&|m| m.emissive([1.0, 0.0, 0.0]))),
        (
            "base colour image",
            with_material(&|m| m.base_color_image(other_image.clone())),
        ),
        (
            "surface size",
            with_material(&|mut m| {
                m.surface_size = (64, 64);
                m
            }),
        ),
        (
            "metallic-roughness map",
            with_material(&|m| m.metallic_roughness_map(image.clone())),
        ),
        (
            "normal map",
            with_material(&|m| m.normal_map(image.clone())),
        ),
        ("normal map scale", with_material(&|m| m.normal_scale(0.5))),
        (
            "emissive map",
            with_material(&|m| m.emissive_map(image.clone())),
        ),
        (
            "occlusion map",
            with_material(&|m| m.occlusion_map(image.clone())),
        ),
        (
            "occlusion strength",
            with_material(&|m| m.occlusion_strength(0.5)),
        ),
        (
            "alpha mode",
            with_material(&|mut m| {
                m.alpha_mode = AlphaMode::Blend;
                m
            }),
        ),
        (
            "wrap",
            with_material(&|m| m.wrap(TextureWrap::Clamp, TextureWrap::Repeat)),
        ),
        (
            "wrap along the other axis",
            with_material(&|m| m.wrap(TextureWrap::Repeat, TextureWrap::Clamp)),
        ),
        ("pixelated", with_material(&|m| m.pixelated(true))),
        (
            "second coordinates",
            with_material(&|m| m.at_second_uvs([MaterialMap::Normal])),
        ),
        (
            "second coordinates' sides",
            with_material(&|m| {
                let ends = SecondMaps::default().wrap(TextureWrap::Clamp, TextureWrap::Clamp);
                m.at_second_uvs(ends)
            }),
        ),
        (
            "unlit",
            with_material(&|mut m| {
                m.unlit = true;
                m
            }),
        ),
        (
            "double sided",
            with_material(&|mut m| {
                m.double_sided = true;
                m
            }),
        ),
        (
            "mesh",
            Scene3d::new(Camera3d::default())
                .with_lights(vec![light])
                .with_instance(instance(&Mesh3d::cube(1.0), material())),
        ),
        (
            "transform",
            Scene3d::new(Camera3d::default())
                .with_lights(vec![light])
                .with_instance(MeshInstance3d::new(
                    mesh.clone(),
                    material(),
                    Matrix4::translation(0.0, 0.5, 0.0),
                )),
        ),
        (
            "second instance",
            first.clone().with_instance(instance(&mesh, material())),
        ),
    ];
    variants.push(("first", first.clone()));
    let fingerprint = |scene: &Scene3d| {
        let mut canvas = Canvas::new();
        canvas.draw_scene3d(Rect::from_xywh(0.0, 0.0, 100.0, 100.0), scene.clone());
        canvas.finish().fingerprint()
    };
    let lit = |lit: bool| with_material(&|material| material.unlit(!lit));
    assert_ne!(
        fingerprint(&lit(true)),
        fingerprint(&lit(false)),
        "a list is recorded again as its surface leaves the light"
    );
    let read_otherwise = [
        material().pixelated(true),
        material().at_second_uvs([MaterialMap::Occlusion]),
        material().wrap(TextureWrap::Clamp, TextureWrap::Repeat),
    ];
    for read in read_otherwise {
        let read = with_material(&|_| read.clone());
        assert_ne!(
            fingerprint(&read),
            fingerprint(&lit(true)),
            "a list is recorded again as its textures are read otherwise"
        );
    }
    for (index, (label, variant)) in variants.iter().enumerate() {
        for (other_label, other) in &variants[index + 1..] {
            assert_ne!(variant, other, "{label} differs from {other_label}");
            assert_ne!(
                variant.content_hash(),
                other.content_hash(),
                "{label} hashes apart from {other_label}"
            );
        }
    }

    // A clone carries its computed hash: each builder hashes the clone's new content.
    let hashed = first.clone();
    assert_eq!(hashed.content_hash(), first.content_hash());
    let added = instance(&Mesh3d::cube(1.0), material());
    assert_eq!(
        hashed.clone().with_instance(added.clone()).content_hash(),
        build().with_instance(added).content_hash(),
        "an instance added to a hashed clone"
    );
    let surface = LayerSurface::new(MeshSurfaceId::mint(), Size::new(4.0, 4.0));
    let shown = hashed.with_layer_surface(0, surface);
    assert_ne!(shown.content_hash(), first.content_hash());
    assert_eq!(
        shown.content_hash(),
        build().with_layer_surface(0, surface).content_hash(),
        "a layer surface shown by a hashed clone"
    );
}

/// A `.glb` of one triangle in the `z = 0` plane facing `+z`, with `uvs` for its corners and
/// `material` (a JSON object) unless that is `None`.
fn triangle_glb(uvs: [[f32; 2]; 3], material: Option<&str>) -> Vec<u8> {
    let positions = [[-1.0_f32, -1.0, 0.0], [1.0, -1.0, 0.0], [1.0, 1.0, 0.0]];
    let normals = [[0.0_f32, 0.0, 1.0]; 3];
    let bin: Vec<u8> = positions
        .iter()
        .chain(&normals)
        .flatten()
        .chain(uvs.iter().flatten())
        .flat_map(|value| value.to_le_bytes())
        .collect();
    let (materials, used) = material.map_or_default(|material| {
        (
            format!(r#""materials":[{material}],"#),
            r#","material":0"#.to_owned(),
        )
    });
    let json = format!(
        r#"{{"asset":{{"version":"2.0"}},"scene":0,"scenes":[{{"nodes":[0]}}],"nodes":[{{"mesh":0}}],{materials}
        "meshes":[{{"primitives":[{{"attributes":{{"POSITION":0,"NORMAL":1,"TEXCOORD_0":2}}{used}}}]}}],
        "buffers":[{{"byteLength":96}}],
        "bufferViews":[{{"buffer":0,"byteOffset":0,"byteLength":36}},{{"buffer":0,"byteOffset":36,"byteLength":36}},{{"buffer":0,"byteOffset":72,"byteLength":24}}],
        "accessors":[{{"bufferView":0,"componentType":5126,"count":3,"type":"VEC3"}},{{"bufferView":1,"componentType":5126,"count":3,"type":"VEC3"}},{{"bufferView":2,"componentType":5126,"count":3,"type":"VEC2"}}]}}"#
    );
    build_glb(&json, &bin)
}

/// The mapping of an upright picture: `u` grows to the right, `v` down.
const UPRIGHT: [[f32; 2]; 3] = [[0.0, 1.0], [1.0, 1.0], [1.0, 0.0]];

/// glTF 2.0 gives a factor a material leaves out the value 1, and so a primitive that names no
/// material; an exporter leaves out what equals the default.
#[test]
pub fn a_glb_material_takes_gltfs_defaults() {
    for (case, material, metallic, roughness) in [
        ("no material", None, 1.0, 1.0),
        ("an empty one", Some("{}"), 1.0, 1.0),
        (
            "a colour alone",
            Some(r#"{"pbrMetallicRoughness":{"baseColorFactor":[1,1,1,1]}}"#),
            1.0,
            1.0,
        ),
        (
            "both factors",
            Some(r#"{"pbrMetallicRoughness":{"metallicFactor":0,"roughnessFactor":0.5}}"#),
            0.0,
            0.5,
        ),
    ] {
        let scene = Scene3d::from_glb_bytes(&triangle_glb(UPRIGHT, material)).expect(case);
        let material = &scene.instances()[0].material;
        assert_eq!(
            (material.metallic, material.roughness),
            (metallic, roughness),
            "{case}"
        );
    }
}

/// `baseColorFactor` is linear and [`PbrMaterial::base_color`] sRGB, which the shader decodes: a
/// loaded factor of a half is shaded as a half, and an encoded colour is the one another viewer
/// shows.
#[test]
pub fn a_glb_base_color_factor_is_linear() {
    let near = |actual: &[f32], expected: &[f32]| {
        actual.len() == expected.len()
            && actual
                .iter()
                .zip(expected)
                .all(|(a, e)| (a - e).abs() < 1e-3)
    };
    let half = r#"{"pbrMetallicRoughness":{"baseColorFactor":[0.5,0.5,0.5,0.25]}}"#;
    let scene = Scene3d::from_glb_bytes(&triangle_glb(UPRIGHT, Some(half))).expect("parses");
    let loaded = scene.instances()[0].material.base_color;
    assert!(near(&loaded, &[0.7354, 0.7354, 0.7354, 0.25]), "{loaded:?}");

    let color = PbrMaterial::from_color(Color::rgb(204, 102, 51), 0.4);
    let bytes = Scene3d::encode_single_mesh_glb(&Mesh3d::quad(1.0, 1.0), &color, Matrix4::IDENTITY);
    let text = String::from_utf8_lossy(&bytes);
    let (_, factor) = text.split_once("\"baseColorFactor\":[").expect("a factor");
    let (factor, _) = factor.split_once(']').expect("a closed list");
    let written: Vec<f32> = factor
        .split(',')
        .map(|value| value.parse().expect("a number"))
        .collect();
    assert!(
        near(&written, &[0.6038, 0.1329, 0.0331, 1.0]),
        "{written:?}"
    );

    let back = Scene3d::from_glb_bytes(&bytes).expect("parses");
    let back = back.instances()[0].material.base_color;
    assert!(near(&back, &color.base_color), "{back:?}");
}

/// A primitive without tangents gets them with the handedness of its mapping, so that
/// `cross(n, t) * w` points up the picture whether the mapping is mirrored or not.
#[test]
pub fn a_generated_tangent_knows_a_mirrored_mapping() {
    for (case, uvs, tangent) in [
        ("upright", UPRIGHT, [1.0, 0.0, 0.0, 1.0]),
        (
            "mirrored across",
            [[1.0, 1.0], [0.0, 1.0], [0.0, 0.0]],
            [-1.0, 0.0, 0.0, -1.0],
        ),
        (
            "upside down",
            [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0]],
            [1.0, 0.0, 0.0, -1.0],
        ),
        (
            "turned half round",
            [[1.0, 0.0], [0.0, 0.0], [0.0, 1.0]],
            [-1.0, 0.0, 0.0, 1.0],
        ),
    ] {
        let mesh = Mesh3d::from_glb_bytes(&triangle_glb(uvs, None)).expect(case);
        for vertex in mesh.vertices() {
            assert_eq!(vertex.tangent, tangent, "{case}");
        }
    }
}

/// A frame is drawn again when nothing but the cutoff of a material changes, or how its alpha is
/// read, and a cutoff that is no number is refused as any such factor is.
///
/// Red-check: the cutoff left out of what a frame is compared by
/// ```diff
/// src/display_list/fingerprint.rs
/// -                self.f32(*cutoff);
/// +                _ = cutoff;
/// ```
///
/// Red-check: the cutoff left out of what a kept image is compared by
/// ```diff
/// src/scene3d/scene.rs
/// -            self.f32(cutoff);
/// +            _ = cutoff;
/// ```
///
/// Red-check: any cutoff taken
/// ```diff
/// src/scene3d/scene.rs
/// -            && !matches!(self.alpha_mode, AlphaMode::Cutout { cutoff } if !cutoff.is_finite())
/// +            && !matches!(self.alpha_mode, AlphaMode::Cutout { cutoff } if cutoff.is_infinite())
/// ```
#[test]
fn a_cutoff_is_part_of_what_a_material_is() {
    let mesh = Mesh3d::quad(1.0, 1.0);
    let modes = [
        AlphaMode::Painted,
        AlphaMode::Opaque,
        AlphaMode::Blend,
        AlphaMode::Cutout { cutoff: 0.5 },
        AlphaMode::Cutout { cutoff: 0.75 },
    ];
    let prints = modes.map(|mode| {
        let material = PbrMaterial::default().alpha_mode(mode);
        let scene = Scene3d::new(Camera3d::default()).with_instance(MeshInstance3d::new(
            mesh.clone(),
            material,
            Matrix4::IDENTITY,
        ));
        let mut canvas = Canvas::new();
        let content = scene.content_hash();
        canvas.draw_scene3d(Rect::from_xywh(0.0, 0.0, 10.0, 10.0), scene);
        (canvas.finish().fingerprint(), content)
    });
    for (index, (print, content)) in prints.iter().enumerate() {
        let mut before = prints[..index].iter();
        assert!(
            before.all(|(other, hash)| other != print && hash != content),
            "{:?}",
            modes[index]
        );
    }
    let cutoff = |cutoff| PbrMaterial::default().alpha_mode(AlphaMode::Cutout { cutoff });
    assert!(cutoff(0.5).is_finite());
    assert!(!cutoff(f32::NAN).is_finite());
}
