//! `DefaultTextLimits` around Material components: each gives its texts a style, and the limits
//! still reach them.

use flui_material::{Card, ListTile, TextButton, Theme, ThemeData};
use flui_objects::RenderParagraph;
use flui_painting::typography::TextOverflow;
use flui_sdk::widgets::{Center, DefaultTextLimits, SizedBox, Text};
use flui_testing::scenario::Tester;
use flui_view::{BoxedView, ViewExt};

/// A label in a card, a list row or a button ends in the ellipsis asked for once, above it.
#[test]
fn limits_reach_the_texts_of_components() {
    let label = || Text::new("Quarterly report for the board and the people it answers to");
    let components: [(&str, BoxedView); 3] = [
        ("card", Card::new().child(label()).boxed()),
        ("list row", ListTile::new().title(label()).boxed()),
        (
            "button",
            TextButton::new(label()).on_pressed(|_ctx| {}).boxed(),
        ),
    ];
    for (name, component) in components {
        let limits = DefaultTextLimits::new(1, TextOverflow::Ellipsis, component);
        let window = Center::new().child(SizedBox::width(160.0).child(limits));
        let mut t = Tester::mount(Theme::new(ThemeData::light(), window));
        let cut = t.frame().read_all::<RenderParagraph, _>(|paragraph| {
            let painter = paragraph.painter();
            (painter.line_metrics().len(), painter.hidden_text().count())
        });
        let read: Vec<_> = cut.into_iter().map(|(_, read)| read).collect();
        assert_eq!(read, [(1, 1)], "{name}");
        t.finish();
    }
}
