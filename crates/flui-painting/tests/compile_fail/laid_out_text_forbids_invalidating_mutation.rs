//! Holding a [`LaidOutText`] witness borrows the [`TextPainter`], so calling a
//! layout-invalidating setter while reading the witness fails to compile for
//! both `layout_checked` and `as_laid_out`.

use flui_foundation::TextDirection;
use flui_painting::typography::TextSpan;
use flui_painting::{FontCollection, TextContext, TextPainter};

fn from_layout_checked(ctx: &mut TextContext, painter: &mut TextPainter) {
    let laid = painter.layout_checked(ctx, 0.0, 200.0).expect("lays out");
    painter.set_max_lines(Some(1));
    let _size = laid.size();
}

fn from_as_laid_out(painter: &mut TextPainter) {
    let laid = painter.as_laid_out().expect("already laid out");
    painter.set_max_lines(Some(1));
    let _size = laid.size();
}

fn main() {
    let fonts = FontCollection::new();
    let mut ctx = TextContext::new(&fonts);
    let mut painter = TextPainter::new()
        .with_text(TextSpan::new("hello"))
        .with_text_direction(TextDirection::Ltr);
    from_layout_checked(&mut ctx, &mut painter);
    from_as_laid_out(&mut painter);
}
