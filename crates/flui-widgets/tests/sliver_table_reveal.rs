//! A `SliverTable` goes to a row by its index, and what a row outside its window keeps
//! (ADR-0538 §5 and §6).

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use flui_foundation::geometry::Size;
use flui_interaction::focus::FocusNode;
use flui_objects::TrackSize;
use flui_rendering::view::ScrollPosition;
use flui_testing::fixture::Constrain;
use flui_testing::scenario::{Tester, find};
use flui_view::KeepAliveLease;
use flui_view::prelude::*;
use flui_widgets::{
    Column, CustomScrollView, Expanded, Focus, PinnedHeaderSliver, RevealAlignment, RevealRowError,
    RowExtent, ScrollController, ScrollView, SizedBox, SliverTable, SliverTableController,
    SliverToBoxAdapter, TableRow, Text, Viewport,
};

const HEADER: f64 = 40.0;

/// How tall the row at an index is.
type HeightOf = fn(usize) -> f64;

/// The nodes made for the cells of the rows at some indexes.
type Nodes = Rc<RefCell<Vec<(usize, Rc<FocusNode>)>>>;

/// A cell `height` tall named `name`.
fn cell(height: f64, name: &str) -> BoxedView {
    SizedBox::new(100.0, height).child(Text::new(name)).boxed()
}

/// `count` rows, each `height` tall, under a header.
fn table(count: usize, extent: RowExtent, height: HeightOf) -> SliverTable {
    SliverTable::new([TrackSize::Flex(1.0)], extent, count, move |index| {
        TableRow::new(vec![cell(height(index), &format!("Row {index}"))])
    })
    .header(TableRow::new(vec![cell(HEADER, "Header")]))
}

/// A table of 1,000 rows 40 tall.
fn fixed(controller: &SliverTableController) -> SliverTable {
    table(1_000, RowExtent::fixed(40.0), |_| 40.0).controller(controller.clone())
}

/// A 400 by 400 window over `view`.
fn mounted(view: impl IntoView) -> Tester {
    let mut t = Tester::mount(Constrain::tight(Size::new(400.0, 400.0)).child(view));
    t.pump();
    t
}

fn top(t: &mut Tester, row: usize) -> f64 {
    t.rect(&find::text(format!("Row {row}").as_str())).y
}

#[test]
fn reveal_puts_an_unbuilt_row_below_the_header_and_keeps_the_focus() {
    let controller = SliverTableController::new();
    let field = FocusNode::new();
    let search = Focus::new(SizedBox::new(10.0, 100.0)).focus_node(Rc::clone(&field));
    let page = CustomScrollView::new((fixed(&controller),));
    let mut t = Tester::mount(
        Constrain::tight(Size::new(400.0, 500.0)).child(Column::new((search, Expanded::new(page)))),
    );
    let _ = field.request_focus();
    t.pump();
    // From the top of the window, 100 below the field.
    let mut goes = |row, alignment, expected: f64| {
        assert_eq!(controller.reveal(row, alignment), Ok(()));
        t.pump();
        assert_eq!(top(&mut t, row) - 100.0, expected, "{row}, {alignment:?}");
        assert!(field.has_focus(), "{row}, {alignment:?}");
    };
    goes(500, RevealAlignment::Leading, HEADER);
    goes(300, RevealAlignment::Center, 200.0);
    goes(700, RevealAlignment::Trailing, 360.0);
    goes(702, RevealAlignment::Nearest, 360.0);
    goes(698, RevealAlignment::Nearest, 200.0);
    goes(100, RevealAlignment::Nearest, HEADER);
    // As far as the page goes.
    goes(999, RevealAlignment::Leading, 360.0);
    goes(0, RevealAlignment::Trailing, HEADER);
    t.finish();
}

/// The rows are three times as tall as the table was told, or a third: the frames that measure
/// them put the row at its place.
#[test]
fn a_row_of_an_estimated_height_reaches_its_place() {
    let heights: [(f64, HeightOf); 2] = [
        (20.0, |index| 50.0 + (index % 3) as f64 * 10.0),
        (120.0, |index| 30.0 + (index % 3) as f64 * 10.0),
    ];
    for (estimate, height) in heights {
        for alignment in [
            RevealAlignment::Leading,
            RevealAlignment::Center,
            RevealAlignment::Trailing,
            RevealAlignment::Nearest,
        ] {
            let controller = SliverTableController::new();
            let rows = table(1_000, RowExtent::content(estimate), height);
            let mut t = mounted(CustomScrollView::new(
                (rows.controller(controller.clone()),),
            ));
            assert_eq!(controller.reveal(500, alignment), Ok(()));
            for _ in 0..10 {
                t.pump();
            }
            let last = 400.0 - height(500);
            let expected = match alignment {
                RevealAlignment::Leading => HEADER,
                RevealAlignment::Center => f64::midpoint(HEADER, last),
                _ => last,
            };
            let at = top(&mut t, 500);
            assert!(
                (at - expected).abs() <= 0.5,
                "estimate {estimate}, {alignment:?}: {at} and not {expected}"
            );
            t.finish();
        }
    }
}

/// A page the user scrolls, or that a later reveal sends elsewhere, is not taken back.
#[test]
fn a_reveal_gives_way_to_what_moves_the_page_next() {
    let controller = SliverTableController::new();
    let scroll = ScrollController::new();
    let rows = table(1_000, RowExtent::content(20.0), |_| 60.0).controller(controller.clone());
    let mut t = mounted(CustomScrollView::new((rows,)).controller(scroll.clone()));
    assert_eq!(controller.reveal(500, RevealAlignment::Trailing), Ok(()));
    scroll.jump_to(0.0).expect("no build is running");
    for _ in 0..10 {
        t.pump();
    }
    assert_eq!((scroll.pixels(), top(&mut t, 0)), (0.0, HEADER));

    assert_eq!(controller.reveal(500, RevealAlignment::Trailing), Ok(()));
    assert_eq!(controller.reveal(200, RevealAlignment::Leading), Ok(()));
    for _ in 0..10 {
        t.pump();
    }
    assert!((top(&mut t, 200) - HEADER).abs() <= 0.5);
    t.finish();
}

#[test]
fn reveal_reaches_a_table_below_the_window() {
    let controller = SliverTableController::new();
    let above = SliverToBoxAdapter::new().child(SizedBox::new(10.0, 3_000.0));
    let mut t = mounted(CustomScrollView::new((above, fixed(&controller))));
    assert_eq!(controller.reveal(500, RevealAlignment::Leading), Ok(()));
    t.pump();
    assert_eq!(top(&mut t, 500), HEADER);
    t.finish();
}

#[test]
fn reveal_clears_a_pinned_app_bar() {
    let bar = || PinnedHeaderSliver::new(SizedBox::new(400.0, 56.0));
    for shrink_wrap in [false, true] {
        let controller = SliverTableController::new();
        let page = CustomScrollView::new((bar(), fixed(&controller))).shrink_wrap(shrink_wrap);
        let mut t = mounted(page);
        for (alignment, expected) in [
            (RevealAlignment::Leading, 56.0 + HEADER),
            (RevealAlignment::Trailing, 360.0),
        ] {
            assert_eq!(controller.reveal(500, alignment), Ok(()));
            t.pump();
            assert_eq!(top(&mut t, 500), expected, "{alignment:?}, {shrink_wrap}");
        }
        t.finish();
    }
}

/// In a page that grows both ways from its center, the header of a table before the center is
/// pinned at the bottom edge, and the rows go up from it.
#[test]
fn reveal_reaches_a_table_that_grows_in_reverse() {
    let (before, after) = (SliverTableController::new(), SliverTableController::new());
    let after_center = SliverTable::new(
        [TrackSize::Flex(1.0)],
        RowExtent::fixed(40.0),
        1_000,
        |index| TableRow::new(vec![cell(40.0, &format!("After {index}"))]),
    );
    let mut t = mounted(
        CustomScrollView::new((fixed(&before), after_center.controller(after.clone())))
            .center(Some(1))
            .anchor(0.25),
    );
    for (alignment, expected) in [
        (RevealAlignment::Leading, 320.0),
        (RevealAlignment::Trailing, 0.0),
        (RevealAlignment::Nearest, 0.0),
    ] {
        assert_eq!(before.reveal(500, alignment), Ok(()));
        t.pump();
        assert_eq!(top(&mut t, 500), expected, "{alignment:?}");
    }
    assert_eq!(after.reveal(500, RevealAlignment::Leading), Ok(()));
    t.pump();
    assert_eq!(t.rect(&find::text("After 500")).y, 0.0);
    t.finish();
}

/// Calls the controller while it is built.
#[derive(Clone, StatelessView)]
struct RevealsInBuild {
    controller: SliverTableController,
    answer: Rc<Cell<Option<Result<(), RevealRowError>>>>,
}

impl StatelessView for RevealsInBuild {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        let answer = self.controller.reveal(1, RevealAlignment::Leading);
        self.answer.set(Some(answer));
        SizedBox::new(10.0, 10.0)
    }
}

#[test]
fn each_refusal_of_reveal_is_answered() {
    let controller = SliverTableController::new();
    let leading = RevealAlignment::Leading;
    assert_eq!(controller.reveal(0, leading), Err(RevealRowError::Detached));

    let answer = Rc::new(Cell::new(None));
    let (rows, scroll) = (Rc::new(Cell::new(1)), ScrollController::new());
    let in_build = RevealsInBuild {
        controller: controller.clone(),
        answer: Rc::clone(&answer),
    };
    let short = SliverTable::new([TrackSize::Flex(1.0)], RowExtent::fixed(40.0), 20, {
        let rows = Rc::clone(&rows);
        move |_| {
            rows.set(rows.get() + 1);
            TableRow::new(vec![in_build.clone().boxed()])
        }
    });
    let page = CustomScrollView::new((short.controller(controller.clone()),));
    let mut t = mounted(page.controller(scroll.clone()));
    assert!(matches!(
        answer.get(),
        Some(Err(RevealRowError::Building(_)))
    ));
    let past = RevealRowError::PastTheEnd {
        row: 20,
        row_count: 20,
    };
    assert_eq!(controller.reveal(20, leading), Err(past));
    assert_eq!(scroll.pixels(), 0.0);
    t.pump();
    t.finish();
    assert_eq!(controller.reveal(0, leading), Err(RevealRowError::Detached));

    // No scroll view drives this viewport.
    let page = Viewport::new(ScrollPosition::fixed(0.0), (fixed(&controller),));
    let t = mounted(page);
    assert_eq!(
        controller.reveal(0, leading),
        Err(RevealRowError::NotLaidOut)
    );
    t.finish();
}

/// Two tables that take turns with one controller, by the number shown.
#[test]
fn a_controller_drives_the_table_that_holds_it() {
    let (one, other) = (SliverTableController::new(), SliverTableController::new());
    let page = |of_first: &SliverTableController, first: usize| {
        let first = table(first, RowExtent::fixed(40.0), |_| 40.0).controller(of_first.clone());
        let second = SliverTable::new([TrackSize::Flex(1.0)], RowExtent::fixed(40.0), 100, |at| {
            TableRow::new(vec![cell(40.0, &format!("Second {at}"))])
        });
        let view = CustomScrollView::new((first, second.controller(one.clone())));
        Constrain::tight(Size::new(400.0, 400.0)).child(view)
    };
    let mut laid =
        flui_testing::widgets::lay_out(page(&one, 100), flui_testing::widgets::tight(400.0, 400.0));
    let refused = |row, row_count| Err(RevealRowError::PastTheEnd { row, row_count });
    let leading = RevealAlignment::Leading;
    assert_eq!(one.reveal(100, leading), refused(100, 100), "the first");
    laid.pump_widget(page(&one, 50));
    assert_eq!(one.reveal(60, leading), refused(60, 50), "its new count");
    laid.pump_widget(page(&other, 50));
    assert_eq!(one.reveal(60, leading), Ok(()), "the one that waited");
    assert_eq!(other.reveal(60, leading), refused(60, 50));
}

#[test]
fn a_focused_row_outlives_the_band() {
    let nodes: Nodes = Rc::default();
    for (extent, shrink_wrap) in [
        (RowExtent::fixed(40.0), false),
        (RowExtent::content(20.0), false),
        (RowExtent::fixed(40.0), true),
    ] {
        nodes.borrow_mut().clear();
        let scroll = ScrollController::new();
        let made = Rc::clone(&nodes);
        let rows = SliverTable::new([TrackSize::Flex(1.0)], extent, 1_000, move |index| {
            let node = FocusNode::new();
            made.borrow_mut().push((index, Rc::clone(&node)));
            let name = cell(40.0, &format!("Row {index}"));
            TableRow::new(vec![Focus::new(name).focus_node(node).boxed()])
        })
        .header(TableRow::new(vec![cell(HEADER, "Header")]))
        .focusable(true);
        let bar = PinnedHeaderSliver::new(SizedBox::new(400.0, 56.0));
        let page = CustomScrollView::new((bar, rows)).shrink_wrap(shrink_wrap);
        let mut t = mounted(page.controller(scroll.clone()));
        let focused = || {
            let nodes = nodes.borrow();
            let of_focus: Vec<_> = nodes.iter().filter(|(_, node)| node.has_focus()).collect();
            assert!(of_focus.len() < 2, "{extent:?}");
            of_focus.first().map(|(index, _)| *index)
        };
        t.press_keys(&["Tab", "ArrowDown", "ArrowDown"]);
        assert_eq!(focused(), Some(2), "{extent:?}");
        scroll.jump_to(20_000.0).expect("no build is running");
        t.pump();
        assert_eq!(focused(), Some(2), "{extent:?}");
        t.press_keys(&["ArrowDown"]);
        t.wait_settled();
        assert_eq!(focused(), Some(3), "{extent:?}");
        let clear = 56.0 + HEADER;
        assert_eq!(top(&mut t, 3), clear, "{extent:?}, {shrink_wrap}");
        t.press_keys(&["End"]);
        t.wait_settled();
        assert_eq!(focused(), Some(999), "{extent:?}");
        assert_eq!(top(&mut t, 999), 360.0, "{extent:?}");
        t.finish();
    }
}

/// An editor that keeps its row while it holds a lease.
#[derive(Clone, StatefulView)]
struct Editor {
    row: usize,
    disposed: Rc<RefCell<Vec<usize>>>,
}

struct EditorState {
    row: usize,
    disposed: Rc<RefCell<Vec<usize>>>,
    _lease: Option<KeepAliveLease>,
}

impl StatefulView for Editor {
    type State = EditorState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> EditorState {
        EditorState {
            row: self.row,
            disposed: Rc::clone(&self.disposed),
            _lease: (self.row == 1).then(|| ctx.keep_alive_handle().hold()),
        }
    }
}

impl ViewState<Editor> for EditorState {
    fn build(&self, view: &Editor, _ctx: &dyn BuildContext) -> impl IntoView {
        cell(40.0, &format!("Row {}", view.row))
    }

    fn dispose(&mut self) {
        self.disposed.borrow_mut().push(self.row);
    }
}

#[test]
fn a_row_that_holds_its_editor_outlives_the_band() {
    let disposed = Rc::new(RefCell::new(Vec::new()));
    let controller = SliverTableController::new();
    let rows = SliverTable::new([TrackSize::Flex(1.0)], RowExtent::fixed(40.0), 1_000, {
        let disposed = Rc::clone(&disposed);
        move |row| {
            let disposed = Rc::clone(&disposed);
            TableRow::new(vec![Editor { row, disposed }.boxed()])
        }
    });
    let page = CustomScrollView::new((rows.controller(controller.clone()),));
    let mut t = mounted(page);
    assert_eq!(controller.reveal(500, RevealAlignment::Center), Ok(()));
    t.pump();
    let gone = disposed.borrow().clone();
    assert!(gone.contains(&0) && gone.contains(&2), "{gone:?}");
    assert!(!gone.contains(&1), "{gone:?}");
    t.finish();
}
