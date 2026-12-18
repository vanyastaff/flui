//! What `FilterQuality::High` reads where an image draw magnifies, and an image larger than
//! the texture side drawn in tiles (ADR-0457 §1, §3). Each pixel claim is checked against
//! an oracle computed here in `f64`, under a rotation and a scale that differs per axis.
use super::*;
use crate::resources::texture_cache::TextureKey;
use flui_foundation::geometry::Matrix4;
use flui_painting::{
    Canvas,
    paint::{ColorFilter, ColorMatrix, FilterQuality, Image, Paint},
    styling::Color,
};

const SIZE: u32 = 128;

/// The Mitchell-Netravali kernel with `B = C = 1/3`, as Mitchell and Netravali give it.
fn mitchell(x: f64) -> f64 {
    const B: f64 = 1.0 / 3.0;
    const C: f64 = 1.0 / 3.0;
    let x = x.abs();
    if x < 1.0 {
        ((12.0 - 9.0 * B - 6.0 * C) * x * x * x
            + (-18.0 + 12.0 * B + 6.0 * C) * x * x
            + (6.0 - 2.0 * B))
            / 6.0
    } else if x < 2.0 {
        ((-B - 6.0 * C) * x * x * x
            + (6.0 * B + 30.0 * C) * x * x
            + (-12.0 * B - 48.0 * C) * x
            + (8.0 * B + 24.0 * C))
            / 6.0
    } else {
        0.0
    }
}

/// An image's texels, row by row.
struct Texels {
    width: u32,
    height: u32,
    rgba: Vec<[u8; 4]>,
}

impl Texels {
    fn new(width: u32, height: u32, texel: impl Fn(u32, u32) -> [u8; 4]) -> Self {
        let rgba = (0..height)
            .flat_map(|y| (0..width).map(move |x| (x, y)))
            .map(|(x, y)| texel(x, y))
            .collect();
        Self {
            width,
            height,
            rgba,
        }
    }

    fn image(&self) -> Image {
        Image::from_rgba8(self.width, self.height, self.rgba.concat())
    }

    /// The straight texel at `(x, y)`, clamped to the image.
    fn at(&self, x: i64, y: i64) -> [f64; 4] {
        let x = x.clamp(0, i64::from(self.width) - 1) as usize;
        let y = y.clamp(0, i64::from(self.height) - 1) as usize;
        self.rgba[y * self.width as usize + x].map(|c| f64::from(c) / 255.0)
    }

    /// The Mitchell read at image point `(u, v)`: sixteen taps clamped to the image, each
    /// passed through `tap` (straight in, premultiplied out) before it is weighed, the sum
    /// clamped to a premultiplied colour.
    fn mitchell(&self, u: f64, v: f64, tap: impl Fn([f64; 4]) -> [f64; 4]) -> [f64; 4] {
        let (px, py) = (u - 0.5, v - 0.5);
        let (bx, by) = (px.floor(), py.floor());
        let (tx, ty) = (px - bx, py - by);
        let mut sum = [0.0; 4];
        for j in -1..=2_i64 {
            for i in -1..=2_i64 {
                let weight = mitchell(tx - i as f64) * mitchell(ty - j as f64);
                let texel = tap(self.at(bx as i64 + i, by as i64 + j));
                for (total, channel) in sum.iter_mut().zip(texel) {
                    *total += weight * channel;
                }
            }
        }
        let alpha = sum[3].clamp(0.0, 1.0);
        [
            sum[0].clamp(0.0, alpha),
            sum[1].clamp(0.0, alpha),
            sum[2].clamp(0.0, alpha),
            alpha,
        ]
    }
}

fn premultiplied(straight: [f64; 4]) -> [f64; 4] {
    let [r, g, b, a] = straight;
    [r * a, g * a, b * a, a]
}

/// An affine map from image texels to target pixels, rotated and scaled differently along
/// its two axes.
struct Placement {
    matrix: Matrix4,
}

impl Placement {
    fn new(translate: [f64; 2], radians: f64, scale: [f64; 2]) -> Self {
        Self {
            matrix: Matrix4::translation(translate[0], translate[1], 0.0)
                * Matrix4::rotation_z(radians)
                * Matrix4::scaling(scale[0], scale[1], 1.0),
        }
    }

    /// The image point drawn at target point `(x, y)`.
    fn image_point(&self, x: f64, y: f64) -> (f64, f64) {
        let origin = self.matrix.transform_point3([0.0, 0.0, 0.0]);
        let along_x = self.matrix.transform_point3([1.0, 0.0, 0.0]);
        let along_y = self.matrix.transform_point3([0.0, 1.0, 0.0]);
        let x_axis = [along_x[0] - origin[0], along_x[1] - origin[1]];
        let y_axis = [along_y[0] - origin[0], along_y[1] - origin[1]];
        let determinant = x_axis[0] * y_axis[1] - x_axis[1] * y_axis[0];
        let offset = [x - origin[0], y - origin[1]];
        (
            (y_axis[1] * offset[0] - y_axis[0] * offset[1]) / determinant,
            (x_axis[0] * offset[1] - x_axis[1] * offset[0]) / determinant,
        )
    }
}

struct Frame {
    pixels: Vec<u8>,
    work: crate::frame::encoder::GpuWork,
}

fn painter(device: &Arc<wgpu::Device>, queue: &Arc<wgpu::Queue>) -> FramePainter {
    FramePainter::with_shared_device(
        Arc::clone(device),
        Arc::clone(queue),
        READBACK_FORMAT,
        (SIZE, SIZE),
    )
}

/// Renders what `draw` records on a canvas, over `clear`.
fn render(
    painter: &mut FramePainter,
    device: &Arc<wgpu::Device>,
    queue: &Arc<wgpu::Queue>,
    clear: wgpu::Color,
    draw: impl FnOnce(&mut Canvas),
) -> Frame {
    let (target, view) = crate::tests::support::create_target(
        device,
        "image sampling",
        SIZE,
        SIZE,
        READBACK_FORMAT,
        wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
    );
    let mut canvas = Canvas::new();
    draw(&mut canvas);
    let list = canvas.finish();
    painter.begin_frame().expect("image frame begins");
    {
        let mut dispatcher = crate::layers::dispatcher::LayerDispatcher::new(painter);
        crate::layers::routing::dispatch_commands(&list, &mut dispatcher);
    }
    let mut encoder = crate::frame::encoder::FrameEncoder::new(device, None);
    painter
        .render_to_view_with_load(&view, wgpu::LoadOp::Clear(clear), &mut encoder)
        .expect("image frame renders");
    let work = encoder.work();
    painter
        .submit_encoder(encoder)
        .expect("image frame submits");
    painter.finish_frame();
    Frame {
        pixels: crate::tests::support::readback_bytes(device, queue, &target, SIZE, SIZE),
        work,
    }
}

/// Draws `image` at its own size under `placement` at `quality`, through `filter` if any.
fn draw_placed(
    canvas: &mut Canvas,
    image: Image,
    placement: &Placement,
    quality: FilterQuality,
    filter: Option<ColorFilter>,
) {
    let dst = Rect::from_xywh(
        0.0,
        0.0,
        f64::from(image.width()),
        f64::from(image.height()),
    );
    let paint = Paint::fill(Color::WHITE).with_filter_quality(quality);
    canvas.save();
    canvas.transform(placement.matrix);
    match filter {
        Some(filter) => canvas.draw_image_filtered(image, dst, filter, Some(&paint)),
        None => canvas.draw_image(image, dst, Some(&paint)),
    }
    canvas.restore();
}

/// A pixel that misses its oracle: its position, what it read and what was expected.
type Miss = (u32, u32, [u8; 4], [u8; 4]);

/// Compares each pixel whose centre lies half a texel or more inside the image with
/// `expected` (premultiplied) composited over `clear` (premultiplied). Answers how many
/// pixels it compared and the ones that differ by more than one code.
fn compare(
    pixels: &[u8],
    placement: &Placement,
    texels: &Texels,
    clear: [f64; 4],
    expected: impl Fn(f64, f64) -> [f64; 4],
) -> (usize, Vec<Miss>) {
    let mut compared = 0;
    let mut differing = Vec::new();
    for y in 0..SIZE {
        for x in 0..SIZE {
            let (u, v) = placement.image_point(f64::from(x) + 0.5, f64::from(y) + 0.5);
            if !(0.5..=f64::from(texels.width) - 0.5).contains(&u)
                || !(0.5..=f64::from(texels.height) - 0.5).contains(&v)
            {
                continue;
            }
            compared += 1;
            let source = expected(u, v);
            let want = [0, 1, 2, 3].map(|c| {
                ((source[c] + (1.0 - source[3]) * clear[c]) * 255.0)
                    .round()
                    .clamp(0.0, 255.0) as u8
            });
            let got = pixel_at(pixels, SIZE, x, y);
            if got.iter().zip(want).any(|(g, w)| g.abs_diff(w) > 1) {
                differing.push((x, y, got, want));
            }
        }
    }
    (compared, differing)
}

/// An 8x8 image with a step along each axis: opaque red beside transparent above, opaque
/// green beside opaque white below.
fn steps() -> Texels {
    Texels::new(8, 8, |x, y| match (x < 4, y < 4) {
        (true, true) => [255, 0, 0, 255],
        (false, true) => [0, 0, 0, 0],
        (true, false) => [0, 255, 0, 255],
        (false, false) => [255, 255, 255, 255],
    })
}

/// Rotated by 30 degrees and magnified six times along x, nine times along y.
fn magnified() -> Placement {
    Placement::new([64.0, 10.0], std::f64::consts::FRAC_PI_6, [6.0, 9.0])
}

/// `FilterQuality::High` magnified along both axes reads the 4x4 Mitchell taps
/// (`B = C = 1/3`): each pixel matches the kernel computed here in `f64` within one code,
/// over a transparent target, where every pixel keeps `rgb <= alpha`, and over an opaque
/// grey one, where an alpha the negative lobes left above one or below zero would brighten
/// or darken the grey beside the step. `Low`'s bilinear taps miss the oracle, and the cubic
/// costs no render pass or draw `Low` does not.
///
/// Red-check: drop the `bicubic` branch of `sampledImage` in `texture_instanced.wgsl`, or
/// the `clamp_premultiplied` of `filter_bicubic_coverage`, and the comparison fails.
#[test]
fn bicubic_high_quality_matches_mitchell_weights_and_clamps_premul() {
    let (device, queue) = test_device_and_queue();
    let texels = steps();
    let placement = magnified();
    let oracle = |u, v| texels.mitchell(u, v, premultiplied);

    // One painter draws one image in both `High` frames: the first builds its mip chain, so
    // the second is the one whose work compares with `Low`'s.
    let mut high = painter(&device, &queue);
    let image = texels.image();
    let transparent = render(
        &mut high,
        &device,
        &queue,
        wgpu::Color::TRANSPARENT,
        |canvas| draw_placed(canvas, image.clone(), &placement, FilterQuality::High, None),
    );
    let (compared, differing) = compare(&transparent.pixels, &placement, &texels, [0.0; 4], oracle);
    assert!(compared > 2000, "the image covers the target: {compared}");
    assert!(
        differing.is_empty(),
        "{} of {compared} pixels miss the Mitchell oracle over transparent: {:?}",
        differing.len(),
        &differing[..differing.len().min(8)]
    );
    for pixel in transparent.pixels.as_chunks::<4>().0 {
        assert!(
            pixel[..3].iter().all(|&c| c <= pixel[3]),
            "premultiplied pixel {pixel:?} has a channel above its alpha"
        );
    }

    let grey = wgpu::Color {
        r: 0.5,
        g: 0.5,
        b: 0.5,
        a: 1.0,
    };
    let over_grey = render(&mut high, &device, &queue, grey, |canvas| {
        draw_placed(canvas, image, &placement, FilterQuality::High, None);
    });
    let cleared = pixel_at(&over_grey.pixels, SIZE, 0, 0).map(|c| f64::from(c) / 255.0);
    let (compared, differing) = compare(&over_grey.pixels, &placement, &texels, cleared, oracle);
    assert!(compared > 2000);
    assert!(
        differing.is_empty(),
        "{} of {compared} pixels miss the Mitchell oracle over grey: {:?}",
        differing.len(),
        &differing[..differing.len().min(8)]
    );

    let low = render(
        &mut painter(&device, &queue),
        &device,
        &queue,
        wgpu::Color::TRANSPARENT,
        |canvas| draw_placed(canvas, texels.image(), &placement, FilterQuality::Low, None),
    );
    let (_, bilinear_misses) = compare(&low.pixels, &placement, &texels, [0.0; 4], oracle);
    assert!(
        bilinear_misses.len() > 100,
        "the oracle tells the cubic from the bilinear read: {} misses",
        bilinear_misses.len()
    );
    assert_eq!(
        (over_grey.work.render_passes, over_grey.work.draws),
        (low.work.render_passes, low.work.draws),
        "the cubic adds no render pass and no draw"
    );
}

/// The colour filter of a filtered image draw runs on each of the sixteen taps before it is
/// weighed, and each tap is clamped to the image's own texels: a matrix that makes every
/// texel opaque turns the transparent half black before the cubic mixes it with the red,
/// which a filter after the sum would leave red, and the taps past the image's edge repeat
/// its edge texels rather than read what lies beside it in its texture.
///
/// Red-check: weigh `textureLoad` straight in `filter_bicubic_coverage` instead of
/// `load_filtered_premultiplied_texel`, or drop the clamp to `bounds` there, and the
/// comparison fails.
#[test]
fn bicubic_high_quality_applies_color_filter_per_tap_and_clamps_to_image_bounds() {
    let (device, queue) = test_device_and_queue();
    let texels = Texels::new(8, 8, |x, y| {
        if x < 4 && y % 4 != 3 {
            [255, 0, 0, 255]
        } else {
            [0, 0, 0, 0]
        }
    });
    let placement = magnified();
    #[rustfmt::skip]
    let opaque = ColorMatrix::new([
        1.0, 0.0, 0.0, 0.0, 0.0,
        0.0, 1.0, 0.0, 0.0, 0.0,
        0.0, 0.0, 1.0, 0.0, 0.0,
        0.0, 0.0, 0.0, 0.0, 1.0,
    ]);
    // Another image drawn first shares the atlas page, so a tap that left the image's
    // texels could read it.
    let neighbour = Texels::new(8, 8, |_, _| [0, 0, 255, 255]);
    let frame = render(
        &mut painter(&device, &queue),
        &device,
        &queue,
        wgpu::Color::TRANSPARENT,
        |canvas| {
            canvas.draw_image(
                neighbour.image(),
                Rect::from_xywh(120.0, 120.0, 8.0, 8.0),
                None,
            );
            draw_placed(
                canvas,
                texels.image(),
                &placement,
                FilterQuality::High,
                Some(ColorFilter::Matrix(opaque)),
            );
        },
    );
    let (compared, differing) = compare(&frame.pixels, &placement, &texels, [0.0; 4], |u, v| {
        texels.mitchell(u, v, |[r, g, b, _]| [r, g, b, 1.0])
    });
    assert!(compared > 2000);
    assert!(
        differing.is_empty(),
        "{} of {compared} pixels miss the per-tap filtered oracle: {:?}",
        differing.len(),
        &differing[..differing.len().min(8)]
    );
}

/// An image shader at `FilterQuality::High` reads the same Mitchell taps where its image is
/// magnified along both axes: a rectangle filled with the clamped image under the rotated,
/// unevenly scaled placement matches the `f64` kernel, with `rgb <= alpha` at every pixel.
///
/// Red-check: drop the `bicubicImage` branch of `shadeFragment` in `image_shader.wgsl` and
/// the comparison fails.
#[test]
fn image_shader_high_quality_matches_mitchell_weights() {
    use flui_painting::paint::{ImageShader, Shader, TileMode};

    let (device, queue) = test_device_and_queue();
    let texels = steps();
    let placement = magnified();
    let image = texels.image();
    let bounds = Rect::from_xywh(
        0.0,
        0.0,
        f64::from(image.width()),
        f64::from(image.height()),
    );
    let paint = Paint::fill(Color::WHITE).with_shader(Shader::image(
        ImageShader::from_image(image, TileMode::Clamp, TileMode::Clamp)
            .with_filter_quality(FilterQuality::High),
    ));
    let frame = render(
        &mut painter(&device, &queue),
        &device,
        &queue,
        wgpu::Color::TRANSPARENT,
        |canvas| {
            canvas.save();
            canvas.transform(placement.matrix);
            canvas.draw_rect(bounds, &paint);
            canvas.restore();
        },
    );
    let (compared, differing) = compare(&frame.pixels, &placement, &texels, [0.0; 4], |u, v| {
        texels.mitchell(u, v, premultiplied)
    });
    assert!(compared > 2000, "the shader covers the target: {compared}");
    assert!(
        differing.is_empty(),
        "{} of {compared} pixels miss the Mitchell oracle: {:?}",
        differing.len(),
        &differing[..differing.len().min(8)]
    );
    for pixel in frame.pixels.as_chunks::<4>().0 {
        assert!(
            pixel[..3].iter().all(|&c| c <= pixel[3]),
            "premultiplied pixel {pixel:?} has a channel above its alpha"
        );
    }
}

/// Opaque white beside transparent red: the taps are premultiplied before they are
/// weighed, so the red of a transparent texel never tints the white, over a transparent
/// target and over an opaque white one. A read that weighed straight texels would leave
/// red above green and blue at the edge.
///
/// Red-check: return `textureLoad(...)` straight from `load_filtered_premultiplied_texel`'s
/// caller in `filter_bicubic_coverage` and the edge turns pink.
#[test]
fn bicubic_weights_premultiplied_taps_at_a_transparent_edge() {
    let (device, queue) = test_device_and_queue();
    let texels = Texels::new(8, 8, |x, _| {
        if x < 4 {
            [255, 255, 255, 255]
        } else {
            [255, 0, 0, 0]
        }
    });
    let placement = magnified();
    let transparent = render(
        &mut painter(&device, &queue),
        &device,
        &queue,
        wgpu::Color::TRANSPARENT,
        |canvas| {
            draw_placed(
                canvas,
                texels.image(),
                &placement,
                FilterQuality::High,
                None,
            );
        },
    );
    let mut covered = 0;
    for pixel in transparent.pixels.as_chunks::<4>().0 {
        if pixel[3] > 0 {
            covered += 1;
        }
        assert!(
            pixel[0].abs_diff(pixel[1]) <= 1 && pixel[0].abs_diff(pixel[2]) <= 1,
            "a transparent red texel tints {pixel:?}"
        );
    }
    assert!(
        covered > 1000,
        "the white half covers the target: {covered}"
    );
    let (compared, differing) = compare(
        &transparent.pixels,
        &placement,
        &texels,
        [0.0; 4],
        |u, v| texels.mitchell(u, v, premultiplied),
    );
    assert!(compared > 2000);
    assert!(
        differing.is_empty(),
        "{:?}",
        &differing[..differing.len().min(8)]
    );

    let white = render(
        &mut painter(&device, &queue),
        &device,
        &queue,
        wgpu::Color::WHITE,
        |canvas| {
            draw_placed(
                canvas,
                texels.image(),
                &placement,
                FilterQuality::High,
                None,
            );
        },
    );
    for pixel in white.pixels.as_chunks::<4>().0 {
        assert!(
            pixel.iter().all(|&c| c >= 254),
            "white over white stays white: {pixel:?}"
        );
    }
}

/// A 36x36 image with every texel distinct, a transparent column across the seam between
/// tiles and a checker in blue.
fn tiled_source() -> Texels {
    Texels::new(36, 36, |x, y| {
        let alpha = if x == 17 || x == 18 { 0 } else { 255 };
        [
            (x * 7) as u8,
            (y * 7) as u8,
            if (x + y) % 2 == 0 { 255 } else { 0 },
            alpha,
        ]
    })
}

/// A texture side of 22 leaves tiles of 18 texels with their two-texel apron: the 36x36
/// image is a 2x2 grid.
const TILED_SIDE: u32 = 22;

/// Rotated by 0.3 radians and magnified 1.6 times along x, 2.2 times along y. The offset
/// keeps the image's edges off the target's sample points: at `[40, 4]` the right edge passes
/// through a sample of pixel `(86, 47)`, which the whole quad and the tile's part then cover
/// or leave by their last bit.
fn tiled_placement() -> Placement {
    Placement::new([40.3, 4.6], 0.3, [1.6, 2.2])
}

/// An image past the texture side is drawn in tiles, each with an apron of its neighbours'
/// texels, and reads back as the same image drawn as one texture: no pixel along the two
/// seams, or anywhere else, differs by more than two codes, at `Low` (bilinear) and at `High`
/// (the cubic), under a rotation and a scale that differs per axis. The rasterizer snaps each
/// part's corners to its subpixel grid apart from the whole quad's, which moves the texel
/// read by up to about `1/256` of a pixel: two codes beside the image's transparent columns.
///
/// Red-check: set `TILE_APRON` to `0`, or fill the apron by repeating each tile's own edge
/// texel in `upload_tiles`, and pixels along the seams differ.
#[test]
fn oversized_image_tiles_without_seams() {
    let (device, queue) = test_device_and_queue();
    let texels = tiled_source();
    let placement = tiled_placement();
    for quality in [FilterQuality::Low, FilterQuality::High] {
        let mut tiled_painter = painter(&device, &queue);
        tiled_painter.texture_cache_mut().set_max_side(TILED_SIDE);
        let image = texels.image();
        let tiled = render(
            &mut tiled_painter,
            &device,
            &queue,
            wgpu::Color::WHITE,
            |canvas| draw_placed(canvas, image.clone(), &placement, quality, None),
        );
        let cache = tiled_painter.texture_cache_mut();
        let entry = cache
            .get(&TextureKey::with_options(&image, false))
            .expect("the tiled image is cached");
        let layout = entry
            .tiles
            .as_ref()
            .expect("the image is drawn in tiles")
            .layout();
        assert_eq!((layout.columns, layout.rows, layout.side), (2, 2, 18));

        // A second image of the same texels is another texture, drawn whole.
        let whole = render(
            &mut painter(&device, &queue),
            &device,
            &queue,
            wgpu::Color::WHITE,
            |canvas| draw_placed(canvas, texels.image(), &placement, quality, None),
        );
        let seams: Vec<(usize, [u8; 4], [u8; 4])> = tiled
            .pixels
            .as_chunks::<4>()
            .0
            .iter()
            .zip(whole.pixels.as_chunks::<4>().0)
            .enumerate()
            .filter(|(_, (a, b))| a.iter().zip(*b).any(|(a, b)| a.abs_diff(*b) > 2))
            .map(|(index, (a, b))| (index, *a, *b))
            .collect();
        assert!(
            seams.is_empty(),
            "{quality:?}: {} pixels differ from the image drawn whole: {:?}",
            seams.len(),
            &seams[..seams.len().min(8)]
        );
        let drawn = whole
            .pixels
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|pixel| **pixel != [255, 255, 255, 255])
            .count();
        assert!(
            drawn > 4000,
            "{quality:?}: the image covers the target: {drawn}"
        );
    }
}

/// The tiles of an image are one entry of the cache: charged together, as many bytes as
/// the four tiles with their aprons hold, and evicted together through the key of any one.
#[test]
fn oversized_image_tiles_are_charged_and_evicted_as_one_entry() {
    let (device, queue) = test_device_and_queue();
    let texels = tiled_source();
    let image = texels.image();
    let mut painter = painter(&device, &queue);
    painter.texture_cache_mut().set_max_side(TILED_SIDE);
    let _frame = render(
        &mut painter,
        &device,
        &queue,
        wgpu::Color::WHITE,
        |canvas| {
            draw_placed(
                canvas,
                image.clone(),
                &tiled_placement(),
                FilterQuality::Low,
                None,
            );
        },
    );
    let key = TextureKey::with_options(&image, false);
    let cache = painter.texture_cache_mut();
    assert_eq!(cache.entries(), 1, "four tiles, one entry");
    let tile_bytes = (18 + 4) * (18 + 4) * 4;
    assert_eq!(
        cache
            .get(&key)
            .expect("the tiled image is cached")
            .size_bytes,
        4 * tile_bytes
    );
    assert!(
        cache.get(&key.with_tile(3)).is_some(),
        "a tile's key reaches its image's entry"
    );
    assert!(cache.evict_entry(&key.with_tile(3)));
    assert_eq!(cache.entries(), 0, "evicting one tile evicts the image");
    assert!(cache.get(&key).is_none());
}
