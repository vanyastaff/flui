//! An image larger than the texture side read from the levels of its chain that fit
//! (ADR-0457 §3): every reader shows it as it shows the same image on a device whose texture holds
//! it whole.
use super::image_sampling::{Placement, SIZE, Texels, draw_placed, painter, render};
use super::*;
use crate::resources::texture_cache::{TextureKey, TextureLoadError};
use flui_foundation::{
    RenderId,
    geometry::{Matrix4, Point},
};
use flui_layer::{BoundaryContent, Chunk, Scene, SceneOp, SceneOwner, SurfaceKey};
use flui_painting::{
    Alignment, BoxFit, Canvas, ImagePlacement, VertexMesh,
    paint::{
        BlendMode, FilterQuality, FragmentProgram, GainMap, GainMapChannels, GainMapMetadata,
        GainMapPixels, Image, ImagePixels, ImageRange, ImageRepeat, ImageShader, ImageSlot,
        Ktx2Format, Ktx2Image, Paint, Shader, TileMode, VertexBlendMode, VertexMode,
    },
    scene3d::{Card3d, CardScene3d},
    styling::Color,
};

/// The image is twice this wide, so the first level that fits is level one.
const MAX_SIDE: u32 = 32;
const SIDES: [u32; 2] = [64, 48];
/// How far the display goes past SDR white: a gain map is applied in full.
const HEADROOM: f32 = 4.0;

/// A texel of a picture whose colours and alpha change slowly, so that levels are close.
fn slow(x: u32, y: u32) -> [u8; 4] {
    let alpha = 255 - (x * 2) as u8;
    [(x * 4) as u8, (y * 5) as u8, 90, alpha]
}

/// A texel of a picture with a detail of one texel, which a read of level zero alone would alias.
fn detailed(x: u32, y: u32) -> [u8; 4] {
    let alpha = if (x / 8 + y / 8).is_multiple_of(2) {
        255
    } else {
        120
    };
    let checker = if (x + y).is_multiple_of(2) { 240 } else { 20 };
    [(x * 4) as u8, (y * 5) as u8, checker, alpha]
}

/// `texels` as pixels of a byte a channel and of half a float.
fn decoded(texels: &Texels) -> [Image; 2] {
    [texels.image(), texels.half_floats()]
}

/// The two frames of `draw`: of an image past a texture side of [`MAX_SIDE`], and of one a texture
/// holds whole.
fn past_the_side_and_whole(draw: impl Fn(&mut Canvas)) -> [Vec<u8>; 2] {
    past_the_side_and_whole_at(HEADROOM, draw)
}

/// [`past_the_side_and_whole`] on a display that goes `headroom` past SDR white.
fn past_the_side_and_whole_at(headroom: f32, draw: impl Fn(&mut Canvas)) -> [Vec<u8>; 2] {
    let (device, queue) = test_device_and_queue();
    [Some(MAX_SIDE), None].map(|side| {
        let mut painter = painter(&device, &queue);
        painter.sample_images_for(headroom);
        if let Some(side) = side {
            painter.texture_cache_mut().set_max_side(side);
        }
        render(
            &mut painter,
            &device,
            &queue,
            wgpu::Color::WHITE,
            |canvas| draw(canvas),
        )
        .pixels
    })
}

/// No channel of the two frames is more than `within` codes apart, and at least `least` pixels
/// are drawn.
fn assert_same(case: &str, [reduced, whole]: &[Vec<u8>; 2], within: u8, least: usize) {
    let drawn = whole.as_chunks::<4>().0.iter().filter(|p| **p != [255; 4]);
    let drawn = drawn.count();
    assert!(drawn >= least, "{case}: {drawn} pixels drawn");
    let apart = reduced.iter().zip(whole).map(|(a, b)| a.abs_diff(*b)).max();
    assert!(apart <= Some(within), "{case}: {apart:?} codes apart");
}

/// An image draw that shows an image past the texture side at two fifths of its size reads the
/// levels a whole texture would have, under every route and with an alpha of its own. The scale is
/// one along both axes: a pixel longer than it is wide asks a whole texture for two points of a
/// finer level.
///
/// Red-check: leave `finer_step` out of `draws_tiles`, and the tiles alias the checker; count the
/// source in the image's texels in `LoadedImage::append`, and the footprint asks for a level more.
/// ```diff
/// src/resources/texture_cache.rs
/// -&& step < f64::from(level).exp2() * std::f64::consts::FRAC_1_SQRT_2
/// +&& step >= 0.0
/// ```
/// ```diff
/// src/record/batches/images.rs
/// -None => f64::from(self.sides[axis]) / own[axis],
/// +None => 1.0,
/// ```
#[test]
fn a_minified_image_past_the_texture_side_reads_the_levels_that_fit() {
    let texels = Texels::new(SIDES[0], SIDES[1], detailed);
    let placement = Placement::new([20.3, 14.6], 0.3, [0.4, 0.4]);
    let size = SIDES.map(f64::from);
    for image in decoded(&texels) {
        for quality in [FilterQuality::Medium, FilterQuality::High] {
            let case = format!("{:?}, {quality:?}", image.pixels());
            let frames = past_the_side_and_whole(|canvas| {
                draw_placed(canvas, image.clone(), &placement, quality, None);
            });
            assert_same(&case, &frames, 3, 350);
            let paint = Paint::fill(Color::WHITE).with_filter_quality(quality);
            let frames = past_the_side_and_whole(|canvas| {
                canvas.draw_image_repeat(
                    image.clone(),
                    Rect::from_xywh(3.0, 5.0, 110.0, 90.0),
                    ImageRepeat::Repeat,
                    Some(&paint),
                );
            });
            // A repeat at its own size asks for more than the levels hold, and takes tiles.
            assert_same(&format!("{case}, repeated"), &frames, 3, 9000);
            let sprite = Rect::from_ltrb(16.0, 16.0, 48.0, 40.0);
            let frames = past_the_side_and_whole(|canvas| {
                canvas.draw_atlas(
                    image.clone(),
                    vec![sprite],
                    vec![Matrix4::translation(9.0, 7.0, 0.0) * Matrix4::scaling(0.5, 0.5, 1.0)],
                    None,
                    BlendMode::SrcOver,
                    Some(&paint),
                );
                canvas.draw_image_region(
                    image.clone(),
                    sprite,
                    Rect::from_xywh(40.0, 40.0, size[0] / 4.0, size[1] / 4.0),
                    Some(&paint),
                );
            });
            assert_same(&format!("{case}, a part"), &frames, 3, 350);
        }
    }
}

/// The readers that sample one texture at any point: an image shader at every quality and tile
/// mode, a mesh and a program. The picture is one whose levels are close, since at `Low` they read
/// level zero of what they are given.
///
/// Red-check: leave the inverse map of `prepare_image_fill` in the image's own texels, and the
/// fill shows a quarter of the image.
/// ```diff
/// src/replay/flush/shader_fills.rs
/// -let inv_row0 = inv_row0.map(|texels| texels * (width as f32 / image.width() as f32));
/// -let inv_row1 = inv_row1.map(|texels| texels * (height as f32 / image.height() as f32));
/// ```
#[test]
fn every_reader_of_one_texture_draws_an_image_past_the_side() {
    let program = FragmentProgram::try_new(
        "an oversized slot",
        "fn flui_fragment(_at: vec2<f32>, uv: vec2<f32>) -> vec4<f32> {
            let read = flui_image(0u, uv);
            return vec4<f32>(read.rgb * read.a, read.a);
        }",
        0,
    )
    .expect("the program compiles");
    let texels = Texels::new(SIDES[0], SIDES[1], slow);
    let area = Rect::from_xywh(10.0, 12.0, 96.0, 72.0);
    let scaled = [[1.5, 0.0, 10.0], [0.0, 1.5, 12.0], [0.0, 0.0, 1.0]];
    for image in decoded(&texels) {
        for quality in [
            FilterQuality::Low,
            FilterQuality::Medium,
            FilterQuality::High,
        ] {
            let shader = |mode: TileMode| {
                ImageShader::from_image(image.clone(), mode, mode).with_filter_quality(quality)
            };
            for mode in [TileMode::Clamp, TileMode::Mirror] {
                let paint = Paint::fill(Color::WHITE)
                    .with_shader(Shader::image(shader(mode).with_transform(scaled)));
                let frames = past_the_side_and_whole(|canvas| canvas.draw_rect(area, &paint));
                let case = format!("{:?}, {quality:?}, {mode:?}", image.pixels());
                assert_same(&case, &frames, 6, 6500);
            }
            let corners = [
                (area.left(), area.top()),
                (area.right(), area.top()),
                (area.right(), area.bottom()),
                (area.left(), area.bottom()),
            ];
            let coordinates = [(0.0, 0.0), (64.0, 0.0), (64.0, 48.0), (0.0, 48.0)];
            let paint =
                Paint::fill(Color::WHITE).with_shader(Shader::image(shader(TileMode::Clamp)));
            let frames = past_the_side_and_whole(|canvas| {
                let mesh = VertexMesh::new(
                    VertexMode::TriangleFan,
                    corners.map(Point::from).to_vec(),
                    None,
                    Some(coordinates.map(Point::from).to_vec()),
                    vec![0, 1, 2, 3],
                );
                canvas.draw_vertices(mesh, VertexBlendMode::Modulate, &paint);
            });
            assert_same(&format!("a mesh, {quality:?}"), &frames, 6, 6500);
            let filled = program
                .shader()
                .try_image(ImageSlot::SLOT_0, shader(TileMode::Clamp))
                .expect("the first slot is there");
            let paint = Paint::fill(Color::WHITE).with_shader(Shader::Fragment(filled));
            let frames = past_the_side_and_whole(|canvas| canvas.draw_rect(area, &paint));
            assert_same(&format!("a program, {quality:?}"), &frames, 6, 6500);
        }
    }
}

/// A 3D card of an image past the texture side shows it.
///
/// Red-check: refuse such an image in `load_inner`, and the card is not drawn.
/// ```diff
/// src/resources/texture_cache.rs
///  let wants_mipmaps = key.mipmapped;
/// +if first_level(key.image_size(), self.max_side) > 0 {
/// +return Err(TextureLoadError::Invalid("past the side".to_string()));
/// +}
/// ```
#[test]
fn a_card_shows_an_image_past_the_texture_side() {
    let image = Texels::new(SIDES[0], SIDES[1], |x, y| {
        let [red, green, blue, _] = slow(x, y);
        [red, green, blue, 255]
    })
    .image();
    let frames = past_the_side_and_whole(|canvas| {
        canvas.draw_card_scene3d(
            Rect::from_xywh(0.0, 0.0, 128.0, 128.0),
            CardScene3d::new().with_card(Card3d::from_image(
                image.clone(),
                64.0,
                48.0,
                Matrix4::identity(),
            )),
        );
    });
    assert_same("a card", &frames, 6, 1000);
}

/// A `KTX2` image past the side is drawn from the levels it brings that fit, at any scale, and an
/// image with a range from its reduced pixels and map: neither has tiles.
///
/// Red-check: start the upload at the first level `ktx2` brings, and the texture held is past the
/// side.
/// ```diff
/// src/resources/texture_cache.rs
/// -let levels = &ktx2.levels()[skipped..];
/// +let levels = &ktx2.levels()[0..];
/// ```
#[test]
fn an_image_that_has_no_tiles_draws_the_levels_that_fit() {
    let texels = Texels::new(SIDES[0], SIDES[1], slow);
    let [half, quarter] = [2, 4].map(|by| {
        Texels::new(SIDES[0] / by, SIDES[1] / by, move |x, y| {
            slow(by * x, by * y)
        })
    });
    let bytes = |texels: &Texels| {
        let image = texels.image();
        image
            .content()
            .pixel_bytes()
            .expect("decoded pixels")
            .to_vec()
    };
    let ktx2 = Ktx2Image::encode(
        Ktx2Format::Rgba8Unorm,
        SIDES[0],
        SIDES[1],
        &[&bytes(&texels), &bytes(&half), &bytes(&quarter)],
    )
    .expect("three levels encode");
    let ktx2 = Image::from_ktx2_bytes(&ktx2).expect("the file parses");
    let map = GainMapPixels::try_new(
        SIDES[0],
        SIDES[1],
        GainMapChannels::One,
        (0..SIDES[1])
            .flat_map(|y| (0..SIDES[0]).map(move |x| (x * 3 + y) as u8))
            .collect(),
    )
    .expect("a whole map");
    let mapped = GainMap::try_new(map, GainMapMetadata::new(0.0, 2.0)).expect("a valid map");
    let ranged = texels
        .image()
        .try_with_range(ImageRange::GainMapped(mapped))
        .expect("a decoded image takes a map");
    let placements = [
        Placement::new([12.3, 10.6], 0.2, [1.5, 1.4]),
        Placement::new([20.3, 14.6], 0.3, [0.4, 0.35]),
    ];
    let (device, queue) = test_device_and_queue();
    let mut painter = painter(&device, &queue);
    let cache = painter.texture_cache_mut();
    cache.set_max_side(MAX_SIDE);
    let held = cache
        .load_image(&ktx2)
        .expect("the levels that fit are held");
    let sides = held.view.texture();
    assert_eq!(
        [sides.width(), sides.height()],
        [32, 24],
        "held past the side"
    );
    let wide = texels
        .half_floats()
        .try_with_range(ImageRange::Hdr)
        .expect("half floats take the range");
    for (case, image) in [
        ("KTX2", ktx2),
        ("a gain map", ranged),
        ("half floats in HDR", wide),
    ] {
        for (placement, least) in placements.iter().zip([5000, 350]) {
            let frames = past_the_side_and_whole(|canvas| {
                draw_placed(
                    canvas,
                    image.clone(),
                    placement,
                    FilterQuality::Medium,
                    None,
                );
            });
            assert_same(case, &frames, 6, least);
        }
    }
}

/// The blocks of a `KTX2` image past the side that decode on the processor, as those of a
/// `BC1` RGB image with a black index do, go to the levels of the texture they are.
///
/// Red-check: count the levels to decode from the first the image brings, and the smaller one
/// shows the colour of the larger.
/// ```diff
/// src/resources/texture_cache.rs
/// -None => self.decode_ktx2_level(ktx2, skipped + mip_idx)?,
/// +None => self.decode_ktx2_level(ktx2, mip_idx)?,
/// ```
#[test]
fn the_levels_of_a_decoded_ktx2_image_past_the_side_keep_their_places() {
    let solid = |colour: u16, index: u8| {
        let [low, high] = colour.to_le_bytes();
        [low, high, low, high, index, index, index, index]
    };
    let level = |side: usize, block: [u8; 8]| block.repeat(side / 4 * side / 4);
    let (black, green, blue) = (solid(0xF800, 0xFF), solid(0x07E0, 0), solid(0x001F, 0));
    let encoded = Ktx2Image::encode(
        Ktx2Format::Bc1RgbUnorm,
        64,
        64,
        &[&level(64, black), &level(32, green), &level(16, blue)],
    )
    .expect("three levels encode");
    let image = Image::from_ktx2_bytes(&encoded).expect("the file parses");
    let paint = Paint::fill(Color::WHITE).with_filter_quality(FilterQuality::Medium);
    for (shown, colour) in [(32.0, [0, 255, 0, 255]), (16.0, [0, 0, 255, 255])] {
        let [reduced, _] = past_the_side_and_whole(|canvas| {
            let shown = Rect::from_xywh(8.0, 8.0, shown, shown);
            canvas.draw_image(image.clone(), shown, Some(&paint));
        });
        assert_eq!(pixel_at(&reduced, SIZE, 14, 14), colour, "{shown} pixels");
    }
}

/// The readers of premultiplied texels share one entry of an image past the side at any quality:
/// the first level that fits and those after it. The pixels of a draw decide between it and the
/// tiles, which hold the image at its own size.
///
/// Red-check: leave `is_reduced` out of `TextureKey::entry`, and a key without the chain gets an
/// entry of its own, of one level.
/// ```diff
/// src/resources/texture_cache.rs
/// -&& (!is_reduced || (self.mipmapped && !self.own && self.cutoff.is_none()));
/// +;
/// ```
#[test]
fn an_image_past_the_texture_side_is_held_as_one_reduced_chain() {
    let (device, queue) = test_device_and_queue();
    let mut painter = painter(&device, &queue);
    let cache = painter.texture_cache_mut();
    cache.set_max_side(MAX_SIDE);
    let image = Texels::new(SIDES[0], SIDES[1], detailed).image();
    for key in [
        TextureKey::drawn(&image, false),
        TextureKey::drawn(&image, true),
        TextureKey::standalone(&image, false),
        TextureKey::standalone(&image, true),
    ] {
        let held = cache
            .load_admitted(key, &mut crate::resources::memory::MemoryLedger::default())
            .expect("the levels that fit are held");
        let texture = held.view.texture();
        assert_eq!([texture.width(), texture.height()], [32, 24]);
        assert_eq!(held.mip_count, 6, "from 32 texels to one");
        assert_eq!(held.size_bytes, 32 * 24 * 4 * 4 / 3);
    }
    assert_eq!(cache.entries(), 1);
    cache
        .load_admitted(
            TextureKey::as_given(&image, true),
            &mut crate::resources::memory::MemoryLedger::default(),
        )
        .expect("the levels as given are held");
    assert_eq!(cache.entries(), 2, "texels not multiplied by their alpha");

    for (step, tiles) in [
        (0.5, true),
        (1.0, true),
        (1.4, true),
        (1.5, false),
        (8.0, false),
    ] {
        assert_eq!(cache.draws_tiles(&image, step), tiles, "a step of {step}");
    }
    let whole = Texels::new(MAX_SIDE, MAX_SIDE, detailed).image();
    assert!(!cache.draws_tiles(&whole, 0.5), "it fits");
}

/// Which texels a draw takes follows the finest of what it shows, in any direction: the levels
/// that fit where all of it is minified, the tiles where a part of it is not.
///
/// Red-check: measure a repeat over the whole destination, a nine-slice by its corners alone, an
/// atlas by its first sprite or its last, or any draw along the coarser axis.
/// ```diff
/// src/record/batches/images.rs
/// -(_, None) => src,
/// +(_, None) => dst,
/// ```
/// ```diff
/// src/record/batches/images.rs
/// -(own / (drawn - (f64::from(side) - own)).max(own)).min(1.0)
/// +1.0
/// ```
/// ```diff
/// src/record/batches/images.rs
///  .map(|transform| finer_step(canvas * *transform, [1.0; 2]))
/// +.take(1)
/// ```
/// ```diff
/// src/record/batches/images.rs
///  .map(|transform| finer_step(canvas * *transform, [1.0; 2]))
/// +.skip(sprites.len() - 1)
/// ```
/// ```diff
/// src/record/texel_read.rs
/// -let finer = area.abs() / self.largest();
/// +let finer = self.largest();
/// ```
#[test]
fn a_draw_takes_tiles_for_the_finest_part_it_shows() {
    let [width, height] = SIDES.map(f64::from);
    let whole = Rect::from_xywh(0.0, 0.0, width, height);
    let small = Rect::from_xywh(0.0, 0.0, width * 0.4, height * 0.4);
    let sprites = |scales: [f64; 2]| {
        move |canvas: &mut Canvas, image: Image| {
            canvas.draw_atlas(
                image,
                vec![whole; 2],
                scales
                    .map(|scale| Matrix4::scaling(scale, scale, 1.0))
                    .to_vec(),
                None,
                BlendMode::SrcOver,
                None,
            );
        }
    };
    let slices = |dst: Rect<f64>| {
        move |canvas: &mut Canvas, image: Image| {
            canvas.save();
            canvas.scale(0.4, 0.4);
            canvas.draw_image_nine_slice(image, Rect::from_ltrb(16.0, 12.0, 48.0, 36.0), dst, None);
            canvas.restore();
        }
    };
    let repeated = |dst: Rect<f64>| {
        move |canvas: &mut Canvas, image: Image| {
            canvas.draw_image_repeat(image, dst, ImageRepeat::Repeat, None);
        }
    };
    let small_repeats = move |canvas: &mut Canvas, image: Image| {
        let placement = ImagePlacement::Fitted {
            fit: BoxFit::None,
            alignment: Alignment::TOP_LEFT,
            repeat: ImageRepeat::Repeat,
        };
        placement.paint(canvas, whole, &image, small.size(), None, None);
    };
    let placed = |dst: Rect<f64>| {
        move |canvas: &mut Canvas, image: Image| canvas.draw_image(image, dst, None)
    };
    let turned = move |canvas: &mut Canvas, image: Image| {
        canvas.save();
        canvas.translate(64.0, 8.0);
        canvas.rotate(std::f64::consts::FRAC_PI_4);
        canvas.draw_image(image, Rect::from_xywh(0.0, 0.0, width, height / 4.0), None);
        canvas.restore();
    };
    type Draw = Box<dyn FnOnce(&mut Canvas, Image)>;
    let cases: [(&str, Draw, bool); 14] = [
        ("small", Box::new(placed(small)), false),
        ("its own size", Box::new(placed(whole)), true),
        (
            "small across alone",
            Box::new(placed(Rect::from_xywh(0.0, 0.0, width * 0.4, height))),
            true,
        ),
        (
            "small down alone",
            Box::new(placed(Rect::from_xywh(0.0, 0.0, width, height * 0.4))),
            true,
        ),
        ("small down alone, turned", Box::new(turned), true),
        ("a repeat cut short", Box::new(repeated(small)), true),
        ("small repeats over much", Box::new(small_repeats), false),
        ("slices as they are", Box::new(slices(whole)), false),
        (
            "slices stretched across",
            Box::new(slices(Rect::from_xywh(0.0, 0.0, 4.0 * width, height))),
            true,
        ),
        (
            "slices stretched down",
            Box::new(slices(Rect::from_xywh(0.0, 0.0, width, 4.0 * height))),
            true,
        ),
        ("small sprites", Box::new(sprites([0.4, 0.3])), false),
        ("a first large sprite", Box::new(sprites([1.0, 0.4])), true),
        ("a last large sprite", Box::new(sprites([0.4, 1.0])), true),
        ("a sprite of no area", Box::new(sprites([0.0, 0.4])), false),
    ];
    let (device, queue) = test_device_and_queue();
    for (case, draw, tiles) in cases {
        let mut painter = painter(&device, &queue);
        painter.texture_cache_mut().set_max_side(MAX_SIDE);
        let image = Texels::new(SIDES[0], SIDES[1], detailed).image();
        let shown = image.clone();
        render(
            &mut painter,
            &device,
            &queue,
            wgpu::Color::WHITE,
            |canvas| draw(canvas, shown),
        );
        let keys = [
            TextureKey::drawn(&image, false).with_tile(0),
            TextureKey::drawn(&image, true),
        ];
        let cache = painter.texture_cache_mut();
        assert_eq!(
            keys.each_ref().map(|key| cache.textures_contains_test(key)),
            [tiles, !tiles],
            "{case}: the tiles and the levels"
        );
    }
}

/// A part of an image, cut within a texel of the level it is read from, shows nothing of what lies
/// beside it.
///
/// Red-check: take every texel the source touches in `texels_of`, and red shows at the edges.
/// ```diff
/// src/record/batches/images.rs
/// -if reduced && inside[0] < inside[1] {
/// +if false && reduced && inside[0] < inside[1] {
/// ```
#[test]
fn a_part_of_an_image_past_the_texture_side_shows_none_of_what_lies_beside_it() {
    let part = Rect::from_ltrb(17.0, 13.0, 47.0, 37.0);
    let image = Texels::new(SIDES[0], SIDES[1], |x, y| {
        let inside = (17..47).contains(&x) && (13..37).contains(&y);
        if inside {
            [0, 255, 0, 255]
        } else {
            [255, 0, 0, 255]
        }
    })
    .image();
    for quality in [
        FilterQuality::None,
        FilterQuality::Low,
        FilterQuality::Medium,
        FilterQuality::High,
    ] {
        let paint = Paint::fill(Color::WHITE).with_filter_quality(quality);
        let shown = Rect::from_xywh(20.0, 16.0, 15.0, 12.0);
        let [reduced, _] = past_the_side_and_whole(|canvas| {
            canvas.draw_image_region(image.clone(), part, shown, Some(&paint));
        });
        let pixels = reduced.as_chunks::<4>().0;
        let green = pixels.iter().filter(|p| **p == [0, 255, 0, 255]).count();
        assert_eq!(green, 15 * 12, "{quality:?}");
        assert!(!pixels.contains(&[255, 0, 0, 255]), "{quality:?}");
    }
}

/// An image whose sides are no whole cells and halve to odd ones reads the levels that fit as a
/// whole texture reads its own.
///
/// Red-check: hold the reduced level in whole cells, and there are texels past it to write.
/// ```diff
/// src/resources/texture_cache.rs
/// -let in_cells = mip_chain && !own && level == 0 && TextureKey::is_padded(image);
/// +let in_cells = mip_chain && !own && TextureKey::is_padded(image);
/// ```
#[test]
fn an_image_of_uneven_sides_past_the_texture_side_reads_the_levels_that_fit() {
    let texels = Texels::new(62, 50, slow);
    let placement = Placement::new([20.3, 14.6], 0.3, [0.4, 0.4]);
    for image in decoded(&texels) {
        let frames = past_the_side_and_whole(|canvas| {
            draw_placed(
                canvas,
                image.clone(),
                &placement,
                FilterQuality::Medium,
                None,
            );
        });
        assert_same(&format!("{:?}", image.pixels()), &frames, 3, 350);
    }
}

/// An image whose tiles the frame has no memory for is drawn close from the levels that fit, and
/// from the tiles in the first frame that has it: no recording of the levels is kept.
///
/// Red-check: record the limit the tiles pass, and the frame is refused; name the tiles where the
/// levels were loaded, and nothing is drawn; leave `stand_ins` out of `keep_recording`, and the
/// last frame shows the levels.
/// ```diff
/// src/record/batches/images.rs
/// -Err(TextureLoadError::HardLimit { .. }) => {
/// +Err(TextureLoadError::HardLimit { .. }) if false => {
/// ```
/// ```diff
/// src/record/batches/images.rs
///  cache.note_stand_in();
/// -(whole.clone(), cache.load_admitted(whole, ledger))
/// +(tiles, cache.load_admitted(whole, ledger))
/// ```
/// ```diff
/// src/painter/chunk_scope.rs
/// -|| self.resources.texture_cache().stand_ins() != entry.stand_ins
/// ```
#[test]
fn a_close_draw_falls_back_to_the_levels_where_the_tiles_have_no_memory() {
    let (device, queue) = test_device_and_queue();
    let mut painter = painter(&device, &queue);
    painter.texture_cache_mut().set_max_side(MAX_SIDE);
    let image = Texels::new(256, 192, |x, y| {
        let [red, green, blue, _] = detailed(x, y);
        [red, green, blue, 255]
    })
    .image();
    let mut canvas = Canvas::new();
    canvas.draw_image(image, Rect::from_xywh(0.0, 0.0, 256.0, 192.0), None);
    let mut owner = SceneOwner::new();
    let mut writer = owner.writer();
    let version = writer.next_content_version().expect("a version is left");
    let mut content = BoundaryContent::builder();
    let chunk = Chunk::new(RenderId::new(1), 0, version, canvas.finish());
    content.chunk(Arc::new(chunk));
    writer.push(SceneOp::Publish {
        node: writer.current().root(),
        content: Arc::new(content.finish()),
    });
    let surface = SurfaceKey::new((SIZE, SIZE), flui_foundation::SurfaceGeneration::ZERO);
    owner.apply(surface).expect("the scene applies");
    let scene = Scene::from_version(owner.current().clone());

    for (frame, is_scarce) in [true, true, true, false].into_iter().enumerate() {
        let (target, _view) = crate::tests::support::create_target(
            &device,
            "a close draw",
            SIZE,
            SIZE,
            READBACK_FORMAT,
            wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        );
        painter.begin_frame().expect("the frame begins");
        // The levels take 4 KB, the tiles more than 192: a budget over the one and, four times,
        // under the other.
        let memory = painter.memory_mut();
        memory.set_explicit_budget(None);
        if is_scarce {
            let room = (0..40).rev().fold(0_u64, |room, bit| {
                let more = room | 1 << bit;
                if memory.has_room(more) { more } else { room }
            });
            let held = memory.hard_limit() - room;
            assert!(held < 32 << 10, "{held} bytes held before");
            memory.set_explicit_budget(Some(held + (8 << 10)));
        }
        crate::testing::record_scene_version(&mut painter, scene.version())
            .expect("the frame is not refused");
        let mut encoder = crate::device::encoder::FrameEncoder::new(&device, None);
        painter
            .render_to_texture_with_load(
                &target,
                wgpu::LoadOp::Clear(wgpu::Color::WHITE),
                &mut encoder,
            )
            .expect("the frame renders");
        painter.submit_encoder(encoder).expect("the frame submits");
        painter.commit_frame();
        painter.finish_frame();
        let pixels = crate::tests::support::readback_bytes(&device, &queue, &target, SIZE, SIZE);
        // The checker of one texel, as it is and as the mean of its two codes.
        let blue = pixel_at(&pixels, SIZE, 20, 20)[2];
        let shown = if is_scarce { 120..=140 } else { 240..=240 };
        assert!(shown.contains(&blue), "frame {frame} shows {blue}");
    }
}

/// An image past the side that goes past SDR white is mapped to a display that does not, as one
/// that fits is.
///
/// Red-check: leave the range out of a reduced image's entry, and its highlights are cut.
/// ```diff
/// src/resources/texture_cache.rs
/// -let cached = self.with_range(cached, image, wants_mipmaps);
/// +let cached = if first_level(key.image_size(), self.max_side) > 0 {
/// +cached
/// +} else {
/// +self.with_range(cached, image, wants_mipmaps)
/// +};
/// ```
#[test]
fn an_hdr_image_past_the_side_keeps_its_range() {
    let halves = |x: u32, y: u32| {
        [x as f32 / 32.0 + 0.5, y as f32 / 24.0, 0.4, 1.0]
            .map(|channel| flui_foundation::half_float::encode(channel).to_le_bytes())
    };
    let bytes: Vec<u8> = (0..SIDES[1])
        .flat_map(|y| (0..SIDES[0]).flat_map(move |x| halves(x, y).into_iter().flatten()))
        .collect();
    let plain = Image::try_from_pixels(SIDES[0], SIDES[1], bytes, ImagePixels::Rgba16Float)
        .expect("finite half floats");
    let ranged = plain
        .clone()
        .try_with_range(ImageRange::Hdr)
        .expect("half floats take the range");
    let shown = |image: &Image| {
        past_the_side_and_whole_at(1.0, |canvas| {
            canvas.draw_image(image.clone(), Rect::from_xywh(0.0, 0.0, 96.0, 72.0), None);
        })
    };
    let frames = shown(&ranged);
    assert_same("HDR", &frames, 6, 6500);
    assert!(frames[0] != shown(&plain)[0], "the highlights are mapped");
}

/// The upload of an image with a gain map, both past the side, asks for the memory it takes, no
/// more: what the levels held and their map's are.
///
/// Red-check: count the map's own texels in `ImageRangeBinding::byte_size`, and it is refused.
/// ```diff
/// src/resources/image_range.rs
/// -HeldMap::new(gain_map.pixels(), mip_chain, max_side)
/// +HeldMap::new(gain_map.pixels(), mip_chain, u32::MAX)
/// ```
#[test]
fn an_image_with_a_gain_map_past_the_side_is_admitted_by_what_it_holds() {
    let (device, queue) = test_device_and_queue();
    let mut painter = painter(&device, &queue);
    let cache = painter.texture_cache_mut();
    cache.set_max_side(MAX_SIDE);
    let mapped = |side: [u32; 2]| {
        let texels = vec![128; (side[0] * side[1] * 4) as usize];
        let map = GainMapPixels::try_new(side[0], side[1], GainMapChannels::Three, texels)
            .expect("a whole map");
        let map = GainMap::try_new(map, GainMapMetadata::new(0.0, 2.0)).expect("a valid map");
        Texels::new(side[0], side[1], slow)
            .image()
            .try_with_range(ImageRange::GainMapped(map))
            .expect("a decoded image takes a map")
    };
    for side in [SIDES, [32, 24]] {
        let image = mapped(side);
        let mut free = crate::resources::memory::MemoryLedger::default();
        let held = cache
            .load_admitted(TextureKey::drawn(&image, true), &mut free)
            .expect("there is room")
            .size_bytes;
        let texels = 32 * 24 * 4 * 4 / 3;
        assert!(
            (2 * texels..2 * texels + 256).contains(&held),
            "{held} bytes"
        );
        let another = mapped(side);
        let mut tight = crate::resources::memory::MemoryLedger::default();
        tight.set_explicit_budget(Some(held.div_ceil(4)));
        let admitted = cache.load_admitted(TextureKey::drawn(&another, true), &mut tight);
        assert!(admitted.is_ok(), "{side:?}: {:?}", admitted.err());
        assert!(
            !tight.has_room(16),
            "{side:?}: it asked for less than it holds"
        );
    }
}

/// A `KTX2` image none of whose levels fits is refused as too large, which is no refusal to
/// decode it, and the cache holds nothing for it.
#[test]
fn a_ktx2_image_without_a_level_that_fits_is_refused() {
    let (device, queue) = test_device_and_queue();
    let mut painter = painter(&device, &queue);
    let cache = painter.texture_cache_mut();
    cache.set_max_side(MAX_SIDE);
    let refusal = cache.load_image(&one_level_ktx2()).map(|_| ());
    assert!(
        matches!(refusal, Err(TextureLoadError::Oversized { .. })),
        "{refusal:?}"
    );
    assert_eq!(cache.entries(), 0);
    assert_eq!(cache.refusals_kept(), 0, "too large is no decode refusal");
}

/// A red `KTX2` image of [`SIDES`] with its first level alone.
pub(super) fn one_level_ktx2() -> Image {
    let [width, height] = SIDES;
    let texels = [255, 0, 0, 255].repeat((width * height) as usize);
    let encoded = Ktx2Image::encode(Ktx2Format::Rgba8Unorm, width, height, &[&texels])
        .expect("a level encodes");
    Image::from_ktx2_bytes(&encoded).expect("the file parses")
}
