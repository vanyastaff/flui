//! ADR-0471 §1: a mask or distance-field glyph's coverage goes through
//! Skia's correcting table for the blend in sRGB encoding, in both glyph
//! pipelines, and a text shadow's silhouette does not.
//!
//! Each case draws once with the table and once with
//! [`CoverageTable::linear`], which draws coverage as the atlas holds it.

use super::*;
use flui_foundation::TextDirection;
use flui_foundation::geometry::{Matrix4, Offset, Point};
use flui_layer::TransformLayer;
use flui_painting::paint::Paint;
use flui_painting::styling::Color;
use flui_painting::typography::{TextSpan, TextStyle};
use flui_painting::{
    BlurSigma, Canvas, DrawOp, FontCollection, ShapedParagraph, TextContext, TextPainter,
};

use crate::resources::glyph_coverage::CoverageTable;

const SIZE: u32 = 128;

/// The table a frame's glyphs read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Table {
    /// Skia's, as every frame draws.
    Skia,
    /// The identity: coverage as the atlas holds it.
    Linear,
}

/// How the string stands on the target.
#[derive(Clone, Copy, Debug)]
enum Placement {
    /// At rest on the device grid: hinted masks.
    Grid,
    /// At rest under a rotation: distance fields mapped off the axes.
    Rotated,
}

/// A string of round and straight strokes at 16 px over the host's face.
fn paragraph() -> Arc<ShapedParagraph> {
    let fonts = FontCollection::new();
    let mut text = TextPainter::new()
        .with_text(TextSpan::styled(
            "Hamburgefonstiv",
            TextStyle::new().with_font_size(16.0),
        ))
        .with_text_direction(TextDirection::Ltr);
    text.layout(&mut TextContext::new(&fonts), 0.0, f64::INFINITY)
        .expect("the fixture has valid text geometry");
    let mut canvas = Canvas::new();
    text.paint(&mut canvas, Offset::ZERO);
    canvas
        .finish()
        .iter()
        .find_map(|command| match &command.op {
            DrawOp::Paragraph { paragraph, .. } => Some(Arc::clone(paragraph)),
            _ => None,
        })
        .expect("public paint records the paragraph")
}

/// The frame `draw` records over `clear`, its glyphs reading `table`, read
/// back, and whether its glyphs went through the compact early-Z shader.
fn render(table: Table, clear: Color, draw: impl FnOnce(&mut FramePainter)) -> (Vec<u8>, bool) {
    let (device, queue) = test_device_and_queue();
    let (target, view) = crate::tests::support::create_target(
        &device,
        "glyph coverage",
        SIZE,
        SIZE,
        READBACK_FORMAT,
        wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
    );
    let mut painter = FramePainter::with_shared_device(
        Arc::clone(&device),
        Arc::clone(&queue),
        READBACK_FORMAT,
        (SIZE, SIZE),
    );
    if table == Table::Linear {
        painter
            .glyph_atlas
            .set_coverage_table(&CoverageTable::linear());
    }
    let [r, g, b, a] = clear.to_rgba_f32_array().map(f64::from);
    let mut encoder = crate::frame::encoder::FrameEncoder::new(&device, None);
    painter.begin_frame().expect("frame begins");
    draw(&mut painter);
    painter
        .render_to_view_with_load(
            &view,
            wgpu::LoadOp::Clear(wgpu::Color { r, g, b, a }),
            &mut encoder,
        )
        .expect("frame renders");
    painter.submit_encoder(encoder).expect("frame submits");
    painter.finish_frame();
    let pixels = crate::tests::support::readback_bytes(&device, &queue, &target, SIZE, SIZE);
    (pixels, painter.replay.compact_glyphs_drawn())
}

/// Opens the transform `placement` stands the string under.
fn stand(painter: &mut FramePainter, placement: Placement) {
    if matches!(placement, Placement::Rotated) {
        painter.open_transform_layer(&TransformLayer::at_rest(Matrix4::rotation_z(0.3)));
    }
}

/// Where the string's top-left is drawn, inside the target under either
/// placement.
const POSITION: Point<f64> = Point::new(30.0, 16.0);

/// The text drawn in `colour` over `clear`.
fn text(
    table: Table,
    placement: Placement,
    paragraph: &Arc<ShapedParagraph>,
    colour: Color,
    clear: Color,
) -> Vec<u8> {
    render(table, clear, |painter| {
        painter.save();
        stand(painter, placement);
        painter.draw_paragraph(paragraph, POSITION, colour);
    })
    .0
}

/// The sRGB decoding of an encoded byte.
fn linear(code: u8) -> f64 {
    let encoded = f64::from(code) / 255.0;
    if encoded <= 0.04045 {
        encoded / 12.92
    } else {
        ((encoded + 0.055) / 1.055).powf(2.4)
    }
}

/// The ink of black text on white and of white text on black, in linear
/// light summed over the red channel.
fn inks(table: Table, placement: Placement, paragraph: &Arc<ShapedParagraph>) -> (f64, f64) {
    let dark = text(table, placement, paragraph, Color::BLACK, Color::WHITE);
    let light = text(table, placement, paragraph, Color::WHITE, Color::BLACK);
    let dark_ink = dark
        .as_chunks::<4>()
        .0
        .iter()
        .map(|pixel| 1.0 - linear(pixel[0]))
        .sum();
    let light_ink = light
        .as_chunks::<4>()
        .0
        .iter()
        .map(|pixel| linear(pixel[0]))
        .sum();
    (dark_ink, light_ink)
}

/// Black text on white and white text on black weigh closer in linear light
/// with the table: their gap is less than half the gap without it, on the
/// grid and under a rotation, where the distance field's ramp is corrected.
#[test]
fn text_ink_gap_between_light_and_dark_narrows() {
    let paragraph = paragraph();
    for placement in [Placement::Grid, Placement::Rotated] {
        let (dark, light) = inks(Table::Skia, placement, &paragraph);
        let (raw_dark, raw_light) = inks(Table::Linear, placement, &paragraph);
        assert!(
            raw_light > 10.0 && raw_dark > raw_light,
            "{placement:?}: precondition: the string inks, dark heavier than light without \
             the table, {raw_dark} against {raw_light}"
        );
        let (gap, raw_gap) = ((dark - light).abs(), (raw_dark - raw_light).abs());
        assert!(
            gap < 0.5 * raw_gap,
            "{placement:?}: the gap {gap} (dark {dark}, light {light}) is not under half the \
             uncorrected {raw_gap} (dark {raw_dark}, light {raw_light})"
        );
    }
}

/// One string drawn through the instanced glyph shader and through the
/// compact early-Z one reads within one code, and the compact one corrects:
/// without the table it reads otherwise.
#[test]
fn both_glyph_pipelines_apply_one_correction() {
    let paragraph = paragraph();
    for (colour, backdrop) in [(Color::BLACK, Color::WHITE), (Color::WHITE, Color::BLACK)] {
        let full = Rect::from_xywh(0.0, 0.0, f64::from(SIZE), f64::from(SIZE));
        // Over the target's clear the glyphs are the segment's only run, and
        // the instanced shader draws them; over an opaque rectangle the
        // early-Z pass takes the glyphs.
        let instanced = render(Table::Skia, backdrop, |painter| {
            painter.draw_paragraph(&paragraph, POSITION, colour);
        });
        let over_rect = |table| {
            render(table, Color::TRANSPARENT, |painter| {
                painter.draw_rect(full, &Paint::fill(backdrop));
                painter.draw_paragraph(&paragraph, POSITION, colour);
            })
        };
        let compact = over_rect(Table::Skia);
        let compact_linear = over_rect(Table::Linear);
        assert!(
            !instanced.1,
            "{colour:?}: the glyphs alone take the instanced shader"
        );
        assert!(
            compact.1,
            "{colour:?}: the glyphs over a rectangle take the compact shader"
        );
        let largest = instanced
            .0
            .iter()
            .zip(&compact.0)
            .map(|(a, b)| a.abs_diff(*b))
            .max();
        assert!(
            largest.is_some_and(|difference| difference <= 1),
            "{colour:?}: the two shaders differ by {largest:?} codes"
        );
        assert_ne!(
            compact.0, compact_linear.0,
            "{colour:?}: the compact shader reads the table"
        );
    }
}

/// A sharp text shadow draws its silhouette's coverage as the atlas holds
/// it: its blur and colour come later than the blend the table is for. Text
/// drawn in the same colour reads the table.
#[test]
fn a_text_shadow_silhouette_is_not_corrected() {
    let paragraph = paragraph();
    for placement in [Placement::Grid, Placement::Rotated] {
        let shadow = |table| {
            render(table, Color::WHITE, |painter| {
                painter.save();
                stand(painter, placement);
                painter.draw_paragraph_shadow(&paragraph, POSITION, Color::BLACK, BlurSigma::ZERO);
            })
            .0
        };
        let corrected = text(
            Table::Skia,
            placement,
            &paragraph,
            Color::BLACK,
            Color::WHITE,
        );
        let raw = text(
            Table::Linear,
            placement,
            &paragraph,
            Color::BLACK,
            Color::WHITE,
        );
        assert_ne!(
            corrected, raw,
            "{placement:?}: precondition: text reads the table"
        );
        let shadow_raw = shadow(Table::Linear);
        assert!(
            shadow_raw.iter().any(|&code| code < 128),
            "{placement:?}: precondition: the shadow inks"
        );
        assert_eq!(
            shadow(Table::Skia),
            shadow_raw,
            "{placement:?}: the shadow's silhouette does not read the table"
        );
    }
}
