//! GPU readback and resource tests for `etagere` atlas slot reclamation,
//! low-occupancy live-entry preservation, and single-segment 9-patch / sprite batching.

use flui_foundation::geometry::{Matrix4, Rect};
use flui_layer::SceneBuilder;
use flui_painting::{
    Canvas,
    paint::{BlendMode, Image},
};

use crate::{painter::FramePainter, resources::texture_cache::TextureKey};

fn pixel_at(bytes: &[u8], width: u32, x: u32, y: u32) -> [u8; 4] {
    let idx = ((y * width + x) * 4) as usize;
    [bytes[idx], bytes[idx + 1], bytes[idx + 2], bytes[idx + 3]]
}

#[test]
fn etagere_atlas_reclaims_slots_preserves_sub_permille_entries_and_batches_sprites() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };

    let icon_red = Image::from_rgba8(16, 16, [255u8, 0, 0, 255].repeat(16 * 16));
    let icon_green = Image::from_rgba8(16, 16, [0u8, 255, 0, 255].repeat(16 * 16));
    let icon_blue = Image::from_rgba8(16, 16, [0u8, 0, 255, 255].repeat(16 * 16));

    let mut nine_data = vec![0u8; 12 * 12 * 4];
    for y in 0..12u32 {
        for x in 0..12u32 {
            let idx = ((y * 12 + x) * 4) as usize;
            let in_center = (4..8).contains(&x) && (4..8).contains(&y);
            let px = if in_center {
                [255, 0, 255, 255]
            } else {
                [255, 255, 0, 255]
            };
            nine_data[idx..idx + 4].copy_from_slice(&px);
        }
    }
    let nine_patch = Image::from_rgba8(12, 12, nine_data);

    let domain = std::sync::Arc::clone(renderer.context().domain());
    let mut painter = FramePainter::with_domain(domain, wgpu::TextureFormat::Rgba8Unorm, (96, 64));

    // 1. Sub-permille live entry (`< 4194` texels on a `2048x2048` page, so
    //    `occupancy_permille() == 0`) must NOT reset the page during `repack_atlas`.
    painter.begin_draw();
    let tiny_live = Image::from_rgba8(4, 4, [255u8, 0, 0, 255].repeat(16));
    let tiny_stale = Image::from_rgba8(4, 4, [0u8, 0, 255, 255].repeat(16));
    let tiny_next = Image::from_rgba8(4, 4, [0u8, 255, 0, 255].repeat(16));
    let uv_tiny_live = painter
        .texture_cache_mut()
        .load_image(&tiny_live)
        .expect("load tiny live")
        .uv_rect
        .expect("tiny live packs");
    let _ = painter
        .texture_cache_mut()
        .load_image(&tiny_stale)
        .expect("load tiny stale");
    assert_eq!(painter.texture_cache_mut().atlas_occupancy_permille(), 0);
    // The next draw touches ONLY `tiny_live`, leaving `tiny_stale` at the draw before.
    painter.begin_draw();
    let _ = painter
        .texture_cache_mut()
        .get(&TextureKey::from_image(&tiny_live))
        .expect("tiny_live hit");
    painter.texture_cache_mut().mark_atlas_full();
    assert!(painter.texture_cache_mut().repack_atlas());
    let uv_tiny_next = painter
        .texture_cache_mut()
        .load_image(&tiny_next)
        .expect("load tiny next")
        .uv_rect
        .expect("tiny next packs");
    assert_ne!(
        uv_tiny_next, uv_tiny_live,
        "live sub-permille atlas entry must not have its page reset underneath it"
    );
    let _ = painter
        .texture_cache_mut()
        .evict_entry(&TextureKey::from_image(&tiny_live));
    let _ = painter
        .texture_cache_mut()
        .evict_entry(&TextureKey::from_image(&tiny_next));

    // 2. Verify individual `etagere` slot deallocation and immediate slot reuse.
    let key_red = TextureKey::from_image(&icon_red);
    let key_green = TextureKey::from_image(&icon_green);
    let uv_red = painter
        .texture_cache_mut()
        .load_image(&icon_red)
        .expect("load red icon")
        .uv_rect
        .expect("16x16 icon packs into atlas");
    let uv_green = painter
        .texture_cache_mut()
        .load_image(&icon_green)
        .expect("load green icon")
        .uv_rect
        .expect("16x16 icon packs into atlas");
    assert_ne!(uv_red, uv_green);

    assert!(painter.texture_cache_mut().evict_entry(&key_red));
    let uv_blue = painter
        .texture_cache_mut()
        .load_image(&icon_blue)
        .expect("load blue icon")
        .uv_rect
        .expect("16x16 blue icon packs into reclaimed atlas slot");
    let uv_green_after = painter
        .texture_cache_mut()
        .get(&key_green)
        .expect("green icon remains resident across red eviction")
        .uv_rect
        .expect("green icon keeps atlas UV");
    assert_eq!(uv_blue, uv_red);
    assert_eq!(uv_green_after, uv_green);

    // 3. Verify icon + 9-patch + draw_atlas stay in one active segment (`draw_order_len == 0`).
    painter.begin_frame().expect("begin frame");
    let mut canvas = Canvas::new();
    canvas.draw_image(icon_blue, Rect::from_xywh(4.0, 4.0, 16.0, 16.0), None);
    canvas.draw_image_nine_slice(
        nine_patch,
        Rect::from_ltrb(4.0, 4.0, 8.0, 8.0),
        Rect::from_xywh(24.0, 4.0, 32.0, 32.0),
        None,
    );
    canvas.draw_atlas(
        icon_green,
        vec![Rect::from_xywh(0.0, 0.0, 16.0, 16.0)],
        vec![Matrix4::translation(64.0, 4.0, 0.0)],
        None,
        BlendMode::SrcOver,
        None,
    );
    let dl = canvas.finish();

    let mut scene_builder = SceneBuilder::new();
    scene_builder.add_picture(dl);
    let scene = scene_builder.build();

    {
        let mut dispatcher = crate::layers::dispatcher::LayerDispatcher::new(&mut painter);
        crate::layers::recorder::record_scene(
            scene.version(),
            None,
            crate::record::cache::CachePolicy::Enabled,
            &mut dispatcher,
        )
        .expect("record batched scene");
    }
    assert_eq!(painter.draw_order_len(), 0);
    painter.finish_frame();

    let bytes = renderer
        .render_scene(&scene, (96, 64))
        .expect("render batched atlas scene");
    assert_eq!(pixel_at(&bytes, 96, 10, 10), [0, 0, 255, 255]);
    assert_eq!(pixel_at(&bytes, 96, 26, 6), [255, 255, 0, 255]);
    assert_eq!(pixel_at(&bytes, 96, 40, 20), [255, 0, 255, 255]);
    assert_eq!(pixel_at(&bytes, 96, 70, 10), [0, 255, 0, 255]);
}

#[test]
fn newly_uploaded_textures_survive_same_frame_maintenance_and_1x1_forced_mip_isolates() {
    use flui_foundation::memory::MemoryPressureLevel;
    use flui_painting::{
        paint::Paint,
        scene3d::{Mesh3d, MeshInstance3d, PbrMaterial},
        styling::Color,
    };

    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let (device, queue) = crate::tests::support::test_device_and_queue("AtlasMaintenance Device");
    let mut painter = FramePainter::with_shared_device(
        std::sync::Arc::clone(&device),
        std::sync::Arc::clone(&queue),
        wgpu::TextureFormat::Rgba8Unorm,
        (64, 64),
    );

    // 1. Dimension validation rejects 0xN, Nx0, and > max_texture_dimension_2d uploads cleanly.
    let zero_key = TextureKey::from_image(&Image::from_rgba8(1, 1, vec![255, 0, 0, 255]));
    assert!(
        painter
            .texture_cache_mut()
            .load_from_rgba(zero_key.clone(), 0, 0, &[])
            .is_err(),
        "0x0 RGBA upload must be rejected before wgpu::Device::create_texture"
    );
    let over_dim = device.limits().max_texture_dimension_2d + 1;
    assert!(
        painter
            .texture_cache_mut()
            .load_from_rgba(zero_key, over_dim, 1, &vec![0u8; (over_dim as usize) * 4])
            .is_err(),
        "oversized width > max_texture_dimension_2d must be rejected"
    );

    // 2. Current-draw survival (`repack_atlas`, the budget, and `reclaim(Moderate)`): entries
    //    uploaded in a draw survive that draw's memory pass even over the budget, and the
    //    ones the next draw leaves unused are evicted by its pass.
    painter.begin_draw();
    painter.memory_mut().set_explicit_budget(Some(1024));
    let fresh_icon = Image::from_rgba8(8, 8, [200u8, 100, 50, 255].repeat(64));
    let fresh_standalone = Image::from_rgba8(300, 300, vec![180u8; 300 * 300 * 4]);
    let _ = painter
        .texture_cache_mut()
        .load_image(&fresh_icon)
        .expect("upload fresh icon");
    let _ = painter
        .texture_cache_mut()
        .load_image(&fresh_standalone)
        .expect("upload fresh standalone");
    painter.texture_cache_mut().mark_atlas_full();
    painter.end_frame_memory();
    assert!(
        [&fresh_icon, &fresh_standalone]
            .into_iter()
            .all(|image| painter
                .texture_cache_mut()
                .textures_contains_test(&TextureKey::from_image(image))),
        "uploads of the current draw survive both repack_atlas and the budget"
    );
    painter.reclaim(MemoryPressureLevel::Moderate);
    assert!(
        painter
            .texture_cache_mut()
            .textures_contains_test(&TextureKey::from_image(&fresh_standalone)),
        "a standalone texture the last draw used survives moderate pressure"
    );
    // The next draw uses only `fresh_icon`; `fresh_standalone` is older and over the
    // 1024 B budget, so the draw's pass evicts it.
    painter.begin_draw();
    assert!(
        painter
            .texture_cache_mut()
            .get(&TextureKey::from_image(&fresh_icon))
            .is_some(),
        "fresh atlas icon survives the draw it was uploaded in"
    );
    painter.end_frame_memory();
    assert!(
        !painter
            .texture_cache_mut()
            .textures_contains_test(&TextureKey::from_image(&fresh_standalone)),
        "an unused over-budget standalone texture is evicted by the next draw's pass"
    );
    painter.memory_mut().set_explicit_budget(None);

    // 3. Both `1x1` and `16x16` images packed into the 2D atlas coexist simultaneously with
    //    their `force_mipmaps = true` (`Scene3d` material) standalone counterparts under
    //    `TextureKey::standalone(image, true)`, preserving BOTH the 2D atlas UVs and the
    //    isolated 3D material texture in the same frame!
    let red_1x1 = Image::from_rgba8(1, 1, vec![255, 0, 0, 255]);
    let mut split_16x16_rgba = Vec::with_capacity(16 * 16 * 4);
    for _y in 0..16 {
        for x in 0..16 {
            if x < 8 {
                split_16x16_rgba.extend_from_slice(&[255, 0, 0, 255]);
            } else {
                split_16x16_rgba.extend_from_slice(&[0, 255, 0, 255]);
            }
        }
    }
    let split_16x16 = Image::from_rgba8(16, 16, split_16x16_rgba);
    let cyan_neighbor = Image::from_rgba8(64, 64, [0u8, 255, 255, 255].repeat(64 * 64));
    let _ = painter
        .texture_cache_mut()
        .load_image(&red_1x1)
        .expect("pack 1x1 into 2D atlas");
    let _ = painter
        .texture_cache_mut()
        .load_image(&split_16x16)
        .expect("pack 16x16 into 2D atlas");
    let _ = painter
        .texture_cache_mut()
        .load_image(&cyan_neighbor)
        .expect("pack 64x64 cyan neighbor into 2D atlas");
    let upgraded_1x1 = painter
        .texture_cache_mut()
        .load_admitted(
            TextureKey::standalone(&red_1x1, true),
            &mut crate::resources::memory::MemoryLedger::default(),
        )
        .expect("standalone 1x1 for 3D material");
    assert!(
        !upgraded_1x1.is_atlas_entry()
            && upgraded_1x1.uv_rect.is_none()
            && upgraded_1x1.mip_count == 1,
        "1x1 image requested with force_mipmaps must be an isolated 1x1 standalone texture"
    );
    let atlas_16x16_still_resident = painter
        .texture_cache_mut()
        .get(&TextureKey::from_image(&split_16x16))
        .expect("2D atlas entry remains resident alongside 3D standalone entry");
    assert!(atlas_16x16_still_resident.is_atlas_entry());

    // End-to-end GPU check: draw `split_16x16` in 2D at `(0..16, 0..16)` AND on a 3D quad at
    // `(16..48, 0..32)` in the SAME frame; both the right-half green of the 2D quad and the
    // right-half green / left-half red of the 3D quad must render intact without UV corruption!
    let quad_3d =
        flui_painting::scene3d::Scene3d::new(super::scene3d_readback::front_orthographic())
            .with_clear_color(Color::BLACK)
            .with_instance(MeshInstance3d::new(
                Mesh3d::quad(4.0, 4.0),
                PbrMaterial::default()
                    .roughness(1.0)
                    .base_color_image(split_16x16.clone()),
                Matrix4::IDENTITY,
            ));
    let mut sb_3d = SceneBuilder::new();
    let mut cv_3d = Canvas::new();
    cv_3d.draw_image(split_16x16, Rect::from_xywh(0.0, 0.0, 16.0, 16.0), None);
    cv_3d.draw_image(cyan_neighbor, Rect::from_xywh(0.0, 16.0, 16.0, 16.0), None);
    cv_3d.draw_scene3d(Rect::from_xywh(16.0, 0.0, 32.0, 32.0), quad_3d);
    sb_3d.add_picture(cv_3d.finish());
    let s3d_bytes = renderer
        .render_scene(&sb_3d.build(), (48, 32))
        .expect("render 16x16 2D+3D material");
    // 2D quad left half `(4, 8)` is pure red; right half `(12, 8)` is pure green (would be red if 2D sampled `[0..16/2048]` of standalone!).
    assert_eq!(pixel_at(&s3d_bytes, 48, 4, 8), [255, 0, 0, 255]);
    assert_eq!(pixel_at(&s3d_bytes, 48, 12, 8), [0, 255, 0, 255]);
    // 3D quad left half `(22, 16)` is shaded red; right half `(42, 16)` is shaded green.
    let px_3d_l = pixel_at(&s3d_bytes, 48, 22, 16);
    let px_3d_r = pixel_at(&s3d_bytes, 48, 42, 16);
    assert!(
        px_3d_l[0] > 100 && px_3d_l[1] < 20 && px_3d_r[1] > 100 && px_3d_r[0] < 20,
        "16x16 base_color_image on 3D quad must sample standalone left=red ({px_3d_l:?}), right=green ({px_3d_r:?})"
    );
    // The atlas marked full in part 2 repacks its entries unused since this
    // draw, which clears the mark before part 4 counts its bindings.
    painter.begin_draw();
    painter.end_frame_memory();

    // 4. `FramePainter::memory_pass` drops `GpuReplay`'s cached standalone bind group
    //    as soon as it evicts the texture, even if no later frame draws images.
    let (target, view) = crate::tests::support::create_sampleable_target(
        &device,
        "evicted binding target",
        64,
        64,
        wgpu::TextureFormat::Rgba8Unorm,
    );
    painter.begin_frame().expect("begin standalone image frame");
    let mut img_cv = Canvas::new();
    img_cv.draw_image(
        fresh_standalone.clone(),
        Rect::from_xywh(0.0, 0.0, 32.0, 32.0),
        None,
    );
    let mut img_sb = SceneBuilder::new();
    img_sb.add_picture(img_cv.finish());
    let img_scene = img_sb.build();
    {
        let mut dispatcher = crate::layers::dispatcher::LayerDispatcher::new(&mut painter);
        crate::layers::recorder::record_scene(
            img_scene.version(),
            None,
            crate::record::cache::CachePolicy::Enabled,
            &mut dispatcher,
        )
        .expect("record standalone image");
    }
    let mut enc = crate::device::encoder::FrameEncoder::new(&device, None);
    painter
        .render_to_texture(&target, &mut enc)
        .expect("render standalone image");
    painter.submit_encoder(enc).expect("submit standalone");
    painter.finish_frame();
    assert_eq!(painter.cached_standalone_bind_group_count(), 1);

    assert!(
        painter
            .texture_cache_mut()
            .evict_entry(&TextureKey::from_image(&fresh_standalone))
    );
    painter.end_frame_memory();
    assert_eq!(
        painter.cached_standalone_bind_group_count(),
        0,
        "evicted standalone texture bind group must be dropped by the memory pass without waiting for another image frame"
    );

    // 5. Tessellated batches sharing one clip deduplicate their clip bind group (`2` binds, not `1 + K`).
    // A path whose edges are shared is a mesh of triangles.
    let square = |left: f64, top: f64, side: f64| {
        let corner = |x: f64, y: f64| flui_foundation::geometry::Point::new(left + x, top + y);
        flui_painting::paint::Path::polygon(&[
            corner(0.0, 0.0),
            corner(side, 0.0),
            corner(side, side),
            corner(0.0, side),
        ])
    };
    painter.begin_frame().expect("begin tess dedup frame");
    for i in 0..8 {
        let color = if i % 2 == 0 {
            Color::rgb(60, 120, 200)
        } else {
            Color::rgba(60, 120, 200, 180)
        };
        painter.draw_path(
            &square(4.0, 4.0, 24.0),
            &Paint::fill(color).with_shared_edges(true),
        );
    }
    let mut tess_enc = crate::device::encoder::FrameEncoder::new(&device, None);
    painter
        .render_to_texture_with_load(
            &target,
            wgpu::LoadOp::Clear(wgpu::Color::BLACK),
            &mut tess_enc,
        )
        .expect("render 8 alternating tessellated batches");
    let tess_work = tess_enc.work();
    painter.submit_encoder(tess_enc).expect("submit tess");
    painter.finish_frame();
    assert_eq!(tess_work.draws, 8);
    assert_eq!(
        tess_work.bind_group_binds, 2,
        "8 tessellated batches sharing one clip must bind group 0 once and group 1 once (2 total, got {})",
        tess_work.bind_group_binds
    );

    // Distinct rounded clips (`radius = 0.0` vs `radius = 14.0`) keep distinct clip bind groups
    // (verified by pixel readback at the unclipped vs rounded-out corner!), and so do ten clips
    // that each cut the corners of what is drawn in them.
    use flui_foundation::geometry::RRect;
    use flui_painting::paint::Clip;
    crate::tests::support::clear_target(&device, &queue, &view, wgpu::Color::BLACK);
    painter.begin_frame().expect("begin multi-clip tess frame");
    // Batch 0: `radius = 0.0` clip at `(2..30, 2..30)` keeps corner `(3, 3)` inked red.
    painter.save();
    painter.clip_rrect(
        RRect::from_rect_circular(Rect::from_xywh(2.0, 2.0, 28.0, 28.0), 0.0),
        Clip::HardEdge,
    );
    painter.draw_path(
        &square(1.0, 1.0, 30.0),
        &Paint::fill(Color::rgb(255, 0, 0)).with_shared_edges(true),
    );
    painter.restore();
    // Batch 1: `radius = 14.0` circle clip at `(34..62, 2..30)` clips out corner `(35, 3)`.
    painter.save();
    painter.clip_rrect(
        RRect::from_rect_circular(Rect::from_xywh(34.0, 2.0, 28.0, 28.0), 14.0),
        Clip::HardEdge,
    );
    painter.draw_path(
        &square(33.0, 1.0, 30.0),
        &Paint::fill(Color::rgb(0, 255, 0)).with_shared_edges(true),
    );
    painter.restore();
    let mut mc_enc = crate::device::encoder::FrameEncoder::new(&device, None);
    painter
        .render_to_texture(&target, &mut mc_enc)
        .expect("render distinct rounded-clip tess batches");
    painter.submit_encoder(mc_enc).expect("submit mc");
    painter.finish_frame();
    let mc_bytes = crate::tests::support::readback_bytes(&device, &queue, &target, 64, 64);
    assert_eq!(
        pixel_at(&mc_bytes, 64, 3, 3),
        [255, 0, 0, 255],
        "batch 0 (radius 0) must keep corner (3, 3)"
    );
    assert_eq!(
        pixel_at(&mc_bytes, 64, 35, 3),
        [0, 0, 0, 255],
        "batch 1 (radius 14) must clip out corner (35, 3) via its own clip slot"
    );
    assert_eq!(
        pixel_at(&mc_bytes, 64, 48, 3),
        [0, 255, 0, 255],
        "batch 1 top midpoint (48, 3) inside circle clip must stay inked green"
    );

    painter.begin_frame().expect("begin 10-clip tess frame");
    for i in 0..10 {
        painter.save();
        painter.clip_rrect(
            RRect::from_rect_circular(
                Rect::from_xywh(0.0, 0.0, 60.0, 60.0),
                1.0 + f64::from(i) * 0.5,
            ),
            Clip::HardEdge,
        );
        painter.draw_path(
            &square(0.0, 0.0, 60.0),
            &Paint::fill(Color::rgb(80, 200, 120)).with_shared_edges(true),
        );
        painter.restore();
    }
    let mut ten_enc = crate::device::encoder::FrameEncoder::new(&device, None);
    painter
        .render_to_texture_with_load(
            &target,
            wgpu::LoadOp::Clear(wgpu::Color::BLACK),
            &mut ten_enc,
        )
        .expect("render 10 distinct rounded-clip tess batches");
    let ten_work = ten_enc.work();
    painter.submit_encoder(ten_enc).expect("submit 10-clip");
    painter.finish_frame();
    assert_eq!(ten_work.draws - ten_work.clip_masks, 10);
}

/// Evicting a large solid-red atlas tile and packing smaller blue/green tiles
/// into its reclaimed space must not bleed stale red pixels into the left or
/// top edge of a rotated or subpixel-positioned green sprite.
#[test]
fn reclaimed_atlas_slot_does_not_bleed_evicted_pixels_on_left_or_top_edges() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let (device, queue) = crate::tests::support::test_device_and_queue("Atlas Four-Side Gutter");
    let mut painter = FramePainter::with_shared_device(
        std::sync::Arc::clone(&device),
        std::sync::Arc::clone(&queue),
        wgpu::TextureFormat::Rgba8Unorm,
        (64, 64),
    );

    let big_red = Image::from_rgba8(32, 32, [255u8, 0, 0, 255].repeat(32 * 32));
    let small_blue = Image::from_rgba8(8, 8, [0u8, 0, 255, 255].repeat(8 * 8));
    let wide_green = Image::from_rgba8(16, 8, [0u8, 255, 0, 255].repeat(16 * 8));

    let red_key = TextureKey::from_image(&big_red);
    let _ = painter
        .texture_cache_mut()
        .load_image(&big_red)
        .expect("upload big red");
    assert!(painter.texture_cache_mut().evict_entry(&red_key));
    let _ = painter
        .texture_cache_mut()
        .load_image(&small_blue)
        .expect("upload small blue");
    let _ = painter
        .texture_cache_mut()
        .load_image(&wide_green)
        .expect("upload wide green");

    let (target, _view) = crate::tests::support::create_target(
        &device,
        "Atlas Gutter Target",
        64,
        64,
        wgpu::TextureFormat::Rgba8Unorm,
        wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
    );

    painter.begin_frame().expect("begin frame");
    painter.save();
    painter.translate(flui_foundation::geometry::Offset::new(24.3, 24.3));
    painter.rotate(0.25);
    painter.draw_image(
        &wide_green,
        Rect::from_xywh(0.0, 0.0, 24.0, 12.0),
        BlendMode::SrcOver,
    );
    painter.restore();
    let mut encoder = crate::device::encoder::FrameEncoder::new(&device, None);
    painter
        .render_to_texture(&target, &mut encoder)
        .expect("render rotated green sprite");
    painter.submit_encoder(encoder).expect("submit");
    painter.finish_frame();

    let bytes = crate::tests::support::readback_bytes(&device, &queue, &target, 64, 64);
    let mut green_pixels = 0usize;
    for y in 0..64u32 {
        for x in 0..64u32 {
            let px = pixel_at(&bytes, 64, x, y);
            if px[1] > 100 {
                green_pixels += 1;
            }
            assert_eq!(px[0], 0, "stale red bleed at ({x}, {y}): pixel={px:?}");
        }
    }
    assert!(
        green_pixels > 50,
        "rotated green sprite must actually render (got {green_pixels} green pixels)"
    );
    let _ = renderer;
}
