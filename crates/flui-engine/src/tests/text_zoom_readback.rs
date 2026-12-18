//! ADR-0430: a paragraph under a moving zoom or spin asks the glyph atlas for
//! the same canonical distance fields on every frame, and lands where the
//! settled frame draws it when the motion comes to rest. A paragraph whose
//! font size animates through layout asks for one grid bitmap per
//! [`GlyphKey::SIZE_STEP`] it passes, not one per frame.

use std::sync::Arc;

use flui_foundation::TextDirection;
use flui_foundation::geometry::{Matrix4, Offset};
use flui_layer::{SceneBuilder, TransformLayer};
use flui_painting::glyphs::GlyphKey;
use flui_painting::styling::Color;
use flui_painting::typography::{TextSpan, TextStyle};
use flui_painting::{Canvas, DrawOp, FontCollection, ShapedParagraph, TextContext, TextPainter};

const SIZE: (u32, u32) = (360, 120);

/// The frames of the zoom, the first at 1.0x and the last at 4.0x. The first
/// is the identity, where a moving matrix carries whole pixels and the glyphs
/// are grid masks (ADR-0425 §3); the second places the distance fields every
/// later frame reuses.
const FRAMES: u32 = 60;

/// "Zoom" at 16 px and a `COLRv1` glyph at 24 px, which the settled frame
/// draws at its 96 px device size on the grid (ADR-0471 §2) and every moving
/// frame as its field image.
fn paragraph() -> Arc<ShapedParagraph> {
    let fonts = FontCollection::new();
    fonts
        .register_font(flui_painting::testing::colrv1_gradient_font())
        .expect("a generated COLR font registers");
    let colour = TextStyle::new()
        .with_font_size(24.0)
        .with_font_family("ColrTest");
    let mut text = TextPainter::new()
        .with_text(
            TextSpan::with_children(vec![
                TextSpan::styled("Zoom", TextStyle::new().with_font_size(16.0)),
                TextSpan::styled("A", colour),
            ])
            .with_style(TextStyle::new().with_font_size(16.0)),
        )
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

/// `text` shaped over `fonts` at `size` logical pixels.
fn paragraph_of(fonts: &FontCollection, text: &str, size: f64) -> Arc<ShapedParagraph> {
    let mut text = TextPainter::new()
        .with_text(TextSpan::styled(
            text,
            TextStyle::new().with_font_size(size),
        ))
        .with_text_direction(TextDirection::Ltr);
    text.layout(&mut TextContext::new(fonts), 0.0, f64::INFINITY)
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
    // The colour glyph ends the line: its blue right edge is the box's.
    let colour_edge = (0..SIZE.1).any(|y| {
        let index = usize::try_from(y * SIZE.0 + rest.2).expect("BUG: a pixel index fits usize");
        let pixel = settled.as_chunks::<4>().0[index];
        pixel[2] > pixel[0].saturating_add(64)
    });
    assert!(
        colour_edge,
        "{row}: precondition: the colour glyph sets the ink box's right edge"
    );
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

/// A label whose font size grows from 16 to 24 px over [`FRAMES`] frames,
/// laid out again each frame and drawn at rest on the device grid, rasterizes
/// at most one bitmap per [`GlyphKey::SIZE_STEP`] the size passes: a key of
/// the exact size would rasterize one per frame.
#[test]
fn a_font_size_animation_rasterizes_one_glyph_per_size_step() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let mut capture = renderer.retained_capture(SIZE).expect("capture target");
    // One collection for every frame, as an application keeps: a new one
    // registers its faces again, under new blob ids.
    let fonts = FontCollection::new();
    let mut steps = std::collections::BTreeSet::new();
    for frame in 0..FRAMES {
        let size = 16.0 + 8.0 * f64::from(frame) / f64::from(FRAMES - 1);
        // The device size the grid route keys, at a device scale of 1.
        #[expect(
            clippy::cast_possible_truncation,
            reason = "a font size between 16 and 24 px narrows to f32 as the run does"
        )]
        let device = size as f32;
        #[expect(clippy::cast_possible_truncation, reason = "at most 96 steps")]
        let step = (device / GlyphKey::SIZE_STEP).round() as i32;
        steps.insert(step);
        // "I" starts at the pen's origin, a whole pixel: one subpixel bin.
        capture
            .render_unmanaged(&scene(
                &paragraph_of(&fonts, "I", size),
                TransformLayer::at_rest(Matrix4::identity()),
            ))
            .expect("a frame of the animation renders");
    }
    let churn = capture.glyph_churn();
    assert!(
        steps.len() < FRAMES as usize,
        "precondition: the animation passes fewer steps ({}) than it has frames",
        steps.len()
    );
    assert!(churn.misses > 0, "the animation rasterizes its glyph");
    assert!(
        churn.misses <= steps.len() as u64,
        "{} glyphs rasterized over {} size steps",
        churn.misses,
        steps.len()
    );
}
