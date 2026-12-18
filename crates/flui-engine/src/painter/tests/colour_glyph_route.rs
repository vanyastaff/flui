//! ADR-0471 §2: on the device grid of a frame at rest, a colour glyph of a
//! run on the distance-field route draws at its device size, keyed as a grid
//! glyph, up to 256 px and that size's image magnified above it; in motion
//! and under a rotation it keeps its 48 px field image. The face is asked
//! whether a glyph draws in colour before any key, so a resting colour glyph
//! leaves no field entry, and a glyph whose ink box misses the scissor is not
//! rasterized.

use super::*;
use flui_foundation::TextDirection;
use flui_foundation::geometry::{Matrix4, Offset, Point};
use flui_layer::TransformLayer;
use flui_painting::glyphs::{GlyphContent, GlyphKey};
use flui_painting::paint::Clip;
use flui_painting::styling::Color;
use flui_painting::typography::{TextSpan, TextStyle};
use flui_painting::{Canvas, DrawOp, FontCollection, ShapedParagraph, TextContext, TextPainter};

use crate::record::batches::COLOUR_MAX_DEVICE_SIZE;
use crate::record::instancing::GlyphInstance;

/// `text` in the generated `COLRv1` family at 32 logical pixels.
fn colour_paragraph(text: &str) -> Arc<ShapedParagraph> {
    let fonts = FontCollection::new();
    fonts
        .register_font(flui_painting::testing::colrv1_gradient_font())
        .expect("a generated COLR font registers");
    let mut painter = TextPainter::new()
        .with_text(TextSpan::styled(
            text,
            TextStyle::new()
                .with_font_size(32.0)
                .with_font_family("ColrTest"),
        ))
        .with_text_direction(TextDirection::Ltr);
    painter
        .layout(&mut TextContext::new(&fonts), 0.0, f64::INFINITY)
        .expect("the fixture has valid text geometry");
    let mut canvas = Canvas::new();
    painter.paint(&mut canvas, Offset::ZERO);
    canvas
        .finish()
        .iter()
        .find_map(|command| match &command.op {
            DrawOp::Paragraph { paragraph, .. } => Some(Arc::clone(paragraph)),
            _ => None,
        })
        .expect("public paint records the paragraph")
}

/// What one frame drawing `paragraph` under `set_up` recorded: its glyph
/// instances, the atlas keys it asked for, and the glyphs it rasterized.
struct Recorded {
    instances: Vec<GlyphInstance>,
    keys: Vec<GlyphKey>,
    misses: u64,
}

fn recorded(paragraph: &Arc<ShapedParagraph>, set_up: impl FnOnce(&mut FramePainter)) -> Recorded {
    let (device, queue) = test_device_and_queue();
    let mut out = None;
    render_to_rgba(&device, &queue, 128, wgpu::Color::WHITE, |painter| {
        let depth = painter.state.depth();
        painter.save();
        set_up(painter);
        painter.glyph_atlas.log_slots();
        painter.draw_paragraph(paragraph, Point::new(0.0, 0.0), Color::BLACK);
        out = Some(Recorded {
            instances: painter.current_glyph_instances().to_vec(),
            keys: painter
                .glyph_atlas
                .take_slot_log()
                .expect("no glyph missed for a full page"),
            misses: painter.glyph_churn().misses,
        });
        while painter.state.depth() > depth {
            painter.restore();
        }
    });
    out.expect("the frame draws")
}

fn scaling(scale: f64) -> Matrix4 {
    Matrix4::scaling(scale, scale, 1.0)
}

const IDENTITY: [f32; 4] = [1.0, 0.0, 0.0, 1.0];

/// A 128 px `COLR` glyph at rest is rasterized at 128 px and drawn 1:1 on
/// the grid; at 320 px it is the 256 px image magnified by 1.25 about its
/// pen; in a zoom, and at rest under a rotation, it is the 48 px field
/// image. At rest the frame rasterizes one glyph and asks for no field key.
#[test]
fn a_resting_colour_glyph_draws_at_its_device_size() {
    let paragraph = colour_paragraph("A");
    let field = |key: &GlyphKey| key.msdf() && key.size() == GlyphContent::MSDF_CANONICAL_SIZE;

    let at_128 = recorded(&paragraph, |painter| {
        painter.open_transform_layer(&TransformLayer::at_rest(scaling(4.0)));
    });
    assert_eq!(at_128.keys.len(), 1, "128 px: one key, {:?}", at_128.keys);
    let key = at_128.keys[0];
    assert!(
        !key.msdf() && key.size() == 128.0,
        "128 px: the key is the grid's at the device size, {key:?}"
    );
    assert_eq!(
        at_128.misses, 1,
        "128 px: one glyph rasterized, no field probe"
    );
    let [instance] = at_128.instances.as_slice() else {
        panic!("128 px: one instance, {:?}", at_128.instances);
    };
    assert_eq!(instance.atlas[2], 1.0, "128 px: drawn from the colour page");
    assert_eq!(instance.transform, IDENTITY, "128 px: drawn on the grid");
    assert!(
        instance.dst_rect[2] > 64.0 && instance.dst_rect[3] > 64.0,
        "128 px: the quad is the 128 px image's, {:?}",
        instance.dst_rect
    );

    let at_320 = recorded(&paragraph, |painter| {
        painter.open_transform_layer(&TransformLayer::at_rest(scaling(10.0)));
    });
    let [key] = at_320.keys.as_slice() else {
        panic!("320 px: one key, {:?}", at_320.keys);
    };
    assert!(
        !key.msdf() && key.size() == COLOUR_MAX_DEVICE_SIZE,
        "320 px: the key is the 256 px grid key, {key:?}"
    );
    let [instance] = at_320.instances.as_slice() else {
        panic!("320 px: one instance, {:?}", at_320.instances);
    };
    assert_eq!(
        instance.transform,
        [1.25, 0.0, 0.0, 1.25],
        "320 px: the 256 px image magnified"
    );

    for (row, layer) in [
        ("a zoom", TransformLayer::moving(scaling(4.0))),
        (
            "a rotation at rest",
            TransformLayer::at_rest(scaling(4.0) * Matrix4::rotation_z(0.3)),
        ),
    ] {
        let drawn = recorded(&paragraph, |painter| {
            painter.open_transform_layer(&layer);
        });
        assert!(
            !drawn.keys.is_empty() && drawn.keys.iter().all(field),
            "{row}: the 48 px field key, {:?}",
            drawn.keys
        );
        assert!(
            !drawn.instances.is_empty() && drawn.instances.iter().all(|i| i.transform != IDENTITY),
            "{row}: the field image mapped by the transform"
        );
    }
}

/// A resting colour glyph whose ink box misses the scissor is not rasterized:
/// of a row of four 128 px glyphs clipped to the first, one is.
#[test]
fn a_resting_colour_glyph_outside_the_scissor_is_not_rasterized() {
    let paragraph = colour_paragraph("AAAA");
    let drawn = recorded(&paragraph, |painter| {
        painter.clip_rect(Rect::from_xywh(0.0, 0.0, 40.0, 128.0), Clip::HardEdge);
        painter.open_transform_layer(&TransformLayer::at_rest(scaling(4.0)));
    });
    assert_eq!(
        drawn.instances.len(),
        1,
        "one glyph inside the scissor, {:?}",
        drawn.instances
    );
    assert_eq!(drawn.misses, 1, "only the glyph inside is rasterized");
}
