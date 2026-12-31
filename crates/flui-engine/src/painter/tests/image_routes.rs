//! An image whose texels are opaque or premultiplied is interpolated by the sampler, and one
//! of straight texels by the shader's walk over them (ADR-0501 §1). Both read the same picture.
use super::clip_frames::Stage;
use super::image_sampling::{Placement, SIZE, Texels, on_route, painter, render};
use super::*;
use crate::{
    resources::texture_cache::TexelRoute,
    resources::{
        memory::MemoryLedger,
        texture_cache::{TexelAlpha, TextureCache, TextureKey},
    },
};
use flui_foundation::geometry::{Offset, Rect};
use flui_painting::{
    paint::{BlendMode, FilterQuality, Image, ImageRange, Ktx2Format, Ktx2Image, Paint},
    styling::Color,
};

/// `texel` over a `side` by `side` image, in bytes and in half floats.
fn in_bytes_and_floats(side: u32, texel: impl Fn(u32, u32) -> [u8; 4]) -> [Image; 2] {
    let texels = Texels::new(side, side, texel);
    [texels.image(), texels.half_floats()]
}

/// A picture of smooth and sharp parts, opaque but for the texel at `(0, 0)`: a gradient
/// along each axis under a grid of dark lines.
fn lines(side: u32) -> impl Fn(u32, u32) -> [u8; 4] {
    move |x, y| {
        let ramp = |at: u32| (at * 255 / (side - 1)) as u8;
        let line = x % 7 == 3 || y % 11 == 5;
        let blue = if line { 40 } else { 200 };
        let alpha = if (x, y) == (0, 0) { 254 } else { 255 };
        [ramp(x), ramp(y), blue, alpha]
    }
}

/// The same picture through holes: a transparent texel, bright green, beside each opaque one
/// on some rows, and a ramp of alpha on the others.
fn glass(side: u32) -> impl Fn(u32, u32) -> [u8; 4] {
    let lines = lines(side);
    move |x, y| {
        let [red, green, blue, _] = lines(x, y);
        if y % 5 < 2 {
            if x % 3 == 0 {
                [0, 255, 0, 0]
            } else {
                [red, green, blue, 255]
            }
        } else {
            [red, green, blue, (x * 255 / (side - 1)) as u8]
        }
    }
}

/// The sampler over premultiplied bytes and the walk over straight half floats read the same
/// picture at every quality: magnified and minified, turned and stretched so that a footprint
/// takes several points, whole, cropped off the grid of the chain, of a side the chain halves
/// unevenly, and from an atlas page of either kind, up to the edge of the crop.
///
/// Red-check: leave `read_at` out of `texture_image.wgsl`, clamp no read of a level in
/// `texture_sampled.wgsl`, or premultiply no upload, and a case fails.
/// ```diff
/// src/shaders/texture_image.wgsl
/// -color = read_point(in, read_at(in, in.uv));
/// +color = read_point(in, in.uv);
/// ```
/// ```diff
/// src/shaders/texture_sampled.wgsl
/// -let at = clamp(uv, clamps.xy, clamps.zw);
/// +let at = uv;
/// ```
/// ```diff
/// src/resources/texture_cache/rows.rs
/// -for texel in texels.as_chunks_mut::<4>().0 {
/// +for texel in texels.as_chunks_mut::<4>().0.iter_mut().take(0) {
/// ```
#[test]
fn the_sampler_and_the_walk_read_the_same_picture() {
    let (device, queue) = test_device_and_queue();
    use FilterQuality::{High, Low, Medium};
    let placements = |side: f64| {
        let fit = f64::from(SIZE) / side;
        [
            (
                "magnified",
                Placement::new([4.0, 4.0], 0.0, [fit * 1.7, fit * 1.7]),
            ),
            (
                "minified",
                Placement::new([4.0, 4.0], 0.0, [fit * 0.31, fit * 0.31]),
            ),
            (
                "turned",
                Placement::new([60.25, 6.0], 0.5, [fit * 0.6, fit * 0.6]),
            ),
            (
                "stretched",
                Placement::new([40.0, 6.0], 0.3, [fit * 0.2, fit * 0.7]),
            ),
        ]
    };
    // One side above the atlas's and one below it. Both odd: no pixel of a quad on whole pixels
    // has its centre between two texels, where the nearest is either.
    for side in [509, 47] {
        let qualities = [FilterQuality::None, Low, Medium, High];
        let extent = f64::from(side);
        let sources = [
            ("whole", Rect::from_xywh(0.0, 0.0, extent, extent)),
            (
                "cropped",
                Rect::from_ltrb(extent * 0.13, extent * 0.21, extent * 0.87, extent * 0.93),
            ),
        ];
        let pictures = [
            ("lines", in_bytes_and_floats(side, lines(side))),
            ("glass", in_bytes_and_floats(side, glass(side))),
        ];
        // One painter, so that each picture is uploaded once.
        let mut painter = painter(&device, &queue);
        for (placed, placement) in placements(extent) {
            for (cut, src) in sources {
                for quality in qualities {
                    for (picture, images) in &pictures {
                        let paint = Paint::fill(Color::WHITE).with_filter_quality(quality);
                        let [sampled, walked] = images.each_ref().map(|image| {
                            render(
                                &mut painter,
                                &device,
                                &queue,
                                wgpu::Color::TRANSPARENT,
                                |canvas| {
                                    canvas.save();
                                    canvas.transform(placement.matrix);
                                    canvas.draw_image_region(image.clone(), src, src, Some(&paint));
                                    canvas.restore();
                                },
                            )
                            .pixels
                        });
                        let worst = sampled
                            .iter()
                            .zip(&walked)
                            .map(|(one, other)| one.abs_diff(*other))
                            .max();
                        // The sampler rounds its weights to eight bits, and the levels of a
                        // chain of bytes are rounded once each.
                        assert!(
                            worst <= Some(3),
                            "{side} {picture} {placed} {cut} {quality:?}: {worst:?} codes apart"
                        );
                        assert!(
                            sampled
                                .as_chunks::<4>()
                                .0
                                .iter()
                                .filter(|pixel| pixel[3] > 0)
                                .count()
                                > 500,
                            "{side} {picture} {placed} {cut} {quality:?} draws the picture"
                        );
                    }
                }
            }
        }
    }
}

/// The sampler reads an image that is opaque, which a `KTX2` image says by its format or its
/// blocks, and one whose bytes the upload premultiplies: in the atlas, in a texture of its own, in
/// tiles and in a mip chain, from bytes and from a plain or a decoded `KTX2` image, with a range
/// or without. The walk is left with half floats and with blocks the device samples, of which one
/// lets light through. The entry of a shader that takes the texels as they are given is never
/// premultiplied, and the one of a shader that tiles the image is the draw's, unless that is in
/// the atlas.
///
/// Red-check: stop `opaque_pixels` a run early, answer `true` for `BC1` RGBA in
/// `Ktx2Image::is_opaque`, or answer `false` for a kind of image in `TextureKey::drawn`, and a
/// case fails.
/// ```diff
/// src/resources/texture_cache/rows.rs
/// -ImagePixels::Rgba8 => bytes.as_chunks::<4>().0.chunks(RUN).all(|run| {
/// +ImagePixels::Rgba8 => bytes.as_chunks::<4>().0.chunks(RUN).rev().skip(1).all(|run| {
/// ```
/// ```diff
/// /crates/flui-painting/src/paint/ktx2/opacity.rs
/// -level.as_chunks::<8>().0.iter().all(bc1_is_opaque)
/// +true
/// ```
/// ```diff
/// src/resources/texture_cache.rs
/// -ImageContent::Ktx2(ktx2) => !ktx2.is_opaque(),
/// +ImageContent::Ktx2(_) => false,
/// ```
/// ```diff
/// src/resources/texture_cache.rs
/// -_ => image.pixels() == ImagePixels::Rgba8,
/// +_ => false,
/// ```
#[test]
fn the_sampler_reads_premultiplied_and_opaque_images_and_the_walk_any_other() {
    use crate::tests::support::{BC1_BLACK, two_level_ktx2};
    use TexelAlpha::{Opaque, Premultiplied, Straight};
    use wgpu::Features;

    /// White under the four-colour mode, which has no transparent texel.
    const BC1_WHITE: [u8; 8] = [0xFF, 0xFF, 0, 0, 0, 0, 0, 0];

    let bytes = |side: u32, last: u8| {
        Texels::new(side, side, |x, y| {
            let alpha = if x + 1 == side && y + 1 == side {
                last
            } else {
                255
            };
            [9, 90, 200, alpha]
        })
        .image()
    };
    let floats = |last: u8| {
        Texels::new(40, 40, |x, y| {
            let alpha = if (x, y) == (39, 39) { last } else { 255 };
            [255, 0, 255, alpha]
        })
        .half_floats()
    };
    let hdr = |image: Image| {
        image
            .try_with_range(ImageRange::Hdr)
            .expect("decoded pixels take a range")
    };
    let compressed = Features::TEXTURE_COMPRESSION_BC;
    let none = Features::empty();
    let red = [255, 0, 0, 255];
    let glass = [255, 0, 0, 254];
    let cases = [
        ("a slot of the atlas", none, bytes(40, 255), Opaque),
        (
            "a slot of the atlas, one texel glass",
            none,
            bytes(40, 254),
            Premultiplied,
        ),
        ("a texture of its own", none, bytes(600, 255), Opaque),
        (
            "a texture of its own, one texel glass",
            none,
            bytes(600, 254),
            Premultiplied,
        ),
        (
            "bytes under a range",
            none,
            hdr(bytes(40, 254)),
            Premultiplied,
        ),
        ("half floats", none, floats(255), Opaque),
        ("half floats, one texel glass", none, floats(254), Straight),
        (
            "half floats under a range, one texel glass",
            none,
            hdr(floats(254)),
            Straight,
        ),
        (
            "opaque half floats under a range",
            none,
            hdr(floats(255)),
            Opaque,
        ),
        (
            "BC1 RGB",
            compressed,
            two_level_ktx2(Ktx2Format::Bc1RgbUnorm, &BC1_BLACK),
            Opaque,
        ),
        (
            "BC1 RGB decoded",
            none,
            two_level_ktx2(Ktx2Format::Bc1RgbUnorm, &BC1_BLACK),
            Opaque,
        ),
        (
            "BC1 RGBA",
            compressed,
            two_level_ktx2(Ktx2Format::Bc1RgbaUnorm, &BC1_BLACK),
            Straight,
        ),
        (
            "BC1 RGBA of opaque blocks",
            compressed,
            two_level_ktx2(Ktx2Format::Bc1RgbaUnorm, &BC1_WHITE),
            Opaque,
        ),
        (
            "BC1 RGBA decoded",
            none,
            two_level_ktx2(Ktx2Format::Bc1RgbaUnorm, &BC1_BLACK),
            Premultiplied,
        ),
        (
            "plain KTX2",
            none,
            two_level_ktx2(Ktx2Format::Rgba8Unorm, &red),
            Opaque,
        ),
        (
            "plain KTX2, glass",
            none,
            two_level_ktx2(Ktx2Format::Rgba8Unorm, &glass),
            Premultiplied,
        ),
    ];
    for (case, features, image, alpha) in cases {
        let route = if alpha == Straight {
            TexelRoute::Walked
        } else {
            TexelRoute::Sampled
        };
        for mip_chain in [false, true] {
            let mut cache = cache_with(features);
            let mut ledger = MemoryLedger::default();
            let drawn = cache
                .load_admitted(TextureKey::drawn(&image, mip_chain), &mut ledger)
                .expect("the image uploads");
            assert_eq!(
                (drawn.alpha, drawn.route()),
                (alpha, route),
                "{case}, chain {mip_chain}"
            );
            let given = cache
                .load_admitted(TextureKey::as_given(&image, mip_chain), &mut ledger)
                .expect("the image uploads as it is given")
                .alpha;
            let as_given = if alpha == Premultiplied {
                Straight
            } else {
                alpha
            };
            assert_eq!(given, as_given, "{case} as given, chain {mip_chain}");
            let drawn = cache
                .get(&TextureKey::drawn(&image, mip_chain))
                .expect("still cached");
            // In the atlas or in whole cells, with texels past the image's.
            let (is_apart, generation) = (drawn.uv_rect.is_some(), drawn.generation);
            let own = cache
                .load_admitted(TextureKey::standalone(&image, mip_chain), &mut ledger)
                .expect("the image uploads into a texture of its own");
            assert_eq!(
                (own.alpha, own.uv_rect),
                (alpha, None),
                "{case} to be tiled, chain {mip_chain}"
            );
            assert_eq!(
                own.generation == generation,
                !is_apart,
                "{case}: a texture of the image's texels alone serves both draws, chain {mip_chain}"
            );
        }
    }
    for (last, alpha) in [(255, Opaque), (254, Premultiplied)] {
        let mut cache = cache_with(none);
        cache.set_max_side(300);
        let cached = cache
            .load_tiled_image_admitted(&bytes(600, last), &mut MemoryLedger::default())
            .expect("the tiles upload");
        assert_eq!(cached.alpha, alpha, "tiles, last alpha {last}");
        assert_eq!(cached.route(), TexelRoute::Sampled);
    }
}

/// Blocks no upload multiplies are held once whoever reads them: a draw or a shader that takes the
/// texels as they are given.
///
/// Red-check: answer the key itself in `TextureKey::entry`, and a second texture is counted.
/// ```diff
/// src/resources/texture_cache.rs
/// -if is_entry {
/// +if true || is_entry {
/// ```
#[test]
fn blocks_are_held_once_for_a_draw_and_a_program() {
    use crate::tests::support::{BC1_BLACK, two_level_ktx2};

    let mut cache = cache_with(wgpu::Features::TEXTURE_COMPRESSION_BC);
    let mut ledger = MemoryLedger::default();
    let blocks = two_level_ktx2(Ktx2Format::Bc1RgbaUnorm, &BC1_BLACK);
    let [drawn, given] = [
        TextureKey::drawn(&blocks, true),
        TextureKey::as_given(&blocks, true),
    ]
    .map(|key| {
        let loaded = cache
            .load_admitted(key.clone(), &mut ledger)
            .expect("the blocks upload")
            .generation;
        assert!(cache.is_placed(&key, loaded));
        loaded
    });
    assert_eq!(drawn, given);
}

/// Blocks the device does not sample and nothing here decodes are refused once for whoever reads
/// them.
///
/// The refusal stands under `TextureKey::refusal`, which the keys of both readers answer alike.
#[cfg(not(feature = "ktx2-software-decode"))]
#[test]
fn blocks_nothing_reads_are_refused_once_for_a_draw_and_a_program() {
    let mut cache = cache_with(wgpu::Features::TEXTURE_COMPRESSION_BC);
    let mut ledger = MemoryLedger::default();
    let refused = crate::tests::support::two_level_ktx2(Ktx2Format::Astc4x4RgbaUnorm, &[0; 16]);
    for key in [
        TextureKey::drawn(&refused, true),
        TextureKey::as_given(&refused, true),
    ] {
        assert!(cache.load_admitted(key, &mut ledger).is_err());
    }
    assert_eq!(cache.take_ktx2_work().images_refused, 1);
}

/// A cache of a no-op device with `features`.
fn cache_with(features: wgpu::Features) -> TextureCache {
    let (device, queue) = crate::tests::support::noop_device_and_queue_with(features);
    let mipmaps = crate::resources::mipmap::GpuMipmapGenerator::new(
        &device,
        crate::device::pipeline_device::PipelineSource::default(),
    );
    TextureCache::new(device, queue, mipmaps)
}

/// A chained image takes whole cells of 16 texels along each side the device has room for them,
/// and is charged for them.
///
/// Red-check: leave the device's side or the added texels out of `upload_standalone`, or count the
/// levels by the held sides.
/// ```diff
/// src/resources/texture_cache.rs
/// -cells if cells <= self.max_side => cells,
/// -_ => side,
/// +cells => cells,
/// ```
/// ```diff
/// src/resources/texture_cache.rs
/// -let level_zero = held_width as usize * held_height as usize * pixels.bytes_per_pixel();
/// +let level_zero = width as usize * height as usize * pixels.bytes_per_pixel();
/// ```
/// ```diff
/// src/resources/texture_cache.rs
/// -width.max(height).ilog2() + 1
/// +held_width.max(held_height).ilog2() + 1
/// ```
#[test]
fn a_chained_image_takes_whole_cells_within_the_devices_side() {
    let mut cache = cache_with(wgpu::Features::empty());
    cache.set_max_side(600);
    for ([width, height], held) in [
        ([511, 40], [512, 48]),
        ([599, 40], [599, 48]),
        ([300, 599], [304, 599]),
        ([300, 1], [304, 16]),
    ] {
        let bytes = vec![255; width as usize * height as usize * 4];
        let image = Image::from_rgba8(width, height, bytes);
        let cached = cache
            .load_admitted(
                TextureKey::drawn(&image, true),
                &mut MemoryLedger::default(),
            )
            .expect("the image uploads");
        assert_eq!(cached.texels_held([width, height]), held);
        let level_zero = u64::from(held[0] * held[1] * 4);
        assert_eq!(cached.size_bytes, level_zero + level_zero / 3);
        // No level past the last of the image's own chain: each is a pass.
        assert_eq!(
            cached.view.texture().mip_level_count(),
            width.max(height).ilog2() + 1
        );
    }
    // One texel has no level after it, so nothing is repeated.
    let texel = crate::tests::support::half_float_image(1, 1, &[255; 4]);
    let cached = cache
        .load_admitted(
            TextureKey::drawn(&texel, true),
            &mut MemoryLedger::default(),
        )
        .expect("the image uploads");
    assert_eq!(cached.view.texture().width(), 1);
}

/// A draw at a scale between two levels shows each by its share, over the levels a `KTX2` image
/// brings: the sampler where they are opaque or premultiplied, the walk over translucent blocks,
/// which are decoded for the sampler where the device has no `BC3`.
///
/// Red-check: leave the share out of `read_point` in `texture_image.wgsl`, or mix the two levels
/// the other way, and a colour is a level's own; multiply no plain level in
/// `TextureCache::upload_ktx2_texture`, and one is as bright as if it were opaque.
/// ```diff
/// src/shaders/texture_image.wgsl
/// -if (share == 0.0) {
/// +if (share >= 0.0) {
/// ```
/// ```diff
/// src/shaders/texture_image.wgsl
/// -return mix(color, read_level(in, uv, in.far, level + 1), share);
/// +return mix(read_level(in, uv, in.far, level + 1), color, share);
/// ```
/// ```diff
/// src/resources/texture_cache.rs
///  let mut texels = Cow::Borrowed(level.bytes());
///  if alpha == TexelAlpha::Premultiplied {
/// -premultiply_rgba8(texels.to_mut());
/// +let _ = &mut texels;
/// ```
#[test]
fn a_scale_between_two_levels_mixes_them() {
    let (device, queue) = test_device_and_queue();
    let mut painter = painter(&device, &queue);
    let plain = |alpha: u8| {
        let level = |side: usize, texel: [u8; 4]| texel.repeat(side * side);
        let levels = [level(64, [255, 0, 0, alpha]), level(32, [0, 0, 255, alpha])];
        Ktx2Image::encode(Ktx2Format::Rgba8Unorm, 64, 64, &levels).expect("encodes")
    };
    let blocks = |alpha: u8| {
        let block =
            |[low, high]: [u8; 2]| [alpha, alpha, 0, 0, 0, 0, 0, 0, low, high, 0, 0, 0, 0, 0, 0];
        // Red and blue in five bits, six of green between them.
        let levels = [block([0, 0xF8]).repeat(256), block([0x1F, 0]).repeat(64)];
        Ktx2Image::encode(Ktx2Format::Bc3RgbaUnorm, 64, 64, &levels).expect("encodes")
    };
    for (alpha, encoded) in [(255, plain(255)), (100, plain(100)), (100, blocks(100))] {
        let image = Image::from_ktx2_bytes(&encoded).expect("parses");
        let format = Ktx2Image::parse(&encoded).expect("parses").format();
        for side in [60_u32, 54, 45, 38] {
            let paint = Paint::fill(Color::WHITE).with_filter_quality(FilterQuality::Medium);
            let extent = f64::from(side);
            let frame = render(
                &mut painter,
                &device,
                &queue,
                wgpu::Color::BLACK,
                |canvas| {
                    canvas.draw_image(
                        image.clone(),
                        Rect::from_xywh(0.0, 0.0, extent, extent),
                        Some(&paint),
                    );
                },
            );
            let share = (64.0 / extent).log2();
            let expected = [1.0 - share, 0.0, share].map(|part| part * f64::from(alpha));
            let shown = frame.pixels.as_chunks::<4>().0[(SIZE * 20 + 20) as usize];
            for (channel, expected) in expected.into_iter().enumerate() {
                assert!(
                    (f64::from(shown[channel]) - expected).abs() <= 3.0,
                    "{side} pixels, {format:?}, alpha {alpha}: {shown:?} at {share:.3}"
                );
            }
        }
    }
}

/// A translucent image of blocks shows the same colour whether its blocks reach the device or are
/// decoded for the upload, as one of a side no whole blocks cover is on every device.
///
/// Red-check: multiply no decoded level in `TextureCache::upload_ktx2_texture` and the second image
/// shows its colour as if it were opaque.
/// ```diff
/// src/resources/texture_cache.rs
/// -premultiply_rgba8(&mut rgba);
/// +let _ = &mut rgba;
/// ```
#[test]
fn translucent_blocks_show_one_colour_sampled_or_decoded() {
    // Alpha 100 at each texel, and red under it.
    const GLASS: [u8; 16] = [100, 100, 0, 0, 0, 0, 0, 0, 0x00, 0xF8, 0, 0, 0, 0, 0, 0];
    let (device, queue) = test_device_and_queue();
    let mut painter = painter(&device, &queue);
    for side in [8, 6] {
        let blocks = [GLASS.repeat(4)];
        let encoded = Ktx2Image::encode(Ktx2Format::Bc3RgbaUnorm, side, side, &blocks)
            .expect("two by two blocks hold either side");
        let image = Image::from_ktx2_bytes(&encoded).expect("parses");
        let frame = render(
            &mut painter,
            &device,
            &queue,
            wgpu::Color::BLACK,
            |canvas| {
                canvas.draw_image(image, Rect::from_xywh(0.0, 0.0, 40.0, 40.0), None);
            },
        );
        let [red, green, blue, _] = pixel_at(&frame.pixels, SIZE, 20, 20);
        assert!(
            red.abs_diff(100) <= 1 && (green, blue) == (0, 0),
            "side {side}: {:?}",
            [red, green, blue]
        );
    }
}

/// An image drawn at its own size shows its own texels at every quality, whole and cropped,
/// whatever its side: no pixel is mixed with its neighbour or with a coarser level. A sampler
/// that interpolates takes the texel's centre to 1/256 of a texel, so a neighbour may move a
/// colour by one code; the nearest texel is the texel.
///
/// Red-check: add one to the level in `read_point` of `texture_image.wgsl` and a pixel is a mean
/// of four texels.
/// ```diff
/// src/shaders/texture_image.wgsl
/// -let level = i32(in.read & READ_LEVEL_MASK);
/// +let level = i32(in.read & READ_LEVEL_MASK) + 1;
/// ```
#[test]
fn an_image_at_its_own_size_shows_its_texels() {
    let (device, queue) = test_device_and_queue();
    let mut painter = painter(&device, &queue);
    for side in [48, 75, 100, 120] {
        let texel = |x: u32, y: u32| [(x * 2) as u8, (y * 2) as u8, ((x ^ y) * 90) as u8, 255];
        let image = Texels::new(side, side, texel).image();
        for start in [0, 5] {
            let extent = f64::from(side - start);
            let src = Rect::from_xywh(f64::from(start), f64::from(start), extent, extent);
            for quality in [
                FilterQuality::None,
                FilterQuality::Low,
                FilterQuality::Medium,
                FilterQuality::High,
            ] {
                let paint = Paint::fill(Color::WHITE).with_filter_quality(quality);
                let within = u8::from(quality != FilterQuality::None);
                let frame = render(
                    &mut painter,
                    &device,
                    &queue,
                    wgpu::Color::TRANSPARENT,
                    |canvas| {
                        canvas.draw_image_region(
                            image.clone(),
                            src,
                            Rect::from_xywh(3.0, 7.0, extent, extent),
                            Some(&paint),
                        );
                    },
                );
                for y in 0..side - start {
                    for x in 0..side - start {
                        let shown = pixel_at(&frame.pixels, SIZE, x + 3, y + 7);
                        let texel = texel(x + start, y + start);
                        assert!(
                            shown
                                .iter()
                                .zip(texel)
                                .all(|(a, b)| a.abs_diff(b) <= within),
                            "side {side} from {start}, {quality:?}, pixel ({x}, {y}): \
                             {shown:?} for {texel:?}"
                        );
                    }
                }
            }
        }
    }
}

/// A minified crop takes nothing from the texels beside it, at any scale and offset, through
/// levels an odd side halves unevenly and between two of them: the crop is white and what
/// surrounds it green, so a pixel of a neighbour is greener than it is red.
///
/// Red-check: let `TexelWindow::halved` keep every texel the window touches, or clamp the second
/// level to the first's, and a crop turns green.
/// ```diff
/// src/record/texel_read.rs
/// -let start = first.div_ceil(2);
/// -let past = (end + 2).saturating_sub(reach) / 2;
/// +let start = first / 2;
/// +let past = end.div_ceil(2) + 0 * reach;
/// ```
/// ```diff
/// src/record/texel_read.rs
/// -far: far.map_or([0.0; 4], |far| far.centres()),
/// +far: near.centres(),
/// ```
#[test]
fn a_minified_crop_takes_nothing_from_its_neighbours() {
    const SIDE: u32 = 509;
    let (device, queue) = test_device_and_queue();
    let crops = [
        [101, 200, 230, 330],
        [256, 1, 400, 96],
        [377, 390, 508, 508],
    ];
    let within = |[left, top, right, bottom]: [u32; 4], x: u32, y: u32| {
        (left..right).contains(&x) && (top..bottom).contains(&y)
    };
    let texels = Texels::new(SIDE, SIDE, |x, y| {
        if crops.iter().any(|&crop| within(crop, x, y)) {
            [255, 255, 255, 255]
        } else {
            [0, 255, 0, 255]
        }
    });
    let mut painter = painter(&device, &queue);
    for route in [TexelRoute::Sampled, TexelRoute::Walked] {
        let image = on_route(&texels, route);
        for crop in crops {
            let [left, top, right, bottom] = crop.map(f64::from);
            let src = Rect::from_ltrb(left, top, right, bottom);
            for (scale, turn) in [
                (0.71, 0.0),
                (0.4, 0.3),
                (0.23, 0.0),
                (0.13, 0.7),
                (0.06, 0.0),
            ] {
                let placement = Placement::new([50.0, 10.0], turn, [scale, scale * 0.8]);
                for quality in [FilterQuality::Medium, FilterQuality::High] {
                    let paint = Paint::fill(Color::WHITE).with_filter_quality(quality);
                    let frame = render(
                        &mut painter,
                        &device,
                        &queue,
                        wgpu::Color::BLACK,
                        |canvas| {
                            canvas.save();
                            canvas.transform(placement.matrix);
                            canvas.draw_image_region(
                                image.clone(),
                                src,
                                Rect::from_xywh(0.0, 0.0, src.width(), src.height()),
                                Some(&paint),
                            );
                            canvas.restore();
                        },
                    );
                    let pixels = frame.pixels.as_chunks::<4>().0;
                    let greenest = pixels.iter().map(|p| p[1].saturating_sub(p[0])).max();
                    assert_eq!(
                        greenest,
                        Some(0),
                        "{route:?} {crop:?} at {scale} turned {turn}, {quality:?}"
                    );
                    assert!(
                        pixels.iter().filter(|pixel| pixel[0] > 100).count() >= 20,
                        "{route:?} {crop:?} at {scale} turned {turn}, {quality:?} is drawn"
                    );
                }
            }
        }
    }
}

/// Images between pixels cost a frame what the same images on whole pixels cost: no pass of its
/// own, no four samples, no mask, no draw more, and a mode a device of two blend sources mixes in
/// place is mixed in place.
#[test]
fn a_turned_image_costs_what_a_level_one_does() {
    let image = Image::from_rgba8(8, 8, vec![200; 8 * 8 * 4]);
    let Some(mut stage) = Stage::with_two_blend_sources(true, (96, 96)) else {
        return;
    };
    for mode in [BlendMode::SrcOver, BlendMode::Src, BlendMode::DstIn] {
        let [level, turned] = [0.0_f32, 0.3].map(|turn| {
            let draw = |painter: &mut FramePainter| {
                painter.translate(Offset::new(48.0, 48.0));
                painter.rotate(turn);
                for left in [-30.0, 4.0] {
                    let place = Rect::from_xywh(left, -10.0, 26.0, 20.0);
                    painter.draw_image(&image, place, mode);
                }
            };
            stage.frame(draw).expect("the frame renders");
            stage.frame(draw).expect("the frame renders").work
        });
        assert_eq!(turned, level, "{mode:?}");
        assert_eq!(level.multisample_passes, 0);
    }
    // `Plus` may not fold a partial coverage into its source on any device: each image with a smooth
    // side is drawn apart, as one under a smooth clip is.
    let passes = [0.0_f32, 0.3].map(|turn| {
        let draw = |painter: &mut FramePainter| {
            painter.translate(Offset::new(48.0, 48.0));
            painter.rotate(turn);
            for left in [-30.0, 4.0] {
                let place = Rect::from_xywh(left, -10.0, 26.0, 20.0);
                painter.draw_image(&image, place, BlendMode::Plus);
            }
        };
        stage.frame(draw).expect("the frame renders");
        stage
            .frame(draw)
            .expect("the frame renders")
            .work
            .render_passes
    });
    assert_eq!(
        passes,
        [1, 5],
        "an isolation and its composite for each image"
    );
}

/// An image shader and a program read an image of one quality from one texture.
///
/// Red-check: load `TextureKey::as_given` for every slot in `resolve_program_slots`, and the cache
/// holds a second texture.
/// ```diff
/// src/filters/program.rs
/// -let key = if image_shader.filter_quality == Some(FilterQuality::None) {
/// +let key = if true || image_shader.filter_quality == Some(FilterQuality::None) {
/// ```
#[test]
fn a_program_and_an_image_shader_share_a_texture() {
    use flui_painting::paint::{FragmentProgram, ImageShader, ImageSlot, Shader, TileMode};

    let program = FragmentProgram::try_new(
        "shows its image",
        "fn flui_fragment(_at: vec2<f32>, uv: vec2<f32>) -> vec4<f32> { return flui_image(0u, uv); }",
        0,
    )
    .expect("a valid program");
    let (device, queue) = test_device_and_queue();
    let texels = (0..20 * 20).flat_map(|at| [at as u8, 7, 90, 120]);
    let image = Image::from_rgba8(20, 20, texels.collect());
    for quality in [
        FilterQuality::Low,
        FilterQuality::Medium,
        FilterQuality::High,
    ] {
        let shader = || {
            ImageShader::from_image(image.clone(), TileMode::Repeat, TileMode::Clamp)
                .with_filter_quality(quality)
        };
        let slotted = program
            .shader()
            .try_image(ImageSlot::SLOT_0, shader())
            .expect("the first slot is there");
        let mut painter = painter(&device, &queue);
        let mut fill = |shader| {
            let paint = Paint::fill(Color::WHITE).with_shader(shader);
            render(
                &mut painter,
                &device,
                &queue,
                wgpu::Color::WHITE,
                |canvas| canvas.draw_rect(Rect::from_xywh(0.0, 0.0, 10.0, 10.0), &paint),
            );
            let reads_levels = quality != FilterQuality::Low;
            let cache = painter.texture_cache_mut();
            let key = TextureKey::standalone(&image, reads_levels);
            let held = cache.get(&key).expect("the image has a texture of its own");
            let as_given = TextureKey::as_given(&image, reads_levels);
            (held.generation, cache.textures_contains_test(&as_given))
        };
        let (first, _) = fill(Shader::Image(shader()));
        assert_eq!(
            fill(Shader::fragment(slotted)),
            (first, false),
            "{quality:?}"
        );
    }
}
