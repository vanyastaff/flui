//! Every run kind draws in the four-sample pass of a path, and draws the same
//! pixels there as in a one-sample pass (ADR-0454 §1, §3 and §6).

use std::sync::Arc;

use flui_foundation::geometry::{Offset, Point, RRect, Rect};
use flui_painting::{
    Canvas,
    paint::{
        BlendMode, FilterQuality, Image, ImageShader, Paint, Path, Shader, TextureId, TileMode,
    },
    styling::Color,
};

use crate::{
    device::encoder::FrameEncoder,
    painter::FramePainter,
    pipelines::unit_quad::EARLY_Z_DEPTH,
    record::command_ir::DrawRun,
    replay::sample_pass::{PassGpu, RenderTargetPass as _, TessellatedEdges, serves_four_samples},
    resources::external_textures::{
        ExternalAlpha, ExternalColorEncoding, ExternalSampling, ExternalTextureDescriptor,
    },
};

const SIZE: u32 = 128;
const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
/// Where the draw of the run kind lands, apart from the path.
const KIND_AREA: Rect<f64> = Rect::from_ltrb(8.0, 8.0, 56.0, 56.0);
const EXTERNAL: TextureId = TextureId::new(454);

/// Every `DrawRun` kind, one row each. `draw_kind` matches them with no
/// wildcard arm, so a new kind fails to compile until it has a row.
const KINDS: [DrawRun; 15] = [
    DrawRun::Rect(0..0),
    DrawRun::EllipticalRect(0..0),
    DrawRun::Arc(0..0),
    DrawRun::Shadow(0..0),
    DrawRun::LinearGradient(0..0),
    DrawRun::RadialGradient(0..0),
    DrawRun::SweepGradient(0..0),
    DrawRun::Tess(0..0),
    DrawRun::ResidentMesh(0..0),
    DrawRun::PathTiles(0..0),
    DrawRun::CachedImage(0..0),
    DrawRun::ExternalImage(0..0),
    DrawRun::ShaderFill(0..0),
    DrawRun::Glyph(0..0),
    DrawRun::GradientGlyph(0..0),
];

/// How the pixels of a kind compare between its two frames.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Compare {
    /// Edges included: the kind computes its own coverage, and a full
    /// sample mask leaves it as it is.
    Whole,
    /// Edges included, but for the pixels a side of a tile splits: there the
    /// tile without the pixel's centre gives its samples the box of its own
    /// nearest point, at most 0.4 of a pixel away, and it has at most half
    /// the samples (`path_tiles.wgsl`).
    Tiles,
    /// The interior only: an image quad's edge takes the sample mask's
    /// coverage in a four-sample pass.
    Interior,
}

fn draw_kind(painter: &mut FramePainter, kind: &DrawRun) -> (&'static str, Compare) {
    let area = KIND_AREA;
    let center = area.center();
    let gradient = |shader: Shader| Paint::fill(Color::BLACK).with_shader(shader);
    match kind {
        DrawRun::Rect(_) => {
            painter.draw_rect(
                Rect::from_ltrb(8.25, 8.5, 55.5, 55.75),
                &Paint::fill(Color::RED),
            );
            ("rect", Compare::Whole)
        }
        DrawRun::EllipticalRect(_) => {
            painter.draw_rrect(
                RRect::from_rect_xy(area, 14.0, 6.0),
                &Paint::fill(Color::RED),
            );
            ("elliptical_rect", Compare::Whole)
        }
        DrawRun::Arc(_) => {
            painter.draw_arc(area, 0.25, 4.0, true, &Paint::fill(Color::RED));
            ("arc", Compare::Whole)
        }
        DrawRun::Shadow(_) => {
            painter.draw_shadow(
                &Path::rectangle(Rect::from_ltrb(16.0, 16.0, 48.0, 48.0)),
                Color::BLACK,
                3.0,
            );
            ("shadow", Compare::Whole)
        }
        DrawRun::LinearGradient(_) => {
            painter.draw_rect(
                area,
                &gradient(Shader::linear_gradient(
                    Offset::new(area.left(), area.top()),
                    Offset::new(area.right(), area.bottom()),
                    [Color::RED, Color::BLUE],
                    TileMode::Clamp,
                )),
            );
            ("linear_gradient", Compare::Whole)
        }
        DrawRun::RadialGradient(_) => {
            painter.draw_rect(
                area,
                &gradient(Shader::radial_gradient(
                    Offset::new(center.x, center.y),
                    24.0,
                    [Color::RED, Color::BLUE],
                    TileMode::Clamp,
                    None,
                    None,
                )),
            );
            ("radial_gradient", Compare::Whole)
        }
        DrawRun::SweepGradient(_) => {
            painter.draw_rect(
                area,
                &gradient(Shader::sweep_gradient(
                    Offset::new(center.x, center.y),
                    [Color::RED, Color::BLUE],
                    TileMode::Clamp,
                    0.0,
                    std::f64::consts::TAU,
                )),
            );
            ("sweep_gradient", Compare::Whole)
        }
        DrawRun::Tess(_) => {
            painter.draw_path(
                &wedge(area),
                &Paint::fill(Color::GREEN).with_shared_edges(true),
            );
            ("tess", Compare::Whole)
        }
        DrawRun::ResidentMesh(_) => {
            painter.draw_path(
                &polygon(area),
                &Paint::fill(Color::GREEN).with_shared_edges(true),
            );
            ("resident_mesh", Compare::Whole)
        }
        DrawRun::PathTiles(_) => {
            painter.draw_path(&polygon(area), &Paint::fill(Color::GREEN));
            ("path_tiles", Compare::Tiles)
        }
        DrawRun::CachedImage(_) => {
            let texels = (0..16 * 16)
                .flat_map(|i| [(i * 16) as u8, 96, 255 - (i as u8), 255])
                .collect::<Vec<u8>>();
            painter.draw_image(&Image::from_rgba8(16, 16, texels), area, BlendMode::SrcOver);
            ("cached_image", Compare::Interior)
        }
        DrawRun::ExternalImage(_) => {
            register_external(painter);
            painter.draw_texture(EXTERNAL, area, None, FilterQuality::None, 1.0);
            ("external_image", Compare::Interior)
        }
        // Its pass has one sample, so a path beside it takes another.
        DrawRun::ShaderFill(_) => {
            let texels = [Color::RED, Color::BLUE].map(|color| color.to_rgba8());
            let image = Image::from_rgba8(2, 1, texels.concat());
            let mut tiled = ImageShader::from_image(image, TileMode::Repeat, TileMode::Repeat);
            tiled.filter_quality = Some(FilterQuality::None);
            painter.draw_rrect(
                RRect::from_rect_xy(Rect::from_ltrb(8.25, 8.5, 55.5, 55.75), 9.0, 9.0),
                &gradient(Shader::image(tiled)),
            );
            ("shader_fill", Compare::Whole)
        }
        DrawRun::Glyph(_) => {
            let fonts = flui_painting::FontCollection::new();
            let style = flui_painting::typography::TextStyle::new().with_font_size(24.0);
            let text = paragraph(&fonts, "MW", style);
            painter.draw_paragraph(&text, Point::new(12.0, 12.0), Color::BLACK);
            ("glyph", Compare::Interior)
        }
        DrawRun::GradientGlyph(_) => {
            let fonts = flui_painting::FontCollection::new();
            let style = flui_painting::typography::TextStyle::new()
                .with_font_size(24.0)
                .with_gradient(flui_painting::styling::LinearGradient::horizontal([
                    Color::RED,
                    Color::BLUE,
                ]));
            let (text, fill) = filled_paragraph(&fonts, "MW", style);
            assert!(
                fill.color().is_none(),
                "the text is recorded with its gradient"
            );
            painter.draw_paragraph(&text, Point::new(12.0, 12.0), fill);
            ("gradient_glyph", Compare::Interior)
        }
    }
}

/// A sloped triangle, so its edges hold fractional coverage.
fn wedge(area: Rect<f64>) -> Path {
    let mut path = Path::new();
    path.move_to(Point::new(area.left(), area.top()));
    path.line_to(Point::new(area.right(), area.top() + 9.0));
    path.line_to(Point::new(area.left() + 13.0, area.bottom()));
    path.close();
    path
}

/// A polygon of 300 sides in `area`: enough vertices for its mesh to live
/// on the GPU (ADR-0466 §3), and few enough pieces to a tile for its tiles.
fn polygon(area: Rect<f64>) -> Path {
    let mut path = Path::new();
    let center = area.center();
    let radius = area.width().min(area.height()) * 0.45;
    for side in 0..300_usize {
        let angle = std::f64::consts::TAU * (side as f64) / 300.0;
        let point = Point::new(
            center.x + radius * angle.cos(),
            center.y + radius * angle.sin(),
        );
        if side == 0 {
            path.move_to(point);
        } else {
            path.line_to(point);
        }
    }
    path.close();
    path
}

fn register_external(painter: &mut FramePainter) {
    if painter.external_texture_registry().get(EXTERNAL).is_some() {
        return;
    }
    let texture = painter.device().create_texture(&wgpu::TextureDescriptor {
        label: Some("run kind external source"),
        size: wgpu::Extent3d {
            width: 2,
            height: 2,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    painter.queue().write_texture(
        wgpu::TexelCopyTextureInfo {
            texture: &texture,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        &[
            255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 0, 255,
        ],
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(8),
            rows_per_image: Some(2),
        },
        wgpu::Extent3d {
            width: 2,
            height: 2,
            depth_or_array_layers: 1,
        },
    );
    painter
        .external_texture_registry_mut()
        .register(
            EXTERNAL,
            texture,
            ExternalTextureDescriptor::new(
                ExternalSampling::Nearest,
                ExternalAlpha::Straight,
                ExternalColorEncoding::EncodedSrgb,
            ),
        )
        .expect("a valid external source is admitted");
}

fn paragraph(
    fonts: &flui_painting::FontCollection,
    text: &str,
    style: flui_painting::typography::TextStyle,
) -> Arc<flui_painting::ShapedParagraph> {
    filled_paragraph(fonts, text, style).0
}

/// [`paragraph`], with what it is painted with.
fn filled_paragraph(
    fonts: &flui_painting::FontCollection,
    text: &str,
    style: flui_painting::typography::TextStyle,
) -> (
    Arc<flui_painting::ShapedParagraph>,
    flui_painting::GlyphFill,
) {
    use flui_foundation::TextDirection;
    use flui_painting::{TextPainter, typography::TextSpan};
    let mut text = TextPainter::new()
        .with_text(TextSpan::new(text).with_style(style))
        .with_text_direction(TextDirection::Ltr);
    text.layout(
        &mut flui_painting::TextContext::new(fonts),
        0.0,
        f64::INFINITY,
    )
    .expect("the fixture's text lays out");
    let mut canvas = Canvas::new();
    text.paint(&mut canvas, Offset::ZERO);
    canvas
        .finish()
        .iter()
        .find_map(|command| match &command.op {
            flui_painting::DrawOp::Paragraph {
                paragraph, fill, ..
            } => Some((Arc::clone(paragraph), fill.clone())),
            _ => None,
        })
        .expect("laid out text records a paragraph")
}

struct Drawn {
    work: flui_foundation::GpuWork,
    pixels: Vec<[u8; 4]>,
    kind: (&'static str, Compare),
}

/// Four opaque rectangles on whole pixels, as few as an early-Z pass draws.
fn four_opaque_boxes(painter: &mut FramePainter) {
    let colors = [
        Color::RED,
        Color::GREEN,
        Color::BLUE,
        Color::rgb(200, 160, 40),
    ];
    for (index, color) in (0_u32..).zip(colors) {
        let offset = f64::from(index) * 8.0;
        painter.draw_rect(
            Rect::from_xywh(8.0 + offset, 8.0 + offset, 24.0, 24.0),
            &Paint::fill(color),
        );
    }
}

/// Draws `kind`, then a path apart from it in the same segment when
/// `with_path`, into a cleared white target.
fn draw_frame(
    painter: &mut FramePainter,
    draw: impl FnOnce(&mut FramePainter) -> (&'static str, Compare),
    with_path: bool,
) -> Drawn {
    let device = Arc::clone(painter.device());
    let queue = Arc::clone(painter.queue());
    let (texture, _view) = crate::tests::support::create_sampleable_target(
        &device,
        "run kind target",
        SIZE,
        SIZE,
        FORMAT,
    );
    painter.begin_frame().expect("the frame begins");
    let kind = draw(painter);
    if with_path {
        painter.draw_path(
            &wedge(Rect::from_ltrb(72.0, 64.0, 120.0, 120.0)),
            &Paint::fill(Color::BLUE).with_shared_edges(true),
        );
    }
    let mut encoder = FrameEncoder::new(&device, None);
    painter
        .render_to_texture_with_load(
            &texture,
            wgpu::LoadOp::Clear(wgpu::Color::WHITE),
            &mut encoder,
        )
        .expect("the frame renders");
    let work = encoder.work();
    painter.submit_encoder(encoder).expect("the frame submits");
    painter.finish_frame();
    Drawn {
        work,
        pixels: crate::tests::support::readback_pixels(&device, &queue, &texture, SIZE, SIZE),
        kind,
    }
}

/// Each run kind draws one draw in the pass of a path and again with no
/// path. The first pass draws at four samples, so a pipeline of the run built
/// at one sample fails wgpu's validation there; the second draws at one. The
/// analytic kinds' pixels, their edges included, are equal within 1/255
/// between the two (not smoothed twice), and the image kinds' interiors are.
#[test]
fn every_run_kind_draws_in_a_four_sample_pass() {
    let Some((device, queue)) =
        crate::tests::support::try_test_device_and_queue("run kinds at four samples")
    else {
        return;
    };
    let mut painter = FramePainter::with_shared_device(device, queue, FORMAT, (SIZE, SIZE));
    for kind in &KINDS {
        let with_path = draw_frame(&mut painter, |painter| draw_kind(painter, kind), true);
        let alone = draw_frame(&mut painter, |painter| draw_kind(painter, kind), false);
        let (name, compare) = alone.kind;
        assert!(
            with_path.work.multisample_passes > 0,
            "{name}: the pass of a path draws at four samples"
        );
        assert_eq!(
            with_path.work.sample_downgrades, 0,
            "{name}: the pass is not downgraded"
        );
        if matches!(kind, DrawRun::Tess(_) | DrawRun::ResidentMesh(_)) {
            assert!(
                alone.work.multisample_passes > 0,
                "{name}: the kind is a path, so its own pass draws at four samples"
            );
        } else {
            assert_eq!(
                alone.work.multisample_passes, 0,
                "{name}: a frame with no path draws at one sample"
            );
        }
        let inset = match compare {
            Compare::Whole | Compare::Tiles => 0,
            Compare::Interior => 1,
        };
        // The levels a split pixel may differ by, and how many may.
        let (split_by, splits) = match compare {
            Compare::Tiles => (51, 64),
            Compare::Whole | Compare::Interior => (1, 0),
        };
        let mut split = 0;
        let mut drawn = 0;
        for y in (8 + inset)..(56 - inset) {
            for x in (8 + inset)..(56 - inset) {
                let index = (y * SIZE + x) as usize;
                let (a, b) = (with_path.pixels[index], alone.pixels[index]);
                drawn += usize::from(b != [255, 255, 255, 255]);
                assert!(
                    a.iter().zip(b).all(|(&a, b)| a.abs_diff(b) <= split_by),
                    "{name}: pixel ({x}, {y}) is {a:?} beside a path and {b:?} alone"
                );
                split += usize::from(a.iter().zip(b).any(|(&a, b)| a.abs_diff(b) > 1));
            }
        }
        assert!(drawn > 0, "{name}: precondition, the kind draws");
        assert!(
            split <= splits,
            "{name}: {split} pixels differ between the two frames"
        );
    }

    // Early-Z row: a segment of four opaque pixel-aligned rects (admitted by
    // Early-Z at one sample) beside a later segment holding a path (at four
    // samples) presents, engages Early-Z at one sample, and draws the same
    // pixels for the rects as a path-free frame (ADR-0454 §3).
    let mut ez_painter = FramePainter::with_shared_device(
        Arc::clone(painter.device()),
        Arc::clone(painter.queue()),
        FORMAT,
        (SIZE, SIZE),
    );
    assert_eq!(
        ez_painter.pass_attachments().entries_of(EARLY_Z_DEPTH),
        0,
        "precondition: fresh painter holds no Early-Z depth attachment"
    );
    let ez_with_path = draw_frame(
        &mut ez_painter,
        |painter| {
            four_opaque_boxes(painter);
            // A translucent layer holding two overlapping rects cannot be
            // elided, so it ends the Early-Z segment at one sample and the
            // following path opens its own four-sample pass.
            painter.save_layer(
                Some(Rect::from_xywh(104.0, 8.0, 16.0, 16.0)),
                &Paint::fill(Color::rgba(255, 255, 255, 128)),
            );
            painter.draw_rect(
                Rect::from_xywh(104.0, 8.0, 12.0, 12.0),
                &Paint::fill(Color::rgb(120, 80, 200)),
            );
            painter.draw_rect(
                Rect::from_xywh(108.0, 12.0, 12.0, 12.0),
                &Paint::fill(Color::rgb(200, 120, 80)),
            );
            painter.restore_layer();
            ("early_z", Compare::Whole)
        },
        true,
    );
    assert_eq!(
        ez_painter.pass_attachments().entries_of(EARLY_Z_DEPTH),
        1,
        "early_z beside a path must engage Early-Z, which draws against a one-sample depth"
    );
    let ez_alone = draw_frame(
        &mut ez_painter,
        |painter| {
            four_opaque_boxes(painter);
            ("early_z", Compare::Whole)
        },
        false,
    );
    assert_eq!(
        ez_alone.work.multisample_passes, 0,
        "early_z alone draws at one sample"
    );
    assert_eq!(
        ez_with_path.work.multisample_passes, 1,
        "early_z beside a path: only the path segment draws at four samples"
    );
    assert!(
        ez_with_path.work.render_passes >= 2,
        "early_z beside a path: both the one-sample early-Z pass and the four-sample path pass run"
    );
    assert_eq!(ez_with_path.work.sample_downgrades, 0);
    for y in 8..56 {
        for x in 8..56 {
            let index = (y * SIZE + x) as usize;
            let (a, b) = (ez_with_path.pixels[index], ez_alone.pixels[index]);
            assert!(
                a.iter().zip(b).all(|(&a, b)| a.abs_diff(b) <= 1),
                "early_z: pixel ({x}, {y}) is {a:?} beside a path and {b:?} alone"
            );
        }
    }
}

/// A colour glyph large enough for the field route lands at fractional
/// device coordinates, and its edge pixels are the same beside a path, in a
/// four-sample pass, as alone, at one sample: its quad reaches past the
/// bitmap into the slot's transparent gutter, so the sample mask is full
/// wherever the glyph inks (ADR-0454 §6).
#[test]
fn a_colour_glyph_keeps_its_edge_in_a_four_sample_pass() {
    let Some((device, queue)) =
        crate::tests::support::try_test_device_and_queue("a colour glyph at four samples")
    else {
        return;
    };
    let mut painter = FramePainter::with_shared_device(device, queue, FORMAT, (SIZE, SIZE));
    let fonts = flui_painting::FontCollection::new();
    let text = colour_glyph_text(&fonts);
    let at = Point::new(3.0, 2.3);
    let [glyph] = recorded_glyphs(&mut painter, &text, at, None)[..] else {
        panic!("precondition: the text records one glyph");
    };
    assert_ne!(
        glyph.transform,
        [1.0, 0.0, 0.0, 1.0],
        "precondition: the glyph takes the field route"
    );
    let draw = |painter: &mut FramePainter| {
        painter.scale(1.0, OFF_GRID_SCALE_Y);
        painter.draw_paragraph(&text, at, Color::BLACK);
        ("colour glyph", Compare::Whole)
    };
    let with_path = draw_frame(&mut painter, draw, true);
    let alone = draw_frame(&mut painter, draw, false);
    assert!(
        with_path.work.multisample_passes > 0 && alone.work.multisample_passes == 0,
        "precondition: the glyph draws at four samples beside the path and at one alone"
    );
    // The path's wedge starts at (72, 64); the glyph inks inside 64x64.
    let mut inked = 0;
    for y in 0..64 {
        for x in 0..64 {
            let index = (y * SIZE + x) as usize;
            let (a, b) = (with_path.pixels[index], alone.pixels[index]);
            inked += usize::from(b != [255, 255, 255, 255]);
            assert!(
                a.iter().zip(b).all(|(&a, b)| a.abs_diff(b) <= 1),
                "pixel ({x}, {y}) is {a:?} beside a path and {b:?} alone"
            );
        }
    }
    assert!(inked > 1000, "precondition: the glyph inks, {inked} pixels");
}

/// The vertical scale the colour glyph tests draw under: a non-uniform scale
/// keeps a colour glyph off the device grid (ADR-0471 §2), so it draws as a
/// quad scaled from the slot's canonical 48 px bitmap.
const OFF_GRID_SCALE_Y: f32 = 1.05;

/// The 66 px COLRv1 "A" of the colour glyph tests: past the grid route's
/// 64 device px.
fn colour_glyph_text(fonts: &flui_painting::FontCollection) -> Arc<flui_painting::ShapedParagraph> {
    fonts
        .register_font(flui_painting::testing::colrv1_gradient_font())
        .expect("the generated COLRv1 font registers");
    let style = flui_painting::typography::TextStyle::new()
        .with_font_size(66.0)
        .with_font_family("ColrTest");
    paragraph(fonts, "A", style)
}

/// The glyph instances `text` records at `at` under the off-grid scale, in a
/// frame of their own, under `clip`, in device pixels, when there is one.
fn recorded_glyphs(
    painter: &mut FramePainter,
    text: &flui_painting::ShapedParagraph,
    at: Point<f64>,
    clip: Option<Rect<f64>>,
) -> Vec<crate::record::instancing::GlyphInstance> {
    painter.begin_frame().expect("the frame begins");
    if let Some(clip) = clip {
        painter.clip_rect(clip, flui_painting::paint::Clip::HardEdge);
    }
    painter.scale(1.0, OFF_GRID_SCALE_Y);
    painter.draw_paragraph(text, at, Color::BLACK);
    let glyphs = painter.current_glyph_instances().to_vec();
    painter.finish_frame();
    glyphs
}

/// A scaled bitmap glyph whose bitmap lies outside the scissor while the
/// gutter it fades into meets it is recorded: the cull reads the quad the
/// instance draws, gutter included.
#[test]
fn a_scaled_glyph_whose_gutter_meets_the_scissor_is_kept() {
    let Some((device, queue)) =
        crate::tests::support::try_test_device_and_queue("a scaled glyph's cull")
    else {
        return;
    };
    let mut painter = FramePainter::with_shared_device(device, queue, FORMAT, (SIZE, SIZE));
    let fonts = flui_painting::FontCollection::new();
    let text = colour_glyph_text(&fonts);
    let at = Point::new(3.0, 2.3);
    let [glyph] = recorded_glyphs(&mut painter, &text, at, None)[..] else {
        panic!("precondition: the text records one glyph");
    };
    assert_ne!(
        glyph.transform,
        [1.0, 0.0, 0.0, 1.0],
        "precondition: the glyph takes the field route"
    );
    // The glyph's border is one texel on each side.
    let origin = [glyph.origin[0], glyph.origin[1]];
    let [x, y, width, height] = glyph.dst_rect;
    let bitmap = [x + 1.0, y + 1.0, width - 2.0, height - 2.0];
    let (bitmap_x, _, bitmap_width, _) =
        crate::record::batches::field_quad_bounds(glyph.transform, origin, bitmap)
            .expect("a finite bitmap box");
    let (quad_x, _, quad_width, _) =
        crate::record::batches::field_quad_bounds(glyph.transform, origin, glyph.dst_rect)
            .expect("a finite quad box");
    let (bitmap_right, quad_right) = (bitmap_x + bitmap_width, quad_x + quad_width);
    assert!(
        quad_right > bitmap_right,
        "precondition: the gutter reaches past the bitmap's box ({quad_right} > {bitmap_right})"
    );
    let scissor = Rect::from_ltrb(bitmap_right as f64, 0.0, quad_right as f64, f64::from(SIZE));
    let kept = recorded_glyphs(&mut painter, &text, at, Some(scissor)).len();
    assert_eq!(kept, 1, "the glyph whose gutter meets the scissor is kept");
}

/// The pipelines and resources a pass opener reads, on the test device.
struct Opener {
    device: Arc<wgpu::Device>,
    queue: Arc<wgpu::Queue>,
    pipelines: crate::replay::pipeline_set::PipelineSet,
    resources: crate::resources::GpuResources,
}

fn opener(label: &str) -> Option<Opener> {
    let (device, queue) = crate::tests::support::try_test_device_and_queue(label)?;
    Some(Opener::on(device, queue, FORMAT))
}

impl Opener {
    /// The pipelines of `format` and fresh resources on `device`.
    fn on(device: Arc<wgpu::Device>, queue: Arc<wgpu::Queue>, format: wgpu::TextureFormat) -> Self {
        let pipelines = crate::tests::support::pipeline_set(&device, format);
        let resources = crate::resources::GpuResources::new(
            crate::device::domain::DeviceDomain::new(Arc::clone(&device), Arc::clone(&queue)),
        );
        Self {
            device,
            queue,
            pipelines,
            resources,
        }
    }

    /// Opens a pass with tessellated geometry on `target`, draws nothing in
    /// it, and answers the count it opened at and the work encoded.
    fn open_empty(
        &mut self,
        target: crate::device::RenderTarget<'_>,
        load: wgpu::LoadOp<wgpu::Color>,
    ) -> (crate::device::samples::Samples, flui_foundation::GpuWork) {
        let mut encoder = FrameEncoder::new(&self.device, None);
        let samples = {
            let pass = target
                .begin_pass(
                    &mut encoder,
                    PassGpu {
                        device: &self.device,
                        pipelines: &mut self.pipelines,
                        resources: &mut self.resources,
                    },
                    "sample pass test",
                    TessellatedEdges::Present,
                    crate::device::samples::StrokeDepth::Absent,
                    load,
                )
                .expect("the pass opens");
            pass.samples()
        };
        let work = encoder.work();
        self.queue.submit(encoder.finish());
        (samples, work)
    }
}

/// A four-sample pass that clears and draws nothing else ends with one draw,
/// so it never resolves without a draw (gfx-rs/wgpu#11415), and its resolve
/// writes the clear colour.
#[test]
fn a_four_sample_pass_that_draws_nothing_holds_a_draw() {
    let Some(mut opener) = opener("an empty four-sample pass") else {
        return;
    };
    let (texture, view) = crate::tests::support::create_sampleable_target(
        &opener.device,
        "empty pass target",
        16,
        16,
        FORMAT,
    );
    let (samples, work) = opener.open_empty(
        crate::device::RenderTarget::sampleable(&view, &texture),
        wgpu::LoadOp::Clear(wgpu::Color::RED),
    );
    assert_eq!(samples, crate::device::samples::Samples::Four);
    assert_eq!(work.multisample_passes, 1);
    assert_eq!(work.draws, 1, "the pass holds the draw that writes nothing");
    let pixels =
        crate::tests::support::readback_pixels(&opener.device, &opener.queue, &texture, 16, 16);
    assert!(
        pixels.iter().all(|pixel| *pixel == [255, 0, 0, 255]),
        "the resolve writes the clear colour"
    );
}

/// A pass that loads on a target with no texture to copy from cannot be
/// seeded, so it draws at one sample and counts a downgrade.
#[test]
fn a_view_only_target_asked_to_load_draws_at_one_sample() {
    let Some(mut opener) = opener("a view-only target that loads") else {
        return;
    };
    let (_texture, view) = crate::tests::support::create_sampleable_target(
        &opener.device,
        "view-only target",
        16,
        16,
        FORMAT,
    );
    let (samples, work) = opener.open_empty(
        crate::device::RenderTarget::view_only(&view),
        wgpu::LoadOp::Load,
    );
    assert_eq!(samples, crate::device::samples::Samples::One);
    assert_eq!(work.sample_downgrades, 1);
    assert_eq!(work.multisample_passes, 0);
}

/// A 3840x2160 `Rgba16Float` root (falling back to 1024x1024 when the adapter's
/// `max_texture_dimension_2d` is below 3840) whose four-sample attachment is
/// past the memory ledger's hard limit draws its path frame at one sample and
/// counts a downgrade, and its next frame does the same with no attachment
/// created for either (ADR-0454 §3).
#[test]
fn a_refused_attachment_draws_at_one_sample() {
    let Some((device, queue)) =
        crate::tests::support::try_test_device_and_queue("a refused attachment")
    else {
        return;
    };
    const MIB: u64 = 1024 * 1024;
    let format = wgpu::TextureFormat::Rgba16Float;
    let (width, height, budget) = if device.limits().max_texture_dimension_2d >= 3840 {
        // 3840 x 2160 x 8 B x 4 samples = 265,420,800 B, past the hard limit
        // of four 60 MiB budgets (251,658,240 B).
        (3840_u32, 2160_u32, 60 * MIB)
    } else {
        // 1024 x 1024 x 8 B x 4 samples = 33,554,432 B, past the hard limit
        // of four 4 MiB budgets (16,777,216 B).
        (1024_u32, 1024_u32, 4 * MIB)
    };
    let mut painter = FramePainter::with_shared_device(
        Arc::clone(&device),
        Arc::clone(&queue),
        format,
        (width, height),
    );
    painter.memory_mut().set_explicit_budget(Some(budget));
    draw_whole(&mut painter);
    let (texture, _view) = crate::tests::support::create_sampleable_target(
        &device,
        "large float root",
        width,
        height,
        format,
    );
    for frame in 0..2 {
        let (result, work) = render(
            &mut painter,
            &texture,
            wgpu::LoadOp::Clear(wgpu::Color::WHITE),
            |painter| {
                wedge_at(painter, 8.0, Color::BLUE);
            },
        );
        result.expect("a budget-refused attachment degrades the pass, not the frame");
        assert_eq!(work.sample_downgrades, 1, "frame {frame}");
        assert_eq!(work.multisample_passes, 0, "frame {frame}");
        assert_eq!(
            work.texture_creations, 0,
            "frame {frame}: a refused attachment is not created"
        );
    }
}

/// Boxes an early-Z pass would draw take the ordered route where the memory
/// ledger refuses the pass its depth, and draw the same pixels (ADR-0461 §4).
#[test]
fn a_refused_early_z_depth_leaves_the_boxes_to_the_ordered_route() {
    let Some((device, queue)) =
        crate::tests::support::try_test_device_and_queue("a refused early-Z depth")
    else {
        return;
    };
    // The depth of a 128 px side takes 65,536 B: past the hard limit of four
    // 4,000 B budgets, and inside that of four 1 MiB ones.
    let [refused, granted] = [(4_000, 0), (1024 * 1024, 1)].map(|(budget, depths)| {
        let mut painter = painter_with_budget(&device, &queue, budget, SIZE);
        let drawn = draw_frame(
            &mut painter,
            |painter| {
                four_opaque_boxes(painter);
                ("four boxes", Compare::Whole)
            },
            false,
        );
        assert_eq!(
            painter.pass_attachments().entries_of(EARLY_Z_DEPTH),
            depths,
            "a budget of {budget} B"
        );
        drawn.pixels
    });
    assert_eq!(refused, granted);
}

/// The depth of an early-Z pass takes no room of what the frame needs: the
/// path after the boxes gets its attachment and its seed scratch under a limit
/// that holds those two and not the depth beside them, as it does in a frame
/// without the boxes (ADR-0461 §4).
///
/// Red-check: admit the depth through `take` and the frame is refused.
#[test]
fn a_granted_early_z_depth_refuses_no_later_pass() {
    let Some((device, queue)) =
        crate::tests::support::try_test_device_and_queue("an early-Z depth and a seeded pass")
    else {
        return;
    };
    const MIB: u64 = 1024 * 1024;
    // A 4 MiB depth, a 16 MiB attachment and a 4 MiB scratch under a 22 MiB
    // hard limit.
    let side = 1024;
    let mut painter = painter_with_budget(&device, &queue, 22 * MIB / 4, side);
    draw_whole(&mut painter);
    let (texture, _view) = crate::tests::support::create_sampleable_target(
        &device,
        "boxes, then a seeded pass",
        side,
        side,
        FORMAT,
    );
    let (result, work) = render(
        &mut painter,
        &texture,
        wgpu::LoadOp::Clear(wgpu::Color::WHITE),
        |painter| {
            four_opaque_boxes(painter);
            break_at(painter, 72.0);
            wedge_at(painter, 96.0, Color::BLUE);
        },
    );
    result.expect("the path's pass has the room it has without the boxes");
    assert_eq!(painter.pass_attachments().entries_of(EARLY_Z_DEPTH), 1);
    assert_eq!((work.multisample_passes, work.sample_downgrades), (1, 0));
}

/// A loading pass whose attachment the ledger refuses draws at one sample
/// and takes no seed scratch: the two are admitted together, so a limit that
/// holds neither costs the pass its samples and the frame nothing else.
#[test]
fn a_refused_attachment_reserves_no_seed_scratch() {
    let Some(mut opener) = opener("a refused attachment that loads") else {
        return;
    };
    // The 16,777,216 B attachment of a 1024 px side and its 4,194,304 B seed
    // scratch are both past the hard limit of four 512 KiB budgets.
    let side = 1024;
    opener
        .resources
        .memory
        .set_explicit_budget(Some(512 * 1024));
    let (texture, view) = crate::tests::support::create_sampleable_target(
        &opener.device,
        "large loading target",
        side,
        side,
        FORMAT,
    );
    let (samples, work) = opener.open_empty(
        crate::device::RenderTarget::sampleable(&view, &texture),
        wgpu::LoadOp::Load,
    );
    assert_eq!(samples, crate::device::samples::Samples::One);
    assert_eq!(work.sample_downgrades, 1);
}

/// A path frame on a format whose guaranteed features lack `MULTISAMPLE_X4` or
/// `MULTISAMPLE_RESOLVE` draws at one sample, counts a downgrade, and writes
/// the path's pixels: `Rgba32Float`, which a device with `FLOAT32_BLENDABLE`
/// renders and blends at one sample only (ADR-0454 §2, §3).
#[test]
fn a_format_without_four_samples_draws_at_one_sample() {
    use wgpu::{Features, TextureFormat};

    // The formats a frame renders to are served; `Rg11b10Ufloat` only with
    // the feature that makes it renderable. Checked ahead of device creation
    // so these assertions run even on adapters without `FLOAT32_BLENDABLE`.
    for format in [
        TextureFormat::Rgba8Unorm,
        TextureFormat::Bgra8Unorm,
        TextureFormat::Rgba16Float,
        TextureFormat::Rgb10a2Unorm,
    ] {
        assert!(
            serves_four_samples(format, Features::empty()),
            "{format:?} resolves four samples"
        );
    }
    assert!(!serves_four_samples(
        TextureFormat::Rg11b10Ufloat,
        Features::empty()
    ));
    assert!(serves_four_samples(
        TextureFormat::Rg11b10Ufloat,
        Features::RG11B10UFLOAT_RENDERABLE
    ));

    let Some((device, queue)) = crate::tests::support::try_device_with_features(
        "a format without four samples",
        Features::FLOAT32_BLENDABLE,
    ) else {
        return;
    };
    let format = TextureFormat::Rgba32Float;
    assert!(
        !serves_four_samples(format, device.features()),
        "precondition: {format:?} is not served four samples"
    );
    let side = 64_u32;
    let mut painter = FramePainter::with_shared_device(
        Arc::clone(&device),
        Arc::clone(&queue),
        format,
        (side, side),
    );
    let (texture, _view) = crate::tests::support::create_sampleable_target(
        &device,
        "a float path target",
        side,
        side,
        format,
    );
    let (result, work) = render(
        &mut painter,
        &texture,
        wgpu::LoadOp::Clear(wgpu::Color::WHITE),
        |painter| {
            wedge_at(painter, 8.0, Color::BLUE);
        },
    );
    result.expect("the Rgba32Float path frame renders at one sample");
    assert_eq!(work.sample_downgrades, 1);
    assert_eq!(work.multisample_passes, 0);

    // Read back the Rgba32Float target (16 bytes per pixel) and verify both
    // the white background and the blue wedge interior rendered.
    let bytes_per_row = side * 16;
    let staging = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("rgba32f readback"),
        size: u64::from(bytes_per_row * side),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut copy_enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    copy_enc.copy_texture_to_buffer(
        texture.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &staging,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(bytes_per_row),
                rows_per_image: Some(side),
            },
        },
        wgpu::Extent3d {
            width: side,
            height: side,
            depth_or_array_layers: 1,
        },
    );
    queue.submit([copy_enc.finish()]);
    let slice = staging.slice(..);
    slice.map_async(wgpu::MapMode::Read, |_| {});
    let _ = device.poll(wgpu::PollType::wait_indefinitely());
    let data = slice.get_mapped_range().expect("mapped rgba32f readback");
    let pixels: &[[f32; 4]] = bytemuck::cast_slice(&data);
    let bg = pixels[0];
    assert!(
        (bg[0] - 1.0).abs() < 0.01
            && (bg[1] - 1.0).abs() < 0.01
            && (bg[2] - 1.0).abs() < 0.01
            && (bg[3] - 1.0).abs() < 0.01,
        "background pixel must be white, got {bg:?}"
    );
    let inside = pixels[(14 * side + 14) as usize];
    assert!(
        inside[0] < 0.01 && inside[1] < 0.01 && inside[2] > 0.99 && inside[3] > 0.99,
        "wedge interior pixel (14, 14) must be blue, got {inside:?}"
    );
    drop(data);
    staging.unmap();
}

/// A painter on the test device whose memory ledger's budget is `budget`
/// bytes, so its hard limit is four times that.
fn painter_with_budget(
    device: &Arc<wgpu::Device>,
    queue: &Arc<wgpu::Queue>,
    budget: u64,
    size: u32,
) -> FramePainter {
    let mut painter = FramePainter::with_shared_device(
        Arc::clone(device),
        Arc::clone(queue),
        FORMAT,
        (size, size),
    );
    painter.memory_mut().set_explicit_budget(Some(budget));
    painter
}

/// Has every pass with tessellated edges draw at four samples over its whole
/// target, whose attachment and seed scratch the ledger's cases weigh
/// (ADR-0482 bounds the pass to the path here, which fits any of them).
fn draw_whole(painter: &mut FramePainter) {
    painter.edge_policy_mut().shape = crate::replay::edge_rects::EdgeShape::Whole;
}

/// A 16 px wedge at `x`, in `color`.
fn wedge_at(painter: &mut FramePainter, x: f64, color: Color) {
    painter.draw_path(
        &wedge(Rect::from_ltrb(x, 8.0, x + 16.0, 24.0)),
        &Paint::fill(color).with_shared_edges(true),
    );
}

/// A `Darken` rect: an advanced blend, which ends the segment, so the
/// path after it draws in a later pass that loads.
fn break_at(painter: &mut FramePainter, x: f64) {
    painter.draw_rect(
        Rect::from_ltrb(x, 40.0, x + 8.0, 48.0),
        &Paint::fill(Color::rgb(200, 120, 40)).with_blend_mode(BlendMode::Darken),
    );
}

/// Renders one frame of `draw` over `texture` with `load`, and answers the
/// frame's result and work.
fn render(
    painter: &mut FramePainter,
    texture: &wgpu::Texture,
    load: wgpu::LoadOp<wgpu::Color>,
    draw: impl FnOnce(&mut FramePainter),
) -> (crate::error::Result<()>, flui_foundation::GpuWork) {
    let device = Arc::clone(painter.device());
    painter.begin_frame().expect("the frame begins");
    draw(painter);
    let mut encoder = FrameEncoder::new(&device, None);
    let result = painter.render_to_texture_with_load(texture, load, &mut encoder);
    let work = encoder.work();
    if result.is_ok() {
        painter.submit_encoder(encoder).expect("the frame submits");
    }
    painter.finish_frame();
    (result, work)
}

/// A path drawn before a break keeps its pixels through the resolve of a
/// later four-sample pass, which is seeded from the image.
#[test]
fn a_pass_after_a_break_is_seeded_from_its_image() {
    let Some((device, queue)) = crate::tests::support::try_test_device_and_queue("a seeded pass")
    else {
        return;
    };
    let mut painter = FramePainter::with_shared_device(
        Arc::clone(&device),
        Arc::clone(&queue),
        FORMAT,
        (SIZE, SIZE),
    );
    let (texture, _view) = crate::tests::support::create_sampleable_target(
        &device,
        "seeded target",
        SIZE,
        SIZE,
        FORMAT,
    );
    let clear = wgpu::LoadOp::Clear(wgpu::Color::WHITE);
    let (result, ref_work) = render(&mut painter, &texture, clear, |painter| {
        wedge_at(painter, 8.0, Color::BLUE);
        break_at(painter, 40.0);
    });
    result.expect("the reference renders");
    let reference = crate::tests::support::readback_pixels(&device, &queue, &texture, SIZE, SIZE);
    let (result, work) = render(&mut painter, &texture, clear, |painter| {
        wedge_at(painter, 8.0, Color::BLUE);
        break_at(painter, 40.0);
        wedge_at(painter, 64.0, Color::GREEN);
    });
    result.expect("the frame renders");
    let pixels = crate::tests::support::readback_pixels(&device, &queue, &texture, SIZE, SIZE);
    assert!(
        work.multisample_passes >= 2,
        "precondition: both paths draw at four samples"
    );
    assert_eq!(work.sample_downgrades, 0);
    assert_eq!(
        work.texture_copies,
        ref_work.texture_copies + 1,
        "the second four-sample pass after the break performs exactly one seeding copy (ref: {}, with second path: {})",
        ref_work.texture_copies,
        work.texture_copies
    );
    for y in 0..32 {
        for x in 0..32 {
            let index = (y * SIZE + x) as usize;
            assert_eq!(
                pixels[index], reference[index],
                "({x}, {y}): the first path survives the later pass's resolve"
            );
        }
    }
    let blend_pixel = pixels[(44 * SIZE + 44) as usize];
    assert_eq!(
        blend_pixel,
        reference[(44 * SIZE + 44) as usize],
        "the advanced blend's pixels survive the second pass's resolve"
    );
    assert_ne!(
        blend_pixel,
        [255, 255, 255, 255],
        "precondition: the advanced blend drew"
    );
    assert_ne!(
        pixels[(16 * SIZE + 72) as usize],
        [255, 255, 255, 255],
        "the second path draws"
    );
}

/// A frame that loads its root keeps the pixels it was given outside what
/// it draws: at four samples, seeded from the image, and at one sample
/// through a view-only target, which counts a downgrade.
#[test]
fn a_loaded_root_keeps_its_pixels() {
    let Some((device, queue)) = crate::tests::support::try_test_device_and_queue("a loaded root")
    else {
        return;
    };
    let mut painter = FramePainter::with_shared_device(
        Arc::clone(&device),
        Arc::clone(&queue),
        FORMAT,
        (SIZE, SIZE),
    );
    let (texture, view) =
        crate::tests::support::create_sampleable_target(&device, "loaded root", SIZE, SIZE, FORMAT);
    let pattern = (0..SIZE * SIZE)
        .flat_map(|i| {
            let (x, y) = (i % SIZE, i / SIZE);
            [(x * 2) as u8, (y * 2) as u8, ((x ^ y) * 3) as u8, 255]
        })
        .collect::<Vec<u8>>();
    let write_pattern = || {
        queue.write_texture(
            texture.as_image_copy(),
            &pattern,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(SIZE * 4),
                rows_per_image: Some(SIZE),
            },
            wgpu::Extent3d {
                width: SIZE,
                height: SIZE,
                depth_or_array_layers: 1,
            },
        );
    };
    let outside_kept = |pixels: &[[u8; 4]], route: &str| {
        for y in 0..SIZE {
            for x in 0..SIZE {
                if (6..26).contains(&x) && (6..26).contains(&y) {
                    continue;
                }
                let index = (y * SIZE + x) as usize;
                let at = index * 4;
                assert_eq!(
                    pixels[index].as_slice(),
                    &pattern[at..at + 4],
                    "{route}: ({x}, {y}) keeps the pattern"
                );
            }
        }
    };

    write_pattern();
    let (result, work) = render(&mut painter, &texture, wgpu::LoadOp::Load, |painter| {
        wedge_at(painter, 8.0, Color::BLUE);
    });
    result.expect("the frame renders");
    assert!(
        work.multisample_passes > 0,
        "the path draws at four samples"
    );
    assert_eq!(work.sample_downgrades, 0);
    let pixels = crate::tests::support::readback_pixels(&device, &queue, &texture, SIZE, SIZE);
    outside_kept(&pixels, "four samples");

    write_pattern();
    painter.begin_frame().expect("the frame begins");
    wedge_at(&mut painter, 8.0, Color::BLUE);
    let mut encoder = FrameEncoder::new(&device, None);
    painter
        .render_to_view(&view, &mut encoder)
        .expect("the frame renders");
    let work = encoder.work();
    painter.submit_encoder(encoder).expect("the frame submits");
    painter.finish_frame();
    assert_eq!(
        work.multisample_passes, 0,
        "a view-only root cannot be seeded"
    );
    assert_eq!(work.sample_downgrades, 1);
    let pixels = crate::tests::support::readback_pixels(&device, &queue, &texture, SIZE, SIZE);
    outside_kept(&pixels, "one sample");
}

/// A 3D scene and a path that both draw at four samples over a target of one
/// size draw through one colour attachment in turn (ADR-0542 §2): the frame of
/// both creates one texture fewer than a frame of each, and leaves the pixels
/// the two frames leave one after the other.
#[test]
fn a_scene_and_a_path_of_one_size_draw_through_one_colour() {
    use flui_foundation::geometry::Matrix4;
    use flui_painting::{
        SpatialPlacement,
        scene3d::{Camera3d, Mesh3d, MeshInstance3d, PbrMaterial, Projection3d, Scene3d},
    };

    let Some((device, queue)) = crate::tests::support::try_test_device_and_queue("one colour")
    else {
        return;
    };
    let camera = Camera3d {
        eye: [0.0, 0.0, 2.0],
        target: [0.0, 0.0, 0.0],
        up: [0.0, 1.0, 0.0],
        projection: Projection3d::Orthographic {
            half_height: 1.0,
            z_near: 0.1,
            z_far: 10.0,
        },
    };
    let quad = MeshInstance3d::new(
        Mesh3d::quad(1.0, 1.0),
        PbrMaterial::from_color(Color::RED, 0.5),
        Matrix4::rotation_z(0.3),
    );
    let scene = Scene3d::new(camera)
        .with_msaa_samples(4)
        .with_instance(quad);
    let placement = SpatialPlacement::Scene3d(Arc::new(scene));
    let scene = |painter: &mut FramePainter| {
        let whole = Rect::from_xywh(0.0, 0.0, f64::from(SIZE), f64::from(SIZE));
        crate::painter::scene3d::record_spatial_draw(painter, whole, &placement, |_, _| {});
    };
    // The wedge ends inside the quad, over a corner of it.
    let path = |painter: &mut FramePainter| {
        painter.draw_path(
            &wedge(Rect::from_ltrb(20.0, 20.0, 60.0, 60.0)),
            &Paint::fill(Color::BLUE).with_shared_edges(true),
        );
    };

    // The frames one painter draws over one target, the first over white: the
    // pixels they leave and the textures they created.
    let draw = |frames: &[&dyn Fn(&mut FramePainter)]| {
        let mut painter = FramePainter::with_shared_device(
            Arc::clone(&device),
            Arc::clone(&queue),
            FORMAT,
            (SIZE, SIZE),
        );
        draw_whole(&mut painter);
        let (texture, _) = crate::tests::support::create_sampleable_target(
            &device,
            "one colour",
            SIZE,
            SIZE,
            FORMAT,
        );
        let mut load = wgpu::LoadOp::Clear(wgpu::Color::WHITE);
        let mut creations = 0;
        for frame in frames {
            let (result, work) = render(&mut painter, &texture, load, frame);
            result.expect("the frame renders");
            assert_eq!(work.sample_downgrades, 0);
            creations += work.texture_creations;
            load = wgpu::LoadOp::Load;
        }
        let pixels = crate::tests::support::readback_pixels(&device, &queue, &texture, SIZE, SIZE);
        (pixels, creations)
    };

    let (together, creations) = draw(&[&|painter: &mut FramePainter| {
        scene(painter);
        path(painter);
    }]);
    let (scene_alone, scene_creations) = draw(&[&scene]);
    let (path_alone, path_creations) = draw(&[&path]);
    assert_eq!(creations + 1, scene_creations + path_creations);

    let (in_turn, _) = draw(&[&scene, &path]);
    assert!(together == in_turn, "the frame of both is the two in turn");
    let at = |pixels: &[[u8; 4]], x: u32, y: u32| pixels[(y * SIZE + x) as usize];
    let white = [255; 4];
    assert_eq!(at(&path_alone, 28, 30), [0, 0, 255, 255], "the wedge");
    assert_eq!(at(&together, 28, 30), [0, 0, 255, 255], "the wedge");
    assert_ne!(at(&scene_alone, 64, 80), white, "the quad");
    assert_eq!(at(&together, 64, 80), at(&scene_alone, 64, 80), "the quad");
    assert_eq!(at(&together, 4, 4), white);
}

/// The seed scratch of a frame's loading passes is admitted to the memory
/// ledger once, for the one scratch the pool creates: three seeded passes
/// fit a hard limit that holds the attachment and one scratch, and not two.
#[test]
fn the_seed_scratch_is_reserved_once_per_scratch_the_pool_creates() {
    let Some((device, queue)) =
        crate::tests::support::try_test_device_and_queue("one seed reservation")
    else {
        return;
    };
    const MIB: u64 = 1024 * 1024;
    // A 16 MiB attachment and a 4 MiB scratch under a 22 MiB hard limit.
    let side = 1024;
    let mut painter = painter_with_budget(&device, &queue, 22 * MIB / 4, side);
    draw_whole(&mut painter);
    let (texture, _view) = crate::tests::support::create_sampleable_target(
        &device,
        "seeded passes",
        side,
        side,
        FORMAT,
    );
    let (result, work) = render(&mut painter, &texture, wgpu::LoadOp::Load, |painter| {
        wedge_at(painter, 8.0, Color::BLUE);
        break_at(painter, 40.0);
        wedge_at(painter, 64.0, Color::GREEN);
        break_at(painter, 96.0);
        wedge_at(painter, 120.0, Color::RED);
    });
    result.expect("three seeded passes share one reserved scratch");
    assert!(
        work.multisample_passes >= 3,
        "precondition: each path's pass draws at four samples"
    );
    assert_eq!(work.sample_downgrades, 0);
}

/// A hard limit that holds a pass's attachment and not the seed scratch beside
/// it refuses the pass its four samples and takes neither: the path is drawn at
/// one sample, and the frame is not lost.
#[test]
fn a_refused_seed_scratch_draws_the_pass_at_one_sample() {
    let Some((device, queue)) =
        crate::tests::support::try_test_device_and_queue("a refused seed scratch")
    else {
        return;
    };
    const MIB: u64 = 1024 * 1024;
    // A 16 MiB attachment fits an 18 MiB hard limit; its 4 MiB scratch
    // does not fit beside it.
    let side = 1024;
    let mut painter = painter_with_budget(&device, &queue, 18 * MIB / 4, side);
    draw_whole(&mut painter);
    let (texture, view) = crate::tests::support::create_sampleable_target(
        &device,
        "refused seed",
        side,
        side,
        FORMAT,
    );
    crate::tests::support::clear_target(&device, &queue, &view, wgpu::Color::WHITE);
    let (result, work) = render(&mut painter, &texture, wgpu::LoadOp::Load, |painter| {
        wedge_at(painter, 8.0, Color::BLUE);
    });
    result.expect("the pass draws at one sample");
    assert_eq!((work.multisample_passes, work.sample_downgrades), (0, 1));
    assert_eq!(work.texture_creations, 0, "the attachment is not made");
    let pixels = crate::tests::support::readback_pixels(&device, &queue, &texture, side, side);
    assert!(
        pixels.contains(&[0, 0, 255, 255]),
        "the path is not drawn over the image it loads"
    );
    assert_eq!(pixels.last(), Some(&[255; 4]), "the loaded image is lost");
}

/// A device whose prepared objects are spent refuses a loading pass its four
/// samples, not the frame its pass.
#[test]
fn a_pass_with_no_objects_for_its_scratch_draws_at_one_sample() {
    use crate::device::domain::{MAX_PREPARED_OBJECTS, PreparedCost};

    let Some(mut opener) = opener("a scratch past the device's objects") else {
        return;
    };
    let (texture, view) = crate::tests::support::create_sampleable_target(
        &opener.device,
        "a loading target",
        SIZE,
        SIZE,
        FORMAT,
    );
    opener
        .resources
        .reserve_prepared(PreparedCost::objects(MAX_PREPARED_OBJECTS))
        .expect("precondition: an idle device has its objects");
    let (samples, work) = opener.open_empty(
        crate::device::RenderTarget::sampleable(&view, &texture),
        wgpu::LoadOp::Load,
    );
    assert_eq!(samples, crate::device::samples::Samples::One);
    assert_eq!((work.sample_downgrades, work.texture_creations), (1, 0));
}

/// The texture a frame creates before it unwinds is not reported by a later
/// frame: the next frame, which creates nothing, reports no creation.
#[test]
fn an_unwound_frames_texture_creations_reach_no_later_frame() {
    let Some((device, queue)) =
        crate::tests::support::try_test_device_and_queue("an unwound frame's creations")
    else {
        return;
    };
    let mut painter = FramePainter::with_shared_device(
        Arc::clone(&device),
        Arc::clone(&queue),
        FORMAT,
        (SIZE, SIZE),
    );
    let (texture, _view) = crate::tests::support::create_sampleable_target(
        &device,
        "unwound frame",
        SIZE,
        SIZE,
        FORMAT,
    );
    // The loading root's seed scratch is the pool's first creation, and the
    // subscriber unwinds the frame at the pool's event for it.
    let unwound = tracing::subscriber::with_default(
        crate::tests::support::PanicAtEvent::new("Created new texture"),
        || {
            flui_foundation::panic::catch(|| {
                painter.begin_frame().expect("the frame begins");
                wedge_at(&mut painter, 8.0, Color::BLUE);
                let mut encoder = FrameEncoder::new(&device, None);
                let _ =
                    painter.render_to_texture_with_load(&texture, wgpu::LoadOp::Load, &mut encoder);
            })
        },
    );
    assert!(
        unwound.is_err(),
        "precondition: the frame unwinds at the creation"
    );
    painter.finish_frame();

    let (result, work) = render(
        &mut painter,
        &texture,
        wgpu::LoadOp::Clear(wgpu::Color::WHITE),
        |painter| {
            painter.draw_rect(
                Rect::from_ltrb(8.0, 8.0, 24.0, 24.0),
                &Paint::fill(Color::RED),
            );
        },
    );
    result.expect("a path-free frame renders");
    assert_eq!(
        work.texture_creations, 0,
        "the unwound frame's creations are not counted by the next frame"
    );
}

/// A frame reports the multisample attachment it creates, the next frame of
/// the same size reuses it, and after more than `IDLE_EVICTION_DRAWS` frames
/// that take none it is dropped, so a path frame creates it again.
#[test]
fn a_frame_reports_the_attachment_it_creates_and_the_cache_ages_it_out() {
    let Some((device, queue)) =
        crate::tests::support::try_test_device_and_queue("attachment creations")
    else {
        return;
    };
    let mut painter = FramePainter::with_shared_device(
        Arc::clone(&device),
        Arc::clone(&queue),
        FORMAT,
        (SIZE, SIZE),
    );
    let (texture, _view) =
        crate::tests::support::create_sampleable_target(&device, "aged target", SIZE, SIZE, FORMAT);
    let clear = wgpu::LoadOp::Clear(wgpu::Color::WHITE);
    let path_frame = |painter: &mut FramePainter| {
        let (result, work) = render(painter, &texture, clear, |painter| {
            wedge_at(painter, 8.0, Color::BLUE);
        });
        result.expect("the path frame renders");
        work.texture_creations
    };
    assert_eq!(
        path_frame(&mut painter),
        1,
        "the first path frame creates its attachment"
    );
    assert_eq!(
        path_frame(&mut painter),
        0,
        "the next one takes it from the cache"
    );
    for _ in 0..=crate::resources::pass_attachments::IDLE_EVICTION_DRAWS {
        painter.begin_frame().expect("an idle frame begins");
        painter.finish_frame();
    }
    assert_eq!(
        path_frame(&mut painter),
        1,
        "an attachment no pass took for the idle frames was dropped"
    );
}
