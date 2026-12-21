//! What `FilterQuality::High` reads where an image draw or an image shader magnifies
//! (ADR-0457 §1). Each pixel claim is checked against an oracle computed here in `f64`,
//! under a rotation and a scale that differs per axis. The image, placement and frame
//! helpers are shared with `image_tiles`.
use super::*;
use flui_foundation::geometry::Matrix4;
use flui_painting::{
    Canvas,
    paint::{ColorFilter, ColorMatrix, FilterQuality, Image, ImageShader, Paint, Shader, TileMode},
    styling::Color,
};

pub(super) const SIZE: u32 = 128;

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
pub(super) struct Texels {
    width: u32,
    height: u32,
    rgba: Vec<[u8; 4]>,
}

impl Texels {
    /// An image of this one's size with every texel `texel`.
    pub(super) fn filled(&self, texel: [u8; 4]) -> Self {
        Self::new(self.width, self.height, |_, _| texel)
    }

    pub(super) fn new(width: u32, height: u32, texel: impl Fn(u32, u32) -> [u8; 4]) -> Self {
        let rgba = (0..height)
            .flat_map(|y| (0..width).map(move |x| (x, y)))
            .map(|(x, y)| texel(x, y))
            .collect::<Vec<[u8; 4]>>();
        Self {
            width,
            height,
            rgba,
        }
    }

    pub(super) fn image(&self) -> Image {
        Image::from_rgba8(self.width, self.height, self.rgba.concat())
    }

    /// The straight texel at `(x, y)`, clamped to the image.
    fn at(&self, x: i64, y: i64) -> [f64; 4] {
        let x = x.clamp(0, i64::from(self.width) - 1) as usize;
        let y = y.clamp(0, i64::from(self.height) - 1) as usize;
        self.rgba[y * self.width as usize + x].map(|c| f64::from(c) / 255.0)
    }

    /// The straight texel at `(x, y)` under the tile modes `modes` (x, then y): a decal
    /// tap outside the image reads transparent.
    fn tiled(&self, x: i64, y: i64, modes: [TileMode; 2]) -> [f64; 4] {
        fn axis(index: i64, size: i64, mode: TileMode) -> Option<i64> {
            match mode {
                TileMode::Clamp => Some(index.clamp(0, size - 1)),
                TileMode::Repeat => Some(index.rem_euclid(size)),
                TileMode::Mirror => {
                    let folded = index.rem_euclid(2 * size);
                    Some(if folded >= size {
                        2 * size - 1 - folded
                    } else {
                        folded
                    })
                }
                TileMode::Decal => (0..size).contains(&index).then_some(index),
            }
        }
        match (
            axis(x, i64::from(self.width), modes[0]),
            axis(y, i64::from(self.height), modes[1]),
        ) {
            (Some(x), Some(y)) => self.at(x, y),
            _ => [0.0; 4],
        }
    }

    /// The Mitchell read at image point `(u, v)`: sixteen taps clamped to the image, each
    /// passed through `tap` (straight in, premultiplied out) before it is weighed, the sum
    /// clamped to a premultiplied colour.
    fn mitchell(&self, u: f64, v: f64, tap: impl Fn([f64; 4]) -> [f64; 4]) -> [f64; 4] {
        self.mitchell_tiled(u, v, [TileMode::Clamp; 2], tap)
    }

    /// [`Self::mitchell`] with each tap tiled by `modes`.
    fn mitchell_tiled(
        &self,
        u: f64,
        v: f64,
        modes: [TileMode; 2],
        tap: impl Fn([f64; 4]) -> [f64; 4],
    ) -> [f64; 4] {
        let (px, py) = (u - 0.5, v - 0.5);
        let (bx, by) = (px.floor(), py.floor());
        let (tx, ty) = (px - bx, py - by);
        let mut sum = [0.0; 4];
        for j in -1..=2_i64 {
            for i in -1..=2_i64 {
                let weight = mitchell(tx - i as f64) * mitchell(ty - j as f64);
                let texel = tap(self.tiled(bx as i64 + i, by as i64 + j, modes));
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
pub(super) struct Placement {
    pub(super) matrix: Matrix4,
}

impl Placement {
    pub(super) fn new(translate: [f64; 2], radians: f64, scale: [f64; 2]) -> Self {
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

pub(super) struct Frame {
    pub(super) pixels: Vec<u8>,
    pub(super) work: crate::device::encoder::GpuWork,
}

pub(super) fn painter(device: &Arc<wgpu::Device>, queue: &Arc<wgpu::Queue>) -> FramePainter {
    FramePainter::with_shared_device(
        Arc::clone(device),
        Arc::clone(queue),
        READBACK_FORMAT,
        (SIZE, SIZE),
    )
}

/// Renders what `draw` records on a canvas, over `clear`, to a texture a blend mode that
/// reads its destination can copy.
pub(super) fn render(
    painter: &mut FramePainter,
    device: &Arc<wgpu::Device>,
    queue: &Arc<wgpu::Queue>,
    clear: wgpu::Color,
    draw: impl FnOnce(&mut Canvas),
) -> Frame {
    let (target, _view) = crate::tests::support::create_target(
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
    let mut encoder = crate::device::encoder::FrameEncoder::new(device, None);
    painter
        .render_to_texture_with_load(&target, wgpu::LoadOp::Clear(clear), &mut encoder)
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
pub(super) fn draw_placed(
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

/// A pixel that misses its oracle.
#[derive(Debug)]
#[expect(
    dead_code,
    reason = "the fields are read through `Debug` in the failure message"
)]
struct Miss {
    x: u32,
    y: u32,
    read: [u8; 4],
    expected: [u8; 4],
}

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
    let inside = [
        0.5,
        0.5,
        f64::from(texels.width) - 0.5,
        f64::from(texels.height) - 0.5,
    ];
    compare_in(pixels, placement, inside, clear, expected)
}

/// [`compare`] over the pixels whose centres lie in `region`, `[u0, v0, u1, v1]` in image
/// texels.
fn compare_in(
    pixels: &[u8],
    placement: &Placement,
    region: [f64; 4],
    clear: [f64; 4],
    expected: impl Fn(f64, f64) -> [f64; 4],
) -> (usize, Vec<Miss>) {
    let mut compared = 0;
    let mut differing = Vec::new();
    for y in 0..SIZE {
        for x in 0..SIZE {
            let (u, v) = placement.image_point(f64::from(x) + 0.5, f64::from(y) + 0.5);
            if !(region[0]..=region[2]).contains(&u) || !(region[1]..=region[3]).contains(&v) {
                continue;
            }
            compared += 1;
            let source = expected(u, v);
            let want = [0, 1, 2, 3].map(|c| {
                ((source[c] + (1.0 - source[3]) * clear[c]) * 255.0)
                    .round()
                    .clamp(0.0, 255.0) as u8
            });
            let read = pixel_at(pixels, SIZE, x, y);
            if read.iter().zip(want).any(|(g, w)| g.abs_diff(w) > 1) {
                differing.push(Miss {
                    x,
                    y,
                    read,
                    expected: want,
                });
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

/// Fills `region` (in image texels) under `placement` with `image` through an image shader
/// tiled by `modes` at `quality`.
fn draw_shader(
    canvas: &mut Canvas,
    image: Image,
    placement: &Placement,
    region: Rect<f64>,
    modes: [TileMode; 2],
    quality: FilterQuality,
) {
    let paint = Paint::fill(Color::WHITE).with_shader(Shader::image(
        ImageShader::from_image(image, modes[0], modes[1]).with_filter_quality(quality),
    ));
    canvas.save();
    canvas.transform(placement.matrix);
    canvas.draw_rect(region, &paint);
    canvas.restore();
}

/// An image shader's cubic taps follow its tile modes: past the image's edge a repeat
/// wraps to the far edge, a mirror folds back, and a decal tap reads transparent while the
/// pixels outside the image draw nothing. Each mode, and a repeat along x with a mirror
/// along y, matches the `f64` kernel over the same tiling, the seams included.
///
/// Red-check: drop `+ size` from the repeat branch of `tileTexel` in `image_shader.wgsl`,
/// fold the mirror at `size` instead of `period - 1 - m`, return `index` for a decal tap,
/// or tile the taps along x by `flags.y`, and the comparison fails.
#[test]
fn image_shader_cubic_taps_follow_the_tile_modes() {
    let (device, queue) = test_device_and_queue();
    let texels = steps();
    // Magnified three and four times, rotated: the image and a margin of four texels on
    // every side fit the target.
    let placement = Placement::new([60.0, 20.0], std::f64::consts::FRAC_PI_6, [3.0, 4.0]);
    let margin = Rect::from_ltrb(-4.0, -4.0, 12.0, 12.0);
    for modes in [
        [TileMode::Repeat, TileMode::Repeat],
        [TileMode::Mirror, TileMode::Mirror],
        [TileMode::Decal, TileMode::Decal],
        [TileMode::Repeat, TileMode::Mirror],
    ] {
        let frame = render(
            &mut painter(&device, &queue),
            &device,
            &queue,
            wgpu::Color::TRANSPARENT,
            |canvas| {
                draw_shader(
                    canvas,
                    texels.image(),
                    &placement,
                    margin,
                    modes,
                    FilterQuality::High,
                );
            },
        );
        // A decal draws only inside the image, 24 by 32 pixels; the others fill the
        // margin, whose edge the rectangle's coverage softens.
        let decal = modes[0] == TileMode::Decal;
        let (region, least) = if decal {
            ([0.05, 0.05, 7.95, 7.95], 600)
        } else {
            ([-3.5, -3.5, 11.5, 11.5], 2000)
        };
        let (compared, differing) =
            compare_in(&frame.pixels, &placement, region, [0.0; 4], |u, v| {
                texels.mitchell_tiled(u, v, modes, premultiplied)
            });
        assert!(
            compared > least,
            "{modes:?}: the shader covers the target: {compared}"
        );
        if decal {
            // Beside the image the taps still reach its edge texels, and the decal mask
            // leaves the pixel clear.
            for beside in [[-3.5, -3.5, -0.3, 11.5], [8.3, -3.5, 11.5, 11.5]] {
                let (outside, drawn) =
                    compare_in(&frame.pixels, &placement, beside, [0.0; 4], |_, _| [0.0; 4]);
                assert!(outside > 200, "{modes:?}: the margin is read: {outside}");
                assert!(
                    drawn.is_empty(),
                    "{modes:?}: a decal draws outside the image: {:?}",
                    &drawn[..drawn.len().min(8)]
                );
            }
        }
        assert!(
            differing.is_empty(),
            "{modes:?}: {} of {compared} pixels miss the tiled Mitchell oracle: {:?}",
            differing.len(),
            &differing[..differing.len().min(8)]
        );
    }
}

/// `FilterQuality::High` at one texel per pixel keeps the bilinear read, which reads each
/// texel centre as that texel: the cubic would weigh its neighbours by `1/18` there and
/// soften the image's steps. An image draw reads the texels exactly. An image shader reads
/// them through the anisotropic sampler, whose footprint is the adapter's to choose (a
/// software rasterizer probes it apart from the texel centre), so its `High` read is held
/// to its `Medium` one, which never takes the cubic.
///
/// Red-check: compare the larger singular value in `magnifies_for_cubic` of `cubic.wgsl`
/// with `1.01` instead of `0.999`, and the steps soften on both routes.
#[test]
fn high_quality_at_one_texel_per_pixel_reads_the_texels() {
    let (device, queue) = test_device_and_queue();
    let texels = steps();
    let placement = Placement::new([10.0, 10.0], 0.0, [1.0, 1.0]);
    let exact = |u: f64, v: f64| premultiplied(texels.at(u.floor() as i64, v.floor() as i64));
    let image_draw = render(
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
    let (compared, differing) = compare(&image_draw.pixels, &placement, &texels, [0.0; 4], exact);
    assert_eq!(compared, 64, "image draw: every texel is a pixel");
    assert!(
        differing.is_empty(),
        "image draw: {:?}",
        &differing[..differing.len().min(8)]
    );

    let shader = |quality| {
        render(
            &mut painter(&device, &queue),
            &device,
            &queue,
            wgpu::Color::TRANSPARENT,
            |canvas| {
                draw_shader(
                    canvas,
                    texels.image(),
                    &placement,
                    Rect::from_xywh(0.0, 0.0, 8.0, 8.0),
                    [TileMode::Clamp; 2],
                    quality,
                );
            },
        )
        .pixels
    };
    let high = shader(FilterQuality::High);
    let medium = shader(FilterQuality::Medium);
    let apart = high
        .as_chunks::<4>()
        .0
        .iter()
        .zip(medium.as_chunks::<4>().0)
        .filter(|(high, medium)| high.iter().zip(*medium).any(|(h, m)| h.abs_diff(*m) > 1))
        .count();
    assert_eq!(apart, 0, "image shader: High reads apart from Medium");
    let drawn = high
        .as_chunks::<4>()
        .0
        .iter()
        .filter(|pixel| pixel[3] > 0)
        .count();
    // Three quarters of the texels are opaque.
    assert!(drawn >= 48, "image shader: the image is drawn: {drawn}");
}

/// A `FilterQuality::High` draw magnified along one axis and minified along the other
/// reads the trilinear chain, as `Medium` does, not the cubic of level zero: the gate takes
/// the larger singular value of the pixel-to-texel map. One-texel stripes squeezed two and
/// a half to a pixel average to grey through the chain, where level zero's taps would alias.
///
/// Red-check: take the smaller singular value in `magnifies_for_cubic` of `cubic.wgsl`, and
/// `High` differs from `Medium` on both routes.
#[test]
fn high_quality_minified_along_one_axis_reads_as_medium() {
    let (device, queue) = test_device_and_queue();
    let texels = Texels::new(8, 64, |x, y| {
        if y % 2 == 0 {
            [255, (x * 30) as u8, 255, 255]
        } else {
            [0, (x * 30) as u8, 0, 255]
        }
    });
    let placement = Placement::new([30.0, 20.0], 0.2, [6.0, 0.4]);
    let draw_image = |quality| {
        render(
            &mut painter(&device, &queue),
            &device,
            &queue,
            wgpu::Color::TRANSPARENT,
            |canvas| draw_placed(canvas, texels.image(), &placement, quality, None),
        )
    };
    let draw_shader_at = |quality| {
        render(
            &mut painter(&device, &queue),
            &device,
            &queue,
            wgpu::Color::TRANSPARENT,
            |canvas| {
                draw_shader(
                    canvas,
                    texels.image(),
                    &placement,
                    Rect::from_xywh(0.0, 0.0, 8.0, 64.0),
                    [TileMode::Clamp; 2],
                    quality,
                );
            },
        )
    };
    for (route, high, medium) in [
        (
            "image draw",
            draw_image(FilterQuality::High),
            draw_image(FilterQuality::Medium),
        ),
        (
            "image shader",
            draw_shader_at(FilterQuality::High),
            draw_shader_at(FilterQuality::Medium),
        ),
    ] {
        let drawn = medium
            .pixels
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|p| p[3] > 0)
            .count();
        assert!(drawn > 800, "{route}: the image covers the target: {drawn}");
        let differing = high
            .pixels
            .as_chunks::<4>()
            .0
            .iter()
            .zip(medium.pixels.as_chunks::<4>().0)
            .filter(|(high, medium)| high.iter().zip(*medium).any(|(h, m)| h.abs_diff(*m) > 1))
            .count();
        assert_eq!(differing, 0, "{route}: High reads apart from Medium");
    }
}

/// A decoded image's draws at `Medium` bind the anisotropic trilinear sampler, never the
/// replay's linear one: an image draw through the cached batch, one under a blend whose
/// coverage is composited apart, and an image shader. `None` binds the nearest sampler.
///
/// Red-check: bind `default_sampler` in place of `image_sampler` in
/// `prepare_segment_cached_images`, `flush_coverage_run` or the batch's `BatchSampling::Image`,
/// or `nearest_sampler` in place of the image shader's `image_sampler`, and a case fails.
#[test]
fn decoded_image_draws_bind_the_anisotropic_sampler() {
    use crate::pipelines::samplers::{LINEAR, NEAREST, TRILINEAR_IMAGE, bound};
    use flui_foundation::geometry::RRect;
    use flui_painting::paint::{BlendMode, Clip, ClipOp};

    let (device, queue) = test_device_and_queue();
    let texels = steps();
    let placement = magnified();
    let label = |descriptor: &wgpu::SamplerDescriptor<'static>| {
        descriptor.label.expect("every replay sampler is labelled")
    };
    /// A case's name, its quality and the drawing it records.
    type Case<'a> = (&'static str, FilterQuality, Box<dyn Fn(&mut Canvas) + 'a>);
    let cases: [Case<'_>; 4] = [
        (
            "image draw",
            FilterQuality::Medium,
            Box::new(|canvas: &mut Canvas| {
                draw_placed(
                    canvas,
                    texels.image(),
                    &placement,
                    FilterQuality::Medium,
                    None,
                );
            }),
        ),
        (
            "image draw composited apart",
            FilterQuality::Medium,
            Box::new(|canvas: &mut Canvas| {
                canvas.save();
                canvas.transform(placement.matrix);
                canvas.clip_rrect_with(
                    RRect::from_rect_xy(Rect::from_ltrb(0.5, 0.5, 7.5, 7.5), 2.0, 1.5),
                    ClipOp::Intersect,
                    Clip::AntiAlias,
                );
                canvas.draw_image(
                    texels.image(),
                    Rect::from_xywh(0.0, 0.0, 8.0, 8.0),
                    Some(
                        &Paint::fill(Color::WHITE)
                            .with_filter_quality(FilterQuality::Medium)
                            .with_blend_mode(BlendMode::Src),
                    ),
                );
                canvas.restore();
            }),
        ),
        (
            "image shader",
            FilterQuality::Medium,
            Box::new(|canvas: &mut Canvas| {
                draw_shader(
                    canvas,
                    texels.image(),
                    &placement,
                    Rect::from_xywh(0.0, 0.0, 8.0, 8.0),
                    [TileMode::Clamp; 2],
                    FilterQuality::Medium,
                );
            }),
        ),
        (
            "image shader at None",
            FilterQuality::None,
            Box::new(|canvas: &mut Canvas| {
                draw_shader(
                    canvas,
                    texels.image(),
                    &placement,
                    Rect::from_xywh(0.0, 0.0, 8.0, 8.0),
                    [TileMode::Clamp; 2],
                    FilterQuality::None,
                );
            }),
        ),
    ];
    for (case, quality, draw) in cases {
        let _earlier = bound::take();
        let frame = render(
            &mut painter(&device, &queue),
            &device,
            &queue,
            wgpu::Color::TRANSPARENT,
            |canvas| draw(canvas),
        );
        let bound = bound::take();
        assert!(
            frame.pixels.as_chunks::<4>().0.iter().any(|p| p[3] > 0),
            "{case}: the image is drawn"
        );
        let expected = if quality == FilterQuality::None {
            label(&NEAREST)
        } else {
            label(&TRILINEAR_IMAGE)
        };
        assert!(bound.contains(&expected), "{case}: bound {bound:?}");
        assert!(!bound.contains(&label(&LINEAR)), "{case}: bound {bound:?}");
    }
}

/// `FilterQuality::High` over a `KTX2` image the sampler reads through its own levels takes
/// the cubic of level zero where the draw magnifies, as over a decoded image.
///
/// Red-check: drop `with_bicubic_magnification` for the hardware-sampled read in
/// `LoadedImage`'s sampling and the comparison fails.
#[test]
fn high_quality_reads_the_cubic_over_a_ktx2_image() {
    use flui_painting::paint::{Ktx2Format, Ktx2Image};

    let (device, queue) = test_device_and_queue();
    let texels = steps();
    let level_one = [0, 0, 255, 255].repeat(16);
    let encoded = Ktx2Image::encode(
        Ktx2Format::Rgba8Unorm,
        8,
        8,
        &[texels.rgba.concat(), level_one],
    )
    .expect("a two-level RGBA8 KTX2 encodes");
    let image = Image::from_ktx2_bytes(&encoded).expect("the KTX2 image parses");
    let placement = magnified();
    let frame = render(
        &mut painter(&device, &queue),
        &device,
        &queue,
        wgpu::Color::TRANSPARENT,
        |canvas| draw_placed(canvas, image, &placement, FilterQuality::High, None),
    );
    let (compared, differing) = compare(&frame.pixels, &placement, &texels, [0.0; 4], |u, v| {
        texels.mitchell(u, v, premultiplied)
    });
    assert!(compared > 2000, "the image covers the target: {compared}");
    assert!(
        differing.is_empty(),
        "{} of {compared} pixels miss the Mitchell oracle: {:?}",
        differing.len(),
        &differing[..differing.len().min(8)]
    );
}

/// An inner 4x4 white-and-blue sprite surrounded with a zero-pixel gutter by neon green
/// `[0, 255, 0, 255]` texels in a standalone `Image` never bleeds green across crop boundaries
/// through `draw_image_region`, `draw_atlas` (axis-aligned and under affine rotation and
/// non-uniform scale), or `draw_image_nine_slice`'s inner patch across `FilterQuality::None`,
/// `Low`, `Medium` (minified 2x), and `High` (minified 2x and magnified 4x).
///
/// White `[255, 255, 255]`, blue `[0, 0, 255]` and the black backdrop `[0, 0, 0]` all have
/// `G == R`, whereas any bleed from the adjacent `[0, 255, 0]` border raises `G` above `R`.
#[test]
fn subregion_sprite_and_nine_slice_clamp_with_zero_neighbor_bleed() {
    use flui_painting::paint::BlendMode;

    let (device, queue) = test_device_and_queue();
    // Standalone 1024x8 sprite sheet (bypasses the icon atlas at every quality, and builds a
    // full mip chain at `Medium`/`High`) plus an 8x8 sheet whose `draw_image_nine_slice`
    // centre `[2..6) x [2..6)` borders neon green `[0, 255, 0, 255]` with zero gutter.
    let standalone = Texels::new(1024, 8, |x, y| {
        if (512..516).contains(&x) && (2..6).contains(&y) {
            if x < 514 {
                [255, 255, 255, 255]
            } else {
                [0, 0, 255, 255]
            }
        } else {
            [0, 255, 0, 255]
        }
    })
    .image();
    let nine_sheet = Texels::new(8, 8, |x, y| {
        if (2..6).contains(&x) && (2..6).contains(&y) {
            if x < 4 {
                [255, 255, 255, 255]
            } else {
                [0, 0, 255, 255]
            }
        } else {
            [0, 255, 0, 255]
        }
    })
    .image();
    let sprite_src = Rect::from_xywh(512.0, 2.0, 4.0, 4.0);

    let cases = [
        ("None magnified 4x", FilterQuality::None, 4.0),
        ("Low magnified 4x", FilterQuality::Low, 4.0),
        ("Medium minified 2x", FilterQuality::Medium, 0.5),
        ("High minified 2x", FilterQuality::High, 0.5),
        ("High magnified 4x", FilterQuality::High, 4.0),
    ];

    for (label, quality, scale) in cases {
        let paint = Paint::fill(Color::WHITE).with_filter_quality(quality);
        let side = 4.0 * scale;

        // 1. `draw_image_region` on standalone sprite sheet.
        let region_frame = render(
            &mut painter(&device, &queue),
            &device,
            &queue,
            wgpu::Color::BLACK,
            |canvas| {
                canvas.draw_image_region(
                    standalone.clone(),
                    sprite_src,
                    Rect::from_xywh(16.0, 16.0, side, side),
                    Some(&paint),
                );
            },
        );
        let mut lit = 0usize;
        for (idx, px) in region_frame.pixels.as_chunks::<4>().0.iter().enumerate() {
            if px[2] > 0 {
                lit += 1;
            }
            assert_eq!(
                px[1].saturating_sub(px[0]),
                0,
                "draw_image_region ({label}): pixel {idx} bled neon green: {px:?}"
            );
        }
        assert!(lit >= 4, "draw_image_region ({label}) painted {lit} pixels");

        // 2. `draw_atlas` under both axis-aligned scale and rotated non-uniform affine scale.
        let atlas_frame = render(
            &mut painter(&device, &queue),
            &device,
            &queue,
            wgpu::Color::BLACK,
            |canvas| {
                let aligned =
                    Matrix4::translation(16.0, 16.0, 0.0) * Matrix4::scaling(scale, scale, 1.0);
                let rotated = Matrix4::translation(64.0, 48.0, 0.0)
                    * Matrix4::rotation_z(0.42)
                    * Matrix4::scaling(scale, scale * 1.15, 1.0);
                canvas.draw_atlas(
                    standalone.clone(),
                    vec![sprite_src, sprite_src],
                    vec![aligned, rotated],
                    None,
                    BlendMode::SrcOver,
                    Some(&paint),
                );
            },
        );
        let mut atlas_lit = 0usize;
        for (idx, px) in atlas_frame.pixels.as_chunks::<4>().0.iter().enumerate() {
            if px[2] > 0 {
                atlas_lit += 1;
            }
            assert_eq!(
                px[1].saturating_sub(px[0]),
                0,
                "draw_atlas ({label}): pixel {idx} bled neon green: {px:?}"
            );
        }
        assert!(
            atlas_lit >= 8,
            "draw_atlas ({label}) painted {atlas_lit} pixels"
        );

        // 3. `draw_image_nine_slice`: outer 2-px neon-green border stays in `[16..18)` and
        // `[18+side .. 20+side)`, while the inner patch `[18 .. 18+side)` must have 0 green bleed.
        let nine_dst = Rect::from_xywh(16.0, 16.0, side + 4.0, side + 4.0);
        let nine_frame = render(
            &mut painter(&device, &queue),
            &device,
            &queue,
            wgpu::Color::BLACK,
            |canvas| {
                canvas.draw_image_nine_slice(
                    nine_sheet.clone(),
                    Rect::from_ltrb(2.0, 2.0, 6.0, 6.0),
                    nine_dst,
                    Some(&paint),
                );
            },
        );
        let inner_end = 18 + (side as u32);
        let mut nine_lit = 0usize;
        for y in 18..inner_end {
            for x in 18..inner_end {
                let px = pixel_at(&nine_frame.pixels, SIZE, x, y);
                if px[2] > 0 {
                    nine_lit += 1;
                }
                assert_eq!(
                    px[1].saturating_sub(px[0]),
                    0,
                    "draw_image_nine_slice ({label}) inner pixel ({x}, {y}) bled neon green: {px:?}"
                );
            }
        }
        assert!(
            nine_lit >= 4,
            "draw_image_nine_slice ({label}) painted {nine_lit} inner pixels"
        );
    }
}
