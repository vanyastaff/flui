//! ADR-0430: a run's glyphs are hinted masks on the device grid of a frame at
//! rest and uniformly scaled up to 64 pixels per em, and canonical distance
//! fields anywhere else; a field glyph whose mapped quad misses the scissor
//! records no instance.

use super::*;
use flui_foundation::TextDirection;
use flui_foundation::geometry::{Matrix4, Offset, Point};
use flui_layer::TransformLayer;
use flui_painting::paint::Clip;
use flui_painting::styling::Color;
use flui_painting::typography::{TextSpan, TextStyle};
use flui_painting::{Canvas, DrawOp, FontCollection, ShapedParagraph, TextContext, TextPainter};

use crate::record::instancing::GlyphInstance;

/// "Glyph" shaped at `size` logical pixels.
pub(super) fn paragraph(size: f64) -> Arc<ShapedParagraph> {
    let fonts = FontCollection::new();
    let mut text = TextPainter::new()
        .with_text(TextSpan::styled(
            "Glyph",
            TextStyle::new().with_font_size(size),
        ))
        .with_text_direction(TextDirection::Ltr);
    text.layout(&mut TextContext::new(&fonts), 0.0, f64::INFINITY)
        .expect("route fixture has valid text geometry");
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

/// Whether an instance was placed by a linear part rather than on the grid.
fn is_field(instance: &GlyphInstance) -> bool {
    instance.atlas[2] == 3.0 && instance.transform != [1.0, 0.0, 0.0, 1.0]
}

/// The glyph instances one paragraph at `size` records at `position` under
/// `set_up`, which pushes the transform and clips around it.
fn recorded(
    size: f64,
    position: Point<f64>,
    set_up: impl FnOnce(&mut FramePainter),
) -> Vec<GlyphInstance> {
    let (device, queue) = test_device_and_queue();
    let paragraph = paragraph(size);
    let mut instances = Vec::new();
    render_to_rgba(&device, &queue, 128, wgpu::Color::WHITE, |painter| {
        let depth = painter.state.depth();
        painter.save();
        set_up(painter);
        painter.draw_paragraph(&paragraph, position, Color::BLACK);
        instances = painter.current_glyph_instances().to_vec();
        // A transform layer opens its own save, which the set-up leaves open.
        while painter.state.depth() > depth {
            painter.restore();
        }
    });
    instances
}

#[test]
fn each_run_takes_the_route_its_transform_and_size_give_it() {
    let scaling = |s: f64| Matrix4::scaling(s, s, 1.0);
    // (row, font size, transform layer, field expected)
    let rows: [(&str, f64, TransformLayer, bool); 6] = [
        (
            "at rest, 16 px at 1x",
            16.0,
            TransformLayer::at_rest(scaling(1.0)),
            false,
        ),
        (
            "at rest, 16 px at 4x: 64 px",
            16.0,
            TransformLayer::at_rest(scaling(4.0)),
            false,
        ),
        (
            "at rest, 16 px at 4.5x: 72 px",
            16.0,
            TransformLayer::at_rest(scaling(4.5)),
            true,
        ),
        (
            "moving translation",
            16.0,
            TransformLayer::moving(Matrix4::translation(3.25, 1.5, 0.0)),
            false,
        ),
        (
            "moving uniform zoom",
            16.0,
            TransformLayer::moving(scaling(1.5)),
            true,
        ),
        (
            "at rest, non-uniform",
            16.0,
            TransformLayer::at_rest(Matrix4::scaling(2.0, 1.0, 1.0)),
            true,
        ),
    ];
    for (row, size, layer, field) in rows {
        let instances = recorded(size, Point::new(4.0, 4.0), |painter| {
            painter.open_transform_layer(&layer);
        });
        assert!(!instances.is_empty(), "{row}: the paragraph records glyphs");
        assert!(
            instances.iter().all(|instance| is_field(instance) == field),
            "{row}: every glyph is {}",
            if field {
                "a distance field"
            } else {
                "a grid mask"
            }
        );
    }
}

#[test]
fn a_field_glyph_outside_the_scissor_records_no_instance() {
    let spin = |painter: &mut FramePainter| {
        painter.open_transform_layer(&TransformLayer::moving(Matrix4::rotation_z(0.3)));
    };
    // The clip is installed before the rotation, so the scissor is the
    // device rectangle (0, 0)..(32, 32).
    let clipped = |painter: &mut FramePainter| {
        painter.clip_rect(Rect::from_xywh(0.0, 0.0, 32.0, 32.0), Clip::HardEdge);
        spin(painter);
    };
    let inside = recorded(16.0, Point::new(2.0, 2.0), clipped);
    assert!(
        !inside.is_empty() && inside.iter().all(is_field),
        "a rotated paragraph inside the scissor records field glyphs"
    );
    let unclipped = recorded(16.0, Point::new(80.0, 80.0), spin);
    assert!(
        !unclipped.is_empty(),
        "the same paragraph far from the origin records its glyphs without a scissor"
    );
    let outside = recorded(16.0, Point::new(80.0, 80.0), clipped);
    assert!(
        outside.is_empty(),
        "every mapped quad misses the scissor, so none is recorded, got {}",
        outside.len()
    );
}
