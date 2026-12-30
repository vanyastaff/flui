//! GPU readback and container validation tests for `KTX2` block-compressed textures,
//! BC1 RGB vs RGBA 1-bit punchthrough alpha semantics, and ZLIB supercompression (`3`); and
//! what the texture cache decodes and refuses of a `KTX2` image on a device with and without
//! its format (ADR-0474).

use flui_foundation::geometry::Rect;
use flui_layer::SceneBuilder;
use flui_painting::{
    Canvas,
    paint::{Image, Ktx2DecodeError, Ktx2Error, Ktx2Format, Ktx2Image, Paint},
    styling::Color,
};

use crate::resources::memory::{MemoryHolder, MemoryLedger, evict_to};
use crate::resources::texture_cache::{Ktx2Work, TextureCache, TextureLoadError};
use crate::tests::support::{BC1_BLACK, two_level_ktx2};

fn pixel_at(bytes: &[u8], width: u32, x: u32, y: u32) -> [u8; 4] {
    let idx = ((y * width + x) * 4) as usize;
    [bytes[idx], bytes[idx + 1], bytes[idx + 2], bytes[idx + 3]]
}

#[test]
fn ktx2_bc1_rgb_vs_rgba_and_zlib_supercompression_read_back() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };

    assert_eq!(
        Ktx2Image::parse(b"not a ktx2"),
        Err(Ktx2Error::InvalidHeader)
    );

    // 1. Two-mip BC1 KTX2 image: left half Red, right half Green.
    let make_red_green = |w: u32, h: u32| -> Vec<u8> {
        let mut rgba = Vec::with_capacity((w * h * 4) as usize);
        for _y in 0..h {
            for x in 0..w {
                if x < w / 2 {
                    rgba.extend_from_slice(&[255, 0, 0, 255]);
                } else {
                    rgba.extend_from_slice(&[0, 255, 0, 255]);
                }
            }
        }
        rgba
    };
    let mip0 = Ktx2Image::compress_rgba8_to_bc1(16, 16, &make_red_green(16, 16));
    let mip1 = Ktx2Image::compress_rgba8_to_bc1(8, 8, &make_red_green(8, 8));
    let encoded =
        Ktx2Image::encode(Ktx2Format::Bc1RgbaUnorm, 16, 16, &[mip0, mip1]).expect("encode KTX2");

    assert!(matches!(
        Ktx2Image::parse(&encoded[..encoded.len() - 1]),
        Err(Ktx2Error::CorruptLevel { level: 1 })
    ));

    let ktx_img = Image::from_ktx2_bytes(&encoded).expect("parse KTX2 image");
    let mut builder = SceneBuilder::new();
    let mut canvas = Canvas::new();
    canvas.draw_image(ktx_img, Rect::from_xywh(0.0, 0.0, 16.0, 16.0), None);
    builder.add_picture(canvas.finish());

    let bytes = renderer
        .render_scene(&builder.build(), (16, 16))
        .expect("render BC1 KTX2 texture");
    let left = pixel_at(&bytes, 16, 2, 8);
    let right = pixel_at(&bytes, 16, 13, 8);
    assert!(left[0] >= 245 && left[1] <= 8 && left[2] <= 8 && left[3] == 255);
    assert!(right[1] >= 245 && right[0] <= 8 && right[2] <= 8 && right[3] == 255);

    // 2. BC1 3-color mode (`color0 <= color1`) with all texels selecting index `3`:
    //    - `Bc1RgbUnorm` (`VK_FORMAT_BC1_RGB_UNORM_BLOCK`) decodes index 3 as OPAQUE black `[0, 0, 0, 255]`.
    //    - `Bc1RgbaUnorm` (`VK_FORMAT_BC1_RGBA_UNORM_BLOCK`) decodes index 3 as TRANSPARENT `[0, 0, 0, 0]`.
    let block_index3 = [0x00_u8, 0x00, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF];
    let bc1_rgb_bytes = Ktx2Image::encode(Ktx2Format::Bc1RgbUnorm, 4, 4, &[block_index3.to_vec()])
        .expect("encode BC1 RGB");
    let bc1_rgba_bytes =
        Ktx2Image::encode(Ktx2Format::Bc1RgbaUnorm, 4, 4, &[block_index3.to_vec()])
            .expect("encode BC1 RGBA");

    let img_rgb = Image::from_ktx2_bytes(&bc1_rgb_bytes).expect("parse BC1 RGB");
    let img_rgba = Image::from_ktx2_bytes(&bc1_rgba_bytes).expect("parse BC1 RGBA");
    assert_ne!(
        {
            let mut c = Canvas::new();
            c.draw_image(img_rgb.clone(), Rect::from_xywh(0.0, 0.0, 4.0, 4.0), None);
            c.finish().fingerprint()
        },
        {
            let mut c = Canvas::new();
            c.draw_image(img_rgba.clone(), Rect::from_xywh(0.0, 0.0, 4.0, 4.0), None);
            c.finish().fingerprint()
        },
        "distinct KTX2 format payloads must produce distinct DisplayList fingerprints"
    );

    let mut alpha_sb = SceneBuilder::new();
    let mut alpha_cv = Canvas::new();
    alpha_cv.draw_rect(
        Rect::from_xywh(0.0, 0.0, 16.0, 8.0),
        &Paint::fill(Color::rgb(0, 255, 0)),
    );
    alpha_cv.draw_image(img_rgb, Rect::from_xywh(0.0, 0.0, 8.0, 8.0), None);
    alpha_cv.draw_image(img_rgba, Rect::from_xywh(8.0, 0.0, 8.0, 8.0), None);
    alpha_sb.add_picture(alpha_cv.finish());
    let alpha_out = renderer
        .render_scene(&alpha_sb.build(), (16, 8))
        .expect("render BC1 RGB vs RGBA over green backdrop");
    assert_eq!(
        pixel_at(&alpha_out, 16, 4, 4),
        [0, 0, 0, 255],
        "BC1 RGB index 3 must paint opaque black over the green backdrop"
    );
    assert_eq!(
        pixel_at(&alpha_out, 16, 12, 4),
        [0, 255, 0, 255],
        "BC1 RGBA index 3 must stay transparent, letting the green backdrop through"
    );

    // 3. KTX2 supercompressionScheme: `2` (Zstandard) is refused with
    //    `UnsupportedSupercompression { scheme: 2 }`, while `3` (ZLIB) inflates and renders.
    let raw_cyan = [0_u8, 200, 255, 255].repeat(4 * 4);
    let zlib_payload = {
        let len = raw_cyan.len() as u16;
        let nlen = !len;
        let mut s1 = 1_u32;
        let mut s2 = 0_u32;
        for &b in &raw_cyan {
            s1 = (s1 + u32::from(b)) % 65_521;
            s2 = (s2 + s1) % 65_521;
        }
        let adler = (s2 << 16) | s1;
        let mut z = Vec::with_capacity(7 + raw_cyan.len() + 4);
        z.extend_from_slice(&[0x78, 0x01, 0x01]);
        z.extend_from_slice(&len.to_le_bytes());
        z.extend_from_slice(&nlen.to_le_bytes());
        z.extend_from_slice(&raw_cyan);
        z.extend_from_slice(&adler.to_be_bytes());
        z
    };
    let make_supercompressed = |scheme: u32| -> Vec<u8> {
        let level_offset = 104_usize;
        let mut buf = vec![0_u8; level_offset + zlib_payload.len()];
        buf[0..12].copy_from_slice(&[
            0xAB, 0x4B, 0x54, 0x58, 0x20, 0x32, 0x30, 0xBB, 0x0D, 0x0A, 0x1A, 0x0A,
        ]);
        buf[12..16].copy_from_slice(&37_u32.to_le_bytes()); // VK_FORMAT_R8G8B8A8_UNORM
        buf[16..20].copy_from_slice(&1_u32.to_le_bytes());
        buf[20..24].copy_from_slice(&4_u32.to_le_bytes());
        buf[24..28].copy_from_slice(&4_u32.to_le_bytes());
        buf[36..40].copy_from_slice(&1_u32.to_le_bytes());
        buf[40..44].copy_from_slice(&1_u32.to_le_bytes());
        buf[44..48].copy_from_slice(&scheme.to_le_bytes());
        buf[80..88].copy_from_slice(&(level_offset as u64).to_le_bytes());
        buf[88..96].copy_from_slice(&(zlib_payload.len() as u64).to_le_bytes());
        buf[96..104].copy_from_slice(&(raw_cyan.len() as u64).to_le_bytes());
        buf[level_offset..].copy_from_slice(&zlib_payload);
        buf
    };
    assert_eq!(
        Ktx2Image::parse(&make_supercompressed(2)),
        Err(Ktx2Error::UnsupportedSupercompression { scheme: 2 })
    );
    let zlib_img =
        Image::from_ktx2_bytes(&make_supercompressed(3)).expect("scheme 3 ZLIB KTX2 parses");
    let mut zlib_sb = SceneBuilder::new();
    let mut zlib_cv = Canvas::new();
    zlib_cv.draw_image(zlib_img, Rect::from_xywh(0.0, 0.0, 4.0, 4.0), None);
    zlib_sb.add_picture(zlib_cv.finish());
    let zlib_out = renderer
        .render_scene(&zlib_sb.build(), (4, 4))
        .expect("render ZLIB KTX2");
    assert_eq!(pixel_at(&zlib_out, 4, 2, 2), [0, 200, 255, 255]);
}

/// A `BC1` RGB image uploads as `Bc1RgbaUnorm` on a device with `BC` compression unless a block
/// selects index `3` in 3-colour mode, which `BC1` RGBA decodes transparent; without `BC` it
/// decodes on the CPU. Every other compressed format maps to its device format only with its
/// feature.
#[test]
fn ktx2_formats_upload_natively_only_where_the_device_decodes_them_alike() {
    use crate::resources::texture_cache::ktx2_native_format;
    use wgpu::{Features, TextureFormat};

    let red = [255_u8, 0, 0, 255].repeat(16);
    let four_colour = Ktx2Image::compress_rgba8_to_bc1(4, 4, &red);
    let index3 = vec![0x00_u8, 0x00, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF];
    // 3-colour mode selecting indices 0 to 2 only: alike in RGB and RGBA.
    let three_colour_no_black = vec![0x00_u8, 0x00, 0xFF, 0xFF, 0b1001_0000, 0, 0, 0];
    let parsed = |format: Ktx2Format, blocks: &[u8]| {
        Ktx2Image::parse(&Ktx2Image::encode(format, 4, 4, &[blocks.to_vec()]).expect("encodes"))
            .expect("parses")
    };
    let bc = Features::TEXTURE_COMPRESSION_BC;
    let cases: [(&str, Ktx2Image, Features, Option<TextureFormat>); 8] = [
        (
            "BC1 RGB in 4-colour mode",
            parsed(Ktx2Format::Bc1RgbUnorm, &four_colour),
            bc,
            Some(TextureFormat::Bc1RgbaUnorm),
        ),
        (
            "BC1 RGB sRGB in 4-colour mode",
            parsed(Ktx2Format::Bc1RgbSrgb, &four_colour),
            bc,
            Some(TextureFormat::Bc1RgbaUnorm),
        ),
        (
            "BC1 RGB in 3-colour mode without index 3",
            parsed(Ktx2Format::Bc1RgbUnorm, &three_colour_no_black),
            bc,
            Some(TextureFormat::Bc1RgbaUnorm),
        ),
        (
            "BC1 RGB selecting index 3",
            parsed(Ktx2Format::Bc1RgbUnorm, &index3),
            bc,
            None,
        ),
        (
            "BC1 RGBA selecting index 3",
            parsed(Ktx2Format::Bc1RgbaUnorm, &index3),
            bc,
            Some(TextureFormat::Bc1RgbaUnorm),
        ),
        (
            "BC1 RGB without BC",
            parsed(Ktx2Format::Bc1RgbUnorm, &four_colour),
            Features::empty(),
            None,
        ),
        (
            "ETC2 with BC only",
            parsed(Ktx2Format::Etc2Rgba8Unorm, &[0; 16]),
            bc,
            None,
        ),
        (
            "ASTC with ASTC",
            parsed(Ktx2Format::Astc4x4RgbaSrgb, &[0; 16]),
            Features::TEXTURE_COMPRESSION_ASTC,
            Some(TextureFormat::Astc {
                block: wgpu::AstcBlock::B4x4,
                channel: wgpu::AstcChannel::Unorm,
            }),
        ),
    ];
    for (case, image, features, expected) in cases {
        assert_eq!(ktx2_native_format(&image, features), expected, "{case}");
    }
}

/// A `BC1` RGB image in 4-colour mode paints its colours opaque, uploaded natively on an
/// adapter with `BC` compression and decoded on the CPU elsewhere.
#[test]
fn ktx2_bc1_rgb_in_four_colour_mode_reads_back_opaque() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let mut rgba = Vec::with_capacity(8 * 8 * 4);
    for _y in 0..8 {
        for x in 0..8 {
            rgba.extend_from_slice(if x < 4 {
                &[255, 0, 0, 255]
            } else {
                &[0, 0, 255, 255]
            });
        }
    }
    let blocks = Ktx2Image::compress_rgba8_to_bc1(8, 8, &rgba);
    let encoded = Ktx2Image::encode(Ktx2Format::Bc1RgbUnorm, 8, 8, &[blocks]).expect("encodes");
    let image = Image::from_ktx2_bytes(&encoded).expect("parses");
    let mut canvas = Canvas::new();
    canvas.draw_rect(
        Rect::from_xywh(0.0, 0.0, 8.0, 8.0),
        &Paint::fill(Color::rgb(0, 255, 0)),
    );
    canvas.draw_image(image, Rect::from_xywh(0.0, 0.0, 8.0, 8.0), None);
    let mut builder = SceneBuilder::new();
    builder.add_picture(canvas.finish());
    let bytes = renderer
        .render_scene(&builder.build(), (8, 8))
        .expect("render BC1 RGB KTX2");
    assert_eq!(pixel_at(&bytes, 8, 1, 4), [255, 0, 0, 255]);
    assert_eq!(pixel_at(&bytes, 8, 6, 4), [0, 0, 255, 255]);
}

/// A `BC7` mode 6 block whose texels decode `(255, 1, 1, 255)`.
fn bc7_red_block() -> Vec<u8> {
    let bits: u128 =
        (1 << 6) | (127 << 7) | (127 << 14) | (127 << 49) | (127 << 56) | (1 << 63) | (1 << 64);
    bits.to_le_bytes().to_vec()
}

/// An `ETC2` RGBA8 block whose texels decode `(253, 0, 0, 255)`.
fn etc2_red_block() -> Vec<u8> {
    vec![
        255, 0, 0, 0, 0, 0, 0, 0, 0xFF, 0x00, 0x00, 0x00, 0xFF, 0xFF, 0x00, 0x00,
    ]
}

/// An `ASTC` void-extent block whose texels decode `(255, 0, 0, 255)`.
fn astc_red_block() -> Vec<u8> {
    let mut block = vec![0xFC, 0xFD, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF];
    for channel in [0xFFFF_u16, 0, 0, 0xFFFF] {
        block.extend_from_slice(&channel.to_le_bytes());
    }
    block
}

/// `BC7`, `ETC2` and `ASTC 4x4` each paint their colour over a green backdrop where the adapter
/// decodes the format or the `ktx2-software-decode` feature decodes it on the CPU, so with the
/// feature every format shows on any adapter (ADR-0431).
#[test]
fn ktx2_block_formats_show_where_the_adapter_or_the_cpu_decodes_them() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let features = renderer.context().features();
    let cases = [
        (
            "BC7",
            Ktx2Format::Bc7RgbaUnorm,
            bc7_red_block(),
            [255, 1, 1, 255],
        ),
        (
            "ETC2",
            Ktx2Format::Etc2Rgba8Unorm,
            etc2_red_block(),
            [253, 0, 0, 255],
        ),
        (
            "ASTC",
            Ktx2Format::Astc4x4RgbaUnorm,
            astc_red_block(),
            [255, 0, 0, 255],
        ),
    ];
    for (case, format, block, texel) in cases {
        let encoded = Ktx2Image::encode(format, 4, 4, &[block]).expect("encodes");
        let ktx2 = Ktx2Image::parse(&encoded).expect("parses");
        let native = crate::resources::texture_cache::ktx2_native_format(&ktx2, features).is_some();
        if !native && !format.supports_cpu_decode() {
            // Neither decodes it: the case the feature exists for.
            continue;
        }
        let mut canvas = Canvas::new();
        canvas.draw_rect(
            Rect::from_xywh(0.0, 0.0, 4.0, 4.0),
            &Paint::fill(Color::rgb(0, 255, 0)),
        );
        canvas.draw_image(
            Image::from_ktx2(ktx2),
            Rect::from_xywh(0.0, 0.0, 4.0, 4.0),
            None,
        );
        let mut builder = SceneBuilder::new();
        builder.add_picture(canvas.finish());
        let bytes = renderer
            .render_scene(&builder.build(), (4, 4))
            .expect("render a KTX2 block format");
        let shown = pixel_at(&bytes, 4, 2, 2);
        let close = shown
            .iter()
            .zip(texel)
            .all(|(shown, expected)| shown.abs_diff(expected) <= 1);
        assert!(close, "{case} (native: {native}): {shown:?} for {texel:?}");
    }
}

/// A texture cache on a noop device with `features`: what an upload decodes and refuses
/// shows in its counts, with no GPU.
fn cache_with(features: wgpu::Features) -> TextureCache {
    let (device, queue) = crate::tests::support::noop_device_and_queue_with(features);
    let mipmaps = crate::resources::mipmap::GpuMipmapGenerator::new(
        &device,
        crate::device::pipeline_device::PipelineSource::default(),
    );
    TextureCache::new(device, queue, mipmaps)
}

/// Whether this build refuses an `ASTC` image on a device without `ASTC`: the CPU decoder is
/// switched by `flui-painting`'s `ktx2-software-decode`, which an application may turn on
/// without `flui-engine`'s, so a test asks the format rather than this crate's feature.
fn astc_is_refused() -> bool {
    !Ktx2Format::Astc4x4RgbaUnorm.supports_cpu_decode()
}

/// An image of [`two_level_ktx2`] in `ASTC 4x4`, a fresh allocation and so a key of its own.
fn astc_image() -> Image {
    two_level_ktx2(Ktx2Format::Astc4x4RgbaUnorm, &[0_u8; 16])
}

/// The levels `image` loads with, or why the cache refused it.
fn load(cache: &mut TextureCache, image: &Image) -> Result<u32, TextureLoadError> {
    cache.load_image(image).map(|cached| cached.mip_count)
}

/// What a load of an `ASTC` image answers on a device without `ASTC`.
fn astc_load() -> Result<u32, TextureLoadError> {
    if astc_is_refused() {
        Err(TextureLoadError::Refused(Ktx2DecodeError::NoDecoder {
            format: Ktx2Format::Astc4x4RgbaUnorm,
        }))
    } else {
        Ok(2)
    }
}

/// Ends a frame of `cache` as the painter's draw clock does: the next draw is one tick newer,
/// and the memory ledger's order evicts what the budget does not hold.
fn end_frame(cache: &mut TextureCache, ledger: &mut MemoryLedger) {
    ledger.advance_tick();
    MemoryHolder::begin_draw(cache, ledger.tick());
    let budget = ledger.budget();
    let _ = evict_to(ledger, &mut [cache], budget);
}

/// `count` where this build refuses `ASTC`, else zero.
fn if_refused(count: usize) -> usize {
    if astc_is_refused() { count } else { 0 }
}

/// On a device with their format, `BC7` and `RGBA8` images upload their blocks over several
/// frames at every quality and no level is decoded.
#[test]
fn a_ktx2_image_on_a_device_with_its_format_is_never_decoded() {
    let mut cache = cache_with(wgpu::Features::TEXTURE_COMPRESSION_BC);
    let mut ledger = MemoryLedger::default();
    let images = [
        two_level_ktx2(Ktx2Format::Bc7RgbaUnorm, &bc7_red_block()),
        two_level_ktx2(Ktx2Format::Rgba8Unorm, &[255, 0, 0, 255]),
    ];
    for _frame in 0..3 {
        for image in &images {
            for mip_chain in [false, true] {
                let cached = cache
                    .load_image_with_options(image, mip_chain)
                    .expect("the blocks upload");
                assert_eq!(cached.mip_count, 2, "the image's own levels");
            }
        }
        end_frame(&mut cache, &mut ledger);
    }
    assert_eq!(cache.take_ktx2_work(), Ktx2Work::default());
}

/// On a device without their format, an upload decodes each level once, at any quality, and a
/// later frame draws the texture it made.
#[test]
fn a_fallback_upload_decodes_each_level_once() {
    let mut cache = cache_with(wgpu::Features::empty());
    let mut ledger = MemoryLedger::default();
    let images = [
        two_level_ktx2(Ktx2Format::Bc1RgbUnorm, &BC1_BLACK),
        two_level_ktx2(Ktx2Format::Bc1RgbaSrgb, &BC1_BLACK),
    ];
    for frame in 0..4 {
        for image in &images {
            for mip_chain in [false, true] {
                let cached = cache
                    .load_image_with_options(image, mip_chain)
                    .expect("the decoded levels upload");
                assert_eq!(cached.mip_count, 2, "frame {frame}: the image's own levels");
            }
        }
        end_frame(&mut cache, &mut ledger);
        let decoded = if frame == 0 { 2 * 2 } else { 0 };
        assert_eq!(
            cache.take_ktx2_work(),
            Ktx2Work {
                levels_decoded: decoded,
                images_refused: 0
            },
            "frame {frame}"
        );
    }
}

/// A `BC7` image on a device without `BC` decodes on the CPU only with `flui-painting`'s
/// `ktx2-software-decode`; without it the cache answers why, as `Ktx2DecodeError`, the load
/// error of an encoded image being `ImageDecodeError`, and makes no texture.
#[test]
fn a_ktx2_without_a_cpu_decoder_is_refused_no_decoder() {
    use crate::resources::texture_cache::TextureKey;

    let mut cache = cache_with(wgpu::Features::empty());
    let image = two_level_ktx2(Ktx2Format::Bc7RgbaUnorm, &bc7_red_block());
    let loaded = load(&mut cache, &image);
    if Ktx2Format::Bc7RgbaUnorm.supports_cpu_decode() {
        assert_eq!(loaded, Ok(2));
        assert_eq!(cache.take_ktx2_work().levels_decoded, 2);
    } else {
        assert_eq!(
            loaded,
            Err(TextureLoadError::Refused(Ktx2DecodeError::NoDecoder {
                format: Ktx2Format::Bc7RgbaUnorm
            }))
        );
        assert!(!cache.textures_contains_test(&TextureKey::from_image(&image)));
        assert_eq!(
            cache.take_ktx2_work(),
            Ktx2Work {
                levels_decoded: 0,
                images_refused: 1
            }
        );
    }
}

/// An image whose levels do not decode is refused once while frames keep drawing it, at any
/// quality: one refusal counted and warned over 100 frames, and frames that do not draw it
/// leave the refusal standing. A build that decodes `ASTC` decodes its two levels once.
///
/// In a build without `ktx2-software-decode`, every frame warns if
/// `TextureCache::load_inner` stores no refusal, and the draw after the
/// undrawn frames warns again if a frame end clears the store.
#[test]
fn a_broken_ktx2_image_is_refused_once() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    let warnings = Arc::new(AtomicUsize::new(0));
    let subscriber =
        crate::tests::support::EventCounter::new("ktx2_image_refused", Arc::clone(&warnings));
    tracing::subscriber::with_default(subscriber, || {
        let mut cache = cache_with(wgpu::Features::empty());
        let mut ledger = MemoryLedger::default();
        let image = astc_image();
        for frame in 0..100 {
            for mip_chain in [false, true] {
                assert_eq!(
                    cache
                        .load_image_with_options(&image, mip_chain)
                        .map(|cached| cached.mip_count),
                    astc_load(),
                    "frame {frame}"
                );
            }
            end_frame(&mut cache, &mut ledger);
        }
        for _undrawn in 0..3 {
            end_frame(&mut cache, &mut ledger);
        }
        assert_eq!(load(&mut cache, &image), astc_load());
        assert_eq!(
            cache.take_ktx2_work(),
            Ktx2Work {
                levels_decoded: if astc_is_refused() { 0 } else { 2 },
                images_refused: if_refused(1) as u64,
            }
        );
        assert_eq!(warnings.load(Ordering::Relaxed), if_refused(1));
    });
}

/// The cache keeps the refusals of the [`MAX_REFUSALS`] images most recently drawn: a new
/// refusal past them evicts the least recently drawn, whose next draw is tried and warned
/// about again, and a draw of a kept one keeps it.
///
/// In a build without `ktx2-software-decode`, a store that evicts the oldest
/// refusal rather than the least recently drawn (an insert that never
/// promotes on a hit) tries the redrawn first image again.
#[test]
fn the_refusals_keep_the_most_recently_drawn_up_to_their_cap() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use crate::resources::texture_cache::MAX_REFUSALS;

    let warnings = Arc::new(AtomicUsize::new(0));
    let subscriber =
        crate::tests::support::EventCounter::new("ktx2_image_refused", Arc::clone(&warnings));
    tracing::subscriber::with_default(subscriber, || {
        let mut cache = cache_with(wgpu::Features::empty());
        let images: Vec<Image> = (0..=MAX_REFUSALS).map(|_| astc_image()).collect();
        for image in &images[..MAX_REFUSALS] {
            assert_eq!(load(&mut cache, image), astc_load());
        }
        assert_eq!(cache.refusals_kept(), if_refused(MAX_REFUSALS));
        // Drawn again, the first is the most recently drawn and the second the least.
        assert_eq!(load(&mut cache, &images[0]), astc_load());
        assert_eq!(load(&mut cache, &images[MAX_REFUSALS]), astc_load());
        assert_eq!(cache.refusals_kept(), if_refused(MAX_REFUSALS));
        assert_eq!(
            warnings.load(Ordering::Relaxed),
            if_refused(MAX_REFUSALS + 1)
        );

        assert_eq!(load(&mut cache, &images[0]), astc_load());
        for image in &images[2..] {
            assert_eq!(load(&mut cache, image), astc_load());
        }
        assert_eq!(
            warnings.load(Ordering::Relaxed),
            if_refused(MAX_REFUSALS + 1),
            "every kept refusal answers its draw"
        );
        assert_eq!(load(&mut cache, &images[1]), astc_load());
        assert_eq!(
            warnings.load(Ordering::Relaxed),
            if_refused(MAX_REFUSALS + 2),
            "the evicted refusal's image is tried again"
        );
        assert_eq!(
            cache.take_ktx2_work().images_refused,
            if_refused(MAX_REFUSALS + 2) as u64
        );
    });
}

/// A `Critical` reclaim drops every refusal, whose key holds its image's blocks, and the next
/// draw of the image is tried and warned about again; the ledger's eviction of the cache,
/// which a `Moderate` reclaim runs, keeps them.
///
/// In a build without `ktx2-software-decode`, an empty
/// `TextureCache::release_refusals`, which `FramePainter::reclaim` calls
/// under `Critical`, keeps the image, and its next draw warns nothing.
#[test]
fn a_critical_reclaim_drops_the_refusals_and_a_moderate_one_keeps_them() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use crate::resources::memory::{MemoryClass, evict_class};

    let warnings = Arc::new(AtomicUsize::new(0));
    let subscriber =
        crate::tests::support::EventCounter::new("ktx2_image_refused", Arc::clone(&warnings));
    tracing::subscriber::with_default(subscriber, || {
        let mut cache = cache_with(wgpu::Features::empty());
        let ledger = MemoryLedger::default();
        let image = astc_image();
        assert_eq!(load(&mut cache, &image), astc_load());
        let _ = evict_class(&ledger, &mut [&mut cache], MemoryClass::Cache);
        assert_eq!(cache.refusals_kept(), if_refused(1));
        assert_eq!(load(&mut cache, &image), astc_load());
        assert_eq!(warnings.load(Ordering::Relaxed), if_refused(1));

        let _ = evict_class(&ledger, &mut [&mut cache], MemoryClass::Cache);
        cache.release_refusals();
        assert_eq!(cache.refusals_kept(), 0);
        assert_eq!(load(&mut cache, &image), astc_load());
        assert_eq!(warnings.load(Ordering::Relaxed), if_refused(2));
        assert_eq!(
            cache.take_ktx2_work(),
            Ktx2Work {
                // A build that decodes `ASTC` decodes again what each eviction dropped.
                levels_decoded: if astc_is_refused() { 0 } else { 6 },
                images_refused: if_refused(2) as u64,
            }
        );
    });
}
