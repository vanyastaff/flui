//! Contract tests for [`LaidOutText`]: panic-free post-layout queries,
//! paint-only recolour retention, and layout-invalidation clearing.

use flui_foundation::TextDirection;
use flui_foundation::geometry::{Offset, Size};
use flui_painting::styling::Color;
use flui_painting::typography::{TextBaseline, TextPosition, TextSpan, TextStyle};
use flui_painting::{
    Canvas, FontCollection, Invalidation, TextConstraints, TextContext, TextMeasurement,
    TextPainter, TextSizing,
};

/// `as_laid_out` is `None` before `layout` and after a layout-invalidating
/// edit, and `Some` after `layout_checked` and across a paint-only recolour.
///
/// Red-check: forget to clear `layout_cache` in `mark_needs_layout`, leaving a
/// stale `LaidOutText` witness alive after a layout-affecting text edit.
/// ```diff
/// /crates/flui-painting/src/text_painter.rs
/// -            self.layout_cache.take(),
/// +            self.layout_cache.take().and_then(|c| { self.layout_cache = Some(c); None }),
/// ```
#[test]
fn laid_out_text_witness_tracks_layout_lifecycle_and_answers_queries() {
    let fonts = FontCollection::new();
    let mut ctx = TextContext::new(&fonts);

    let mut painter = TextPainter::new();
    assert!(
        painter.as_laid_out().is_none(),
        "empty painter has no layout"
    );

    painter.set_text(Some(
        TextSpan::styled(
            "Hello world",
            TextStyle::new()
                .with_font_size(16.0)
                .with_color(Color::BLACK),
        )
        .into(),
    ));
    painter.set_text_direction(Some(TextDirection::Ltr));
    assert!(
        painter.as_laid_out().is_none(),
        "unlaid-out text exposes no LaidOutText witness"
    );

    let (initial_size, baseline, caret_x) = {
        let laid = painter
            .layout_checked(&mut ctx, 0.0, 240.0)
            .expect("valid text lays out");
        assert_eq!(laid.constraints(), TextConstraints::of_width(0.0, 240.0));
        assert!(laid.width() > 0.0 && laid.height() > 0.0);
        assert_eq!(laid.size(), Size::new(laid.width(), laid.height()));
        assert!(!laid.did_exceed_max_lines());
        assert_eq!(laid.line_metrics().len(), 1);
        assert_eq!(laid.line_layouts().len(), 1);
        let caret = laid.offset_for_caret(TextPosition::downstream(5));
        assert!(caret.dx > 0.0);
        assert_eq!(laid.line_of(TextPosition::downstream(5)), 0);

        let mut canvas = Canvas::new();
        laid.paint(&mut canvas, Offset::ZERO);
        let recorded = canvas.finish();
        assert!(
            !recorded.is_empty(),
            "painting LaidOutText records draw ops"
        );
        (
            laid.size(),
            laid.compute_distance_to_actual_baseline(TextBaseline::Alphabetic),
            caret.dx,
        )
    };
    assert!(baseline > 0.0);

    // A paint-only colour change preserves the committed layout witness.
    let impact = painter.set_text(Some(
        TextSpan::styled(
            "Hello world",
            TextStyle::new()
                .with_font_size(16.0)
                .with_color(Color::WHITE),
        )
        .into(),
    ));
    assert_eq!(impact, Invalidation::Paint);
    let kept = painter
        .as_laid_out()
        .expect("paint-only recolour keeps LaidOutText valid");
    assert_eq!(kept.size(), initial_size);
    assert!((kept.offset_for_caret(TextPosition::downstream(5)).dx - caret_x).abs() < f64::EPSILON);

    // A layout-affecting edit clears the witness until layout runs again.
    let relayout = painter.set_text(Some(
        TextSpan::styled(
            "Hello longer world with more words",
            TextStyle::new().with_font_size(24.0),
        )
        .into(),
    ));
    assert_eq!(relayout, Invalidation::Layout);
    assert!(
        painter.as_laid_out().is_none(),
        "layout-affecting edit drops the stale LaidOutText witness"
    );

    let relaid = TextMeasurement::new(&mut ctx, &TextSizing::fixed())
        .layout_checked(&mut painter, TextConstraints::of_width(0.0, 400.0))
        .expect("relayout succeeds");
    assert!(relaid.height() > initial_size.height);
}
