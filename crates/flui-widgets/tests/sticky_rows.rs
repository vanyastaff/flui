//! Lazy lists with sticky rows mounted as an application mounts them: the header of the current
//! section stays built, painted and hit at the leading edge however far its own row has left the
//! band, the lazy element keeps it beside its held children, and a reveal stops below it. The
//! layout is pinned by the `harness_sticky_row_*` rows of `flui-objects`.

use std::cell::RefCell;
use std::rc::Rc;

use flui_foundation::geometry::Size;
use flui_objects::RenderViewport;
use flui_rendering::RenderUpdateImpact;
use flui_rendering::constraints::AxisDirection;
use flui_rendering::protocol::BoxProtocol;
use flui_rendering::view::FixedViewportOffset;
use flui_testing::fixture::Constrain;
use flui_testing::scenario::{Tester, find, matcher};
use flui_view::element::ElementKind;
use flui_view::{RenderObjectContext, RenderView, View, ViewExt};
use flui_widgets::prelude::*;
use flui_widgets::{
    ItemExtentDelegate, ItemExtentDimensions, PinnedHeaderSliver, SliverToBoxAdapter, StickyRows,
};

/// The main-axis extent of every row but the tall last one of the reveal test.
const ROW: f64 = 20.0;

/// The rows pressed, by name, in order.
type Pressed = Rc<RefCell<Vec<String>>>;

/// `view` in a window of exactly 200 × 200: ten rows.
fn show(view: impl IntoView) -> Tester {
    Tester::mount(Constrain::tight(Size::new(200.0, 200.0)).child(view))
}

/// A row named `name`, `ROW` high, whose press is logged in `pressed`.
fn button(name: String, pressed: &Pressed) -> BoxedView {
    let pressed = Rc::clone(pressed);
    let label = name.clone();
    SizedBox::new(200.0, ROW)
        .child(RawButton::new(Text::new(name)).on_pressed(move |_ctx| {
            pressed.borrow_mut().push(label.clone());
        }))
        .boxed()
}

/// The name of row `index` when `headers` head the sections.
fn name(index: usize, headers: &StickyRows) -> String {
    if headers.header_of(index) == Some(index) {
        format!("Header {index}")
    } else {
        format!("Row {index}")
    }
}

/// The headers `indices`, which rise.
fn headers(indices: impl IntoIterator<Item = usize>) -> StickyRows {
    StickyRows::try_new(indices).expect("the test's headers rise")
}

/// Which lazy list a test mounts.
#[derive(Clone, Copy, Debug)]
enum Lazy {
    /// `ListView::builder`, over `RenderSliverList`.
    Measured,
    /// `ListView::varied_extent`, over `RenderSliverVariedExtentList`.
    Authored,
}

const LISTS: [Lazy; 2] = [Lazy::Measured, Lazy::Authored];

/// Every row `ROW` high, whatever the window.
#[derive(Debug)]
pub(crate) struct Uniform;

impl ItemExtentDelegate for Uniform {
    fn extent(&self, _index: usize, _dimensions: &ItemExtentDimensions) -> f64 {
        ROW
    }

    fn should_relayout(&self, _old: &dyn ItemExtentDelegate) -> bool {
        false
    }
}

/// A `kind` list of `count` rows `ROW` high built by `build`, unsticky.
fn lazy(
    kind: Lazy,
    count: usize,
    build: impl Fn(usize) -> Option<BoxedView> + 'static,
) -> ListView {
    match kind {
        Lazy::Measured => ListView::builder(count, ROW, build),
        Lazy::Authored => ListView::varied_extent(count, Uniform, build),
    }
}

/// A `kind` list of `count` buttons `ROW` high whose sections start at `rows`.
fn sections_of(kind: Lazy, count: usize, rows: StickyRows, pressed: &Pressed) -> ListView {
    let rows = Rc::new(rows);
    let names = Rc::clone(&rows);
    let pressed = Rc::clone(pressed);
    lazy(kind, count, move |index| {
        Some(button(name(index, &names), &pressed))
    })
    .sticky_rows(rows)
}

/// A measured list of `count` buttons `ROW` high whose sections start at `rows`.
fn sections(count: usize, rows: StickyRows, pressed: &Pressed) -> ListView {
    sections_of(Lazy::Measured, count, rows, pressed)
}

/// Whether the semantics tree has a button `label`.
fn announces(t: &mut Tester, label: &str) -> bool {
    !t.find_all(&find::button(label).all()).is_empty()
}

/// A section of a thousand rows scrolled to its end, on each list: its header, 19,800 px above
/// the band and kept by the list's element as its kept index, is built, painted at the leading
/// edge and takes the press over the row it covers.
#[test]
fn a_sticky_header_far_above_the_band_stays_built_and_painted() {
    for kind in LISTS {
        let pressed = Pressed::default();
        let controller = ScrollController::new();
        let mut t = show(
            sections_of(kind, 1_100, headers([0, 1_000]), &pressed).controller(controller.clone()),
        );
        controller
            .jump_to(990.0 * ROW)
            .expect("no build is running");
        t.pump();
        assert!(
            !announces(&mut t, "Row 1"),
            "{kind:?}: the band is the window"
        );
        assert_eq!(t.rect(&find::button("Header 0")).y, 0.0, "{kind:?}");
        assert_eq!(t.rect(&find::button("Row 999")).y, 180.0, "{kind:?}");
        let painted = t
            .frame()
            .draw_commands(&find::button("Header 0"))
            .expect("the header is built");
        assert!(!painted.is_empty(), "{kind:?}: the stuck header is painted");

        t.tap(&find::button("Header 0"));
        assert!(
            t.try_tap(&find::button("Row 990")).is_err(),
            "{kind:?}: the row under the header takes no hit"
        );
        assert_eq!(*pressed.borrow(), ["Header 0"], "{kind:?}");
        t.finish();
    }
}

/// Each list rebuilt with other sticky rows sticks the new header: deep in the first section,
/// rows that start a section at row 400 stick header 400 in place of header 0, which is
/// released, and rows taken away stick none.
#[test]
fn changing_the_sticky_rows_sticks_the_new_header() {
    for kind in LISTS {
        let pressed = Pressed::default();
        let controller = ScrollController::new();
        let list = |rows: StickyRows| {
            sections_of(kind, 1_100, rows, &pressed).controller(controller.clone())
        };
        let mut t = show(list(headers([0, 1_000])));
        controller
            .jump_to(500.0 * ROW)
            .expect("no build is running");
        t.pump();
        assert_eq!(t.rect(&find::button("Header 0")).y, 0.0, "{kind:?}");

        t.replace_root(
            Constrain::tight(Size::new(200.0, 200.0)).child(list(headers([0, 400, 1_000]))),
        );
        t.pump();
        assert_eq!(
            t.rect(&find::button("Header 400")).y,
            0.0,
            "{kind:?}: the new header sticks"
        );
        assert!(
            !announces(&mut t, "Header 0"),
            "{kind:?}: the old header is released"
        );

        let names = headers([0, 400, 1_000]);
        let pressed_rows = Rc::clone(&pressed);
        t.replace_root(
            Constrain::tight(Size::new(200.0, 200.0)).child(
                lazy(kind, 1_100, move |index| {
                    Some(button(name(index, &names), &pressed_rows))
                })
                .controller(controller.clone()),
            ),
        );
        t.pump();
        assert!(
            !announces(&mut t, "Header 400"),
            "{kind:?}: without sticky rows the header has left with its row"
        );
        assert_eq!(t.rect(&find::button("Row 500")).y, 0.0, "{kind:?}");
        t.finish();
    }
}

/// A section header that logs its mount and its retirement.
#[derive(Clone, StatefulView)]
struct LoggedHeader {
    index: usize,
    log: Rc<RefCell<Vec<(usize, &'static str)>>>,
}

struct LoggedHeaderState {
    index: usize,
    log: Rc<RefCell<Vec<(usize, &'static str)>>>,
}

impl StatefulView for LoggedHeader {
    type State = LoggedHeaderState;
    fn create_state(&self, _ctx: &dyn LifecycleContext) -> LoggedHeaderState {
        LoggedHeaderState {
            index: self.index,
            log: Rc::clone(&self.log),
        }
    }
}

impl ViewState<LoggedHeader> for LoggedHeaderState {
    fn init_state(&mut self, _ctx: &dyn LifecycleContext) {
        self.log.borrow_mut().push((self.index, "init"));
    }
    fn build(&self, _view: &LoggedHeader, _ctx: &dyn BuildContext) -> impl IntoView {
        SizedBox::new(200.0, ROW).child(Text::new(format!("Header {}", self.index)))
    }
    fn dispose(&mut self) {
        self.log.borrow_mut().push((self.index, "dispose"));
    }
}

/// Scrolled from deep in the first section into the second, the list sticks the second header
/// and releases the first: it is disposed once, and no element of it is left.
#[test]
fn a_sticky_header_that_is_no_longer_current_is_released() {
    let log = Rc::new(RefCell::new(Vec::new()));
    let rows = Rc::new(headers([0, 1_000]));
    let names = Rc::clone(&rows);
    let built = Rc::clone(&log);
    let controller = ScrollController::new();
    let list = ListView::builder(1_100, ROW, move |index| {
        Some(if names.header_of(index) == Some(index) {
            LoggedHeader {
                index,
                log: Rc::clone(&built),
            }
            .boxed()
        } else {
            SizedBox::new(200.0, ROW)
                .child(Text::new(format!("Row {index}")))
                .boxed()
        })
    })
    .sticky_rows(rows)
    .controller(controller.clone());
    let mut t = show(list);
    controller
        .jump_to(500.0 * ROW)
        .expect("no build is running");
    t.pump();
    assert_eq!(
        t.rect(&find::text("Header 0")).y,
        0.0,
        "the first header sticks"
    );

    controller
        .jump_to(1_050.0 * ROW)
        .expect("no build is running");
    t.pump();
    assert_eq!(
        t.rect(&find::text("Header 1000")).y,
        0.0,
        "the second header sticks"
    );
    assert!(
        t.find_all(&find::text("Header 0").all()).is_empty(),
        "the first header is not built"
    );
    let entries = log.borrow();
    assert_eq!(
        entries
            .iter()
            .filter(|entry| **entry == (0, "init"))
            .count(),
        1,
        "the first header was mounted once: {entries:?}"
    );
    assert_eq!(
        entries
            .iter()
            .filter(|entry| **entry == (0, "dispose"))
            .count(),
        1,
        "the first header is released once: {entries:?}"
    );
    drop(entries);
    t.finish();
}

/// A header that has focus and is stuck is painted and hit, not only announced as a held row
/// is: the sticky rule lays it out, not the pinned one.
#[test]
fn a_focused_sticky_header_is_painted_and_hit() {
    let pressed = Pressed::default();
    let controller = ScrollController::new();
    let mut t = show(
        sections(1_100, headers([0, 1_000]), &pressed)
            .focusable(true)
            .controller(controller.clone()),
    );
    t.press_keys(&["Tab"]);
    t.expect(&find::button("Header 0"), matcher::focused());

    controller
        .jump_to(990.0 * ROW)
        .expect("no build is running");
    t.pump();
    t.expect(&find::button("Header 0"), matcher::focused());
    assert_eq!(t.rect(&find::button("Header 0")).y, 0.0);
    let painted = t
        .frame()
        .draw_commands(&find::button("Header 0"))
        .expect("the header is built");
    assert!(!painted.is_empty(), "the focused stuck header is painted");
    t.tap(&find::button("Header 0"));
    assert_eq!(*pressed.borrow(), ["Header 0"]);
    t.finish();
}

/// A keyless list whose first header is renamed while the window is deep in its section shows
/// the new name: the stuck header is rebuilt with the rows of the band, not left as it was when
/// it left the band.
#[test]
fn a_stuck_header_outside_the_band_rebuilds_when_its_data_changes() {
    let pressed = Pressed::default();
    let controller = ScrollController::new();
    let list = |title: &'static str| {
        let rows = Rc::new(headers([0, 1_000]));
        let names = Rc::clone(&rows);
        let pressed = Rc::clone(&pressed);
        ListView::builder(1_100, ROW, move |index| {
            let name = if index == 0 {
                title.to_owned()
            } else {
                name(index, &names)
            };
            Some(button(name, &pressed))
        })
        .sticky_rows(rows)
        .controller(controller.clone())
    };
    let mut t = show(list("Header 0"));
    controller
        .jump_to(500.0 * ROW)
        .expect("no build is running");
    t.pump();
    assert_eq!(t.rect(&find::button("Header 0")).y, 0.0);

    t.replace_root(Constrain::tight(Size::new(200.0, 200.0)).child(list("Renamed")));
    t.pump();
    assert!(!announces(&mut t, "Header 0"), "the old name is gone");
    assert_eq!(t.rect(&find::button("Renamed")).y, 0.0);
    t.finish();
}

/// A keyless list whose stuck header, outside the band, is rebuilt as a view of another type
/// shows the new header in the frame of the rebuild, and the builder is asked for it once: the
/// reconcile mounts the kept index's new view in the pass that built it.
#[test]
fn a_stuck_header_whose_view_type_changes_is_replaced_in_one_pass() {
    let pressed = Pressed::default();
    let controller = ScrollController::new();
    let header_builds = Rc::new(std::cell::Cell::new(0_usize));
    let list = |replaced: bool| {
        let rows = Rc::new(headers([0, 1_000]));
        let names = Rc::clone(&rows);
        let pressed = Rc::clone(&pressed);
        let header_builds = Rc::clone(&header_builds);
        ListView::builder(1_100, ROW, move |index| {
            if index != 0 {
                return Some(button(name(index, &names), &pressed));
            }
            header_builds.set(header_builds.get() + 1);
            Some(if replaced {
                Padding::all(0.0)
                    .child(button("New header".to_owned(), &pressed))
                    .boxed()
            } else {
                button("Header 0".to_owned(), &pressed)
            })
        })
        .repaint_boundaries(false)
        .sticky_rows(rows)
        .controller(controller.clone())
    };
    let mut t = show(list(false));
    controller
        .jump_to(500.0 * ROW)
        .expect("no build is running");
    t.pump();
    assert_eq!(t.rect(&find::button("Header 0")).y, 0.0);

    header_builds.set(0);
    t.replace_root(Constrain::tight(Size::new(200.0, 200.0)).child(list(true)));
    assert_eq!(
        header_builds.get(),
        1,
        "the builder is asked once for the replaced header"
    );
    assert!(!announces(&mut t, "Header 0"), "the old header is gone");
    assert_eq!(t.rect(&find::button("New header")).y, 0.0);
    t.finish();
}

/// A keyed row that takes a keep-alive hold in `did_update_view` when its view asks it to.
#[derive(Clone, StatefulView)]
struct HoldingRow {
    hold: bool,
    #[view(key)]
    key: flui_foundation::ValueKey<u32>,
    disposed: Rc<std::cell::Cell<bool>>,
}

struct HoldingRowState {
    handle: Option<flui_view::KeepAliveHandle>,
    lease: Option<flui_view::KeepAliveLease>,
    disposed: Rc<std::cell::Cell<bool>>,
}

impl StatefulView for HoldingRow {
    type State = HoldingRowState;
    fn create_state(&self, _ctx: &dyn LifecycleContext) -> HoldingRowState {
        HoldingRowState {
            handle: None,
            lease: None,
            disposed: Rc::clone(&self.disposed),
        }
    }
}

impl ViewState<HoldingRow> for HoldingRowState {
    fn init_state(&mut self, ctx: &dyn LifecycleContext) {
        self.handle = Some(ctx.keep_alive_handle());
    }
    fn did_update_view(&mut self, _old: &HoldingRow, view: &HoldingRow) {
        if view.hold && self.lease.is_none() {
            self.lease = self.handle.as_ref().map(flui_view::KeepAliveHandle::hold);
        }
    }
    fn build(&self, _view: &HoldingRow, _ctx: &dyn BuildContext) -> impl IntoView {
        SizedBox::new(200.0, ROW).child(Text::new("Holding"))
    }
    fn dispose(&mut self) {
        self.disposed.set(true);
    }
}

/// A keyed row that takes a keep-alive hold in the update of the frame whose band leaves it is
/// kept: the band eviction resolves the holds after the reconcile that ran the update.
#[test]
fn a_hold_taken_in_an_update_keeps_a_row_the_band_leaves() {
    let disposed = Rc::new(std::cell::Cell::new(false));
    let controller = ScrollController::new();
    let list = |hold: bool| {
        let disposed = Rc::clone(&disposed);
        ListView::builder(1_000, ROW, move |index| {
            Some(if index == 0 {
                HoldingRow {
                    hold,
                    key: flui_foundation::ValueKey::new(0),
                    disposed: Rc::clone(&disposed),
                }
                .boxed()
            } else {
                SizedBox::new(200.0, ROW)
                    .child(Text::new(format!("Row {index}")))
                    .boxed()
            })
        })
        .repaint_boundaries(false)
        .controller(controller.clone())
    };
    let mut t = show(list(false));
    t.expect(&find::text("Holding"), matcher::exists());

    controller
        .jump_to(500.0 * ROW)
        .expect("no build is running");
    t.replace_root(Constrain::tight(Size::new(200.0, 200.0)).child(list(true)));
    t.pump();
    assert!(
        !disposed.get(),
        "the row that took a hold in its update is kept"
    );
    t.finish();
}

/// A keyed row that records the id its state was born as.
#[derive(Clone, StatefulView)]
struct KeyedRow {
    id: u32,
    header: bool,
    #[view(key)]
    key: flui_foundation::ValueKey<u32>,
    inits: Rc<RefCell<Vec<u32>>>,
}

struct KeyedRowState {
    born_as: u32,
    header: bool,
    inits: Rc<RefCell<Vec<u32>>>,
}

impl StatefulView for KeyedRow {
    type State = KeyedRowState;
    fn create_state(&self, _ctx: &dyn LifecycleContext) -> KeyedRowState {
        KeyedRowState {
            born_as: self.id,
            header: self.header,
            inits: Rc::clone(&self.inits),
        }
    }
}

impl ViewState<KeyedRow> for KeyedRowState {
    fn init_state(&mut self, _ctx: &dyn LifecycleContext) {
        self.inits.borrow_mut().push(self.born_as);
    }
    fn build(&self, _view: &KeyedRow, _ctx: &dyn BuildContext) -> impl IntoView {
        let kind = if self.header { "Header" } else { "Row" };
        SizedBox::new(200.0, ROW).child(Text::new(format!("{kind} {}", self.born_as)))
    }
}

/// A keyed list over `ids` whose sections start at the ids `header_ids`.
fn keyed_sections(
    ids: &[u32],
    header_ids: &[u32],
    inits: &Rc<RefCell<Vec<u32>>>,
    controller: &ScrollController,
) -> ListView {
    let rows = headers(
        ids.iter()
            .enumerate()
            .filter(|(_, id)| header_ids.contains(id))
            .map(|(index, _)| index),
    );
    let data: Rc<[u32]> = ids.into();
    let positions = Rc::clone(&data);
    let header_ids: Rc<[u32]> = header_ids.into();
    let inits = Rc::clone(inits);
    ListView::builder(data.len(), ROW, move |index| {
        data.get(index).map(|&id| {
            KeyedRow {
                id,
                header: header_ids.contains(&id),
                key: flui_foundation::ValueKey::new(id),
                inits: Rc::clone(&inits),
            }
            .boxed()
        })
    })
    .find_index_by_key(move |key| {
        (key as &dyn std::any::Any)
            .downcast_ref::<flui_foundation::ValueKey<u32>>()
            .and_then(|key| positions.iter().position(|id| id == key.value()))
    })
    .sticky_rows(rows)
    .controller(controller.clone())
}

/// A row inserted above the stuck header of the second section, far above the band, moves the
/// header's index from 500 to 501: the header keeps its element and its state.
#[test]
fn a_stuck_header_keeps_its_state_when_a_row_is_inserted_above_it() {
    const SECOND: u32 = 500;
    let inits = Rc::new(RefCell::new(Vec::new()));
    let controller = ScrollController::new();
    let mut ids: Vec<u32> = (0..1_000).collect();
    let header_ids = [0, SECOND];
    let mut t = show(keyed_sections(&ids, &header_ids, &inits, &controller));
    controller
        .jump_to(800.0 * ROW)
        .expect("no build is running");
    t.pump();
    assert_eq!(t.rect(&find::text("Header 500")).y, 0.0);
    let mounts =
        |inits: &Rc<RefCell<Vec<u32>>>| inits.borrow().iter().filter(|&&id| id == SECOND).count();
    assert_eq!(mounts(&inits), 1);

    ids.insert(10, 5_000);
    t.replace_root(
        Constrain::tight(Size::new(200.0, 200.0)).child(keyed_sections(
            &ids,
            &header_ids,
            &inits,
            &controller,
        )),
    );
    t.pump();
    assert_eq!(t.rect(&find::text("Header 500")).y, 0.0);
    assert_eq!(
        mounts(&inits),
        1,
        "the moved header keeps the state it was mounted with"
    );
    t.finish();
}

/// Rows `ROW` high, but rows 10 to 17, which are 100 px high.
#[derive(Debug)]
struct TallMiddle;

impl ItemExtentDelegate for TallMiddle {
    fn extent(&self, index: usize, _dimensions: &ItemExtentDimensions) -> f64 {
        if (10..18).contains(&index) {
            100.0
        } else {
            ROW
        }
    }

    fn should_relayout(&self, _old: &dyn ItemExtentDelegate) -> bool {
        false
    }
}

/// A focusable varied-extent list reaches an unbuilt row with Page Down at the offset that
/// puts the row's top at the bottom of its section's stuck header, not behind it. From row 9,
/// the last of the ten visible rows, a page is ten rows: row 18, 1,000 px down, past the band.
#[test]
fn revealing_a_row_stops_below_the_sticky_header() {
    let pressed = Pressed::default();
    let rows = Rc::new(headers([0, 15]));
    let names = Rc::clone(&rows);
    let list = ListView::varied_extent(40, TallMiddle, move |index| {
        Some(button(name(index, &names), &pressed))
    })
    .sticky_rows(rows)
    .focusable(true);
    let mut t = show(list);
    t.press_keys(&["Tab"]);
    t.expect(&find::button("Header 0"), matcher::focused());
    t.press_keys(&["PageDown"]);
    t.expect(&find::button("Row 9"), matcher::focused());
    assert!(!announces(&mut t, "Row 18"), "row 18 is not built yet");
    t.press_keys(&["PageDown"]);
    t.expect(&find::button("Row 18"), matcher::focused());
    let header = t.rect(&find::button("Header 15"));
    assert_eq!(header.y, 0.0, "the section's header sticks");
    assert_eq!(header.height, 100.0);
    assert_eq!(
        t.rect(&find::button("Row 18")).y,
        header.y + header.height,
        "the revealed row starts below the header"
    );
    t.finish();
}

/// Read in tree order, a stuck header far above the band comes before every row of its section
/// that is built, though it is painted after them.
#[test]
fn a_sticky_header_is_read_before_its_sections_rows() {
    let pressed = Pressed::default();
    let controller = ScrollController::new();
    let mut t = show(sections(1_100, headers([0, 1_000]), &pressed).controller(controller.clone()));
    controller
        .jump_to(500.0 * ROW)
        .expect("no build is running");
    t.pump();
    let read: Vec<String> = t
        .find_all(&find::role(flui_protocol::wire::Role::Button).all())
        .into_iter()
        .filter_map(|found| found.node.name)
        .collect();
    assert_eq!(
        read.first().map(String::as_str),
        Some("Header 0"),
        "the header is read first: {read:?}"
    );
    assert!(
        read.iter().any(|name| name == "Row 505"),
        "the window's rows are read: {read:?}"
    );
    t.finish();
}
/// Ten thousand sections of forty rows, each longer than the window and its cache. A jump to
/// the middle of section 5,000 asks the builder only for rows near the window and its header,
/// 400 px above it and outside the band, so the list's element keeps it as its kept index; the
/// rows the jump left are released and no other header is kept, so the elements built are the
/// same list's without sticky rows mounted at that offset, and one row more.
#[test]
fn a_list_of_ten_thousand_sections_builds_only_its_window() {
    const SECTIONS: usize = 10_000;
    const SECTION: usize = 40;
    const HEADER: usize = 5_000 * SECTION;
    const FIRST: usize = HEADER + 20;
    let builds = Rc::new(RefCell::new(Vec::new()));
    let rows = Rc::new(headers((0..SECTIONS).map(|section| section * SECTION)));
    let list = |count: usize, asked: Option<&Rc<RefCell<Vec<usize>>>>| {
        let names = Rc::clone(&rows);
        let asked = asked.map(Rc::clone);
        ListView::builder(count, ROW, move |index| {
            if let Some(asked) = &asked {
                asked.borrow_mut().push(index);
            }
            Some(
                SizedBox::new(200.0, ROW)
                    .child(Text::new(name(index, &names)))
                    .boxed(),
            )
        })
    };
    let elements = |view: ListView| {
        let mut t = show(view);
        let count = t.frame().element_count();
        t.finish();
        count
    };
    let middle = || ScrollController::with_initial_scroll_offset(FIRST as f64 * ROW);
    let window_elements = elements(list(SECTIONS * SECTION, None).controller(middle()));
    let one_row = elements(list(2, None)) - elements(list(1, None));

    let controller = ScrollController::new();
    let mut t = show(
        list(SECTIONS * SECTION, Some(&builds))
            .sticky_rows(Rc::clone(&rows))
            .controller(controller.clone()),
    );
    builds.borrow_mut().clear();
    controller
        .jump_to(FIRST as f64 * ROW)
        .expect("no build is running");
    t.pump();
    assert_eq!(t.rect(&find::text(format!("Header {HEADER}"))).y, 0.0);
    let built = builds.borrow();
    assert!(
        built
            .iter()
            .all(|&index| index == HEADER || index.abs_diff(FIRST) < 40),
        "every row built is near the window or its header: {built:?}"
    );
    drop(built);
    assert_eq!(
        t.frame().element_count(),
        window_elements + one_row,
        "the window's elements and the stuck header's"
    );
    t.finish();
}

/// A row named `name` with explicit height `height`, whose press is logged in `pressed`.
fn sized_button(name: String, height: f64, pressed: &Pressed) -> BoxedView {
    let pressed = Rc::clone(pressed);
    let label = name.clone();
    SizedBox::new(200.0, height)
        .child(RawButton::new(Text::new(name)).on_pressed(move |_ctx| {
            pressed.borrow_mut().push(label.clone());
        }))
        .boxed()
}

/// Semantics `ScrollIntoView` on a row partially or fully behind its section's stuck header
/// scrolls the row out from under the header; asking to reveal the stuck header itself leaves the
/// scroll offset unchanged.
#[test]
fn semantics_scroll_into_view_stops_below_the_sticky_header() {
    use flui_protocol::wire::ActionName;

    for kind in LISTS {
        let pressed = Pressed::default();
        let controller = ScrollController::new();
        let rows = Rc::new(headers([0, 15]));
        let names = Rc::clone(&rows);
        let list = match kind {
            Lazy::Measured => ListView::builder(40, ROW, move |index| {
                let height = if index == 15 { 100.0 } else { ROW };
                Some(sized_button(name(index, &names), height, &pressed))
            }),
            Lazy::Authored => ListView::varied_extent(
                40,
                TallAt {
                    index: 15,
                    extent: 100.0,
                },
                move |index| Some(button(name(index, &names), &pressed)),
            ),
        }
        .sticky_rows(rows)
        .controller(controller.clone());

        let mut t = show(list);
        // Scroll into section 15 so Header 15 (100 px tall) sticks at y = 0..100 and Row 16
        // sits behind it (at y = 40..60).
        controller
            .jump_to(15.0 * ROW + 60.0)
            .expect("no build is running");
        t.pump();

        let header = t.rect(&find::button("Header 15"));
        assert_eq!(header.y, 0.0, "{kind:?}: Header 15 sticks");
        assert_eq!(header.height, 100.0, "{kind:?}: Header 15 is 100 px tall");
        let before = t.rect(&find::button("Row 16"));
        assert!(
            before.y < header.y + header.height,
            "{kind:?}: Row 16 starts behind Header 15 (y={})",
            before.y
        );

        // Revealing the stuck header itself does not scroll it away from the leading edge.
        let offset_before_header = controller.pixels();
        t.semantics_action(&find::button("Header 15"), ActionName::ScrollIntoView);
        t.pump();
        assert_eq!(
            controller.pixels(),
            offset_before_header,
            "{kind:?}: revealing the stuck header itself leaves the scroll offset unchanged"
        );

        // Revealing Row 16 brings its top edge to the bottom of Header 15.
        t.semantics_action(&find::button("Row 16"), ActionName::ScrollIntoView);
        t.pump();
        let after = t.rect(&find::button("Row 16"));
        assert_eq!(
            after.y,
            header.y + header.height,
            "{kind:?}: Row 16 stops below Header 15"
        );
        t.finish();
    }
}

/// Moving keyboard focus onto a built row behind its section's stuck header reveals the row below
/// the header through `ScrollReveal`; focusing the stuck header itself does not scroll.
#[test]
fn focus_reveal_stops_below_the_sticky_header() {
    for kind in LISTS {
        let pressed = Pressed::default();
        let controller = ScrollController::new();
        let rows = Rc::new(headers([0, 35]));
        let names = Rc::clone(&rows);
        let list = match kind {
            Lazy::Measured => ListView::builder(60, ROW, move |index| {
                let height = if index == 35 { 100.0 } else { ROW };
                Some(sized_button(name(index, &names), height, &pressed))
            }),
            Lazy::Authored => ListView::varied_extent(
                60,
                TallAt {
                    index: 35,
                    extent: 100.0,
                },
                move |index| Some(button(name(index, &names), &pressed)),
            ),
        }
        .sticky_rows(rows)
        .controller(controller.clone());

        let mut t = show(list);
        // Scroll so Header 35 (100 px) sticks at y = 0..100, Row 36 sits at y = 40..60 (behind
        // Header 35), and Row 39 sits visibly at y = 100..120 right below Header 35.
        controller
            .jump_to(35.0 * ROW + 60.0)
            .expect("no build is running");
        t.pump();

        let header = t.rect(&find::button("Header 35"));
        assert_eq!(header.y, 0.0, "{kind:?}: Header 35 sticks");
        assert_eq!(header.height, 100.0, "{kind:?}: Header 35 is 100 px tall");
        let row36_before = t.rect(&find::button("Row 36"));
        assert!(
            row36_before.y < header.y + header.height,
            "{kind:?}: Row 36 starts behind Header 35 (y={})",
            row36_before.y
        );

        // Move focus onto the visible Row 39, then step backward with Shift+Tab into Row 36
        // behind Header 35.
        t.semantics_action(
            &find::button("Row 39"),
            flui_protocol::wire::ActionName::Focus,
        );
        t.expect(&find::button("Row 39"), matcher::focused());
        t.press_keys(&["Shift+Tab"]);
        t.expect(&find::button("Row 38"), matcher::focused());
        t.press_keys(&["Shift+Tab"]);
        t.expect(&find::button("Row 37"), matcher::focused());
        t.press_keys(&["Shift+Tab"]);
        t.expect(&find::button("Row 36"), matcher::focused());

        let row36_after = t.rect(&find::button("Row 36"));
        assert_eq!(
            row36_after.y,
            header.y + header.height,
            "{kind:?}: focusing Row 36 reveals it below Header 35"
        );

        // Moving focus onto Header 35 itself while it is stuck leaves the scroll offset unchanged.
        controller
            .jump_to(35.0 * ROW + 60.0)
            .expect("no build is running");
        t.pump();
        let offset_before_header = controller.pixels();
        t.semantics_action(
            &find::button("Header 35"),
            flui_protocol::wire::ActionName::Focus,
        );
        t.expect(&find::button("Header 35"), matcher::focused());
        assert_eq!(
            controller.pixels(),
            offset_before_header,
            "{kind:?}: focusing the stuck header itself leaves the scroll offset unchanged"
        );
        t.finish();
    }
}

/// Every row `ROW` high except `index`, which is `extent` high.
#[derive(Debug)]
struct TallAt {
    index: usize,
    extent: f64,
}

impl ItemExtentDelegate for TallAt {
    fn extent(&self, index: usize, _dimensions: &ItemExtentDimensions) -> f64 {
        if index == self.index {
            self.extent
        } else {
            ROW
        }
    }

    fn should_relayout(&self, _old: &dyn ItemExtentDelegate) -> bool {
        false
    }
}

/// A focusable measured `ListView::builder` reaches an unbuilt row with Page Down below its
/// section's stuck header, even when the header is taller than `item_extent_estimate`.
#[test]
fn focusable_measured_list_reveals_unbuilt_row_below_sticky_header() {
    let pressed = Pressed::default();
    let rows = Rc::new(headers([0, 15]));
    let names = Rc::clone(&rows);
    let list = ListView::builder(40, ROW, move |index| {
        let height = if index == 10 {
            1_000.0
        } else if index == 15 {
            100.0
        } else {
            ROW
        };
        Some(sized_button(name(index, &names), height, &pressed))
    })
    .sticky_rows(rows)
    .focusable(true);

    let mut t = show(list);
    t.press_keys(&["Tab"]);
    t.expect(&find::button("Header 0"), matcher::focused());
    t.press_keys(&["PageDown"]);
    t.expect(&find::button("Row 9"), matcher::focused());
    assert!(!announces(&mut t, "Row 18"), "row 18 is not built yet");
    t.press_keys(&["PageDown"]);
    t.expect(&find::button("Row 18"), matcher::focused());
    let header = t.rect(&find::button("Header 15"));
    assert_eq!(header.y, 0.0, "the section's header sticks");
    assert_eq!(header.height, 100.0);
    assert_eq!(
        t.rect(&find::button("Row 18")).y,
        header.y + header.height,
        "the revealed row starts below the header"
    );
    t.finish();
}

/// A list with sticky rows that shows all of them, in a scroll view that is the row of
/// another list, does not add its header to what the outer list keeps clear: focus on a nested
/// row that already stands in full at the outer list's edge scrolls nothing.
#[test]
fn a_nested_lists_sticky_header_does_not_hold_back_the_outer_list() {
    for (kind, shrink_wrap) in LISTS
        .into_iter()
        .flat_map(|kind| [(kind, true), (kind, false)])
    {
        let pressed = Pressed::default();
        let controller = ScrollController::new();
        let outer = ListView::builder(2, 400.0, move |index| {
            Some(match index {
                0 => {
                    let list =
                        sections_of(kind, 20, headers([0]), &pressed).shrink_wrap(shrink_wrap);
                    let list = if shrink_wrap {
                        list.boxed()
                    } else {
                        SizedBox::height(20.0 * ROW).child(list).boxed()
                    };
                    SingleChildScrollView::new().child(list).boxed()
                }
                _ => SizedBox::new(200.0, 400.0).boxed(),
            })
        })
        .controller(controller.clone());
        let mut t = show(outer);
        controller.jump_to(5.0 * ROW).expect("no build is running");
        t.pump();
        assert_eq!(
            t.rect(&find::button("Row 5")).y,
            0.0,
            "{kind:?}: premise: the row stands at the outer list's edge"
        );

        t.semantics_action(
            &find::button("Row 6"),
            flui_protocol::wire::ActionName::Focus,
        );
        t.expect(&find::button("Row 6"), matcher::focused());
        t.press_keys(&["Shift+Tab"]);
        t.expect(&find::button("Row 5"), matcher::focused());
        t.settle();
        assert_eq!(
            controller.pixels(),
            5.0 * ROW,
            "{kind:?}: the outer list has nothing to move for a row in full view"
        );
        t.finish();
    }
}

/// A viewport of slivers that is not one of the framework's scroll views: no scroll position moves
/// it.
#[derive(Clone)]
struct StillViewport(Vec<BoxedView>);

impl RenderView for StillViewport {
    type Protocol = BoxProtocol;
    type RenderObject = RenderViewport<FixedViewportOffset>;

    fn create_render_object(&self, _: &RenderObjectContext<'_>) -> Self::RenderObject {
        RenderViewport::with_offset(
            AxisDirection::TopToBottom,
            AxisDirection::LeftToRight,
            FixedViewportOffset::zero(),
        )
    }

    fn update_render_object(
        &self,
        _: &RenderObjectContext<'_>,
        _: &mut Self::RenderObject,
    ) -> RenderUpdateImpact {
        RenderUpdateImpact::NONE
    }

    fn has_children(&self) -> bool {
        !self.0.is_empty()
    }

    fn visit_child_views(&self, visitor: &mut dyn FnMut(&BoxedView)) {
        self.0.iter().for_each(visitor);
    }
}

impl View for StillViewport {
    fn create_element(self: Rc<Self>) -> ElementKind {
        ElementKind::render_variable(self)
    }
}

/// What a viewport pins it pins at its own edge, whatever the type of that viewport: focus on a row
/// that stands in full at the outer list's edge scrolls nothing.
#[test]
fn a_header_pinned_in_any_inner_viewport_does_not_hold_back_the_outer_list() {
    let controller = ScrollController::new();
    let pressed = Pressed::default();
    let outer = ListView::builder(2, 400.0, move |index| {
        Some(match index {
            0 => {
                let row = |index| {
                    let row = button(format!("Row {index}"), &pressed);
                    SliverToBoxAdapter::new().child(row).boxed()
                };
                let header = PinnedHeaderSliver::new(SizedBox::new(200.0, ROW)).boxed();
                let slivers = std::iter::once(header).chain((1..20).map(row)).collect();
                SizedBox::height(20.0 * ROW)
                    .child(StillViewport(slivers))
                    .boxed()
            }
            _ => SizedBox::new(200.0, 400.0).boxed(),
        })
    })
    .controller(controller.clone());
    let mut t = show(outer);
    controller.jump_to(5.0 * ROW).expect("no build is running");
    t.pump();
    assert_eq!(t.rect(&find::button("Row 5")).y, 0.0, "premise");
    t.semantics_action(
        &find::button("Row 6"),
        flui_protocol::wire::ActionName::Focus,
    );
    t.press_keys(&["Shift+Tab"]);
    t.expect(&find::button("Row 5"), matcher::focused());
    t.settle();
    assert_eq!(controller.pixels(), 5.0 * ROW);
    t.finish();
}
