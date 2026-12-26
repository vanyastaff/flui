//! A focusable list: one Tab stop, the arrow keys and Page Up/Down, Home and
//! End over its rows, and the row it focused kept built while the pointer
//! scrolls it away.

use std::cell::Cell;
use std::rc::Rc;

use flui_interaction::focus::KeyEventResult;
use flui_platform::input::keyboard::{Key, KeyPress, KeyState, NamedKey};
use flui_rendering::delegates::SliverGridDelegateWithFixedCrossAxisCount;
use flui_view::ViewExt;
use flui_widgets::{
    Column, CustomScrollView, Expanded, Focus, FocusableSliver, GridView, ListView, RawButton,
    ScrollController, ScrollView, SizedBox, SliverList, SliverToBoxAdapter, Text,
};

use super::{press, tab};
use crate::common::{LaidOut, lay_out, tight};

const ROW: f64 = 40.0;

/// A button labelled `label`, one row tall.
fn button(label: String) -> flui_view::BoxedView {
    SizedBox::new(300.0, ROW)
        .child(RawButton::new(Text::new(label)).on_pressed(|_ctx| {}))
        .boxed()
}

/// A `before` button, a list of `count` buttons in a 200 px
/// scrollable, and an `after` button; and how many arrow keys the list's
/// parent received.
fn list_app(
    count: usize,
    scroll: &ScrollController,
    focusable: bool,
) -> (LaidOut, Rc<Cell<usize>>) {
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
    let mut app = lay_out(
        Column::new(vec![
            button("before".to_owned()),
            SizedBox::new(300.0, 200.0).child(parent).boxed(),
            button("after".to_owned()),
            Expanded::new(SizedBox::new(300.0, 0.0)).boxed(),
        ]),
        tight(300.0, 400.0),
    );
    app.enable_semantics();
    settle(&mut app);
    (app, outer)
}

fn settle(app: &mut LaidOut) {
    for _ in 0..4 {
        app.pump();
    }
}

/// The label of the node the accessibility tree reports focused.
fn focused(app: &LaidOut) -> Option<String> {
    let tree = app.a11y_tree().expect("semantics enabled");
    tree.focus()
        .and_then(|node| node.label().map(ToOwned::to_owned))
}

fn key(app: &mut LaidOut, named: NamedKey) -> bool {
    let manager = app.focus_manager();
    let handled = app.enter_owner_scope(|| press(&manager, &Key::Named(named)));
    settle(app);
    handled
}

fn tab_once(app: &mut LaidOut) {
    let manager = app.focus_manager();
    let _ = app.enter_owner_scope(|| tab(&manager));
    settle(app);
}

/// Tab stops once at the list, on its first row; the arrows, Page Down, End
/// and Home move between rows, building the ones out of the band; Tab leaves
/// the list, and Tab back returns to the row it left.
pub(crate) fn list_keyboard_navigation() {
    let scroll = ScrollController::new();
    let (mut app, outer) = list_app(10_000, &scroll, true);

    tab_once(&mut app);
    assert_eq!(focused(&app).as_deref(), Some("before"));
    tab_once(&mut app);
    assert_eq!(
        focused(&app).as_deref(),
        Some("row0"),
        "Tab enters on the first row"
    );

    assert!(key(&mut app, NamedKey::ArrowDown));
    assert_eq!(focused(&app).as_deref(), Some("row1"));
    assert!(key(&mut app, NamedKey::ArrowUp));
    assert_eq!(focused(&app).as_deref(), Some("row0"));
    assert!(key(&mut app, NamedKey::ArrowUp));
    assert_eq!(
        outer.get(),
        0,
        "the first row keeps its up arrow: focus does not leave the list by direction"
    );
    assert_eq!(focused(&app).as_deref(), Some("row0"));

    // Five rows fit; Page Down first goes to the last fully visible one,
    // not a page past the focused row.
    assert!(key(&mut app, NamedKey::ArrowDown));
    assert!(key(&mut app, NamedKey::ArrowDown));
    assert_eq!(focused(&app).as_deref(), Some("row2"));
    assert!(key(&mut app, NamedKey::PageDown));
    assert_eq!(focused(&app).as_deref(), Some("row4"));
    assert!(key(&mut app, NamedKey::PageDown));
    let paged = focused(&app);
    assert!(
        matches!(paged.as_deref(), Some("row8")),
        "a second Page Down moves a page past the edge; got {paged:?}"
    );

    // Page Down held: each repeat moves on, and the list never builds more
    // rows than the same list scrolled there by the pointer, plus the one
    // pinned row.
    let baseline_scroll = ScrollController::new();
    let (mut baseline, _) = list_app(10_000, &baseline_scroll, false);

    let manager = app.focus_manager();
    let _ = app.enter_owner_scope(|| super::down(&manager, &Key::Named(NamedKey::PageDown)));
    app.pump();
    for _ in 0..30 {
        let repeat = super::key(
            KeyState::Down(KeyPress::AutoRepeat),
            Key::Named(NamedKey::PageDown),
        );
        let _ = app.enter_owner_scope(|| manager.dispatch_key_event(&repeat));
        app.pump();
        let built = app.count_elements_by_view_type::<RawButton>() - 2;
        baseline_scroll
            .jump_to(scroll.pixels())
            .expect("no build is running");
        baseline.pump();
        baseline.pump();
        let bound = baseline.count_elements_by_view_type::<RawButton>() - 2 + 1;
        assert!(
            built <= bound,
            "{built} rows built; the pointer-scrolled list builds {bound} with the pinned row"
        );
    }
    super::up(&manager, &Key::Named(NamedKey::PageDown));
    settle(&mut app);
    let held = focused(&app).expect("a row holds focus");
    let reached: usize = held
        .strip_prefix("row")
        .and_then(|index| index.parse().ok())
        .expect("a row label");
    assert!(reached > 100, "held Page Down kept moving; reached {held}");

    assert!(key(&mut app, NamedKey::End));
    assert_eq!(
        focused(&app).as_deref(),
        Some("row9999"),
        "End builds and focuses the last row"
    );
    assert!(key(&mut app, NamedKey::ArrowDown));
    assert_eq!(outer.get(), 0, "the last row keeps its down arrow");
    assert!(key(&mut app, NamedKey::Home));
    assert_eq!(focused(&app).as_deref(), Some("row0"));

    assert!(key(&mut app, NamedKey::ArrowDown));
    tab_once(&mut app);
    assert_eq!(
        focused(&app).as_deref(),
        Some("after"),
        "Tab leaves after one stop"
    );
    let manager = app.focus_manager();
    let shift_tab = app.enter_owner_scope(|| {
        super::chord(
            &manager,
            &Key::Named(NamedKey::Tab),
            flui_platform::input::keyboard::Modifiers::SHIFT,
        )
    });
    assert!(shift_tab);
    settle(&mut app);
    assert_eq!(
        focused(&app).as_deref(),
        Some("row1"),
        "Shift+Tab returns to the row the list remembers"
    );
}

/// The focused row stays focused, built and announced while the pointer
/// scrolls it far away, and the next arrow key moves from it.
pub(crate) fn focused_row_is_pinned_while_scrolled_away() {
    let scroll = ScrollController::new();
    let (mut app, _) = list_app(10_000, &scroll, true);
    tab_once(&mut app);
    tab_once(&mut app);
    assert!(key(&mut app, NamedKey::ArrowDown));
    assert_eq!(focused(&app).as_deref(), Some("row1"));

    scroll.jump_to(200_000.0).expect("no build is running");
    settle(&mut app);
    assert_eq!(
        scroll.pixels(),
        200_000.0,
        "the pointer's scroll stands: nothing scrolls the focused row back into view"
    );
    assert_eq!(
        focused(&app).as_deref(),
        Some("row1"),
        "the scrolled-away row keeps focus and its node"
    );

    assert!(key(&mut app, NamedKey::ArrowDown));
    assert_eq!(
        focused(&app).as_deref(),
        Some("row2"),
        "the arrow moves from the focused row, not from the viewport"
    );
}

/// A list that scrolls to reach a row it has not built moves through its
/// scrollable's nested scroll chain: the connection around it is offered the
/// whole move, as programmatic steps of a sequence of its own (ADR-0209 §3).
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
    let mut app = lay_out(
        Column::new(vec![
            SizedBox::new(300.0, 200.0)
                .child(NestedScroll::new(probe.connection(), list))
                .boxed(),
            Expanded::new(SizedBox::new(300.0, 0.0)).boxed(),
        ]),
        tight(300.0, 400.0),
    );
    app.enable_semantics();
    settle(&mut app);
    tab_once(&mut app);
    assert_eq!(focused(&app).as_deref(), Some("row0"));
    let _ = probe.take();

    assert!(key(&mut app, NamedKey::End));
    assert_eq!(
        focused(&app).as_deref(),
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
        probe.seen()
    );
}

/// The `before` and `after` buttons around an empty focusable list.
fn empty_app() -> LaidOut {
    let scroll = ScrollController::new();
    let list = ListView::builder(0, ROW, |_| None)
        .controller(scroll)
        .focusable(true)
        .semantics_label("Notes")
        .empty_label("No notes");
    let mut app = lay_out(
        Column::new(vec![
            button("before".to_owned()),
            SizedBox::new(300.0, 200.0).child(list).boxed(),
            button("after".to_owned()),
            Expanded::new(SizedBox::new(300.0, 0.0)).boxed(),
        ]),
        tight(300.0, 400.0),
    );
    app.enable_semantics();
    settle(&mut app);
    app
}

/// An empty focusable list is still one Tab stop and announces its empty
/// label.
pub(crate) fn an_empty_list_is_a_tab_stop_with_its_empty_label() {
    let mut app = empty_app();
    tab_once(&mut app);
    tab_once(&mut app);
    assert_eq!(focused(&app).as_deref(), Some("No notes"));
    tab_once(&mut app);
    assert_eq!(focused(&app).as_deref(), Some("after"));
}

/// The list's name is on its list node, with no separate label node beside
/// it; an empty list's focus lands on that named list node.
pub(crate) fn the_list_node_carries_the_list_name() {
    use flui_testing::a11y::Role;

    let scroll = ScrollController::new();
    let (app, _) = list_app(10_000, &scroll, true);
    let tree = app.a11y_tree().expect("semantics enabled");
    let named: Vec<Role> = tree
        .nodes()
        .filter(|node| node.label() == Some("Notes"))
        .map(|node| node.role())
        .collect();
    assert_eq!(named, vec![Role::List], "{}", tree.describe());

    let mut empty = empty_app();
    tab_once(&mut empty);
    tab_once(&mut empty);
    let tree = empty.a11y_tree().expect("semantics enabled");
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
}

/// `before`, a 200 px scrollable `CustomScrollView` of a `header` button, a
/// focusable sliver list of `count` buttons, then `after`; and how many
/// arrow keys the scroll view's parent received.
fn sliver_app(count: usize, scroll: &ScrollController) -> (LaidOut, Rc<Cell<usize>>) {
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
    let mut app = lay_out(
        Column::new(vec![
            button("before".to_owned()),
            SizedBox::new(300.0, 200.0).child(parent).boxed(),
            button("after".to_owned()),
            Expanded::new(SizedBox::new(300.0, 0.0)).boxed(),
        ]),
        tight(300.0, 400.0),
    );
    app.enable_semantics();
    settle(&mut app);
    (app, outer)
}

/// A focusable sliver after a header sliver in a `CustomScrollView` is one
/// Tab stop after the header, and its rows move by the arrows, Page Down,
/// End and Home, the unbuilt ones scrolled into the band through the scroll
/// view.
pub(crate) fn sliver_keyboard_navigation() {
    let scroll = ScrollController::new();
    let (mut app, outer) = sliver_app(1_000, &scroll);

    tab_once(&mut app);
    tab_once(&mut app);
    assert_eq!(focused(&app).as_deref(), Some("header"));
    tab_once(&mut app);
    assert_eq!(
        focused(&app).as_deref(),
        Some("row0"),
        "Tab enters the sliver on its first row"
    );

    assert!(key(&mut app, NamedKey::ArrowDown));
    assert_eq!(focused(&app).as_deref(), Some("row1"));
    assert!(key(&mut app, NamedKey::ArrowUp));
    assert!(key(&mut app, NamedKey::ArrowUp));
    assert_eq!(
        (focused(&app).as_deref(), outer.get()),
        (Some("row0"), 0),
        "the first row keeps its up arrow: focus does not go to the header"
    );

    // The header takes 40 px, so four rows fit wholly under it.
    assert!(key(&mut app, NamedKey::PageDown));
    assert_eq!(focused(&app).as_deref(), Some("row3"));

    assert!(key(&mut app, NamedKey::End));
    assert_eq!(
        focused(&app).as_deref(),
        Some("row999"),
        "End scrolls the last row into the band and focuses it"
    );
    assert!(key(&mut app, NamedKey::ArrowDown));
    assert_eq!(
        (focused(&app).as_deref(), outer.get()),
        (Some("row999"), 0),
        "the last row keeps its down arrow"
    );
    assert!(key(&mut app, NamedKey::Home));
    assert_eq!(focused(&app).as_deref(), Some("row0"));

    assert!(key(&mut app, NamedKey::ArrowDown));
    tab_once(&mut app);
    assert_eq!(
        focused(&app).as_deref(),
        Some("after"),
        "Tab leaves the sliver after one stop"
    );
    let manager = app.focus_manager();
    let shift_tab = app.enter_owner_scope(|| {
        super::chord(
            &manager,
            &Key::Named(NamedKey::Tab),
            flui_platform::input::keyboard::Modifiers::SHIFT,
        )
    });
    assert!(shift_tab);
    settle(&mut app);
    assert_eq!(
        focused(&app).as_deref(),
        Some("row1"),
        "Shift+Tab returns to the row the sliver remembers"
    );
}

/// A tile 90 px square labelled `label`.
fn tile(label: String) -> flui_view::BoxedView {
    SizedBox::new(90.0, 90.0)
        .child(RawButton::new(Text::new(label)).on_pressed(|_ctx| {}))
        .boxed()
}

/// A focusable three-column grid of `count` tiles in a 270 px scrollable
/// after a `before` button.
fn grid_app(count: usize) -> LaidOut {
    let grid = GridView::builder(
        SliverGridDelegateWithFixedCrossAxisCount::new(3),
        count,
        move |index| (index < count).then(|| tile(format!("tile{index}"))),
    )
    .controller(ScrollController::new())
    .focusable(true);
    let mut app = lay_out(
        Column::new(vec![
            button("before".to_owned()),
            SizedBox::new(270.0, 270.0).child(grid).boxed(),
            Expanded::new(SizedBox::new(270.0, 0.0)).boxed(),
        ]),
        tight(270.0, 400.0),
    );
    app.enable_semantics();
    settle(&mut app);
    app
}

/// The arrows move over a focusable grid in two dimensions: by a row of
/// tiles along the scroll axis, along the row across it, onto the last tile
/// from a column past the end of a short last row; Page Down keeps the
/// column and End reaches the last tile unbuilt.
pub(crate) fn grid_keyboard_navigation() {
    let mut app = grid_app(3_001);
    tab_once(&mut app);
    tab_once(&mut app);
    assert_eq!(focused(&app).as_deref(), Some("tile0"));

    assert!(key(&mut app, NamedKey::ArrowRight));
    assert_eq!(focused(&app).as_deref(), Some("tile1"));
    assert!(key(&mut app, NamedKey::ArrowDown));
    assert_eq!(
        focused(&app).as_deref(),
        Some("tile4"),
        "Down moves a row of three"
    );
    assert!(key(&mut app, NamedKey::ArrowRight));
    assert!(key(&mut app, NamedKey::ArrowRight));
    assert_eq!(
        focused(&app).as_deref(),
        Some("tile5"),
        "Right stops at the row's edge"
    );
    assert!(key(&mut app, NamedKey::ArrowUp));
    assert!(key(&mut app, NamedKey::ArrowUp));
    assert_eq!(
        focused(&app).as_deref(),
        Some("tile2"),
        "Up stops at the top row"
    );
    assert!(key(&mut app, NamedKey::ArrowLeft));
    assert_eq!(focused(&app).as_deref(), Some("tile1"));

    // Three rows fit: Page Down goes to the last visible row, same column.
    assert!(key(&mut app, NamedKey::PageDown));
    assert_eq!(focused(&app).as_deref(), Some("tile7"));

    assert!(key(&mut app, NamedKey::End));
    assert_eq!(
        focused(&app).as_deref(),
        Some("tile3000"),
        "End scrolls the last tile into the band and focuses it"
    );
    assert!(key(&mut app, NamedKey::ArrowUp));
    assert!(key(&mut app, NamedKey::ArrowRight));
    assert_eq!(focused(&app).as_deref(), Some("tile2998"));
    assert!(key(&mut app, NamedKey::ArrowDown));
    assert_eq!(
        focused(&app).as_deref(),
        Some("tile3000"),
        "a column past the short last row lands on its last tile"
    );
    assert!(key(&mut app, NamedKey::ArrowDown));
    assert_eq!(focused(&app).as_deref(), Some("tile3000"));
}

/// The right arrow leaves a list taller than its rows for the button beside it.
#[test]
fn r4a_the_cross_axis_arrow_leaves_a_short_list() {
    for count in [3, 5] {
        let list = ListView::builder(count, ROW, move |index| {
            (index < count).then(|| button(format!("row{index}")))
        })
        .focusable(true)
        .semantics_label("Notes");
        let mut app = lay_out(
            flui_widgets::Row::new(vec![
                SizedBox::new(300.0, 200.0).child(list).boxed(),
                button("side".to_owned()),
            ]),
            tight(600.0, 200.0),
        );
        app.enable_semantics();
        settle(&mut app);
        tab_once(&mut app);
        assert_eq!(focused(&app).as_deref(), Some("row0"), "premise");
        let _ = key(&mut app, NamedKey::ArrowRight);
        assert_eq!(focused(&app).as_deref(), Some("side"), "{count} rows");
    }
}
