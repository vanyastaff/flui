//! `ListView::varied_extent` and `SliverVariedExtentList` mounted as an application mounts them:
//! each row is laid out at the extent its delegate answers, the scroll extent of a known count is
//! exact from the first frame, and a jump lands on the row at the offset. The layout is pinned by
//! the `harness_varied_extent_list_*` rows of `flui-objects`.

use std::cell::RefCell;
use std::rc::Rc;

use flui_foundation::geometry::Size;
use flui_objects::RenderSliverVariedExtentList;
use flui_protocol::wire::Role;
use flui_testing::fixture::Constrain;
use flui_testing::scenario::{Tester, find, matcher};
use flui_view::ViewExt;
use flui_widgets::{
    CustomScrollView, ItemExtentDelegate, ItemExtentDimensions, ListView, RawButton, Row,
    ScrollController, ScrollView, SliverVariedExtentList, Text,
};

/// Rows 40 and 60 px high in turn, whatever the window; each index it is asked for is recorded.
#[derive(Debug, Default)]
struct Alternating {
    asked: Rc<RefCell<Vec<usize>>>,
}

impl ItemExtentDelegate for Alternating {
    fn extent(&self, index: usize, _dimensions: &ItemExtentDimensions) -> f64 {
        self.asked.borrow_mut().push(index);
        if index.is_multiple_of(2) { 40.0 } else { 60.0 }
    }

    fn depends_on_dimensions(&self) -> bool {
        false
    }

    fn should_relayout(&self, _old: &dyn ItemExtentDelegate) -> bool {
        false
    }
}

/// Every row the same extent, whatever the window.
#[derive(Debug)]
struct Uniform(f64);

impl ItemExtentDelegate for Uniform {
    fn extent(&self, _index: usize, _dimensions: &ItemExtentDimensions) -> f64 {
        self.0
    }

    fn should_relayout(&self, _old: &dyn ItemExtentDelegate) -> bool {
        false
    }
}

/// The view of row `index`.
fn row(index: usize) -> flui_view::BoxedView {
    Text::new(format!("Row {index}")).boxed()
}

/// A list of 1,000 rows in a 200 × 400 window knows its scroll extent exactly from its first
/// frame, every row asked once, and a jump to the offset of row 500 puts that row at the top and
/// row 501 40 px below it; the jump asks nothing more.
#[test]
fn a_varied_extent_list_view_scrolls_to_an_exact_offset() {
    let controller = ScrollController::new();
    let delegate = Alternating::default();
    let asked = Rc::clone(&delegate.asked);
    let list = ListView::varied_extent(1_000, delegate, |index| Some(row(index)))
        .controller(controller.clone());
    let mut t = Tester::mount(Constrain::tight(Size::new(200.0, 400.0)).child(list));
    t.pump();
    assert_eq!(
        controller.max_scroll_extent(),
        50_000.0 - 400.0,
        "the scroll extent is the sum of every answer"
    );
    assert_eq!(asked.borrow().len(), 1_000, "every row is asked once");

    controller.jump_to(25_000.0).expect("no build is running");
    t.pump();
    assert_eq!(t.rect(&find::text("Row 500")).y, 0.0);
    assert_eq!(t.rect(&find::text("Row 501")).y, 40.0);
    assert_eq!(t.rect(&find::text("Row 500")).height, 40.0);
    assert_eq!(asked.borrow().len(), 1_000, "the jump asks nothing");
    t.finish();
}

/// A `SliverVariedExtentList` in a custom scroll view names its list node, lays each row out at
/// its answer, and a rebuild with a new delegate whose `should_relayout` is false keeps the
/// answers it has, while one of another type replaces them.
#[test]
fn a_sliver_varied_extent_list_keeps_its_answers_across_a_rebuild() {
    let asked = Rc::new(RefCell::new(Vec::new()));
    let view = |asked: &Rc<RefCell<Vec<usize>>>| {
        let delegate = Alternating {
            asked: Rc::clone(asked),
        };
        Constrain::tight(Size::new(200.0, 400.0)).child(CustomScrollView::new((
            SliverVariedExtentList::builder(20, delegate, |index| Some(row(index)))
                .semantics_label("rows"),
        )))
    };
    let mut t = Tester::mount(view(&asked));
    t.pump();
    t.expect(&find::role(Role::List), matcher::name("rows"));
    assert_eq!(t.rect(&find::text("Row 1")).y, 40.0);
    assert_eq!(t.rect(&find::text("Row 2")).y, 100.0);
    assert_eq!(t.rect(&find::text("Row 1")).height, 60.0);
    assert_eq!(asked.borrow().len(), 20, "every row is asked once");
    let geometry = t
        .frame()
        .only::<RenderSliverVariedExtentList>()
        .expect("one varied-extent list")
        .sliver
        .expect("laid out");
    assert_eq!(geometry.scroll_extent, 1_000.0);

    t.replace_root(view(&asked));
    t.pump();
    assert_eq!(asked.borrow().len(), 20, "the rebuild asks nothing again");

    t.replace_root(
        Constrain::tight(Size::new(200.0, 400.0)).child(CustomScrollView::new((
            SliverVariedExtentList::builder(20, Uniform(30.0), |index| Some(row(index))),
        ))),
    );
    t.pump();
    assert_eq!(
        t.rect(&find::text("Row 1")).y,
        30.0,
        "a delegate of another type replaces the answers"
    );
    t.finish();
}

/// A count only the builder knows is probed to a finite count in the list's first build: a builder
/// that ends after 30 rows gives a list of 30 within the eager limit, so every row is asked once in
/// the first frame and the scroll extent is exactly their sum.
#[test]
fn a_sliver_varied_extent_list_of_unknown_count_finds_its_end() {
    let asked = Rc::new(RefCell::new(Vec::new()));
    let mut t = Tester::mount(Constrain::tight(Size::new(200.0, 400.0)).child(
        CustomScrollView::new((SliverVariedExtentList::builder(
            flui_view::element::ItemCount::Unknown,
            Alternating {
                asked: Rc::clone(&asked),
            },
            |index| (index < 30).then(|| row(index)),
        ),)),
    ));
    t.pump();
    let mut every = asked.borrow().clone();
    every.sort_unstable();
    assert_eq!(every, (0..30).collect::<Vec<usize>>(), "every row, once");
    let list = t
        .frame()
        .only::<RenderSliverVariedExtentList>()
        .expect("one varied-extent list");
    assert_eq!(list.sliver.expect("laid out").scroll_extent, 1_500.0);
    t.finish();
}

/// A focusable varied-extent list reaches its last row with End: the list jumps to the offset
/// its sliver's index holds for that row, 60 px a row, which builds it, and focuses it.
#[test]
fn a_focusable_varied_extent_list_view_reaches_its_last_row() {
    let list = ListView::varied_extent(1_000, Uniform(60.0), |index| {
        Some(
            RawButton::new(Text::new(format!("Row {index}")))
                .on_pressed(|_ctx| {})
                .boxed(),
        )
    })
    .focusable(true);
    let mut t = Tester::mount(Constrain::tight(Size::new(200.0, 400.0)).child(list));
    t.pump();
    t.press_keys(&["Tab"]);
    t.expect(&find::button("Row 0"), matcher::focused());
    t.press_keys(&["End"]);
    t.expect(&find::button("Row 999"), matcher::focused());
    t.finish();
}

/// Rows a quarter of the list's width high.
#[derive(Debug)]
struct QuarterOfWidth;

impl ItemExtentDelegate for QuarterOfWidth {
    fn extent(&self, _index: usize, dimensions: &ItemExtentDimensions) -> f64 {
        dimensions.cross_axis_extent / 4.0
    }

    fn should_relayout(&self, _old: &dyn ItemExtentDelegate) -> bool {
        false
    }
}

/// One focusable varied-extent list value mounted twice, 400 and 200 px wide, so its rows are
/// 100 and 50 px high: the wider mount reaches its last row with End at the offset its own
/// sliver's index holds, not the narrower mount's 49,950 px, where row 999 is not built.
#[test]
fn a_focusable_varied_extent_list_mounted_twice_reaches_a_row_by_its_own_index() {
    let list = ListView::varied_extent(1_000, QuarterOfWidth, |index| {
        Some(
            RawButton::new(Text::new(format!("Row {index}")))
                .on_pressed(|_ctx| {})
                .boxed(),
        )
    })
    .focusable(true);
    let mut t = Tester::mount(Row::new((
        Constrain::tight(Size::new(400.0, 400.0)).child(list.clone()),
        Constrain::tight(Size::new(200.0, 400.0)).child(list),
    )));
    t.pump();
    t.press_keys(&["Tab"]);
    t.expect(&find::button("Row 0").all().first(), matcher::focused());
    t.press_keys(&["End"]);
    t.expect(&find::button("Row 999"), matcher::focused());
    t.finish();
}

/// A `SliverVariedExtentList` wrapped in `FocusableSliver` inside a
/// `CustomScrollView` is one Tab stop whose arrow keys and End reach unbuilt
/// rows through the scroll view.
#[test]
fn a_focusable_varied_extent_sliver_in_a_custom_scroll_view_reaches_its_last_row() {
    use flui_widgets::{Column, CustomScrollView, FocusableSliver, SizedBox, SliverToBoxAdapter};

    let sliver = SliverVariedExtentList::builder(1_000, QuarterOfWidth, |index| {
        Some(
            RawButton::new(Text::new(format!("Row {index}")))
                .on_pressed(|_ctx| {})
                .boxed(),
        )
    });
    let view = Column::new((
        SizedBox::new(400.0, 200.0).child(CustomScrollView::new((
            SliverToBoxAdapter::new().child(RawButton::new(Text::new("Header")).on_pressed(|_| {})),
            FocusableSliver::new(sliver),
        ))),
        RawButton::new(Text::new("After")).on_pressed(|_| {}),
    ));
    let mut t = Tester::mount(Constrain::tight(Size::new(400.0, 300.0)).child(view));
    t.pump();

    t.press_keys(&["Tab"]);
    t.expect(&find::button("Header"), matcher::focused());
    t.press_keys(&["Tab"]);
    t.expect(&find::button("Row 0"), matcher::focused());
    t.press_keys(&["ArrowDown"]);
    t.expect(&find::button("Row 1"), matcher::focused());
    t.press_keys(&["End"]);
    t.expect(&find::button("Row 999"), matcher::focused());
    t.press_keys(&["Tab"]);
    t.expect(&find::button("After"), matcher::focused());
    t.finish();
}
