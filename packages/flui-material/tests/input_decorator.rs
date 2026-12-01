//! `InputDecorator` mounted in a window: the composed text rows (`RenderParagraph`) it lays out,
//! and the label and hint it leaves readable. The hover blend math is pinned by
//! `input_decorator.rs`'s own unit tests (`hover_blend_*`).

use flui_material::{InputDecoration, InputDecorator, Theme, ThemeData};
use flui_objects::RenderParagraph;
use flui_protocol::tree::outline;
use flui_sdk::widgets::SizedBox;
use flui_testing::scenario::{TestWindow, Tester, WindowSpec, find};

/// A small render-object child standing in for a real field's content (e.g.
/// a future `EditableText`) — `SizedBox` renders as `RenderConstrainedBox`,
/// distinct from the decorator's own `RenderDecoratedBox`/`RenderParagraph`
/// nodes, so it can't be confused with them in a render-type count.
fn child_stub() -> SizedBox {
    SizedBox::new(20.0, 20.0)
}

fn decorator_window() -> TestWindow {
    TestWindow::new(WindowSpec::new(300, 150))
}

/// Error replaces helper: with both set, exactly one helper/error text row
/// renders, not two.
pub fn error_replaces_helper_at_the_mounted_level() {
    let theme = ThemeData::light();
    let decoration = InputDecoration {
        helper_text: Some("Helper".to_string()),
        error_text: Some("Error".to_string()),
        filled: true,
        ..Default::default()
    };
    // No label/hint set, so the only text row is the helper-or-error line.
    let mut t = Tester::mount_in(
        Theme::new(theme, InputDecorator::new(decoration).child(child_stub())),
        decorator_window(),
    );

    let text_rows = t.frame().render_all::<RenderParagraph>().len();
    assert_eq!(
        text_rows, 1,
        "error must replace helper, not render alongside it"
    );
    t.finish();
}

/// A standalone decorator keeps its label and hint readable: only a field
/// that publishes them as its own name (as `TextField` does) takes them out of
/// the tree, so a custom field is never left unnamed.
pub fn a_standalone_decorator_keeps_its_label_and_hint_readable() {
    let decoration = InputDecoration {
        label_text: Some("Email".to_string()),
        hint_text: Some("name@example.com".to_string()),
        ..Default::default()
    };
    let mut t = Tester::mount_in(
        Theme::new(
            ThemeData::light(),
            InputDecorator::new(decoration)
                .is_empty(true)
                .focused(true)
                .child(child_stub()),
        ),
        decorator_window(),
    );
    for text in ["Email", "name@example.com"] {
        let found = t.try_read(&find::text(text));
        assert!(
            found.is_ok(),
            "{text:?} must stay in the tree:\n{}",
            outline(&t.snapshot().roots)
        );
    }
    t.finish();
}
