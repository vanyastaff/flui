//! Every run kind draws in the four-sample pass of a path, and draws the same
//! pixels there as in a one-sample pass (ADR-0454 §1, §3 and §6).

use std::sync::Arc;

use flui_foundation::geometry::{Offset, Point, RRect, Rect};
use flui_painting::{
    Canvas,
    paint::{BlendMode, FilterQuality, Image, Paint, Path, Shader, TextureId, TileMode},
    styling::Color,
};

use crate::{
    frame::encoder::FrameEncoder,
    painter::FramePainter,
    record::command_ir::DrawRun,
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
const KINDS: [DrawRun; 12] = [
    DrawRun::Rect(0..0),
    DrawRun::EllipticalRect(0..0),
    DrawRun::Circle(0..0),
    DrawRun::Arc(0..0),
    DrawRun::Shadow(0..0),
    DrawRun::LinearGradient(0..0),
    DrawRun::RadialGradient(0..0),
    DrawRun::SweepGradient(0..0),
    DrawRun::Tess(0..0),
    DrawRun::CachedImage(0..0),
    DrawRun::ExternalImage(0..0),
    DrawRun::Glyph(0..0),
];

/// How the pixels of a kind compare between its two frames.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Compare {
    /// Edges included: the kind computes its own coverage, and a full
    /// sample mask leaves it as it is.
    Whole,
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
        DrawRun::Circle(_) => {
            painter.draw_circle(center, 23.5, &Paint::fill(Color::RED));
            ("circle", Compare::Whole)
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
                    vec![Color::RED, Color::BLUE],
                    None,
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
                    vec![Color::RED, Color::BLUE],
                    None,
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
                    vec![Color::RED, Color::BLUE],
                    None,
                    TileMode::Clamp,
                    0.0,
                    std::f64::consts::TAU,
                )),
            );
            ("sweep_gradient", Compare::Whole)
        }
        DrawRun::Tess(_) => {
            painter.draw_path(&wedge(area), &Paint::fill(Color::GREEN));
            ("tess", Compare::Whole)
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
        DrawRun::Glyph(_) => {
            painter.draw_paragraph(&paragraph(), Point::new(12.0, 12.0), Color::BLACK);
            ("glyph", Compare::Interior)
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

fn paragraph() -> Arc<flui_painting::ShapedParagraph> {
    use flui_foundation::TextDirection;
    use flui_painting::{
        TextPainter,
        typography::{TextSpan, TextStyle},
    };
    let mut text = TextPainter::new()
        .with_text(TextSpan::new("MW").with_style(TextStyle::new().with_font_size(24.0)))
        .with_text_direction(TextDirection::Ltr);
    text.layout(
        &mut flui_painting::TextContext::new(&flui_painting::FontCollection::new()),
        0.0,
        64.0,
    )
    .expect("the fixture's text lays out");
    let mut canvas = Canvas::new();
    text.paint(&mut canvas, Offset::ZERO);
    canvas
        .finish()
        .iter()
        .find_map(|command| match &command.op {
            flui_painting::DrawOp::Paragraph { paragraph, .. } => Some(Arc::clone(paragraph)),
            _ => None,
        })
        .expect("laid out text records a paragraph")
}

struct Drawn {
    work: flui_foundation::GpuWork,
    pixels: Vec<[u8; 4]>,
    kind: (&'static str, Compare),
}

/// Draws `kind`, then a path apart from it in the same segment when
/// `with_path`, into a cleared white target.
fn draw_frame(painter: &mut FramePainter, kind: &DrawRun, with_path: bool) -> Drawn {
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
    let kind = draw_kind(painter, kind);
    if with_path {
        painter.draw_path(
            &wedge(Rect::from_ltrb(72.0, 64.0, 120.0, 120.0)),
            &Paint::fill(Color::BLUE),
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
        let with_path = draw_frame(&mut painter, kind, true);
        let alone = draw_frame(&mut painter, kind, false);
        let (name, compare) = alone.kind;
        let alone = draw_frame(&mut painter, kind, false);
        assert!(
            with_path.work.multisample_passes > 0,
            "{name}: the pass of a path draws at four samples"
        );
        assert_eq!(
            with_path.work.sample_downgrades, 0,
            "{name}: the pass is not downgraded"
        );
        if matches!(kind, DrawRun::Tess(_)) {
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
            Compare::Whole => 0,
            Compare::Interior => 1,
        };
        let mut drawn = 0;
        for y in (8 + inset)..(56 - inset) {
            for x in (8 + inset)..(56 - inset) {
                let index = (y * SIZE + x) as usize;
                let (a, b) = (with_path.pixels[index], alone.pixels[index]);
                drawn += usize::from(b != [255, 255, 255, 255]);
                assert!(
                    a.iter().zip(b).all(|(&a, b)| a.abs_diff(b) <= 1),
                    "{name}: pixel ({x}, {y}) is {a:?} beside a path and {b:?} alone"
                );
            }
        }
        assert!(drawn > 0, "{name}: precondition, the kind draws");
    }
}
