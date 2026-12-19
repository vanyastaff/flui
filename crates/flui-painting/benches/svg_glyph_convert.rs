//! What one `SVG ` glyph's conversion costs in the release profile
//! (ADR-0476): the glyph of 1 000 paths `svg_paths_font` builds, read by a
//! registry that has not read it, so each sample parses the document and
//! converts the glyph. ADR-0476's bar is this figure; the test
//! `an_svg_glyph_converts_within_its_budget` guards the same glyph against a
//! regression of an order of magnitude in the test profile. Run with
//! `cargo bench -p flui-painting --features testing --bench svg_glyph_convert`.

use std::hint::black_box;
use std::sync::Arc;

use criterion::{BatchSize, Criterion, criterion_group, criterion_main};
use flui_painting::glyphs::{FaceKey, FontBytes, FontRegistry};
use flui_painting::testing::svg_paths_font;

const FACE: FaceKey = FaceKey {
    blob_id: 1,
    index: 0,
};

fn bench_convert(criterion: &mut Criterion) {
    let font = Arc::new(svg_paths_font(1_000)) as FontBytes;
    criterion.bench_function("svg_glyph_of_1000_paths", |bencher| {
        bencher.iter_batched(
            || {
                let mut registry = FontRegistry::new();
                registry
                    .register_face(FACE, Arc::clone(&font))
                    .expect("BUG: the generated font is a face");
                registry
            },
            |mut registry| black_box(registry.is_color_glyph(FACE, 1)),
            BatchSize::SmallInput,
        );
    });
}

criterion_group!(benches, bench_convert);
criterion_main!(benches);
