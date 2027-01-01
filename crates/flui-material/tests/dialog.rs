//! `AlertDialog` mounted in a window: its title, content and actions compose, an action is
//! hit-testable where it is laid out, and the dialog fits the room it is given: a narrow
//! window, or what the soft keyboard leaves.

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use flui_material::{AlertDialog, Dialog, TextButton, Theme, ThemeData};
use flui_platform::{KeyboardPlacement, SoftKeyboard};
use flui_protocol::geometry::LogicalRect;
use flui_protocol::wire::Role;
use flui_sdk::foundation::TextDirection;
use flui_sdk::geometry::EdgeInsets;
use flui_sdk::view::environment::MediaQuery;
use flui_sdk::view::prelude::*;
use flui_sdk::widgets::{Directionality, SizedBox, Text};
use flui_testing::scenario::{TestWindow, Tester, WindowSpec, find};

/// A tap on an action reaches its own handler: the action row is hit-testable, not just laid
/// out. The action is a labelled `TextButton`, as an application's is, so the tap is aimed at
/// the action's own node and checked for being hit where it is drawn. (A bare
/// `GestureDetector` publishes no node of its own: its click and label merge into the
/// dialog's.)
#[test]
fn a_tap_on_an_action_fires_its_handler() {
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
#[test]
fn a_dialog_without_a_title_is_named() {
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

/// Two actions whose labels are too long for one row in a phone's window.
fn long_actions() -> Vec<BoxedView> {
    vec![
        TextButton::new(Text::new("Keep editing this draft"))
            .on_pressed(|_ctx| {})
            .boxed(),
        TextButton::new(Text::new("Discard this draft"))
            .on_pressed(|_ctx| {})
            .boxed(),
    ]
}

/// Actions too wide for one row stand in a column, in the order they are read and at the
/// trailing edge, so neither is cut off at the dialog's side. The words of an action wrap only
/// where the column is narrower than they are.
///
/// Red-check: in a `Row` the first action leaves the dialog at its leading side.
/// ```diff
/// src/dialog.rs
/// -                        OverflowBar::new(self.actions.clone())
/// +                        flui_sdk::widgets::Row::new(self.actions.clone())
/// -                            .alignment(MainAxisAlignment::End)
/// -                            .spacing(ACTION_SPACING)
/// -                            .overflow_alignment(OverflowBarAlignment::End),
/// +                            .main_axis_alignment(MainAxisAlignment::End),
/// ```
#[test]
fn actions_too_wide_for_a_row_stand_in_a_column() {
    for direction in [TextDirection::Ltr, TextDirection::Rtl] {
        let mut t = Tester::mount_in(
            Theme::new(
                ThemeData::light(),
                Directionality::new(
                    direction,
                    AlertDialog::new()
                        .title(Text::new("Discard?"))
                        .actions(long_actions()),
                ),
            ),
            TestWindow::new(WindowSpec::new(360, 640)),
        );
        let dialog = t.rect(&find::role(Role::Dialog));
        let keep = t.rect(&find::button("Keep editing this draft"));
        let discard = t.rect(&find::button("Discard this draft"));

        assert!(
            keep.y + keep.height <= discard.y,
            "{direction:?}: the actions are read down the column: {keep:?}, {discard:?}"
        );
        for action in [keep, discard] {
            let left = action.x - dialog.x;
            let right = dialog.x + dialog.width - (action.x + action.width);
            assert!(
                left >= 24.0 && right >= 24.0,
                "{direction:?}: {action:?} stands inside the dialog's padding, {dialog:?}"
            );
            let trailing = if direction == TextDirection::Ltr {
                right
            } else {
                left
            };
            assert!(
                (trailing - 24.0).abs() < 0.01,
                "{direction:?}: {action:?} stands at the trailing edge of {dialog:?}"
            );
        }
        t.finish();
    }
}

/// A box that writes down what it reads as covered: by the keyboard, and by the safe area past it.
#[derive(Clone, StatelessView)]
struct CoveredReader {
    seen: Rc<Cell<[Option<EdgeInsets>; 2]>>,
}

impl StatelessView for CoveredReader {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        self.seen
            .set([MediaQuery::view_insets_of(ctx), MediaQuery::padding_of(ctx)]);
        SizedBox::new(280.0, 200.0).child(Text::new("Rename"))
    }
}

/// A dialog stands in the middle of the room the soft keyboard leaves and never under it, in
/// the frame the keyboard is in; what is inside the dialog sees no keyboard to make room for.
///
/// Red-check: a dialog that pads itself by its inset alone reaches under the keyboard.
/// ```diff
/// src/dialog.rs
/// -        let covered = std::mem::take(&mut media.view_insets);
/// +        let covered = EdgeInsets::ZERO;
/// ```
/// Red-check: left in what the dialog's content reads, the keyboard is made room for twice.
/// ```diff
/// src/dialog.rs
/// -        let covered = std::mem::take(&mut media.view_insets);
/// +        let covered = media.view_insets;
/// ```
/// Red-check: the home indicator the keyboard covers is made room for above the keyboard.
/// ```diff
/// src/dialog.rs
/// -        media.view_padding = media.padding();
/// ```
#[test]
fn a_dialog_stands_above_the_soft_keyboard() {
    let docked = |bottom| {
        SoftKeyboard::try_at_rest(KeyboardPlacement::Docked {
            inset: EdgeInsets::new(0.0, 0.0, bottom, 0.0),
        })
        .expect("a docked keyboard")
    };
    let seen: Rc<Cell<[Option<EdgeInsets>; 2]>> = Rc::default();
    let mut t = Tester::mount_in(
        Theme::new(
            ThemeData::light(),
            Dialog::new().child(CoveredReader {
                seen: Rc::clone(&seen),
            }),
        ),
        TestWindow::new(WindowSpec::new(400, 800).safe_area(EdgeInsets::new(0.0, 0.0, 30.0, 0.0)))
            .keyboard(docked(400.0)),
    );
    // 400 px are left: the dialog's 200 px stand 100 px from their top.
    assert_eq!(
        t.rect(&find::role(Role::Dialog)),
        LogicalRect::new(60.0, 100.0, 280.0, 200.0)
    );
    assert_eq!(seen.get(), [Some(EdgeInsets::ZERO); 2]);
    t.finish();
}
