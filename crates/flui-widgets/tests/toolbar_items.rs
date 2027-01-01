//! `ToolbarItems`: a toolbar's commands in one row, the trailing ones that
//! don't fit behind an overflow button, driven by its own controller or one
//! a design package holds. Buttons are found and pressed as assistive
//! technology reads them.

use std::cell::RefCell;
use std::ops::Range;
use std::rc::Rc;

use flui_interaction::focus::FocusNode;
use flui_interaction::pointer::HitTestBehavior;
use flui_painting::Alignment;
use flui_protocol::wire::Role;
use flui_semantics::SemanticsRole;
use flui_testing::scenario::tree::nodes_below_window;
use flui_testing::scenario::{TestWindow, Tester, WindowSpec, find};
use flui_view::{BoxedView, ViewExt};
use flui_widgets::GestureDetector;
use flui_widgets::{
    Align, Focus, Semantics, SizedBox, ToolbarItems, ToolbarItemsController, WidgetsApp,
};

/// A button `width` wide, heard as `label`, that runs `tap`.
fn button(label: &str, width: f64, tap: impl Fn() + 'static) -> BoxedView {
    Semantics::new()
        .container(true)
        .role(SemanticsRole::Button)
        .label(label)
        .child(
            GestureDetector::new()
                .behavior(HitTestBehavior::Opaque)
                .on_tap(move |_ctx| tap())
                .child(SizedBox::new(width, 20.0)),
        )
        .boxed()
}

/// `count` items 40 wide, "a", "b", …, that do nothing.
fn items(count: usize) -> Vec<BoxedView> {
    ["a", "b", "c", "d"][..count]
        .iter()
        .map(|label| button(label, 40.0, || {}))
        .collect::<Vec<BoxedView>>()
}

/// `toolbar` at the top left of a window 100 wide.
fn app(toolbar: ToolbarItems) -> WidgetsApp {
    WidgetsApp::new(Align::new(Alignment::TOP_LEFT).child(toolbar))
}

fn mount(toolbar: ToolbarItems) -> Tester {
    Tester::mount_in(app(toolbar), TestWindow::new(WindowSpec::new(100, 200)))
}

/// The buttons that show, in tree order.
fn shown(t: &mut Tester) -> Vec<String> {
    let tree = t.snapshot();
    nodes_below_window(&tree)
        .into_iter()
        .filter(|node| node.role == Role::Button)
        .filter_map(|node| node.name.clone())
        .collect::<Vec<String>>()
}

/// A design package's toolbar holds its controller: the controller names
/// the items the row left out, the package's own button offers them (here
/// it notes them, as its popup would), and expanding through the controller
/// shows them in the column.
///
/// Red-check: report no split (`hidden` stays empty); listen to no
/// controller given (the column never shows).
/// ```diff
/// src/text/selection_menu/toolbar_items.rs
/// -        self.inner.split.hidden()
/// +        0..0
/// ```
/// ```diff
/// src/text/selection_menu/toolbar_items.rs
/// -        let controller = self.in_use().clone();
/// +        let controller = self.own.clone();
/// ```
#[test]
pub(crate) fn a_toolbar_s_controller_expands_it_and_names_what_it_hides() {
    let controller = ToolbarItemsController::new();
    let offered: Rc<RefCell<Vec<Range<usize>>>> = Rc::default();
    let noted = Rc::clone(&offered);
    let toolbar = ToolbarItems::new(items(3))
        .controller(controller.clone())
        .overflow_button(move |controller, _ctx| {
            let (controller, noted) = (controller.clone(), Rc::clone(&noted));
            button("Popup", 20.0, move || {
                noted.borrow_mut().push(controller.hidden());
            })
        });
    let mut t = mount(toolbar);
    assert_eq!(controller.hidden(), 2..3);
    assert_eq!(shown(&mut t), ["a", "b", "Popup"]);

    t.tap(&find::button("Popup"));
    assert_eq!(offered.borrow().as_slice(), &[Range { start: 2, end: 3 }]);
    assert!(
        !controller.is_expanded(),
        "the package's button chose a popup"
    );

    controller.set_expanded(true);
    t.pump();
    assert_eq!(shown(&mut t), ["c", "Popup"]);
    controller.toggle();
    t.pump();
    assert_eq!(shown(&mut t), ["a", "b", "Popup"]);
    t.expect_finding(
        flui_protocol::audit::AuditRule::NoKeyboard,
        "a toolbar alone, without the text whose keys do the same",
    );
    t.finish();
}

/// Without a controller the plain button shows the left-over items and
/// takes them back; a toolbar rebuilt with another number of items starts
/// from its row, and one whose items all fit shows no button.
///
/// Red-check: keep the expanded state across the change of items (the
/// column still shows).
/// ```diff
/// src/text/selection_menu/toolbar_items.rs
/// -            self.own.inner.expanded.set(false);
/// ```
#[test]
pub(crate) fn a_toolbar_s_own_controller_starts_from_the_row_when_its_items_change() {
    let mut t = mount(ToolbarItems::new(items(3)));
    let row = shown(&mut t);
    assert_eq!(row.first().map(String::as_str), Some("a"));
    assert_eq!(row.last().map(String::as_str), Some("More"));
    assert!(!row.contains(&"c".to_owned()), "c is behind More: {row:?}");

    t.tap(&find::button("More"));
    let column = shown(&mut t);
    assert!(
        column.contains(&"c".to_owned()) && column.contains(&"Back".to_owned()),
        "the column shows c and Back: {column:?}"
    );
    assert!(
        !column.contains(&"a".to_owned()),
        "a stays in the row: {column:?}"
    );

    t.replace_root(app(ToolbarItems::new(items(4))));
    let row = shown(&mut t);
    assert_eq!(row.last().map(String::as_str), Some("More"));
    assert!(row.contains(&"a".to_owned()), "the row is back: {row:?}");

    t.replace_root(app(ToolbarItems::new(items(2))));
    assert_eq!(shown(&mut t), ["a", "b"]);
    t.expect_finding(
        flui_protocol::audit::AuditRule::NoKeyboard,
        "a toolbar alone, without the text whose keys do the same",
    );
    t.finish();
}

/// Nothing in a toolbar takes the focus, so a field under it keeps the
/// focus and its input session, and no hidden item can hold it.
///
/// Red-check: build the row without `ExcludeFocus` (the item's node takes
/// the focus).
/// ```diff
/// src/text/selection_menu/toolbar_items.rs
/// -        ExcludeFocus::new(ToolbarRow {
/// +        (ToolbarRow {
/// ```
#[test]
pub(crate) fn nothing_in_a_toolbar_takes_the_focus() {
    let node = FocusNode::with_debug_label("item");
    let focusable = Focus::new(SizedBox::new(40.0, 20.0))
        .focus_node(Rc::clone(&node))
        .boxed();
    let mut t = mount(ToolbarItems::new(vec![focusable]));
    let _outcome = node.request_focus();
    t.pump();
    assert!(!node.has_focus(), "the toolbar's item takes no focus");
    t.finish();
}
