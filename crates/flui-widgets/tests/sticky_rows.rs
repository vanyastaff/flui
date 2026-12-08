//! Lazy lists with sticky rows mounted as an application mounts them: the header of the current
//! section stays built, painted and hit at the leading edge however far its own row has left the
//! band, the lazy element keeps it beside its held children, and a reveal stops below it. The
//! layout is pinned by the `harness_sticky_row_*` rows of `flui-objects`.

use std::cell::RefCell;
use std::rc::Rc;

use flui_foundation::geometry::Size;
use flui_testing::fixture::Constrain;
use flui_testing::scenario::{Tester, find, matcher};
use flui_view::ViewExt;
use flui_widgets::prelude::*;
use flui_widgets::{ItemExtentDelegate, ItemExtentDimensions, StickyRows};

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

/// A lazy list of `count` rows `ROW` high whose sections start at `rows`.
fn sections(count: usize, rows: StickyRows, pressed: &Pressed) -> ListView {
    let rows = Rc::new(rows);
    let names = Rc::clone(&rows);
    let pressed = Rc::clone(pressed);
    ListView::builder(count, ROW, move |index| {
        Some(button(name(index, &names), &pressed))
    })
    .sticky_rows(rows)
}

/// Whether the semantics tree has a button `label`.
fn announces(t: &mut Tester, label: &str) -> bool {
    !t.find_all(&find::button(label).all()).is_empty()
}

/// A section of a thousand rows scrolled to its end: its header, 19,800 px above the band, is
/// built, painted at the leading edge and takes the press over the row it covers.
#[test]
fn a_sticky_header_far_above_the_band_stays_built_and_painted() {
    let pressed = Pressed::default();
    let controller = ScrollController::new();
    let mut t = show(sections(1_100, headers([0, 1_000]), &pressed).controller(controller.clone()));
    controller
        .jump_to(990.0 * ROW)
        .expect("no build is running");
    t.pump();
    assert!(!announces(&mut t, "Row 1"), "the band is the window");
    assert_eq!(t.rect(&find::button("Header 0")).y, 0.0);
    assert_eq!(t.rect(&find::button("Row 999")).y, 180.0);
    let painted = t
        .frame()
        .draw_commands(&find::button("Header 0"))
        .expect("the header is built");
    assert!(!painted.is_empty(), "the stuck header is painted");

    t.tap(&find::button("Header 0"));
    assert!(
        t.try_tap(&find::button("Row 990")).is_err(),
        "the row under the header takes no hit"
    );
    assert_eq!(*pressed.borrow(), ["Header 0"]);
    t.finish();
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
/// Ten thousand sections of three rows. A jump to the middle asks the builder only for rows near
/// the window, and leaves as many elements built as the same list without sticky rows mounted
/// at that offset: the rows the jump left are released and no other header is kept.
#[test]
fn a_list_of_ten_thousand_sections_builds_only_its_window() {
    const SECTIONS: usize = 10_000;
    // Row 15,001: the middle of section 5,000, whose header 15,000 is a row above the window.
    const MIDDLE: f64 = 15_001.0 * ROW;
    let builds = Rc::new(RefCell::new(Vec::new()));
    let rows = Rc::new(headers((0..SECTIONS).map(|section| section * 3)));
    let list = |asked: Option<&Rc<RefCell<Vec<usize>>>>| {
        let names = Rc::clone(&rows);
        let asked = asked.map(Rc::clone);
        ListView::builder(SECTIONS * 3, ROW, move |index| {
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

    let mut plain =
        show(list(None).controller(ScrollController::with_initial_scroll_offset(MIDDLE)));
    let window_elements = plain.frame().element_count();
    plain.finish();

    let controller = ScrollController::new();
    let mut t = show(
        list(Some(&builds))
            .sticky_rows(Rc::clone(&rows))
            .controller(controller.clone()),
    );
    builds.borrow_mut().clear();
    controller.jump_to(MIDDLE).expect("no build is running");
    t.pump();
    assert_eq!(t.rect(&find::text("Header 15000")).y, 0.0);
    let built = builds.borrow();
    assert!(
        built.len() <= 60,
        "a jump builds the window, not the sections: {} rows",
        built.len()
    );
    assert!(
        built.iter().all(|&index| index.abs_diff(15_001) < 60),
        "every row built is near the window: {built:?}"
    );
    drop(built);
    assert_eq!(
        t.frame().element_count(),
        window_elements,
        "the sticky list keeps nothing built beyond its window"
    );
    t.finish();
}
