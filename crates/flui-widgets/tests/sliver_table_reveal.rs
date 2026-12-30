//! A `SliverTable` goes to a row by its index, and what a row outside its window keeps
//! (ADR-0538 §5 and §6).

use std::cell::{Cell, RefCell};
use std::num::NonZeroU32;
use std::rc::Rc;
use std::time::Duration;

use flui_animation::{SharedCurve, curves};
use flui_foundation::geometry::{Axis, Size};
use flui_interaction::focus::FocusNode;
use flui_objects::TrackSize;
use flui_protocol::wire::Role;
use flui_rendering::view::ScrollPosition;
use flui_testing::fixture::Constrain;
use flui_testing::scenario::{Tester, find};
use flui_view::KeepAliveLease;
use flui_view::prelude::*;
use flui_widgets::{
    Column, CustomScrollView, Expanded, Focus, PinnedHeaderSliver, RevealAlignment, RevealRowError,
    RowExtent, ScrollController, ScrollView, ShrinkWrappingViewport, SizedBox,
    SliverCrossAxisGroup, SliverMainAxisGroup, SliverPadding, SliverTable, SliverTableController,
    SliverToBoxAdapter, SliverVariedExtentList, StickyRows, TableRow, Text, Viewport,
};

use super::sticky_rows::Uniform;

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

/// Rows whose height changes every hundred, so that no window of them says how tall the others are.
fn by_hundreds(index: usize) -> f64 {
    if (index / 100).is_multiple_of(2) {
        30.0
    } else {
        90.0
    }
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

/// The rows of the first window say nothing of those around the revealed one, which are three times
/// as tall, or a third: the frames that measure them put the row at its place.
#[test]
fn a_row_of_an_estimated_height_reaches_its_place() {
    let heights: [(f64, HeightOf); 2] = [
        (20.0, by_hundreds),
        (120.0, |index| if index < 100 { 90.0 } else { 30.0 }),
    ];
    for ((estimate, height), asked) in heights.into_iter().flat_map(|of| [(of, 1), (of, 2)]) {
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
            // Asked twice before a frame, it is still on its way.
            for _ in 0..asked {
                assert_eq!(controller.reveal(500, alignment), Ok(()));
            }
            for _ in 0..10 {
                t.pump();
            }
            let last = 400.0 - height(500);
            let at = top(&mut t, 500);
            let expected = match alignment {
                RevealAlignment::Leading => HEADER,
                RevealAlignment::Center => f64::midpoint(HEADER, last),
                RevealAlignment::Trailing => last,
                // It shows whole.
                _ => at.clamp(HEADER, last),
            };
            assert!(
                (at - expected).abs() <= 0.5,
                "estimate {estimate}, {alignment:?}, asked {asked}: {at} and not {expected}"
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
    let rows = table(1_000, RowExtent::content(20.0), by_hundreds).controller(controller.clone());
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

    // An animation that has the page has not moved it in its first frame. No row there was measured.
    assert_eq!(controller.reveal(800, RevealAlignment::Trailing), Ok(()));

    scroll
        .animate_to(
            0.0,
            Duration::from_millis(300),
            SharedCurve::new(curves::EASE_IN),
        )
        .expect("no build is running");
    t.wait_settled();
    assert_eq!(scroll.pixels(), 0.0);

    // Asked again before a frame, for the place it is on its way to.
    assert_eq!(controller.reveal(650, RevealAlignment::Leading), Ok(()));
    assert_eq!(controller.reveal(650, RevealAlignment::Leading), Ok(()));
    for _ in 0..10 {
        t.pump();
    }
    assert!((top(&mut t, 650) - HEADER).abs() <= 0.5, "asked twice");

    // A row that is there already is not brought back.
    assert_eq!(controller.reveal(650, RevealAlignment::Leading), Ok(()));
    scroll.jump_to(0.0).expect("no build is running");
    t.pump();
    assert_eq!(scroll.pixels(), 0.0);

    t.finish();
}

/// A reveal of a row that is in its place ends there: the page stays when the window then changes.
#[test]
fn a_row_that_is_there_is_not_held_there() {
    let controller = SliverTableController::new();
    let scroll = ScrollController::new();
    let page = CustomScrollView::new((fixed(&controller),)).controller(scroll.clone());
    let mut t = Tester::mount(page);
    t.pump();
    for _ in 0..2 {
        assert_eq!(controller.reveal(500, RevealAlignment::Trailing), Ok(()));
        t.pump();
    }
    let at = scroll.pixels();
    assert_eq!(controller.reveal(500, RevealAlignment::Trailing), Ok(()));
    t.resize(400, 300, NonZeroU32::MIN);
    t.pump();
    assert_eq!(scroll.pixels(), at);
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

/// In a page that grows both ways from its center, the rows of a table before the center go up from
/// it. Its header is above the last of them and covers none.
#[test]
fn reveal_reaches_a_table_that_grows_in_reverse() {
    let (before, after) = (SliverTableController::new(), SliverTableController::new());
    let after_center = SliverTable::new(
        [TrackSize::Flex(1.0)],
        RowExtent::fixed(40.0),
        1_000,
        |at| TableRow::new(vec![cell(40.0, &format!("After {at}"))]),
    );
    let mut t = mounted(
        CustomScrollView::new((fixed(&before), after_center.controller(after.clone())))
            .center(Some(1))
            .anchor(0.25),
    );
    for (row, alignment, expected) in [
        (500, RevealAlignment::Leading, 360.0),
        (500, RevealAlignment::Center, 180.0),
        (500, RevealAlignment::Nearest, 180.0),
        (500, RevealAlignment::Trailing, 0.0),
        (490, RevealAlignment::Nearest, 360.0),
        (500, RevealAlignment::Nearest, 0.0),
    ] {
        assert_eq!(before.reveal(row, alignment), Ok(()));
        t.pump();
        assert_eq!(top(&mut t, row), expected, "{row}, {alignment:?}");
    }
    assert_eq!(after.reveal(500, RevealAlignment::Leading), Ok(()));
    t.pump();
    assert_eq!(t.rect(&find::text("After 500")).y, 0.0);
    t.finish();
}

/// What a section before the table pinned left with it, and an app bar stays, whatever holds them.
#[test]
fn a_row_is_not_kept_clear_of_a_header_that_left() {
    let section = || table(20, RowExtent::fixed(40.0), |_| 40.0);
    let bar = || PinnedHeaderSliver::new(SizedBox::new(400.0, 56.0));
    let list = || {
        SliverVariedExtentList::builder(20, Uniform, |_| Some(SizedBox::new(10.0, 20.0).boxed()))
            .sticky_rows(StickyRows::try_new([0]).expect("one header"))
    };
    let cases: [(&str, BoxedView, f64); 7] = [
        ("a table", section().boxed(), 0.0),
        (
            "a padded table",
            SliverPadding::all(10.0).child(section()).boxed(),
            0.0,
        ),
        ("a sticky list", list().boxed(), 0.0),
        (
            "a table beside another",
            SliverCrossAxisGroup::new((section(), section())).boxed(),
            0.0,
        ),
        ("an app bar", bar().boxed(), 56.0),
        (
            "a padded app bar",
            SliverPadding::all(10.0).child(bar()).boxed(),
            56.0,
        ),
        (
            "a bar beside a table",
            SliverCrossAxisGroup::new((section(), bar())).boxed(),
            0.0,
        ),
    ];
    for (name, before, covered) in cases {
        let controller = SliverTableController::new();
        let mut t = mounted(CustomScrollView::new((before, fixed(&controller))));
        assert_eq!(controller.reveal(500, RevealAlignment::Leading), Ok(()));
        t.pump();
        assert_eq!(top(&mut t, 500), covered + HEADER, "after {name}");
        let at = top(&mut t, 501);
        assert_eq!(controller.reveal(501, RevealAlignment::Nearest), Ok(()));
        t.pump();
        assert_eq!(top(&mut t, 501), at, "it shows whole, after {name}");
        t.finish();
    }
}

/// A bar that a group before the center pins at the trailing edge covers the rows before it.
#[test]
fn a_row_before_the_center_is_clear_of_the_bar_at_the_trailing_edge() {
    let controller = SliverTableController::new();
    let bar = PinnedHeaderSliver::new(SizedBox::new(400.0, 56.0));
    let group = SliverMainAxisGroup::new((fixed(&controller), bar));
    let end = SliverToBoxAdapter::new().child(SizedBox::new(400.0, 4_000.0));
    let mut t = mounted(CustomScrollView::new((group, end)).center(Some(1)));
    assert_eq!(controller.reveal(500, RevealAlignment::Leading), Ok(()));
    t.pump();
    assert_eq!(top(&mut t, 500), 400.0 - 56.0 - 40.0);
    t.finish();
}

/// A bar in the other column of a group covers none of a table's rows, whichever way they grow.
#[test]
fn a_bar_beside_a_table_covers_none_of_its_rows() {
    for (center, bar_first, shown_at) in [
        (None, false, HEADER),
        (None, true, HEADER),
        (Some(1), false, 360.0),
        (Some(1), true, 360.0),
    ] {
        let controller = SliverTableController::new();
        let bar = PinnedHeaderSliver::new(SizedBox::new(200.0, 56.0));
        let rows = fixed(&controller);
        let beside = if bar_first {
            SliverCrossAxisGroup::new((bar, rows)).boxed()
        } else {
            SliverCrossAxisGroup::new((rows, bar)).boxed()
        };
        let group = SliverMainAxisGroup::new((beside,));
        let end = SliverToBoxAdapter::new().child(SizedBox::new(400.0, 4_000.0));
        let mut t = mounted(CustomScrollView::new((group, end)).center(center));
        assert_eq!(controller.reveal(500, RevealAlignment::Leading), Ok(()));
        t.pump();
        assert_eq!(top(&mut t, 500), shown_at, "{center:?}, {bar_first}");
        t.finish();
    }
}

/// A table goes by the controller that its page has now, and one that lost its own controller
/// before the frame that measures the rows stays where the reveal took it.
#[test]
fn a_reveal_follows_the_controllers_of_the_page_and_of_the_table() {
    let controller = SliverTableController::new();
    let page = |scroll: &ScrollController, is_driven: bool| {
        let rows = table(1_000, RowExtent::content(20.0), by_hundreds);
        let rows = if is_driven {
            rows.controller(controller.clone())
        } else {
            rows
        };
        let view = CustomScrollView::new((rows,)).controller(scroll.clone());
        Constrain::tight(Size::new(400.0, 400.0)).child(view)
    };
    let (first, second) = (ScrollController::new(), ScrollController::new());
    let mut t = Tester::mount(page(&first, true));
    t.pump();
    t.replace_root(page(&second, true));
    t.pump();
    assert_eq!(controller.reveal(500, RevealAlignment::Trailing), Ok(()));
    let sent_to = second.pixels() - second.position().corrected_by_layout();
    assert!(sent_to > 0.0, "the page that is there now moves");
    t.replace_root(page(&second, false));
    for _ in 0..10 {
        t.pump();
    }
    let stands = second.pixels() - second.position().corrected_by_layout();
    assert!(
        (stands - sent_to).abs() < 0.01,
        "{stands} and not {sent_to}"
    );
    t.finish();
}

/// A build of the page between the reveal and the frame that measures the rows leaves the row on
/// its way.
#[test]
fn a_rebuilt_table_still_reaches_its_row() {
    let controller = SliverTableController::new();
    let page = || {
        let rows = table(1_000, RowExtent::content(20.0), by_hundreds);
        let view = CustomScrollView::new((rows.controller(controller.clone()),));
        Constrain::tight(Size::new(400.0, 400.0)).child(view)
    };
    let mut t = Tester::mount(page());
    t.pump();
    // The layout has moved the page by the time of the later ones.
    for row in [500, 300, 700, 100] {
        assert_eq!(controller.reveal(row, RevealAlignment::Trailing), Ok(()));
        for _ in 0..10 {
            t.replace_root(page());
            t.pump();
        }
        let at = top(&mut t, row);
        let expected = 400.0 - by_hundreds(row);
        assert!((at - expected).abs() <= 0.5, "row {row} at {at}");
    }
    t.finish();
}

/// The keyboard stops at the rows of a table that asks for it and has some, and none of these
/// tables is announced as a list.
#[test]
fn only_a_focusable_table_with_rows_is_a_tab_stop() {
    let read = [(true, 10), (true, 0), (false, 10)].map(|(focusable, count)| {
        let after = FocusNode::new();
        let next = Focus::new(SizedBox::new(10.0, 100.0)).focus_node(Rc::clone(&after));
        let rows = table(count, RowExtent::fixed(40.0), |_| 40.0);
        let rows = if focusable {
            rows.focusable(true)
        } else {
            rows
        };
        let page = Column::new((Expanded::new(CustomScrollView::new((rows,))), next));
        let mut t = Tester::mount(Constrain::tight(Size::new(400.0, 500.0)).child(page));
        t.pump();
        t.press_keys(&["Tab"]);
        let lists = t.find_all(&find::role(Role::List).all()).len();
        let read = (after.has_focus(), lists);
        t.finish();
        read
    });
    assert_eq!(read, [(false, 0), (true, 0), (true, 0)]);
}

/// The rows of a focusable table before the center run up the screen, and so do its keys.
#[test]
fn keys_follow_the_rows_of_a_table_that_grows_in_reverse() {
    let rows = SliverTable::new(
        [TrackSize::Flex(1.0)],
        RowExtent::fixed(40.0),
        1_000,
        |row| {
            let name = cell(40.0, &format!("Row {row}"));
            TableRow::new(vec![Focus::new(name).boxed()])
        },
    );
    let end = SliverToBoxAdapter::new().child(SizedBox::new(400.0, 4_000.0));
    let scroll = ScrollController::new();
    let page = CustomScrollView::new((rows.focusable(true), end)).center(Some(1));
    let mut t = mounted(page.anchor(0.5).controller(scroll.clone()));
    t.press_keys(&["Tab"]);
    let keys: [(&str, f64); 6] = [
        ("ArrowUp", 1.0),
        ("End", 999.0),
        ("Home", 0.0),
        ("ArrowUp", 1.0),
        ("ArrowDown", 0.0),
        ("End", 999.0),
    ];
    for (key, row) in keys {
        t.press_keys(&[key]);
        t.wait_settled();
        let at = t.rect(&find::text(format!("Row {row}").as_str())).y;
        assert!(
            (0.0..=360.0).contains(&at),
            "{key} shows row {row}, at {at}"
        );
    }
    assert_eq!(scroll.pixels(), scroll.position().min_scroll_extent());
    t.finish();
}

/// From the edge that the page starts at, whatever way it goes, with room around the table.
#[test]
fn reveal_follows_the_direction_of_the_page() {
    // The place of a row along the page, and whether that is counted from the end.
    type Way = (Axis, bool);
    let ways: [Way; 3] = [
        (Axis::Vertical, true),
        (Axis::Horizontal, false),
        (Axis::Horizontal, true),
    ];
    for (axis, reverse) in ways {
        let controller = SliverTableController::new();
        let rows = SliverTable::new(
            [TrackSize::Flex(1.0)],
            RowExtent::fixed(40.0),
            1_000,
            |at| TableRow::new(vec![Text::new(format!("Row {at}")).boxed()]),
        )
        .controller(controller.clone());
        let page = CustomScrollView::new((SliverPadding::all(24.0).child(rows),));
        let mut t = mounted(page.scroll_direction(axis).reverse(reverse));
        let mut goes = |alignment, expected: f64| {
            assert_eq!(controller.reveal(500, alignment), Ok(()));
            t.pump();
            let cell = t.rect(&find::text("Row 500"));
            // The text stands at the top left of its row.
            let at = match axis {
                Axis::Vertical => cell.y,
                Axis::Horizontal => cell.x,
            };
            assert_eq!(at, expected, "{axis:?}, {reverse}, {alignment:?}");
        };
        let (first, last) = if reverse { (360.0, 0.0) } else { (0.0, 360.0) };
        goes(RevealAlignment::Leading, first);
        goes(RevealAlignment::Trailing, last);
        t.finish();
    }
}

/// A row taller than what the header leaves free starts below the header.
#[test]
fn a_row_too_tall_to_show_is_put_at_its_leading_edge() {
    let controller = SliverTableController::new();
    let rows = table(100, RowExtent::fixed(500.0), |_| 500.0).controller(controller.clone());
    let mut t = mounted(CustomScrollView::new((rows,)));
    for alignment in [
        RevealAlignment::Trailing,
        RevealAlignment::Center,
        RevealAlignment::Nearest,
    ] {
        for row in [80, 50] {
            assert_eq!(controller.reveal(row, alignment), Ok(()));
            t.pump();
            assert_eq!(top(&mut t, row), HEADER, "{row}, {alignment:?}");
        }
    }
    t.finish();
}

/// A page as long as its content shows every row, and has nowhere to go.
#[test]
fn a_page_that_shows_all_its_rows_stays() {
    let controller = SliverTableController::new();
    let rows = table(5, RowExtent::fixed(40.0), |_| 40.0).controller(controller.clone());
    let mut t = mounted(Column::new((
        CustomScrollView::new((rows,)).shrink_wrap(true),
    )));
    for alignment in [RevealAlignment::Leading, RevealAlignment::Trailing] {
        assert_eq!(controller.reveal(4, alignment), Ok(()));
        t.pump();
        assert_eq!(top(&mut t, 4), HEADER + 160.0);
    }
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

    // Nor does the one around the viewport.
    let (still, rows) = (|| ScrollPosition::fixed(0.0), || (fixed(&controller),));
    for inner in [
        Viewport::new(still(), rows()).boxed(),
        ShrinkWrappingViewport::new(still(), rows()).boxed(),
    ] {
        let page = SliverToBoxAdapter::new().child(SizedBox::new(400.0, 1_000.0).child(inner));
        let scroll = ScrollController::new();
        let t = mounted(CustomScrollView::new((page,)).controller(scroll.clone()));
        assert_eq!(
            controller.reveal(500, leading),
            Err(RevealRowError::NotLaidOut)
        );
        assert_eq!(scroll.pixels(), 0.0);
        t.finish();
    }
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
    let mut t = Tester::mount(page(&one, 100));
    t.pump();
    let refused = |row, row_count| Err(RevealRowError::PastTheEnd { row, row_count });
    let leading = RevealAlignment::Leading;
    assert_eq!(one.reveal(100, leading), refused(100, 100), "the first");
    t.replace_root(page(&one, 50));
    t.pump();
    assert_eq!(one.reveal(60, leading), refused(60, 50), "its new count");
    t.replace_root(page(&other, 50));
    t.pump();
    assert_eq!(one.reveal(60, leading), Ok(()), "the one that waited");
    assert_eq!(other.reveal(60, leading), refused(60, 50));
    t.finish();
}

#[test]
fn a_focused_row_outlives_the_band() {
    if crate::common::is_not_for_recomputation(
        "the row builder makes a new focus node at each build",
    ) {
        return;
    }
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
