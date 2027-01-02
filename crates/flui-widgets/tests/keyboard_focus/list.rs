//! A focusable list: one Tab stop, the arrow keys and Page Up/Down, Home and
//! End over its rows, and the row it focused kept built while the pointer
//! scrolls it away.

use std::cell::Cell;
use std::rc::Rc;

use flui_interaction::focus::{FocusCause, KeyEventResult};
use flui_platform::input::keyboard::{Key, KeyPress, KeyState, NamedKey};
use flui_protocol::inspect::InspectLevel;
use flui_rendering::delegates::SliverGridDelegateWithFixedCrossAxisCount;
use flui_view::ViewExt;
use flui_widgets::{
    Column, CustomScrollView, Expanded, Focus, FocusableSliver, GridView, ListView, RawButton,
    ScrollController, ScrollView, SizedBox, SliverList, SliverToBoxAdapter, Text,
};

use super::{press, tab};
use flui_testing::scenario::{TestWindow, Tester, WindowSpec};

const ROW: f64 = 40.0;

/// `content` in a window of 300 by 400.
fn window(content: Column) -> Tester {
    Tester::mount_in(content, TestWindow::new(WindowSpec::new(300, 400)))
}

/// A button labelled `label`, one row tall.
fn button(label: String) -> flui_view::BoxedView {
    SizedBox::new(300.0, ROW)
        .child(RawButton::new(Text::new(label)).on_pressed(|_ctx| {}))
        .boxed()
}

/// A `before` button, a list of `count` buttons in a 200 px
/// scrollable, and an `after` button; and how many arrow keys the list's
/// parent received.
fn list_app(count: usize, scroll: &ScrollController, focusable: bool) -> (Tester, Rc<Cell<usize>>) {
    let outer = Rc::new(Cell::new(0));
    let arrows = Rc::clone(&outer);
    let list = ListView::builder(count, ROW, move |index| {
        (index < count).then(|| button(format!("row{index}")))
    })
    .controller(scroll.clone())
    .focusable(focusable)
    .semantics_label("Notes");
    let parent = Focus::new(list)
        .can_request_focus(false)
        .on_key_event(move |_ctx, event| {
            let arrow = matches!(
                event.key,
                Key::Named(NamedKey::ArrowUp | NamedKey::ArrowDown)
            );
            if arrow && matches!(event.state, KeyState::Down(_)) {
                arrows.set(arrows.get() + 1);
                return KeyEventResult::Handled;
            }
            KeyEventResult::Ignored
        });
    let mut app = window(Column::new(vec![
        button("before".to_owned()),
        SizedBox::new(300.0, 200.0).child(parent).boxed(),
        button("after".to_owned()),
        Expanded::new(SizedBox::new(300.0, 0.0)).boxed(),
    ]));
    settle(&mut app);
    (app, outer)
}

/// How many rows the list of [`list_app`] has built, on the screen or off it.
fn rows_built(app: &mut Tester) -> usize {
    let widgets = app.inspect_widget_tree(InspectLevel::Summary);
    assert!(!widgets.truncated, "the whole tree is read");
    let buttons = widgets.nodes.iter().filter(|node| node.kind == "RawButton");
    buttons.count() - ["before", "after"].len()
}

fn settle(app: &mut Tester) {
    for _ in 0..4 {
        app.pump();
    }
}

/// The label of the node the accessibility tree reports focused.
fn focused(app: &mut Tester) -> Option<String> {
    let tree = app.platform().accessibility_tree();
    tree.focus()
        .and_then(|node| node.label().map(ToOwned::to_owned))
}

fn key(app: &mut Tester, named: NamedKey) -> bool {
    let handled = press(app, &Key::Named(named));
    settle(app);
    handled
}

fn tab_once(app: &mut Tester) {
    let _ = tab(app);
    settle(app);
}

/// Which way the focus came to where it is: what a row that is entered at an end of its own, a
/// native view, asks.
fn came(app: &mut Tester) -> Option<FocusCause> {
    app.platform()
        .focus_manager()
        .primary_focus()?
        .focus_cause()
}

/// Tab stops once at the list, on its first row; the arrows, Page Down, End
/// and Home move between rows, building the ones out of the band; Tab leaves
/// the list, and Tab back returns to the row it left.
#[test]
pub(crate) fn list_keyboard_navigation() {
    let scroll = ScrollController::new();
    let (mut app, outer) = list_app(10_000, &scroll, true);

    tab_once(&mut app);
    assert_eq!(focused(&mut app).as_deref(), Some("before"));
    tab_once(&mut app);
    assert_eq!(
        focused(&mut app).as_deref(),
        Some("row0"),
        "Tab enters on the first row"
    );

    assert!(key(&mut app, NamedKey::ArrowDown));
    assert_eq!(focused(&mut app).as_deref(), Some("row1"));
    assert_eq!(came(&mut app), Some(FocusCause::Traversal));
    assert!(key(&mut app, NamedKey::ArrowUp));
    assert_eq!(focused(&mut app).as_deref(), Some("row0"));
    assert_eq!(came(&mut app), Some(FocusCause::TraversalBack));
    assert!(key(&mut app, NamedKey::ArrowUp));
    assert_eq!(
        outer.get(),
        0,
        "the first row keeps its up arrow: focus does not leave the list by direction"
    );
    assert_eq!(focused(&mut app).as_deref(), Some("row0"));

    // Five rows fit; Page Down first goes to the last fully visible one,
    // not a page past the focused row.
    assert!(key(&mut app, NamedKey::ArrowDown));
    assert!(key(&mut app, NamedKey::ArrowDown));
    assert_eq!(focused(&mut app).as_deref(), Some("row2"));
    assert!(key(&mut app, NamedKey::PageDown));
    assert_eq!(focused(&mut app).as_deref(), Some("row4"));
    assert!(key(&mut app, NamedKey::PageDown));
    let paged = focused(&mut app);
    assert!(
        matches!(paged.as_deref(), Some("row8")),
        "a second Page Down moves a page past the edge; got {paged:?}"
    );

    // Page Down held: each repeat moves on, and the list never builds more
    // rows than the same list scrolled there by the pointer, plus the one
    // pinned row.
    let baseline_scroll = ScrollController::new();
    let (mut baseline, _) = list_app(10_000, &baseline_scroll, false);

    let _ = super::down(&mut app, &Key::Named(NamedKey::PageDown));
    app.pump();
    for _ in 0..30 {
        let repeat = super::key(
            KeyState::Down(KeyPress::AutoRepeat),
            Key::Named(NamedKey::PageDown),
        );
        let _ = app.platform().key(repeat);
        app.pump();
        let built = rows_built(&mut app);
        baseline_scroll
            .jump_to(scroll.pixels())
            .expect("no build is running");
        baseline.pump();
        baseline.pump();
        let bound = rows_built(&mut baseline) + 1;
        assert!(
            built <= bound,
            "{built} rows built; the pointer-scrolled list builds {bound} with the pinned row"
        );
    }
    super::up(&mut app, &Key::Named(NamedKey::PageDown));
    settle(&mut app);
    let held = focused(&mut app).expect("a row holds focus");
    let reached: usize = held
        .strip_prefix("row")
        .and_then(|index| index.parse().ok())
        .expect("a row label");
    assert!(reached > 100, "held Page Down kept moving; reached {held}");

    assert!(key(&mut app, NamedKey::End));
    assert_eq!(
        focused(&mut app).as_deref(),
        Some("row9999"),
        "End builds and focuses the last row"
    );
    assert_eq!(came(&mut app), Some(FocusCause::Traversal), "built for it");
    assert!(key(&mut app, NamedKey::ArrowDown));
    assert_eq!(outer.get(), 0, "the last row keeps its down arrow");
    assert!(key(&mut app, NamedKey::Home));
    assert_eq!(focused(&mut app).as_deref(), Some("row0"));
    assert_eq!(
        came(&mut app),
        Some(FocusCause::TraversalBack),
        "built for it"
    );

    assert!(key(&mut app, NamedKey::ArrowDown));
    tab_once(&mut app);
    assert_eq!(
        focused(&mut app).as_deref(),
        Some("after"),
        "Tab leaves after one stop"
    );
    let shift_tab = super::chord(
        &mut app,
        &Key::Named(NamedKey::Tab),
        flui_platform::input::keyboard::Modifiers::SHIFT,
    );
    assert!(shift_tab);
    settle(&mut app);
    assert_eq!(
        focused(&mut app).as_deref(),
        Some("row1"),
        "Shift+Tab returns to the row the list remembers"
    );
    app.finish();
}

/// The focused row stays focused, built and announced while the pointer
/// scrolls it far away, and the next arrow key moves from it.
#[test]
pub(crate) fn focused_row_is_pinned_while_scrolled_away() {
    let scroll = ScrollController::new();
    let (mut app, _) = list_app(10_000, &scroll, true);
    tab_once(&mut app);
    tab_once(&mut app);
    assert!(key(&mut app, NamedKey::ArrowDown));
    assert_eq!(focused(&mut app).as_deref(), Some("row1"));

    scroll.jump_to(200_000.0).expect("no build is running");
    settle(&mut app);
    assert_eq!(
        scroll.pixels(),
        200_000.0,
        "the pointer's scroll stands: nothing scrolls the focused row back into view"
    );
    assert_eq!(
        focused(&mut app).as_deref(),
        Some("row1"),
        "the scrolled-away row keeps focus and its node"
    );

    assert!(key(&mut app, NamedKey::ArrowDown));
    assert_eq!(
        focused(&mut app).as_deref(),
        Some("row2"),
        "the arrow moves from the focused row, not from the viewport"
    );
    app.finish();
}

/// A list that scrolls to reach a row it has not built moves through its
/// scrollable's nested scroll chain: the connection around it is offered the
/// whole move, as programmatic steps of a sequence of its own (ADR-0209 §3).
#[test]
pub(crate) fn reaching_an_unbuilt_row_scrolls_through_the_nested_scroll_chain() {
    use crate::nested_scroll::Probe;
    use flui_widgets::{NestedScroll, ScrollCause};

    let scroll = ScrollController::new();
    let probe = Probe::new();
    let list = ListView::builder(10_000, ROW, |index| {
        (index < 10_000).then(|| button(format!("row{index}")))
    })
    .controller(scroll.clone())
    .focusable(true)
    .semantics_label("Notes");
    let mut app = window(Column::new(vec![
        SizedBox::new(300.0, 200.0)
            .child(NestedScroll::new(probe.connection(), list))
            .boxed(),
        Expanded::new(SizedBox::new(300.0, 0.0)).boxed(),
    ]));
    settle(&mut app);
    tab_once(&mut app);
    assert_eq!(focused(&mut app).as_deref(), Some("row0"));
    let _ = probe.take();

    assert!(key(&mut app, NamedKey::End));
    assert_eq!(
        focused(&mut app).as_deref(),
        Some("row9999"),
        "End builds and focuses the last row"
    );
    let moved = scroll.pixels();
    assert!(moved > 0.0, "the list scrolled to reach the row");
    let steps = probe.steps();
    assert!(
        steps
            .iter()
            .all(|step| step.cause == ScrollCause::Programmatic),
        "the move is programmatic: {steps:?}"
    );
    let offered: f64 = steps.iter().map(|step| step.available.y).sum();
    assert_eq!(
        offered, moved,
        "the connection is offered the whole move, which a direct write of the offset skips"
    );
    assert!(
        !probe.started().is_empty() && !probe.ended().is_empty(),
        "the move is a sequence of its own: {:?}",
        probe.scroll_events()
    );
    app.finish();
}

/// The `before` and `after` buttons around an empty focusable list.
fn empty_app() -> Tester {
    let scroll = ScrollController::new();
    let list = ListView::builder(0, ROW, |_| None)
        .controller(scroll)
        .focusable(true)
        .semantics_label("Notes")
        .empty_label("No notes");
    let mut app = window(Column::new(vec![
        button("before".to_owned()),
        SizedBox::new(300.0, 200.0).child(list).boxed(),
        button("after".to_owned()),
        Expanded::new(SizedBox::new(300.0, 0.0)).boxed(),
    ]));
    settle(&mut app);
    app
}

/// An empty focusable list is still one Tab stop and announces its empty
/// label.
#[test]
pub(crate) fn an_empty_list_is_a_tab_stop_with_its_empty_label() {
    let mut app = empty_app();
    tab_once(&mut app);
    tab_once(&mut app);
    assert_eq!(focused(&mut app).as_deref(), Some("No notes"));
    tab_once(&mut app);
    assert_eq!(focused(&mut app).as_deref(), Some("after"));
    app.finish();
}

/// The list's name is on its list node, with no separate label node beside
/// it; an empty list's focus lands on that named list node.
#[test]
pub(crate) fn the_list_node_carries_the_list_name() {
    use flui_testing::a11y::Role;

    let scroll = ScrollController::new();
    let (mut app, _) = list_app(10_000, &scroll, true);
    let tree = app.platform().accessibility_tree();
    let named: Vec<Role> = tree
        .nodes()
        .filter(|node| node.label() == Some("Notes"))
        .map(|node| node.role())
        .collect();
    assert_eq!(named, vec![Role::List], "{}", tree.describe());

    let mut empty = empty_app();
    tab_once(&mut empty);
    tab_once(&mut empty);
    let tree = empty.platform().accessibility_tree();
    let focus = tree.focus().expect("the empty list holds focus");
    assert_eq!(
        (focus.role(), focus.label()),
        (Role::List, Some("No notes")),
        "{}",
        tree.describe()
    );
    assert!(
        focus.supports_action(flui_testing::a11y::Action::Focus),
        "assistive technology can focus the empty list:\n{}",
        tree.describe()
    );
    assert_eq!(tree.find_all(Role::List).len(), 1, "{}", tree.describe());
    app.finish();
    empty.finish();
}

/// `before`, a 200 px scrollable `CustomScrollView` of a `header` button, a
/// focusable sliver list of `count` buttons, then `after`; and how many
/// arrow keys the scroll view's parent received.
fn sliver_app(count: usize, scroll: &ScrollController) -> (Tester, Rc<Cell<usize>>) {
    let outer = Rc::new(Cell::new(0));
    let arrows = Rc::clone(&outer);
    let rows = SliverList::new(
        count,
        ROW,
        Rc::new(move |index| (index < count).then(|| button(format!("row{index}")))),
    );
    let view = CustomScrollView::new((
        SliverToBoxAdapter::new().child(button("header".to_owned())),
        FocusableSliver::new(rows),
    ))
    .controller(scroll.clone());
    let parent = Focus::new(view)
        .can_request_focus(false)
        .on_key_event(move |_ctx, event| {
            let arrow = matches!(
                event.key,
                Key::Named(NamedKey::ArrowUp | NamedKey::ArrowDown)
            );
            if arrow && matches!(event.state, KeyState::Down(_)) {
                arrows.set(arrows.get() + 1);
                return KeyEventResult::Handled;
            }
            KeyEventResult::Ignored
        });
    let mut app = window(Column::new(vec![
        button("before".to_owned()),
        SizedBox::new(300.0, 200.0).child(parent).boxed(),
        button("after".to_owned()),
        Expanded::new(SizedBox::new(300.0, 0.0)).boxed(),
    ]));
    settle(&mut app);
    (app, outer)
}

/// A focusable sliver after a header sliver in a `CustomScrollView` is one
/// Tab stop after the header, and its rows move by the arrows, Page Down,
/// End and Home, the unbuilt ones scrolled into the band through the scroll
/// view.
#[test]
pub(crate) fn sliver_keyboard_navigation() {
    let scroll = ScrollController::new();
    let (mut app, outer) = sliver_app(1_000, &scroll);

    tab_once(&mut app);
    tab_once(&mut app);
    assert_eq!(focused(&mut app).as_deref(), Some("header"));
    tab_once(&mut app);
    assert_eq!(
        focused(&mut app).as_deref(),
        Some("row0"),
        "Tab enters the sliver on its first row"
    );

    assert!(key(&mut app, NamedKey::ArrowDown));
    assert_eq!(focused(&mut app).as_deref(), Some("row1"));
    assert!(key(&mut app, NamedKey::ArrowUp));
    assert!(key(&mut app, NamedKey::ArrowUp));
    assert_eq!(
        (focused(&mut app).as_deref(), outer.get()),
        (Some("row0"), 0),
        "the first row keeps its up arrow: focus does not go to the header"
    );

    // The header takes 40 px, so four rows fit wholly under it.
    assert!(key(&mut app, NamedKey::PageDown));
    assert_eq!(focused(&mut app).as_deref(), Some("row3"));

    assert!(key(&mut app, NamedKey::End));
    assert_eq!(
        focused(&mut app).as_deref(),
        Some("row999"),
        "End scrolls the last row into the band and focuses it"
    );
    assert!(key(&mut app, NamedKey::ArrowDown));
    assert_eq!(
        (focused(&mut app).as_deref(), outer.get()),
        (Some("row999"), 0),
        "the last row keeps its down arrow"
    );
    assert!(key(&mut app, NamedKey::Home));
    assert_eq!(focused(&mut app).as_deref(), Some("row0"));

    assert!(key(&mut app, NamedKey::ArrowDown));
    tab_once(&mut app);
    assert_eq!(
        focused(&mut app).as_deref(),
        Some("after"),
        "Tab leaves the sliver after one stop"
    );
    let shift_tab = super::chord(
        &mut app,
        &Key::Named(NamedKey::Tab),
        flui_platform::input::keyboard::Modifiers::SHIFT,
    );
    assert!(shift_tab);
    settle(&mut app);
    assert_eq!(
        focused(&mut app).as_deref(),
        Some("row1"),
        "Shift+Tab returns to the row the sliver remembers"
    );
    app.finish();
}

/// A tile 90 px square labelled `label`.
fn tile(label: String) -> flui_view::BoxedView {
    SizedBox::new(90.0, 90.0)
        .child(RawButton::new(Text::new(label)).on_pressed(|_ctx| {}))
        .boxed()
}

/// A focusable three-column grid of `count` tiles in a 270 px scrollable
/// after a `before` button.
fn grid_app(count: usize) -> Tester {
    let grid = GridView::builder(
        SliverGridDelegateWithFixedCrossAxisCount::new(3),
        count,
        move |index| (index < count).then(|| tile(format!("tile{index}"))),
    )
    .controller(ScrollController::new())
    .focusable(true);
    let mut app = window(Column::new(vec![
        button("before".to_owned()),
        SizedBox::new(270.0, 270.0).child(grid).boxed(),
        Expanded::new(SizedBox::new(270.0, 0.0)).boxed(),
    ]));
    settle(&mut app);
    app
}

/// The arrows move over a focusable grid in two dimensions: by a row of
/// tiles along the scroll axis, along the row across it, onto the last tile
/// from a column past the end of a short last row; Page Down keeps the
/// column and End reaches the last tile unbuilt.
#[test]
pub(crate) fn grid_keyboard_navigation() {
    let mut app = grid_app(3_001);
    tab_once(&mut app);
    tab_once(&mut app);
    assert_eq!(focused(&mut app).as_deref(), Some("tile0"));

    assert!(key(&mut app, NamedKey::ArrowRight));
    assert_eq!(focused(&mut app).as_deref(), Some("tile1"));
    assert!(key(&mut app, NamedKey::ArrowDown));
    assert_eq!(
        focused(&mut app).as_deref(),
        Some("tile4"),
        "Down moves a row of three"
    );
    assert!(key(&mut app, NamedKey::ArrowRight));
    assert!(key(&mut app, NamedKey::ArrowRight));
    assert_eq!(
        focused(&mut app).as_deref(),
        Some("tile5"),
        "Right stops at the row's edge"
    );
    assert!(key(&mut app, NamedKey::ArrowUp));
    assert!(key(&mut app, NamedKey::ArrowUp));
    assert_eq!(
        focused(&mut app).as_deref(),
        Some("tile2"),
        "Up stops at the top row"
    );
    assert!(key(&mut app, NamedKey::ArrowLeft));
    assert_eq!(focused(&mut app).as_deref(), Some("tile1"));

    // Three rows fit: Page Down goes to the last visible row, same column.
    assert!(key(&mut app, NamedKey::PageDown));
    assert_eq!(focused(&mut app).as_deref(), Some("tile7"));

    assert!(key(&mut app, NamedKey::End));
    assert_eq!(
        focused(&mut app).as_deref(),
        Some("tile3000"),
        "End scrolls the last tile into the band and focuses it"
    );
    assert!(key(&mut app, NamedKey::ArrowUp));
    assert!(key(&mut app, NamedKey::ArrowRight));
    assert_eq!(focused(&mut app).as_deref(), Some("tile2998"));
    assert!(key(&mut app, NamedKey::ArrowDown));
    assert_eq!(
        focused(&mut app).as_deref(),
        Some("tile3000"),
        "a column past the short last row lands on its last tile"
    );
    assert!(key(&mut app, NamedKey::ArrowDown));
    assert_eq!(focused(&mut app).as_deref(), Some("tile3000"));
    app.finish();
}

/// Prepending or swapping keyed rows in a focusable list must keep `remembered` on the
/// original row's identity instead of cascading to the last built row.
#[test]
pub(crate) fn prepending_rows_keeps_remembered_row_identity_instead_of_cascading() {
    use std::cell::RefCell;

    use flui_foundation::ValueKey;
    use flui_platform::input::keyboard::Modifiers;
    use flui_view::prelude::*;

    #[derive(Clone, StatelessView)]
    struct KeyedRow {
        #[view(key)]
        key: ValueKey<&'static str>,
        label: &'static str,
    }

    impl StatelessView for KeyedRow {
        fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
            SizedBox::new(300.0, ROW)
                .child(RawButton::new(Text::new(self.label)).on_pressed(|_ctx| {}))
        }
    }

    type ItemsSlot = Rc<RefCell<Option<(Signal<Vec<&'static str>>, WriterSource)>>>;

    #[derive(Clone, StatefulView)]
    struct KeyedListPage {
        slot: ItemsSlot,
    }

    struct KeyedListPageState(Signal<Vec<&'static str>>);

    impl StatefulView for KeyedListPage {
        type State = KeyedListPageState;
        fn create_state(&self, ctx: &dyn LifecycleContext) -> KeyedListPageState {
            let items = ctx.signal(vec!["rowA", "rowB", "rowC"]);
            *self.slot.borrow_mut() = Some((items, ctx.writer_source()));
            KeyedListPageState(items)
        }
    }

    impl ViewState<KeyedListPage> for KeyedListPageState {
        fn build(&self, _view: &KeyedListPage, ctx: &dyn BuildContext) -> impl IntoView {
            let rows: Vec<flui_view::BoxedView> = self
                .0
                .get(ctx)
                .into_iter()
                .map(|label| {
                    KeyedRow {
                        key: ValueKey::new(label),
                        label,
                    }
                    .boxed()
                })
                .collect();
            let list = ListView::new(ROW, rows).focusable(true);
            Column::new(vec![
                button("before".to_owned()),
                SizedBox::new(300.0, 240.0).child(list).boxed(),
                button("after".to_owned()),
            ])
        }
    }

    let slot: ItemsSlot = Rc::default();
    let mut app = Tester::mount_in(
        KeyedListPage {
            slot: Rc::clone(&slot),
        },
        TestWindow::new(WindowSpec::new(300, 400)),
    );
    settle(&mut app);
    let set_items = |next: Vec<&'static str>| {
        let (sig, writer) = slot.borrow().clone().expect("mounted signal");
        writer.write(|ctx| sig.set(ctx, next)).expect("write");
    };

    // Tab to "before", then Tab into the list (focuses & remembers "rowA" at index 0).
    tab_once(&mut app);
    assert_eq!(focused(&mut app).as_deref(), Some("before"));
    tab_once(&mut app);
    assert_eq!(focused(&mut app).as_deref(), Some("rowA"));

    // Tab out to "after" while "rowA" stays remembered.
    tab_once(&mut app);
    assert_eq!(focused(&mut app).as_deref(), Some("after"));

    // Prepend "rowX" so rowA shifts 0->1, rowB 1->2, rowC 2->3.
    set_items(vec!["rowX", "rowA", "rowB", "rowC"]);
    settle(&mut app);

    // Shift-Tab back into the list: must return to "rowA", NOT cascade to "rowC".
    assert!(super::chord(
        &mut app,
        &Key::Named(NamedKey::Tab),
        Modifiers::SHIFT
    ));
    settle(&mut app);
    assert_eq!(
        focused(&mut app).as_deref(),
        Some("rowA"),
        "prepending a row must keep remembered focus on rowA instead of cascading to rowC"
    );

    // Tab out, swap rowX and rowA (rowA moves 1->0, rowX moves 0->1), then re-enter.
    tab_once(&mut app);
    assert_eq!(focused(&mut app).as_deref(), Some("after"));
    set_items(vec!["rowA", "rowX", "rowB", "rowC"]);
    settle(&mut app);
    assert!(super::chord(
        &mut app,
        &Key::Named(NamedKey::Tab),
        Modifiers::SHIFT
    ));
    settle(&mut app);
    assert_eq!(
        focused(&mut app).as_deref(),
        Some("rowA"),
        "swapping rows must keep remembered focus on rowA instead of stealing it back to rowX"
    );
    app.finish();
}
