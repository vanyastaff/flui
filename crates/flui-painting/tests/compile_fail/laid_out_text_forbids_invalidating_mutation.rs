//! Holding a [`LaidOutText`] witness borrows the [`TextPainter`], so calling a
//! layout-invalidating setter while reading the witness fails to compile.

use flui_foundation::TextDirection;
use flui_painting::typography::TextSpan;
use flui_painting::{FontCollection, TextContext, TextPainter};

fn main() {
    let fonts = FontCollection::new();
    let mut ctx = TextContext::new(&fonts);
    let mut painter = TextPainter::new()
        .with_text(TextSpan::new("hello"))
        .with_text_direction(TextDirection::Ltr);

    let laid = painter
        .layout_checked(&mut ctx, 0.0, 200.0)
        .expect("lays out");
    painter.set_max_lines(Some(1));
    let _size = laid.size();
}
