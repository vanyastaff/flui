//! `ToolbarPages`: a toolbar's commands in pages of one row, stepped by a
//! back and a next button the toolbar names and taps for any look. Buttons
//! are found and pressed as assistive technology reads them.

use std::rc::Rc;

use flui_foundation::TextDirection;

use flui_interaction::focus::FocusNode;
use flui_interaction::pointer::HitTestBehavior;
use flui_painting::Alignment;
use flui_protocol::wire::Role;
use flui_semantics::SemanticsRole;
use flui_testing::scenario::tree::nodes_below_window;
use flui_testing::scenario::{TestWindow, Tester, WindowSpec, find};
use flui_view::{BoxedView, ViewExt};
use flui_widgets::{
    Align, Directionality, Focus, GestureDetector, Semantics, SizedBox, ToolbarPageStep,
    ToolbarPages, WidgetsApp,
};

/// A button 40 wide, heard as `label`, that does nothing.
fn item(label: &str) -> BoxedView {
    Semantics::new()
        .container(true)
        .role(SemanticsRole::Button)
        .label(label)
        .child(
            GestureDetector::new()
                .behavior(HitTestBehavior::Opaque)
                .on_tap(|_ctx| {})
                .child(SizedBox::new(40.0, 20.0)),
        )
        .boxed()
}

/// The first `count` of the items "a" to "e".
fn items(count: usize) -> Vec<BoxedView> {
    ["a", "b", "c", "d", "e"][..count]
        .iter()
        .map(|label| item(label))
        .collect::<Vec<BoxedView>>()
}

/// Page buttons 10 wide, so a page of the 100-wide window holds two items.
fn narrow_buttons(toolbar: ToolbarPages) -> ToolbarPages {
    toolbar.page_button(|_step, _ctx| SizedBox::new(10.0, 20.0).boxed())
}

/// `toolbar` at the top left of a window 100 wide.
fn app(toolbar: ToolbarPages) -> WidgetsApp {
    WidgetsApp::new(Align::new(Alignment::TOP_LEFT).child(toolbar))
}

fn mount(toolbar: ToolbarPages) -> Tester {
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

/// The page buttons of a look of the app's own are heard as "Back" and
/// "More" and step the toolbar a page at a time.
///
/// Red-check: schedule no rebuild on a step (the first page stays); give
/// the look a label of its own in place of the toolbar's (the buttons are not
/// found).
/// ```diff
/// src/text/selection_menu/toolbar_pages.rs
/// -            self.handle.schedule(RebuildReason::StateChange);
/// ```
/// ```diff
/// src/text/selection_menu/toolbar_pages.rs
/// -        .label(label)
/// +        .label("page")
/// ```
pub(crate) fn a_toolbar_s_page_buttons_step_between_its_pages() {
    let looks: Rc<std::cell::RefCell<Vec<ToolbarPageStep>>> = Rc::default();
    let built = Rc::clone(&looks);
    let mut t = mount(ToolbarPages::new(items(5)).page_button(move |step, _ctx| {
        built.borrow_mut().push(step);
        SizedBox::new(10.0, 20.0).boxed()
    }));
    assert!(
        looks.borrow().contains(&ToolbarPageStep::Back)
            && looks.borrow().contains(&ToolbarPageStep::Next),
        "the toolbar asks the look for both buttons"
    );
    assert_eq!(shown(&mut t), ["a", "b", "More"]);

    t.tap(&find::button("More"));
    assert_eq!(shown(&mut t), ["Back", "c", "d", "More"]);
    t.tap(&find::button("More"));
    assert_eq!(shown(&mut t), ["Back", "e"]);
    t.tap(&find::button("Back"));
    assert_eq!(shown(&mut t), ["Back", "c", "d", "More"]);
    t.tap(&find::button("Back"));
    assert_eq!(shown(&mut t), ["a", "b", "More"]);
    t.expect_finding(
        flui_protocol::audit::AuditRule::NoKeyboard,
        "a toolbar alone, without the text whose keys do the same",
    );
    t.finish();
}

/// A toolbar rebuilt with another number of items starts from its first
/// page, and one whose items all fit shows no page button.
///
/// Red-check: keep the page across the change of items (the second page
/// still shows).
/// ```diff
/// src/text/selection_menu/toolbar_pages.rs
/// -            self.pager.page.set(0);
/// ```
pub(crate) fn a_toolbar_starts_from_its_first_page_when_its_items_change() {
    let mut t = mount(narrow_buttons(ToolbarPages::new(items(5))));
    t.tap(&find::button("More"));
    assert_eq!(shown(&mut t), ["Back", "c", "d", "More"]);

    t.replace_root(app(narrow_buttons(ToolbarPages::new(items(4)))));
    assert_eq!(shown(&mut t), ["a", "b", "More"]);

    t.replace_root(app(narrow_buttons(ToolbarPages::new(items(2)))));
    assert_eq!(shown(&mut t), ["a", "b"]);
    t.expect_finding(
        flui_protocol::audit::AuditRule::NoKeyboard,
        "a toolbar alone, without the text whose keys do the same",
    );
    t.finish();
}

/// Nothing in a paged toolbar takes the focus, so a field under it keeps
/// the focus and its input session.
///
/// Red-check: build the row without `ExcludeFocus` (the item's node takes
/// the focus).
/// ```diff
/// src/text/selection_menu/toolbar_pages.rs
/// -        ExcludeFocus::new(PagedRow {
/// +        (PagedRow {
/// ```
pub(crate) fn nothing_in_a_paged_toolbar_takes_the_focus() {
    let node = FocusNode::with_debug_label("item");
    let focusable = Focus::new(SizedBox::new(40.0, 20.0))
        .focus_node(Rc::clone(&node))
        .boxed();
    let mut t = mount(ToolbarPages::new(vec![focusable]));
    let _outcome = node.request_focus();
    t.pump();
    assert!(!node.has_focus(), "the toolbar's item takes no focus");
    t.finish();
}

/// Under a right-to-left `Directionality` the toolbar mirrors its page:
/// Back stands at the right edge and More at the left.
///
/// Red-check: build the row left to right whatever the ambient direction
/// (Back stands at the left edge).
/// ```diff
/// src/text/selection_menu/toolbar_pages.rs
/// -            direction: Directionality::maybe_of(ctx).unwrap_or(TextDirection::Ltr),
/// +            direction: TextDirection::Ltr,
/// ```
pub(crate) fn a_right_to_left_toolbar_mirrors_its_page() {
    let toolbar = narrow_buttons(ToolbarPages::new(items(5)));
    let mut t = Tester::mount_in(
        WidgetsApp::new(Directionality::new(
            TextDirection::Rtl,
            Align::new(Alignment::TOP_LEFT).child(toolbar),
        )),
        TestWindow::new(WindowSpec::new(100, 200)),
    );
    t.tap(&find::button("More"));
    assert_eq!(shown(&mut t), ["Back", "c", "d", "More"]);
    assert_eq!(t.rect(&find::button("Back")).x, 90.0);
    assert_eq!(t.rect(&find::button("c")).x, 50.0);
    assert_eq!(t.rect(&find::button("More")).x, 0.0);
    t.expect_finding(
        flui_protocol::audit::AuditRule::NoKeyboard,
        "a toolbar alone, without the text whose keys do the same",
    );
    t.finish();
}
