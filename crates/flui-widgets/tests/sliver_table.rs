//! `SliverTable` in a page: the columns of its rows line up, close once a window of rows measured
//! them, and stay where they are after that (ADR-0538).

use std::cell::{Cell, RefCell};
use std::num::NonZeroU32;
use std::rc::Rc;

use flui_foundation::geometry::Size;
use flui_objects::{RenderTable, TrackSize};
use flui_painting::styling::{
    BorderRadius, BorderRadiusExt as _, BorderSide, BorderStyle, Color, TableBorder,
};
use flui_platform::SystemPreferences;
use flui_testing::fixture::Constrain;
use flui_testing::scenario::{Tester, find};
use flui_view::prelude::*;
use flui_view::{RebuildHandle, RebuildReason};
use flui_widgets::{
    CustomScrollView, RowExtent, ScrollController, ScrollView, SizedBox, SliverTable,
    SliverToBoxAdapter, TableRow, Text,
};

const CONTENT: TrackSize = TrackSize::Intrinsic { flex: None };

/// What a page shows, changed by a test between two frames.
struct Page {
    /// The width of the first cell of each row, by the row's name.
    rows: RefCell<Vec<(u32, f64)>>,
    header: Cell<f64>,
    extent: RowExtent,
    /// The height of what stands before the table.
    above: f64,
    measured_by: Cell<u32>,
    built: RefCell<Vec<u32>>,
    rebuild: RefCell<Option<RebuildHandle>>,
}

impl Page {
    fn of(rows: impl IntoIterator<Item = (u32, f64)>) -> Self {
        Self {
            rows: RefCell::new(rows.into_iter().collect()),
            header: Cell::new(20.0),
            extent: RowExtent::fixed(40.0),
            above: 0.0,
            measured_by: Cell::new(0),
            built: RefCell::default(),
            rebuild: RefCell::default(),
        }
    }

    /// `count` rows whose first cells are 30 wide.
    fn long(count: u32) -> Self {
        Self::of((0..count).map(|name| (name, 30.0)))
    }

    fn change(&self) {
        let rebuild = self.rebuild.borrow();
        rebuild
            .as_ref()
            .expect("the page is built")
            .schedule(RebuildReason::StateChange);
    }
}

/// A cell `width` wide, and then the text the test finds the second column by.
fn cells(width: f64, name: &str) -> TableRow {
    TableRow::new(vec![
        SizedBox::new(width, 10.0).boxed(),
        Text::new(name).boxed(),
    ])
}

#[derive(Clone, StatefulView)]
struct Shown {
    page: Rc<Page>,
    controller: ScrollController,
}

struct ShownState;

impl StatefulView for Shown {
    type State = ShownState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> ShownState {
        self.page.rebuild.replace(Some(ctx.rebuild_handle()));
        ShownState
    }
}

impl ViewState<Shown> for ShownState {
    fn build(&self, view: &Shown, _ctx: &dyn BuildContext) -> impl IntoView {
        let page = Rc::clone(&view.page);
        let rows = page.rows.borrow().clone();
        let table = SliverTable::new([CONTENT, TrackSize::Flex(1.0)], page.extent, rows.len(), {
            let page = Rc::clone(&page);
            move |index| {
                let (name, width) = rows[index];
                page.built.borrow_mut().push(name);
                cells(width, &format!("Row {name}"))
            }
        })
        .header(cells(page.header.get(), "Header"))
        .measured_by(page.measured_by.get());
        CustomScrollView::new((
            SliverToBoxAdapter::new().child(SizedBox::new(10.0, page.above)),
            table,
        ))
        .controller(view.controller.clone())
    }
}

/// A 400 by 400 window over `page`, after its first frames.
fn shown(page: Page) -> (Tester, Rc<Page>, ScrollController) {
    let page = Rc::new(page);
    let controller = ScrollController::new();
    let view = Shown {
        page: Rc::clone(&page),
        controller: controller.clone(),
    };
    let mut t = Tester::mount(Constrain::tight(Size::new(400.0, 400.0)).child(view));
    t.pump();
    (t, page, controller)
}

/// Where the second column of a row starts.
fn column(t: &mut Tester, name: &str) -> f64 {
    t.rect(&find::text(name)).x
}

#[test]
fn columns_agree_in_the_first_frame_and_after_a_scroll() {
    let (mut t, page, controller) = shown(Page::of(
        (0..1_000).map(|name| (name, if name == 3 { 90.0 } else { 30.0 })),
    ));
    for name in ["Header", "Row 0", "Row 3", "Row 8"] {
        assert_eq!(column(&mut t, name), 90.0, "{name}");
    }
    assert!(page.built.borrow().len() < 40, "a window of rows is built");

    controller.jump_to(20_000.0).expect("no build is running");
    t.pump();
    assert_eq!(column(&mut t, "Row 501"), 90.0);
    let header = t.rect(&find::text("Header"));
    assert_eq!((header.x, header.y), (90.0, 0.0), "the header stays");
    t.finish();
}

#[test]
fn a_later_wider_row_does_not_widen_its_column() {
    let (mut t, page, controller) = shown(Page::long(1_000));
    page.rows.borrow_mut()[500].1 = 200.0;
    controller.jump_to(20_000.0).expect("no build is running");
    page.change();
    t.pump();
    assert_eq!(column(&mut t, "Row 500"), 30.0);
    assert_eq!(column(&mut t, "Header"), 30.0);
    t.finish();
}

#[test]
fn a_sort_or_a_filter_moves_no_column() {
    let (mut t, page, _) = shown(Page::of(
        (0..100).map(|name| (name, f64::from(name) + 10.0)),
    ));
    let measured = column(&mut t, "Row 0");
    assert!(measured < 60.0, "the first window measured: {measured}");
    page.rows.borrow_mut().reverse();
    page.change();
    t.pump();
    assert_eq!(column(&mut t, "Row 99"), measured, "sorted");
    page.rows.borrow_mut().retain(|(name, _)| *name == 1);
    page.change();
    t.pump();
    assert_eq!(column(&mut t, "Row 1"), measured, "filtered");

    page.measured_by.set(1);
    page.change();
    t.pump();
    assert_eq!(column(&mut t, "Row 1"), 20.0, "measured as other data");
    t.finish();
}

/// While the columns are open, a row that arrives widens them for every row in one frame.
#[test]
fn rows_that_arrive_later_are_measured() {
    let (mut t, page, _) = shown(Page::long(0));
    assert_eq!(column(&mut t, "Header"), 20.0);
    page.rows
        .replace((0..100).map(|name| (name, 70.0)).collect());
    page.change();
    t.pump();
    assert_eq!(column(&mut t, "Header"), 70.0);
    assert_eq!(column(&mut t, "Row 0"), 70.0);
    page.header.set(120.0);
    page.change();
    t.pump();
    assert_eq!(column(&mut t, "Row 0"), 70.0, "the window closed them");
    t.finish();
}

#[test]
fn a_table_that_opens_below_the_window_closes_after_its_first_window() {
    let mut page = Page::long(100);
    page.above = 3_000.0;
    page.rows.borrow_mut()[30].1 = 60.0;
    page.rows.borrow_mut()[99].1 = 90.0;
    let (mut t, page, controller) = shown(page);
    // A lazy list lays its first row out wherever it stands.
    assert_eq!(*page.built.borrow(), [0], "nothing of it is near");

    // One row at the bottom edge, and those of the cache beyond it.
    controller.jump_to(2_670.0).expect("no build is running");
    t.pump();
    assert_eq!(column(&mut t, "Row 0"), 30.0);
    controller.jump_to(4_100.0).expect("no build is running");
    t.pump();
    assert_eq!(column(&mut t, "Row 30"), 60.0, "still open");
    controller.jump_to(6_600.0).expect("no build is running");
    t.pump();
    assert_eq!(column(&mut t, "Row 99"), 60.0, "a window closed them");
    t.finish();
}

/// The header cell grows in a page whose only row does not fill the window yet.
#[test]
fn while_open_a_header_cell_that_grows_moves_every_row_in_the_same_frame() {
    let mut page = Page::long(100);
    page.above = 330.0;
    let (mut t, page, _) = shown(page);
    assert_eq!(column(&mut t, "Row 0"), 30.0);
    page.header.set(120.0);
    page.change();
    t.pump();
    assert_eq!(column(&mut t, "Header"), 120.0);
    assert_eq!(column(&mut t, "Row 0"), 120.0);
    t.finish();
}

#[test]
fn a_row_is_built_once_by_a_frame_that_shows_it() {
    let (t, page, _) = shown(Page::of((0..100).map(|name| (name, f64::from(name)))));
    let mut built = page.built.borrow().clone();
    let count = built.len();
    built.sort_unstable();
    built.dedup();
    assert_eq!(built.len(), count, "{:?}", page.built);
    t.finish();
}

/// Content rows stand one under the other, each as tall as its tallest cell.
#[test]
fn a_content_row_is_as_tall_as_its_tallest_cell() {
    let tall = |height: f64| SizedBox::new(10.0, height).boxed();
    let table = SliverTable::new(
        [CONTENT, CONTENT],
        RowExtent::content(40.0),
        50,
        move |index| {
            let height = if index % 2 == 0 { 30.0 } else { 70.0 };
            TableRow::new(vec![
                tall(height),
                Text::new(format!("Row {index}")).boxed(),
            ])
        },
    );
    let mut t = Tester::mount(
        Constrain::tight(Size::new(400.0, 400.0)).child(CustomScrollView::new((table,))),
    );
    t.pump();
    let tops = [0, 1, 2, 3].map(|row| t.rect(&find::text(format!("Row {row}").as_str())).y);
    assert_eq!(tops, [0.0, 30.0, 100.0, 130.0]);
    t.finish();
}

#[test]
fn a_resize_builds_no_row() {
    let page = Rc::new(Page::long(1_000));
    let view = Shown {
        page: Rc::clone(&page),
        controller: ScrollController::new(),
    };
    let mut t = Tester::mount(view);
    t.pump();
    page.built.borrow_mut().clear();
    t.resize(500, 400, NonZeroU32::MIN);
    assert_eq!(*page.built.borrow(), Vec::<u32>::new());
    t.finish();
}

/// A larger text size measures the columns of a table that closed them again.
#[test]
fn another_text_size_measures_the_columns_again() {
    let row = |index: usize| {
        TableRow::new(vec![
            Text::new("Some words").boxed(),
            Text::new(format!("Row {index}")).boxed(),
        ])
    };
    let table = SliverTable::new(
        [CONTENT, TrackSize::Flex(1.0)],
        RowExtent::fixed(40.0),
        100,
        row,
    );
    let mut t = Tester::mount(
        Constrain::tight(Size::new(400.0, 400.0)).child(CustomScrollView::new((table,))),
    );
    t.pump();
    let normal = column(&mut t, "Row 0");
    for scale in [2.0, 0.5] {
        let preferences = SystemPreferences::default().with_text_scale(scale);
        t.platform()
            .set_system_preferences(preferences.expect("a valid scale"));
        t.pump();
        let scaled = column(&mut t, "Row 0");
        assert!(
            (scaled - normal * scale).abs() < 1.0,
            "{normal} at {scale} is {scaled}"
        );
    }
    t.finish();
}

fn line(width: f64) -> BorderSide {
    BorderSide::new(Color::BLACK, width, BorderStyle::Solid)
}

/// The sides of the outer border each row draws, by width: top, bottom, left, right, and the
/// radius of its top and bottom corners.
fn borders(header: bool, rows: usize) -> Vec<[f64; 6]> {
    let border = TableBorder::new(
        line(1.0),
        line(2.0),
        line(3.0),
        line(4.0),
        line(5.0),
        line(6.0),
    )
    .with_border_radius(BorderRadius::circular(8.0));
    let row = || TableRow::new(vec![SizedBox::new(10.0, 10.0).boxed()]);
    let mut table = SliverTable::new(
        [TrackSize::Flex(1.0)],
        RowExtent::fixed(40.0),
        rows,
        move |_| row(),
    )
    .border(border);
    if header {
        table = table.header(row());
    }
    let mut t = Tester::mount(
        Constrain::tight(Size::new(400.0, 400.0)).child(CustomScrollView::new((table,))),
    );
    t.pump();
    let drawn = t.frame().read_all::<RenderTable, _>(|table| {
        let border = table.border().expect("each row has a border");
        [
            border.top.width,
            border.bottom.width,
            border.left.width,
            border.right.width,
            border.border_radius.top_left.x,
            border.border_radius.bottom_right.x,
        ]
    });
    t.finish();
    drawn.into_iter().map(|(_, sides)| sides).collect()
}

/// Each line of the table's border is one row's, and the line under the header is the header's.
#[test]
fn a_border_is_drawn_once_around_and_between_the_rows() {
    let none = BorderSide::NONE.width;
    assert_eq!(
        borders(true, 3),
        [
            [1.0, 5.0, 4.0, 2.0, 8.0, 0.0],
            [none, none, 4.0, 2.0, 0.0, 0.0],
            [5.0, none, 4.0, 2.0, 0.0, 0.0],
            [5.0, 3.0, 4.0, 2.0, 0.0, 8.0],
        ]
    );
    assert_eq!(
        borders(false, 2),
        [
            [1.0, none, 4.0, 2.0, 8.0, 0.0],
            [5.0, 3.0, 4.0, 2.0, 0.0, 8.0],
        ]
    );
    assert_eq!(borders(true, 0), [[1.0, 3.0, 4.0, 2.0, 8.0, 8.0]]);
}

/// The rows fail their layout, and the frame is shown without them.
#[test]
fn an_extent_no_row_can_have_shows_no_row() {
    for extent in [
        RowExtent::fixed(0.0),
        RowExtent::fixed(f64::NAN),
        RowExtent::content(-1.0),
        RowExtent::content(f64::INFINITY),
    ] {
        let table = SliverTable::new([CONTENT], extent, 3, |_| {
            TableRow::new(vec![SizedBox::new(10.0, 10.0).boxed()])
        });
        let mut t = Tester::mount(CustomScrollView::new((table,)));
        t.pump();
        let rows = t.frame().render_all::<RenderTable>().len();
        assert_eq!(rows, 0, "{extent:?}");
        t.finish();
    }
}
