//! What text the last frame submitted to a sink paints.

use std::sync::Arc;

use flui_layer::Layer;
use flui_painting::glyphs::{FontRegistry, GlyphKey};
use flui_painting::{DrawOp, ShapedParagraph};
use flui_runtime::testing::ScriptedSink;

/// A sink whose last scene the functions of this module read.
pub(super) fn painting_sink() -> ScriptedSink {
    ScriptedSink::always_presents().keeping_scene()
}

/// The paragraphs of the last frame `sink` was handed, in paint order; none before the first.
pub(super) fn paragraphs(sink: &ScriptedSink) -> Vec<Arc<ShapedParagraph>> {
    let Some(scene) = &sink.scene else {
        return Vec::new();
    };
    let tree = scene.flatten();
    let mut painted = Vec::new();
    for (_, node) in tree.iter() {
        if let Layer::Picture(picture) = node.layer() {
            for command in picture.picture() {
                if let DrawOp::Paragraph { paragraph, .. } = &command.op {
                    painted.push(Arc::clone(paragraph));
                }
            }
        }
    }
    painted
}

/// Asserts that the last frame paints `text`, and every glyph of it at the font size `expected`.
pub(super) fn assert_text_size(sink: &ScriptedSink, text: &str, expected: f64) {
    let painted = paragraphs(sink);
    let paragraph = painted
        .iter()
        .find(|paragraph| paragraph.text() == text)
        .expect("the intended text reaches the submitted scene");
    let mut registry = FontRegistry::with_owned_sources();
    let mut sizes = Vec::new();
    for run in paragraph.runs() {
        let key = registry.prepare_run(&run).expect("the submitted font");
        for glyph in run.placed_glyphs(key, (0.0, 0.0), (0.0, 0.0), 1.0) {
            assert_ne!(glyph.key.glyph_id(), 0, "the text paints actual glyphs");
            // The painted key holds the run's size, rounded to the key's step.
            assert_eq!(
                glyph.key.size(),
                GlyphKey::rounded_size(run.font_size()),
                "the painted glyph is keyed at its run's size"
            );
            sizes.push(f64::from(run.font_size()));
        }
    }
    assert_ne!(sizes.as_slice(), [] as [f64; 0], "{text:?} paints glyphs");
    assert!(
        sizes.iter().all(|size| (*size - expected).abs() < 0.001),
        "submitted {text:?}: wanted {expected}, got {sizes:?}"
    );
}
