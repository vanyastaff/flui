//! `SliverTable` in a page: the columns of its rows line up, close once a window of rows measured
//! them, and stay where they are after that (ADR-0538).

use std::any::Any;
use std::cell::{Cell, RefCell};
use std::num::NonZeroU32;
use std::rc::Rc;

use flui_foundation::geometry::Size;
use flui_foundation::inspect::{Fields, Inspect};
use flui_foundation::{Leaf, TextDirection, ValueKey};
use flui_interaction::focus::FocusNode;
use flui_interaction::pointer::HitTestBehavior;
use flui_objects::{RenderTable, TrackSize};
use flui_painting::DrawOp;
use flui_painting::styling::{
    BorderRadius, BorderRadiusExt as _, BorderSide, BorderStyle, BoxDecoration, Color, TableBorder,
};
use flui_painting::typography::{Hyphens, TextBaseline, TextOverflow, TextStyle};
use flui_platform::{Locale, SystemPreferences};
use flui_protocol::geometry::LogicalPoint;
use flui_rendering::context::{BoxIntrinsicsContext, BoxLayoutContext};
use flui_rendering::layout::Mounted;
use flui_rendering::parent_data::{BoxParentData, TableCellVerticalAlignment};
use flui_rendering::protocol::BoxProtocol;
use flui_rendering::traits::RenderBox;
use flui_rendering::{RenderError, RenderResult, RenderUpdateImpact};
use flui_testing::a11y::{A11yNode, A11yTree, Role};
use flui_testing::fixture::Constrain;
use flui_testing::scenario::gesture::tap_at;
use flui_testing::scenario::{Tester, find};
use flui_testing::widgets::{LaidOut, lay_out, tight};
use flui_view::environment::{MediaQuery, MediaQueryData};
use flui_view::prelude::*;
use flui_view::{RebuildHandle, RebuildReason, RenderObjectContext, RenderView, impl_render_view};
use flui_widgets::{
    BoxedLocalizationsDelegate, ColoredBox, CustomScrollView, DefaultTextBreaks, DefaultTextLimits,
    DefaultTextStyle, DefaultWidgetsLocalizationsDelegate, Directionality, Focus, GestureDetector,
    Localizations, Padding, RowExtent, ScrollController, ScrollView, SizedBox, SliverSemantics,
    SliverTable, SliverToBoxAdapter, TableCell, TableRow, Text,
};

const CONTENT: TrackSize = TrackSize::Intrinsic { flex: None };

/// Something a test adds to the table before it is shown.
type ChangeTable = Box<dyn Fn(SliverTable) -> SliverTable>;

/// A change of the page by its name, and whether it measures the columns again.
type Change = (&'static str, fn(&Page), bool);

/// What a page shows, changed by a test between two frames.
struct Page {
    /// The width of the first cell of each row, by the row's name.
    rows: RefCell<Vec<(u32, f64)>>,
    header: Cell<f64>,
    /// The share of the second column.
    second: Cell<f64>,
    font_size: Cell<f64>,
    overflow: Cell<TextOverflow>,
    hyphens: Cell<Hyphens>,
    max_lines: Cell<u32>,
    /// What the user adds to the weight of every text.
    weight: Cell<i32>,
    locale: Cell<&'static str>,
    direction: Cell<TextDirection>,
    /// What a test does to the table before it is shown.
    given: RefCell<Option<ChangeTable>>,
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
            second: Cell::new(1.0),
            font_size: Cell::new(14.0),
            overflow: Cell::new(TextOverflow::Visible),
            hyphens: Cell::new(Hyphens::Manual),
            max_lines: Cell::new(0),
            weight: Cell::new(0),
            locale: Cell::new("en"),
            direction: Cell::new(TextDirection::Ltr),
            given: RefCell::default(),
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
        let table = SliverTable::new(
            [CONTENT, TrackSize::Flex(page.second.get())],
            page.extent,
            rows.len(),
            {
                let page = Rc::clone(&page);
                move |index| {
                    let (name, width) = rows[index];
                    page.built.borrow_mut().push(name);
                    cells(width, &format!("Row {name}"))
                }
            },
        )
        .header(cells(page.header.get(), "Header"))
        .measured_by(page.measured_by.get());
        let table = match &*page.given.borrow() {
            Some(change) => change(table),
            None => table,
        };
        let scroll = CustomScrollView::new((
            SliverToBoxAdapter::new().child(SizedBox::new(10.0, page.above)),
            table,
        ))
        .controller(view.controller.clone());
        let locale = Locale::try_new(page.locale.get(), None::<&str>).expect("a language");
        let media = MediaQueryData {
            font_weight_adjustment: page.weight.get(),
            ..MediaQueryData::default()
        };
        let style = TextStyle::new().with_font_size(page.font_size.get());
        Localizations::new(
            locale,
            vec![BoxedLocalizationsDelegate::new(
                DefaultWidgetsLocalizationsDelegate,
            )],
            Directionality::new(
                page.direction.get(),
                MediaQuery::new(
                    media,
                    DefaultTextStyle::new(
                        style,
                        DefaultTextLimits::new(
                            page.max_lines.get(),
                            page.overflow.get(),
                            DefaultTextBreaks::new(scroll).hyphens(page.hyphens.get()),
                        ),
                    ),
                ),
            ),
        )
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

/// What a border of black outer sides and blue lines inside draws around each row, in tree order:
/// the widths of the outer sides (top, bottom, left, right) and the radii of the corners (top left, top
/// right, bottom left, bottom right); and where each blue line is in the table.
fn borders(header: bool, rows: usize) -> (Vec<[f64; 8]>, Vec<f64>) {
    let inside = BorderSide::new(Color::BLUE, 1.0, BorderStyle::Solid);
    let border = TableBorder::new(line(1.0), line(2.0), line(3.0), line(4.0), inside, inside)
        .with_border_radius(BorderRadius::circular(8.0));
    let row = || TableRow::new(vec![SizedBox::new(10.0, 10.0).boxed()]);
    let extent = RowExtent::fixed(40.0);
    let mut table =
        SliverTable::new([TrackSize::Flex(1.0)], extent, rows, move |_| row()).border(border);
    if header {
        table = table.header(TableRow::new(vec![SizedBox::new(10.0, 24.0).boxed()]));
    }
    let mut t = Tester::mount(
        Constrain::tight(Size::new(400.0, 400.0)).child(CustomScrollView::new((table,))),
    );
    t.pump();
    let outer = t.frame().read_all::<Mounted<RenderTable>, _>(|table| {
        let border = table
            .configuration()
            .border()
            .expect("each row has a border");
        [
            border.top.width,
            border.bottom.width,
            border.left.width,
            border.right.width,
            border.border_radius.top_left.x,
            border.border_radius.top_right.x,
            border.border_radius.bottom_left.x,
            border.border_radius.bottom_right.x,
        ]
    });
    let mut lines = Vec::new();
    for command in &t.frame().draw_list() {
        match &command.op {
            DrawOp::Line { p1, p2, paint } => {
                assert_eq!(paint.color, Color::BLUE);
                // Between the inner edges of the left and the right side.
                assert_eq!((p1.x, p2.x, p1.y), (4.0, 398.0, p2.y));
                lines.push(command.transform.transform_point(p1.x, p1.y).1);
            }
            DrawOp::Rect { paint, .. } | DrawOp::DRRect { paint, .. } => {
                assert_eq!(paint.color, Color::BLACK, "a line inside is no outer side");
            }
            _ => {}
        }
    }
    t.finish();
    (outer.into_iter().map(|(_, sides)| sides).collect(), lines)
}

/// Each line of the table's border is one row's, and the line under the header is the header's.
#[test]
fn a_border_is_drawn_once_around_and_between_the_rows() {
    let none = BorderSide::NONE.width;
    let (outer, mut lines) = borders(true, 3);
    assert_eq!(
        outer,
        [
            [1.0, none, 4.0, 2.0, 8.0, 8.0, 0.0, 0.0],
            [none, none, 4.0, 2.0, 0.0, 0.0, 0.0, 0.0],
            [none, none, 4.0, 2.0, 0.0, 0.0, 0.0, 0.0],
            [none, 3.0, 4.0, 2.0, 0.0, 0.0, 8.0, 8.0],
        ]
    );
    lines.sort_by(f64::total_cmp);
    assert_eq!(
        lines,
        [24.0, 64.0, 104.0],
        "one under the header, and one under each row but the last"
    );
    let (outer, lines) = borders(false, 2);
    assert_eq!(
        outer,
        [
            [1.0, none, 4.0, 2.0, 8.0, 8.0, 0.0, 0.0],
            [none, 3.0, 4.0, 2.0, 0.0, 0.0, 8.0, 8.0],
        ]
    );
    assert_eq!(lines, [40.0]);
    assert_eq!(
        borders(true, 0),
        (vec![[1.0, 3.0, 4.0, 2.0, 8.0, 8.0, 8.0, 8.0]], vec![])
    );
}

/// `TableBorder::border_radius` rounds the first and the last row whatever the colours of the sides.
#[test]
fn a_border_of_two_colors_is_round_at_the_ends_of_the_table() {
    let red = BorderSide::new(Color::RED, 1.0, BorderStyle::Solid);
    for (top, right) in [(red, line(1.0)), (line(1.0), red)] {
        let border = TableBorder::new(top, right, line(1.0), line(1.0), red, red)
            .with_border_radius(BorderRadius::circular(8.0));
        let extent = RowExtent::fixed(40.0);
        let table = SliverTable::new([TrackSize::Flex(1.0)], extent, 2, |_| {
            TableRow::new(vec![SizedBox::new(10.0, 10.0).boxed()])
        });
        let mut t = Tester::mount(CustomScrollView::new((table.border(border),)));
        t.pump();
        let radii = t.frame().read_all::<Mounted<RenderTable>, _>(|table| {
            let radius = table
                .configuration()
                .border()
                .expect("each row has a border")
                .border_radius;
            (radius.top_left.x, radius.bottom_right.x)
        });
        let radii: Vec<_> = radii.into_iter().map(|(_, radii)| radii).collect();
        assert_eq!(radii, [(8.0, 0.0), (0.0, 8.0)]);
        t.finish();
    }
}

/// A tap beside the cells of the header does not go through it to the row under it.
#[test]
fn a_tap_on_the_header_reaches_no_row_under_it() {
    let tapped = Rc::new(RefCell::new(Vec::new()));
    let controller = ScrollController::new();
    let rows = Rc::clone(&tapped);
    let table = SliverTable::new([TrackSize::Flex(1.0)], RowExtent::fixed(40.0), 100, {
        move |index| {
            let rows = Rc::clone(&rows);
            TableRow::new(vec![
                GestureDetector::new()
                    .behavior(HitTestBehavior::Opaque)
                    .on_tap(move |_| rows.borrow_mut().push(index))
                    .child(SizedBox::new(400.0, 40.0).child(Text::new(format!("Row {index}"))))
                    .boxed(),
            ])
        }
    })
    .header(TableRow::new(vec![
        Padding::symmetric(20.0, 20.0)
            .child(SizedBox::new(10.0, 10.0))
            .boxed(),
    ]));
    let view = CustomScrollView::new((table,)).controller(controller.clone());
    let mut t = Tester::mount(Constrain::tight(Size::new(400.0, 400.0)).child(view));
    t.pump();
    controller.jump_to(400.0).expect("no build is running");
    t.pump();
    t.perform(&tap_at(LogicalPoint::new(200.0, 5.0)));
    assert_eq!(*tapped.borrow(), Vec::<usize>::new());
    t.perform(&tap_at(LogicalPoint::new(200.0, 55.0)));
    assert_eq!(tapped.borrow().len(), 1, "the row below the header");
    t.expect_finding(
        flui_protocol::audit::AuditRule::NoKeyboard,
        "its detector stands alone, with no focus of its own",
    );
    t.finish();
}

/// `measured_by` whose value panics as it is replaced: the columns measured after it close.
#[test]
fn a_replaced_value_that_panics_leaves_no_column_open() {
    struct Failing(u32);
    impl PartialEq for Failing {
        fn eq(&self, other: &Self) -> bool {
            self.0 == other.0
        }
    }
    impl Drop for Failing {
        fn drop(&mut self) {
            assert!(self.0 != 0, "the first value fails to go");
        }
    }

    let page = Rc::new(Page::long(100));
    let mut t = Tester::mount(Constrain::tight(Size::new(400.0, 400.0)).child(Shown {
        page: Rc::clone(&page),
        controller: ScrollController::new(),
    }));
    page.given
        .replace(Some(Box::new(|table| table.measured_by(Failing(0)))));
    page.change();
    t.pump();
    page.given
        .replace(Some(Box::new(|table| table.measured_by(Failing(1)))));
    page.change();
    // The frame contains the panic.
    t.pump();
    for _ in 0..2 {
        page.change();
        t.pump();
    }
    page.header.set(120.0);
    page.change();
    t.pump();
    assert_eq!(column(&mut t, "Row 0"), 30.0, "the columns closed");
    t.finish();
}

/// Each value the cells are laid out by opens the columns again, and nothing else does.
#[test]
fn what_the_cells_are_laid_out_by_measures_them_again() {
    let changes: [Change; 9] = [
        ("nothing", |_| {}, false),
        ("the line limit", |page| page.max_lines.set(1), false),
        ("the text style", |page| page.font_size.set(20.0), true),
        (
            "the text overflow",
            |page| page.overflow.set(TextOverflow::Ellipsis),
            true,
        ),
        ("the hyphens", |page| page.hyphens.set(Hyphens::Auto), true),
        ("the text weight", |page| page.weight.set(300), true),
        ("the locale", |page| page.locale.set("de"), true),
        (
            "the text direction",
            |page| page.direction.set(TextDirection::Rtl),
            true,
        ),
        ("the columns", |page| page.second.set(2.0), true),
    ];
    for (what, change, measured) in changes {
        let (mut t, page, _) = shown(Page::long(100));
        change(&page);
        page.header.set(120.0);
        page.change();
        t.pump();
        let header = t.rect(&find::text("Header"));
        let width = match page.direction.get() {
            TextDirection::Ltr => header.x,
            TextDirection::Rtl => 400.0 - header.x - header.width,
        };
        assert_eq!(width, if measured { 120.0 } else { 30.0 }, "{what}");
        t.finish();
    }
}

/// A table with no column of its content reads nothing of what the cells are laid out by.
#[test]
fn a_table_of_no_content_column_is_not_rebuilt_by_a_text_size() {
    let built = Rc::new(Cell::new(0));
    let count = Rc::clone(&built);
    let columns = [
        TrackSize::max(TrackSize::Fixed(40.0), TrackSize::Fraction(0.1)),
        TrackSize::Flex(1.0),
    ];
    let table = SliverTable::new(columns, RowExtent::fixed(40.0), 100, move |index| {
        count.set(count.get() + 1);
        cells(30.0, &format!("Row {index}"))
    });
    let mut t = Tester::mount(CustomScrollView::new((table,)));
    t.pump();
    let before = built.replace(0);
    assert!(before > 0);
    let preferences = SystemPreferences::default().with_text_scale(2.0);
    t.platform()
        .set_system_preferences(preferences.expect("a valid scale"));
    t.pump();
    assert_eq!(built.get(), 0);
    t.finish();
}

#[test]
fn cells_align_by_the_baseline_that_the_table_names() {
    let table = SliverTable::new(
        [TrackSize::Flex(1.0), TrackSize::Flex(1.0)],
        RowExtent::fixed(80.0),
        3,
        |index| {
            let sized = |size: f64| TextStyle::new().with_font_size(size);
            TableRow::new(vec![
                Text::new(format!("Large {index}"))
                    .style(sized(40.0))
                    .boxed(),
                Text::new(format!("Small {index}"))
                    .style(sized(10.0))
                    .boxed(),
            ])
        },
    )
    .vertical_alignment(TableCellVerticalAlignment::Baseline)
    .text_baseline(TextBaseline::Alphabetic);
    let mut t = Tester::mount(CustomScrollView::new((table,)));
    t.pump();
    let (large, small) = (
        t.rect(&find::text("Large 1")).y,
        t.rect(&find::text("Small 1")).y,
    );
    assert!(small > large + 10.0, "{small} under {large}");
    t.finish();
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
        let rows = t.frame().render_all::<Mounted<RenderTable>>().len();
        assert_eq!(rows, 0, "{extent:?}");
        t.finish();
    }
}

/// A table that shows all its rows closes its columns, though they do not fill the window.
#[test]
fn a_table_shorter_than_the_window_closes_its_columns() {
    let (mut t, page, _) = shown(Page::long(3));
    page.rows.borrow_mut()[1].1 = 200.0;
    page.change();
    t.pump();
    assert_eq!(column(&mut t, "Row 1"), 30.0);
    t.finish();
}

/// A table that names no version of its data keeps the columns it measured, and one that starts to
/// name it measures them again.
#[test]
fn a_rebuild_measures_nothing_again_without_a_version_of_the_data() {
    let page = Page::long(100);
    let width = Rc::new(Cell::new(30.0));
    let versioned = Rc::new(Cell::new(false));
    let (row_width, is_versioned) = (Rc::clone(&width), Rc::clone(&versioned));
    page.given.replace(Some(Box::new(move |_| {
        let width = Rc::clone(&row_width);
        let columns = [CONTENT, TrackSize::Flex(1.0)];
        let table = SliverTable::new(columns, RowExtent::fixed(40.0), 100, move |index| {
            cells(width.get(), &format!("Row {index}"))
        });
        if is_versioned.get() {
            table.measured_by(1)
        } else {
            table
        }
    })));
    let (mut t, page, _) = shown(page);
    width.set(90.0);
    page.change();
    t.pump();
    assert_eq!(column(&mut t, "Row 0"), 30.0);
    versioned.set(true);
    page.change();
    t.pump();
    assert_eq!(column(&mut t, "Row 0"), 90.0);
    t.finish();
}

/// The decoration of a row fills the height the row is given, and not that of its cells.
#[test]
fn a_decoration_fills_the_row() {
    let table = SliverTable::new([TrackSize::Flex(1.0)], RowExtent::fixed(40.0), 2, |index| {
        let color = [Color::RED, Color::BLUE][index];
        TableRow::new(vec![SizedBox::new(10.0, 10.0).boxed()])
            .decoration(BoxDecoration::with_color(color))
    });
    let mut t = Tester::mount(
        Constrain::tight(Size::new(400.0, 400.0)).child(CustomScrollView::new((table,))),
    );
    t.pump();
    let rows: Vec<_> = t
        .frame()
        .draw_list()
        .rects()
        .into_iter()
        .map(|(rect, color)| (rect.min.y, rect.max.y, color))
        .collect();
    assert_eq!(rows, [(0.0, 40.0, Color::RED), (40.0, 80.0, Color::BLUE)]);
    t.finish();
}

/// The children of `node` in `tree`, in the order of the tree.
fn children<'a>(tree: &'a A11yTree, node: &A11yNode<'_>) -> Vec<A11yNode<'a>> {
    let ids = node.child_ids();
    let child = |id| tree.nodes().find(|node| node.id() == id);
    ids.iter().map(|&id| child(id).expect("a child")).collect()
}

/// A screen reader is told the table, its rows and their cells with nothing between them, and how
/// many rows there are, whatever part of them is built.
#[test]
fn the_semantics_tree_is_a_table_of_rows_of_cells() {
    for (header, focusable) in [(true, false), (false, false), (true, true)] {
        let mut table = SliverTable::new(
            [CONTENT, TrackSize::Flex(1.0)],
            RowExtent::fixed(40.0),
            1_000,
            |index| {
                let name = TableCell::new(
                    TableCellVerticalAlignment::Bottom,
                    Text::new(format!("Name {index}")),
                );
                TableRow::new(vec![name.boxed(), SizedBox::new(10.0, 10.0).boxed()])
            },
        )
        .focusable(focusable)
        .semantics_label("Orders");
        if header {
            table = table.header(cells(20.0, "State"));
        }
        let controller = ScrollController::new();
        let page = CustomScrollView::new((table,)).controller(controller.clone());
        let mut laid = lay_out(page, tight(400.0, 400.0));
        laid.enable_semantics();
        controller.jump_to(20_000.0).expect("no build is running");
        laid.tick();
        laid.tick();
        let tree = laid.a11y_tree().expect("semantics are enabled");
        let described = tree.describe();
        assert!(tree.find_all(Role::List).is_empty(), "{described}");
        let table = tree
            .find_by_role_and_label(Role::Table, "Orders")
            .expect("one table");
        let above = usize::from(header);
        assert_eq!(
            (table.row_count(), table.column_count()),
            (Some(1_000 + above), Some(2)),
            "{described}"
        );

        let rows = children(&tree, &table);
        assert!((11..40).contains(&rows.len()), "{described}");
        for (at, row) in rows.iter().enumerate() {
            let of_header = header && at == 0;
            let role = if of_header {
                Role::ColumnHeader
            } else {
                Role::Cell
            };
            let index = row.row_index().expect("each row says which it is");
            assert_eq!(
                (row.role(), row.position_in_set(), index == 0),
                (Role::Row, None, of_header),
                "{described}"
            );
            let row_cells = children(&tree, row);
            let places: Vec<_> = row_cells
                .iter()
                .map(|cell| (cell.role(), cell.row_index(), cell.column_index()))
                .collect();
            let expected = [0, 1].map(|column| (role, Some(index), Some(column)));
            assert_eq!(places, expected, "{described}");
            if !of_header {
                // Counted from zero, the index of the data and the header above it.
                let name = format!("Name {}", index - above);
                assert_eq!(row_cells[0].label(), Some(&*name), "{described}");
            }
        }
    }
}

/// A cell of `TableCell` is a cell of the tree too, and keeps its alignment.
#[test]
fn an_aligned_cell_keeps_its_alignment() {
    let table = SliverTable::new([CONTENT], RowExtent::fixed(40.0), 1, |_| {
        let cell = SizedBox::new(10.0, 10.0).child(ColoredBox::new(Color::RED));
        TableRow::new(vec![
            TableCell::new(TableCellVerticalAlignment::Bottom, cell).boxed(),
        ])
    });
    let mut t = Tester::mount(CustomScrollView::new((table,)));
    t.pump();
    let drawn = t.frame().draw_list().rects_of(Color::RED);
    let tops: Vec<_> = drawn.iter().map(|rect| rect.min.y).collect();
    assert_eq!(tops, [30.0]);
    t.finish();
}

#[test]
fn widest_cells_are_not_painted_hit_focused_or_announced() {
    let node = FocusNode::new();
    let tapped = Rc::new(Cell::new(false));
    let taps = Rc::clone(&tapped);
    let page = Page::long(100);
    let focus = Rc::clone(&node);
    page.given.replace(Some(Box::new(move |table| {
        let taps = Rc::clone(&taps);
        let cell = GestureDetector::new()
            .behavior(HitTestBehavior::Opaque)
            .on_tap(move |_| taps.set(true))
            .child(SizedBox::new(150.0, 400.0).child(ColoredBox::new(Color::RED)));
        let cell = Focus::new(cell).focus_node(Rc::clone(&focus));
        table.widest(TableRow::new(vec![
            cell.boxed(),
            Text::new("Widest").boxed(),
        ]))
    })));
    let (mut t, _, _) = shown(page);
    assert_eq!(column(&mut t, "Header"), 150.0);
    assert_eq!(column(&mut t, "Row 0"), 150.0);
    assert_eq!(t.rect(&find::text("Header")).y, 0.0, "they take no room");

    assert_eq!(t.frame().draw_list().rects_of(Color::RED).len(), 0);
    assert_eq!(t.find_all(&find::text("Widest").all()).len(), 0);
    t.perform(&tap_at(LogicalPoint::new(75.0, 200.0)));
    assert!(!tapped.get());
    let _ = node.request_focus();
    t.pump();
    assert!(!node.has_focus());
    t.finish();
}

/// Cells only measured that come or go after the columns closed are a change of what the columns
/// are measured by, and a table that measures no column builds none of them.
#[test]
fn widest_cells_are_measured_when_they_first_appear() {
    let widest = |width: f64| -> Option<ChangeTable> {
        Some(Box::new(move |table| table.widest(cells(width, "Widest"))))
    };
    let (mut t, page, _) = shown(Page::long(100));
    assert_eq!(column(&mut t, "Row 0"), 30.0);
    page.given.replace(widest(150.0));
    page.change();
    t.pump();
    assert_eq!(column(&mut t, "Row 0"), 150.0);
    page.given.replace(None);
    page.change();
    t.pump();
    assert_eq!(column(&mut t, "Row 0"), 30.0);
    t.finish();

    let created = Rc::new(RefCell::new(Vec::new()));
    let widest = Born {
        row: 0,
        created: Rc::clone(&created),
    };
    let table = SliverTable::new([TrackSize::Flex(1.0)], RowExtent::fixed(40.0), 1, |_| {
        TableRow::new(vec![Text::new("Row").boxed()])
    })
    .widest(TableRow::new(vec![widest.boxed()]));
    let mut t = Tester::mount(CustomScrollView::new((table,)));
    t.pump();
    assert_eq!(*created.borrow(), Vec::<usize>::new());
    t.finish();
}

/// A cell that tells of each state created for its row.
#[derive(Clone, StatefulView)]
struct Born {
    row: usize,
    created: Rc<RefCell<Vec<usize>>>,
}

struct BornState;

impl StatefulView for Born {
    type State = BornState;

    fn create_state(&self, _ctx: &dyn LifecycleContext) -> BornState {
        self.created.borrow_mut().push(self.row);
        BornState
    }
}

impl ViewState<Born> for BornState {
    fn build(&self, view: &Born, _ctx: &dyn BuildContext) -> impl IntoView {
        Text::new(format!("Row {}", view.row))
    }
}

/// A row that the data moves far away, to where the page scrolls in the same frame, keeps its
/// state. Without `find_index_by_key` nothing says that the row is at the new index, and it is
/// created again there.
#[test]
fn a_keyed_row_keeps_its_state_where_the_data_moves_it() {
    for (extent, finds, states) in [
        (RowExtent::fixed(40.0), true, 1),
        (RowExtent::content(40.0), true, 1),
        (RowExtent::fixed(40.0), false, 2),
    ] {
        let order: Rc<RefCell<Vec<usize>>> = Rc::new(RefCell::new((0..100).collect()));
        let created = Rc::new(RefCell::new(Vec::new()));
        let page = Page::long(1);
        let (data, log) = (Rc::clone(&order), Rc::clone(&created));
        page.given.replace(Some(Box::new(move |_| {
            let rows = data.borrow().clone();
            let now = rows.clone();
            let created = Rc::clone(&log);
            let table = SliverTable::new([CONTENT], extent, rows.len(), move |index| {
                let row = rows[index];
                let created = Rc::clone(&created);
                let cell = SizedBox::new(100.0, 40.0).child(Born { row, created });
                TableRow::new(vec![cell.boxed()]).key(ValueKey::new(row))
            });
            if !finds {
                return table;
            }
            table.find_index_by_key(move |key| {
                let key = (key as &dyn Any).downcast_ref::<ValueKey<usize>>()?;
                now.iter().position(|row| row == key.value())
            })
        })));
        let (mut t, page, controller) = shown(page);
        let row = order.borrow_mut().remove(1);
        order.borrow_mut().insert(60, row);
        controller
            .jump_to(58.0 * 40.0)
            .expect("no build is running");
        page.change();
        t.pump();
        assert_eq!(t.rect(&find::text("Row 1")).y, 80.0, "{extent:?}");
        let of_row = created.borrow().iter().filter(|&&row| row == 1).count();
        assert_eq!(of_row, states, "{extent:?}, found by key: {finds}");
        t.finish();
    }
}

/// A row that stays while a header comes or a row is inserted above it is told its new place.
#[test]
fn a_row_that_stays_is_announced_at_its_new_place() {
    let table = |names: &[&'static str], header: bool| {
        let names = names.to_vec();
        let table = SliverTable::new([CONTENT], RowExtent::fixed(40.0), names.len(), move |at| {
            let name = Text::new(names[at]).boxed();
            TableRow::new(vec![name]).key(ValueKey::new(names[at]))
        });
        let table = if header {
            table.header(TableRow::new(vec![Text::new("Name").boxed()]))
        } else {
            table
        };
        CustomScrollView::new((table,))
    };
    let mut laid = lay_out(table(&["A", "B"], false), tight(400.0, 400.0));
    laid.enable_semantics();
    laid.tick();
    // Counted from zero, the table and its cell.
    let place_of_b = |laid: &LaidOut| {
        let tree = laid.a11y_tree().expect("semantics are enabled");
        let table = tree.find_all(Role::Table)[0].row_count();
        let is_b = |node: &A11yNode<'_>| node.label() == Some("B");
        let cell = tree.nodes().find(is_b).expect("a cell").row_index();
        let of_b = |node: &A11yNode<'_>| children(&tree, node).iter().any(is_b);
        let rows = tree.find_all(Role::Row);
        let row = rows.iter().find(|row| of_b(row)).expect("a row");
        (table, row.row_index(), cell)
    };
    assert_eq!(place_of_b(&laid), (Some(2), Some(1), Some(1)));
    laid.pump_widget(table(&["A", "B"], true));
    assert_eq!(place_of_b(&laid), (Some(3), Some(2), Some(2)));
    laid.pump_widget(table(&["New", "A", "B"], true));
    assert_eq!(place_of_b(&laid), (Some(4), Some(3), Some(3)));
}

/// A box whose layout fails while it `refuses`.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Refusing {
    width: f64,
    refuses: bool,
}

impl Refusing {
    fn checked(&self) -> RenderResult<()> {
        if self.refuses {
            return Err(RenderError::contract_violation("Refusing", "it refuses"));
        }
        Ok(())
    }
}

impl Inspect for Refusing {
    fn kind(&self) -> &'static str {
        "Refusing"
    }

    fn inspect(&self, _out: &mut Fields<'_>) {}
}

impl RenderBox for Refusing {
    type Arity = Leaf;
    type ParentData = BoxParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Leaf, BoxParentData>,
    ) -> RenderResult<Size> {
        self.checked()?;
        Ok(ctx.constraints().constrain(Size::new(self.width, 20.0)))
    }

    fn compute_max_intrinsic_width(
        &self,
        _height: f64,
        _ctx: &mut BoxIntrinsicsContext<'_>,
    ) -> RenderResult<f64> {
        self.checked()?;
        Ok(self.width)
    }
}

impl RenderView for Refusing {
    type Protocol = BoxProtocol;
    type RenderObject = Self;

    fn create_render_object(&self, _ctx: &RenderObjectContext<'_>) -> Self {
        *self
    }

    fn update_render_object(
        &self,
        _ctx: &RenderObjectContext<'_>,
        render_object: &mut Self,
    ) -> RenderUpdateImpact {
        if std::mem::replace(render_object, *self) == *self {
            return RenderUpdateImpact::NONE;
        }
        RenderUpdateImpact::LAYOUT
    }
}
impl_render_view!(Refusing);

/// A frame in which a cell could not be measured leaves the columns open: what the rows were laid
/// out to before it says nothing of the record that they are to be measured by now. They close once
/// each cell is measured.
#[test]
fn a_frame_that_failed_to_measure_a_cell_leaves_the_columns_open() {
    #[derive(Clone, Copy, Debug, PartialEq)]
    enum In {
        Rows,
        Header,
        Widest,
    }
    for place in [In::Rows, In::Header, In::Widest] {
        // The cell of `place` is `width` wide, and the others of its column are `others` wide.
        let table = |width: f64, refuses: bool, others: f64| -> Option<ChangeTable> {
            Some(Box::new(move |_| {
                let row = move |at: In, name: String| {
                    let cell = if at == place {
                        Refusing { width, refuses }.boxed()
                    } else {
                        SizedBox::new(others, 20.0).boxed()
                    };
                    TableRow::new(vec![cell, Text::new(name).boxed()])
                };
                let columns = [CONTENT, TrackSize::Flex(1.0)];
                SliverTable::new(columns, RowExtent::fixed(40.0), 100, move |index| {
                    row(In::Rows, format!("Row {index}"))
                })
                .header(row(In::Header, "Header".to_owned()))
                .widest(row(In::Widest, "Widest".to_owned()))
            }))
        };
        let page = Page::long(1);
        page.given.replace(table(30.0, false, 20.0));
        let (mut t, page, _) = shown(page);
        assert_eq!(column(&mut t, "Row 0"), 30.0, "{place:?}");
        // Another text size starts another record.
        page.font_size.set(20.0);
        for (refuses, others, width) in [
            (true, 20.0, None),
            (false, 20.0, Some(90.0)),
            (false, 200.0, Some(90.0)),
        ] {
            page.given.replace(table(90.0, refuses, others));
            page.change();
            t.pump();
            if let Some(width) = width {
                assert_eq!(column(&mut t, "Row 0"), width, "{place:?}");
            }
        }
        t.finish();
    }
}

/// A table is a node of its own under an annotation that gathers what is below it.
#[test]
fn a_table_does_not_merge_into_what_wraps_it() {
    let table = SliverTable::new([CONTENT], RowExtent::fixed(40.0), 3, |at| {
        TableRow::new(vec![Text::new(format!("Row {at}")).boxed()])
    });
    let section = SliverSemantics::new().label("Section").child(table);
    let mut laid = lay_out(CustomScrollView::new((section,)), tight(400.0, 400.0));
    laid.enable_semantics();
    laid.tick();
    let tree = laid.a11y_tree().expect("semantics are enabled");
    let table = &tree.find_all(Role::Table)[0];
    assert_eq!(table.label(), None, "{}", tree.describe());
    assert_eq!(children(&tree, table).len(), 3);
}

/// The rows, and the header, keep their state when a header or `widest` cells come or go.
#[test]
fn a_part_that_comes_or_goes_leaves_the_others_mounted() {
    let created = Rc::new(RefCell::new(Vec::new()));
    let log = Rc::clone(&created);
    let born = move |row| {
        let created = Rc::clone(&log);
        TableRow::new(vec![Born { row, created }.boxed()])
    };
    let table = |header: bool, widest: bool| {
        let row = born.clone();
        let mut table = SliverTable::new([CONTENT], RowExtent::fixed(40.0), 1, move |_| row(1));
        if header {
            table = table.header(born(0));
        }
        if widest {
            table = table.widest(TableRow::new(vec![Text::new("Widest").boxed()]));
        }
        CustomScrollView::new((table,))
    };
    let mut laid = lay_out(table(false, false), tight(400.0, 400.0));
    assert_eq!(*created.borrow(), [1]);
    laid.pump_widget(table(true, false));
    assert_eq!(*created.borrow(), [1, 0], "a header came");
    laid.pump_widget(table(true, true));
    laid.pump_widget(table(true, false));
    laid.pump_widget(table(false, false));
    assert_eq!(*created.borrow(), [1, 0]);
}
