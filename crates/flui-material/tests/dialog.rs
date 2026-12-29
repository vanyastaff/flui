//! `AlertDialog` mounted in a window: its title, content and actions compose, and an action
//! is hit-testable where it is laid out.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use flui_material::{AlertDialog, TextButton, Theme, ThemeData};
use flui_protocol::wire::Role;
use flui_sdk::view::ViewExt;
use flui_sdk::widgets::Text;
use flui_testing::scenario::{TestWindow, Tester, WindowSpec, find};

/// A tap on an action reaches its own handler: the action row is hit-testable, not just laid
/// out. The action is a labelled `TextButton`, as an application's is, so the tap is aimed at
/// the action's own node and checked for being hit where it is drawn. (A bare
/// `GestureDetector` publishes no node of its own: its click and label merge into the
/// dialog's.)
pub fn a_tap_on_an_action_fires_its_handler() {
    let taps = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&taps);

    let mut t = Tester::mount_in(
        Theme::new(
            ThemeData::light(),
            AlertDialog::new().title(Text::new("Delete?")).actions(vec![
                TextButton::new(Text::new("Yes"))
                    .on_pressed(move |_ctx| {
                        counted.fetch_add(1, Ordering::SeqCst);
                    })
                    .boxed(),
            ]),
        ),
        TestWindow::new(WindowSpec::new(1000, 1000)),
    );

    t.tap(&find::button("Yes"));

    assert_eq!(
        taps.load(Ordering::SeqCst),
        1,
        "a tap at the action's own on-screen position must fire its handler"
    );
    t.finish();
}

/// An alert without a title is named for what it is, in the scope's language, before the
/// text it holds; one with a title is named by it.
pub fn a_dialog_without_a_title_is_named() {
    let name = |dialog: AlertDialog, german: bool| -> Option<String> {
        let themed = Theme::new(ThemeData::light(), dialog);
        let root = if german {
            crate::common::in_german(themed)
        } else {
            themed.boxed()
        };
        let mut t = Tester::mount_in(root, TestWindow::new(WindowSpec::new(1000, 1000)));
        let found = t.read(&find::role(Role::Dialog)).name;
        t.finish();
        found
    };
    let untitled = || AlertDialog::new().content(Text::new("The file is gone."));
    assert_eq!(
        name(untitled(), false).as_deref(),
        Some("Alert The file is gone.")
    );
    assert_eq!(
        name(untitled(), true).as_deref(),
        Some("Warnung The file is gone.")
    );
    assert_eq!(
        name(AlertDialog::new().title(Text::new("Delete?")), false).as_deref(),
        Some("Delete?")
    );
}
