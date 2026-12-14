//! ADR-0430: a paragraph under a moving zoom or spin asks the glyph atlas for
//! the same canonical distance fields on every frame, and lands where the
//! settled frame draws it when the motion comes to rest.

use std::sync::Arc;

use flui_foundation::TextDirection;
use flui_foundation::geometry::{Matrix4, Offset};
use flui_layer::{SceneBuilder, TransformLayer};
use flui_painting::styling::Color;
use flui_painting::typography::{TextSpan, TextStyle};
use flui_painting::{Canvas, DrawOp, FontCollection, ShapedParagraph, TextContext, TextPainter};

const SIZE: (u32, u32) = (360, 120);

/// The frames of the zoom, the first at 1.0x and the last at 4.0x. The first
/// is the identity, where a moving matrix carries whole pixels and the glyphs
/// are grid masks (ADR-0425 §3); the second places the distance fields every
/// later frame reuses.
const FRAMES: u32 = 60;

fn paragraph() -> Arc<ShapedParagraph> {
    let fonts = FontCollection::new();
    let mut text = TextPainter::new()
        .with_text(TextSpan::styled(
            "Zoom",
            TextStyle::new().with_font_size(16.0),
        ))
        .with_text_direction(TextDirection::Ltr);
    text.layout(&mut TextContext::new(&fonts), 0.0, f64::INFINITY)
        .expect("zoom fixture has valid text geometry");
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

/// The paragraph at `(4, 2)` under `layer`, a scale about the origin.
fn scene(paragraph: &Arc<ShapedParagraph>, layer: TransformLayer) -> flui_layer::Scene {
    let mut canvas = Canvas::new();
    canvas.draw_paragraph(paragraph, Offset::new(4.0, 2.0), Color::BLACK);
    let mut builder = SceneBuilder::new();
    builder.push_transform(layer);
    builder.add_picture(canvas.finish());
    builder.pop();
    builder.build()
}

/// The box of every pixel darker than mid-grey, `(left, top, right, bottom)`.
fn ink_box(pixels: &[u8]) -> (u32, u32, u32, u32) {
    let mut found: Option<(u32, u32, u32, u32)> = None;
    for (index, pixel) in pixels.as_chunks::<4>().0.iter().enumerate() {
        if pixel[0] >= 128 {
            continue;
        }
        let index = u32::try_from(index).expect("BUG: the target is under 2^32 pixels");
        let (x, y) = (index % SIZE.0, index / SIZE.0);
        found = Some(match found {
            None => (x, y, x, y),
            Some((left, top, right, bottom)) => {
                (left.min(x), top.min(y), right.max(x), bottom.max(y))
            }
        });
    }
    found.expect("the paragraph inks the target")
}

fn zoom(row: &str, at: impl Fn(f64) -> Matrix4) {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let mut capture = renderer.retained_capture(SIZE).expect("capture target");
    let paragraph = paragraph();
    let mut after_second = None;
    let mut last_moving = Vec::new();
    for frame in 0..FRAMES {
        let scale = 1.0 + 3.0 * f64::from(frame) / f64::from(FRAMES - 1);
        capture
            .render_unmanaged(&scene(&paragraph, TransformLayer::moving(at(scale))))
            .expect("a frame of the zoom renders");
        if frame == 1 {
            after_second = Some(capture.glyph_churn());
        }
        if frame == FRAMES - 1 {
            last_moving = capture
                .read_rgba()
                .expect("the last moving frame reads back");
        }
    }
    let after_second = after_second.expect("BUG: the zoom has a second frame");
    let churn = capture.glyph_churn();
    assert!(
        after_second.misses > 0,
        "{row}: the second frame places the distance fields"
    );
    assert_eq!(
        churn.misses, after_second.misses,
        "{row}: no glyph is rasterized after the second frame of the zoom"
    );
    assert_eq!(
        churn.evictions, 0,
        "{row}: no glyph is evicted during the zoom"
    );

    capture
        .render_unmanaged(&scene(&paragraph, TransformLayer::at_rest(at(4.0))))
        .expect("the settled frame renders");
    let settled = capture.read_rgba().expect("the settled frame reads back");
    let (moving, rest) = (ink_box(&last_moving), ink_box(&settled));
    let jump = [
        moving.0.abs_diff(rest.0),
        moving.1.abs_diff(rest.1),
        moving.2.abs_diff(rest.2),
        moving.3.abs_diff(rest.3),
    ];
    assert!(
        jump.iter().all(|&edge| edge <= 1),
        "{row}: the ink box moves by at most one device pixel when the zoom rests, \
         moving {moving:?}, at rest {rest:?}"
    );
}

#[test]
fn a_zoom_rasterizes_no_glyph_after_its_second_frame_and_rests_in_place() {
    zoom("uniform zoom", |scale| Matrix4::scaling(scale, scale, 1.0));
}

#[test]
fn an_affine_zoom_rasterizes_no_glyph_after_its_second_frame_and_rests_in_place() {
    // A shear that the zoom carries: the settled frame is off the grid too,
    // so it keeps the distance fields and moves no edge.
    zoom("sheared zoom", |scale| {
        let mut matrix = Matrix4::scaling(scale, scale, 1.0);
        matrix.m[4] = 0.25 * scale;
        matrix
    });
}
