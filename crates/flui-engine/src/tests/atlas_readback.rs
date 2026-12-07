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
    //    `occupancy_permille() == 0`) must NOT reset the page during `maybe_reset_atlas`.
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
    // End frame 1 so `use_count` resets to 0 on both entries.
    let _ = painter.texture_cache_mut().end_frame_maintenance();
    // Frame 2 touches ONLY `tiny_live` (`use_count = 1`), leaving `tiny_stale` at `use_count = 0`.
    let _ = painter
        .texture_cache_mut()
        .get(&TextureKey::from_image(&tiny_live))
        .expect("tiny_live hit");
    painter.texture_cache_mut().mark_atlas_full();
    let maint = painter.texture_cache_mut().end_frame_maintenance();
    assert!(maint.atlas_reset);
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
        crate::layers::walk::record_scene(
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
