//! `MenuAnchor`: a menu that hangs from the button its builder returns. Where
//! it opens, what choosing an item performs, what closes it, what its
//! builder sees of that, what its style sets, and that opening it costs the
//! same over a page of 30 rows and of 3000: it rebuilds the anchor and builds
//! the menu, and nothing of the page.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use flui_foundation::TextDirection;
use flui_foundation::geometry::{EdgeInsets, Offset};
use flui_objects::{CrossAxisAlignment, RenderBackdropFilter, RenderClipRRect, RenderDecoratedBox};
use flui_painting::DrawOp;
use flui_painting::paint::{FilterLength, ImageFilter};
use flui_painting::styling::{
    Border, BorderDirectional, BorderRadius, BorderRadiusExt, BorderSide, BorderStyle,
    BoxDecoration, BoxShadow, Color, DecorationGeometry,
};
use flui_painting::typography::TextStyle;
use flui_protocol::geometry::{LogicalPoint, LogicalRect};
use flui_protocol::locator::Locator;
use flui_protocol::wire::Role;
use flui_rendering::layout::Mounted;
use flui_testing::fixture::SharedSignal;
use flui_testing::scenario::{Find, HeldPointer, TestWindow, Tester, WindowSpec, find};
use flui_view::BoxedView;
use flui_view::prelude::*;
use flui_widgets::{
    Actions, CallbackAction, Column, Directionality, Expanded, Focus, GestureCommand, Intent,
    MenuAnchor, MenuHandle, MenuStyle, Padding, RawButton, SingleChildScrollView, SizedBox, Text,
    WidgetsApp,
};

/// Export the page as CSV.
#[derive(Clone, Copy, Debug)]
struct ExportCsv;
impl Intent for ExportCsv {}

/// Export the page as PDF.
#[derive(Clone, Copy, Debug)]
struct ExportPdf;
impl Intent for ExportPdf {}

const CSV: &str = "Export CSV";
const PDF: &str = "Export PDF";
/// The button's leading and top insets in the window, and its size.
const BUTTON: (f64, f64, f64, f64) = (20.0, 20.0, 100.0, 40.0);

/// What the commands did, in order.
type Log = Rc<RefCell<Vec<&'static str>>>;

/// One row of the page, counting its builds.
#[derive(Clone, StatelessView)]
struct CountedRow {
    builds: Rc<Cell<usize>>,
}

impl PartialEq for CountedRow {
    fn eq(&self, other: &Self) -> bool {
        // Never equal, so any rebuild above a row rebuilds the row.
        let _ = (self, other);
        false
    }
}

impl StatelessView for CountedRow {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        self.builds.set(self.builds.get() + 1);
        SizedBox::new(200.0, 2.0)
    }
}

/// How a scene is built.
#[derive(Clone)]
struct Scene {
    rows: usize,
    style: Option<MenuStyle>,
    offset: Offset<f64>,
    /// The button's top in the window.
    top: f64,
    direction: TextDirection,
    /// Whether the menu has its two items.
    items: bool,
    shown: SharedSignal<bool>,
}

impl Scene {
    fn new() -> Self {
        Self {
            rows: 3,
            style: None,
            offset: Offset::ZERO,
            top: BUTTON.1,
            direction: TextDirection::Ltr,
            items: true,
            shown: SharedSignal::new(true),
        }
    }

    fn top(mut self, top: f64) -> Self {
        self.top = top;
        self
    }

    fn no_items(mut self) -> Self {
        self.items = false;
        self
    }

    fn rtl(mut self) -> Self {
        self.direction = TextDirection::Rtl;
        self
    }

    fn rows(mut self, rows: usize) -> Self {
        self.rows = rows;
        self
    }

    fn style(mut self, style: MenuStyle) -> Self {
        self.style = Some(style);
        self
    }

    fn offset(mut self, dx: f64, dy: f64) -> Self {
        self.offset = Offset::new(dx, dy);
        self
    }

    /// The scene mounted in a 400 × 300 window: the export button with its
    /// menu over a page of counted rows.
    fn mount(self) -> Live {
        let log: Log = Rc::default();
        let builds = Rc::new(Cell::new(0));
        let seen: Rc<Cell<Option<bool>>> = Rc::default();
        let saw = Rc::clone(&seen);
        let mut anchor = MenuAnchor::new(move |menu, _ctx| {
            saw.set(Some(menu.is_open()));
            SizedBox::new(BUTTON.2, BUTTON.3)
                .child(RawButton::new(Text::new("Export")).on_pressed(move |ctx| menu.toggle(ctx)))
        })
        .offset(self.offset);
        if self.items {
            anchor = anchor
                .item(GestureCommand::new(CSV, ExportCsv))
                .item(GestureCommand::new(PDF, ExportPdf));
        }
        if let Some(style) = self.style.clone() {
            anchor = anchor.style(style);
        }
        let rows = (0..self.rows)
            .map(|_| {
                CountedRow {
                    builds: Rc::clone(&builds),
                }
                .boxed()
            })
            .collect::<Vec<_>>();
        let (csv, pdf) = (Rc::clone(&log), Rc::clone(&log));
        let shown = self.shown;
        let direction = self.direction;
        let page = Actions::new(Directionality::new(
            direction,
            Column::new((
                Padding::new(match direction {
                    TextDirection::Ltr => EdgeInsets::new(self.top, 0.0, 0.0, BUTTON.0),
                    TextDirection::Rtl => EdgeInsets::new(self.top, BUTTON.0, 0.0, 0.0),
                })
                .child(ToggledChild {
                    shown,
                    child: anchor.boxed(),
                }),
                Expanded::new(SingleChildScrollView::new().child(Column::new(rows))),
            ))
            .cross_axis_alignment(CrossAxisAlignment::Start),
        ))
        .action(CallbackAction::new(move |_ctx, _: &ExportCsv| {
            csv.borrow_mut().push(CSV);
        }))
        .action(CallbackAction::new(move |_ctx, _: &ExportPdf| {
            pdf.borrow_mut().push(PDF);
        }));
        let t = Tester::mount_in(
            WidgetsApp::new(page),
            TestWindow::new(WindowSpec::new(400, 300)),
        );
        let mut live = Live {
            t,
            log,
            builds,
            seen,
        };
        live.settle();
        live
    }
}

/// The anchor while `shown` holds true.
#[derive(Clone, StatefulView)]
struct ToggledChild {
    shown: SharedSignal<bool>,
    child: BoxedView,
}

struct ToggledChildState {
    shown: Signal<bool>,
}

impl StatefulView for ToggledChild {
    type State = ToggledChildState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        ToggledChildState {
            shown: self.shown.bind(ctx),
        }
    }
}

impl ViewState<ToggledChild> for ToggledChildState {
    fn build(&self, view: &ToggledChild, ctx: &dyn BuildContext) -> impl IntoView {
        if self.shown.get(ctx) {
            view.child.clone()
        } else {
            SizedBox::shrink().boxed()
        }
    }
}

impl std::fmt::Debug for ToggledChild {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ToggledChild")
    }
}

impl std::fmt::Debug for ToggledChildState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ToggledChildState")
    }
}

/// A mounted scene.
struct Live {
    t: Tester,
    log: Log,
    /// How many times the page's rows built, together.
    builds: Rc<Cell<usize>>,
    /// Whether the menu was open when the anchor's builder last ran.
    seen: Rc<Cell<Option<bool>>>,
}

impl Live {
    fn settle(&mut self) {
        for _ in 0..4 {
            self.t.pump_for(Duration::from_millis(16));
        }
    }

    fn click(&mut self, at: LogicalPoint) {
        let mouse = HeldPointer::mouse();
        mouse.press(&mut self.t, at);
        self.t.pump_for(Duration::from_millis(16));
        mouse.release(&mut self.t);
        self.settle();
    }

    fn press_export(&mut self) {
        self.t.tap(&find::button("Export"));
        self.settle();
    }

    fn menu(&mut self) -> Option<LogicalRect> {
        let menu = find::role(Role::Menu);
        if self.t.find_all(&menu.clone().all()).is_empty() {
            return None;
        }
        Some(self.t.rect(&menu))
    }

    fn item(&mut self, label: &str) -> LogicalRect {
        self.t.rect(&Find::from_locator(
            Locator::role(Role::MenuItem).name(label),
        ))
    }

    /// Whether the anchor's builder last saw the menu open.
    fn builder_saw_open(&self) -> Option<bool> {
        self.seen.get()
    }
}

fn center(rect: LogicalRect) -> LogicalPoint {
    LogicalPoint::new(rect.x + rect.width / 2.0, rect.y + rect.height / 2.0)
}

/// A press on the button opens the menu below it, its leading edge under
/// the button's, moved by the anchor's offset; a second press (on the
/// barrier over the button) closes it.
///
/// Red-check: drop the offset from the placement (the second row's menu
/// stands at the button's bottom).
/// ```diff
/// src/menu_anchor.rs
/// -            offset: view.offset,
/// +            offset: Offset::ZERO,
/// ```
#[test]
fn a_press_on_the_button_opens_the_menu_below_it() {
    for (name, scene, dx, dy) in [
        ("no offset", Scene::new(), 0.0, 0.0),
        ("an offset", Scene::new().offset(6.0, 4.0), 6.0, 4.0),
    ] {
        let mut live = scene.mount();
        assert!(live.menu().is_none(), "{name}: the menu starts closed");
        // The page below an open menu is hidden from assistive technology,
        // the button with it.
        let button = live.t.rect(&find::button("Export"));
        live.press_export();
        let menu = live.menu().expect("the press opened the menu");
        assert!(
            (menu.x - (button.x + dx)).abs() < 0.5,
            "{name}: the menu's left edge is under the button's: {menu:?} {button:?}"
        );
        assert!(
            (menu.y - (button.y + button.height + dy)).abs() < 0.5,
            "{name}: the menu hangs from the button's bottom: {menu:?} {button:?}"
        );
        live.click(center(button));
        assert!(
            live.menu().is_none(),
            "{name}: the second press closed the menu"
        );
        assert!(live.log.borrow().is_empty(), "{name}: no command ran");
    }
}

/// Choosing an item closes the menu and performs its command through the
/// actions where the anchor is mounted.
///
/// Red-check: perform the item's command through no chain (the log stays
/// empty).
/// ```diff
/// src/menu_anchor.rs
/// -        let menu = menu_items(view.entries.iter(), chain.as_ref(), |command| {
/// +        let menu = menu_items(view.entries.iter(), None, |command| {
/// ```
#[test]
fn choosing_an_item_closes_the_menu_and_performs_its_command() {
    let mut live = Scene::new().mount();
    live.press_export();
    let pdf = live.item(PDF);
    live.click(center(pdf));
    assert_eq!(*live.log.borrow(), vec![PDF]);
    assert!(live.menu().is_none(), "the choice closed the menu");
}

/// The builder reads whether the menu is open, and reads it again however
/// the menu closed: a choice, Escape, a tap outside.
///
/// Red-check: stop the session rebuilding its anchor on a change (the
/// builder last saw the menu open after Escape).
/// ```diff
/// src/popup_menu.rs
/// -            watcher.schedule(RebuildReason::StateChange);
/// +            let _ = watcher;
/// ```
#[test]
fn the_builder_sees_the_menu_open_and_closed_however_it_closed() {
    let mut live = Scene::new().mount();
    assert_eq!(live.builder_saw_open(), Some(false));
    live.press_export();
    assert_eq!(
        live.builder_saw_open(),
        Some(true),
        "opening rebuilt the anchor"
    );

    live.t.press_keys(&["Escape"]);
    live.settle();
    assert!(live.menu().is_none(), "Escape closed the menu");
    assert_eq!(
        live.builder_saw_open(),
        Some(false),
        "Escape rebuilt the anchor"
    );

    live.press_export();
    live.click(LogicalPoint::new(350.0, 280.0));
    assert!(live.menu().is_none(), "a tap outside closed the menu");
    assert_eq!(
        live.builder_saw_open(),
        Some(false),
        "the tap outside rebuilt the anchor"
    );

    live.press_export();
    let csv = live.item(CSV);
    live.click(center(csv));
    assert_eq!(
        live.builder_saw_open(),
        Some(false),
        "the choice rebuilt the anchor"
    );
    assert_eq!(*live.log.borrow(), vec![CSV]);
}

/// The style's width and item height size the menu, and its padding
/// surrounds the items.
///
/// Red-check: ignore the style's width (the menu is as wide as its widest
/// label).
/// ```diff
/// src/popup_menu.rs
/// -        let sized = match style.width {
/// +        let sized = match None::<f64> {
/// ```
#[test]
fn the_style_sizes_the_menu_and_its_items() {
    let style = MenuStyle::new()
        .surface(BoxDecoration::with_color(Color::rgb(250, 250, 250)))
        .padding(EdgeInsets::all(4.0))
        .width(160.0)
        .item_height(36.0)
        .hover(Color::rgb(240, 240, 240));
    let mut live = Scene::new().style(style).mount();
    live.press_export();
    let menu = live.menu().expect("the press opened the menu");
    assert!((menu.width - 160.0).abs() < 0.5, "{menu:?}");
    assert!(
        (menu.height - (2.0 * 4.0 + 2.0 * 36.0)).abs() < 0.5,
        "{menu:?}"
    );
    let csv = live.item(CSV);
    assert!((csv.height - 36.0).abs() < 0.5, "{csv:?}");
    assert!((csv.y - (menu.y + 4.0)).abs() < 0.5, "{csv:?} {menu:?}");
}

/// A surface with a rule at the start of its lines has it at the side the text of the page
/// starts at.
#[test]
fn the_menus_surface_follows_the_text() {
    let rule = Some(BorderSide::new(Color::GREEN, 4.0, BorderStyle::Solid));
    let drawn = |direction, surface: DecorationGeometry| {
        let mut scene = Scene::new().style(MenuStyle::new().surface(surface));
        scene.direction = direction;
        let mut live = scene.mount();
        live.press_export();
        assert!(live.menu().is_some(), "the press opened the menu");
        let list = live.t.frame().draw_list();
        list.iter().map(|command| format!("{command:?}")).collect()
    };
    let start = BorderDirectional::new(rule, None, None, None);
    for (direction, physical, other) in [
        (
            TextDirection::Ltr,
            Border::new(None, None, None, rule),
            Border::new(None, rule, None, None),
        ),
        (
            TextDirection::Rtl,
            Border::new(None, rule, None, None),
            Border::new(None, None, None, rule),
        ),
    ] {
        let logical: Vec<String> =
            drawn(direction, BoxDecoration::directional().border(start).into());
        let of = |border| BoxDecoration::new().set_border(Some(border)).into();
        assert_eq!(logical, drawn(direction, of(physical)), "{direction:?}");
        assert_ne!(logical, drawn(direction, of(other)), "{direction:?}");
    }
}

/// Unmounting the anchor closes its menu.
///
/// Red-check: leave the session alone in the anchor's dispose (the menu
/// stays).
/// ```diff
/// src/menu_anchor.rs
///  drop(outgoing);
/// -self.shared.session.close_current();
/// ```
#[test]
fn unmounting_the_anchor_closes_its_menu() {
    let scene = Scene::new();
    let shown = scene.shown.clone();
    let mut live = scene.mount();
    live.press_export();
    assert!(live.menu().is_some());
    shown.set(false);
    live.settle();
    assert!(live.menu().is_none(), "the anchor took its menu with it");
}

/// Opening the menu builds no row of the page, and costs the same over 30
/// rows as over 3000: it rebuilds the anchor and builds the menu.
///
/// Red-check: have an element's update rebuild its child whether or not the
/// view is the one it holds (the rows build again as the menu opens).
/// ```diff
/// /crates/flui-view/src/element/dispatch.rs
/// -        && core.is_taken_from(shared)
/// +        && false
/// +        && core.is_taken_from(shared)
/// ```
#[test]
fn opening_the_menu_costs_the_same_over_any_page() {
    let mut costs = Vec::new();
    for rows in [30, 3000] {
        let mut live = Scene::new().rows(rows).mount();
        let built = live.builds.get();
        let measured = live.t.measure(|t| {
            t.tap(&find::button("Export"));
            for _ in 0..4 {
                t.pump_for(Duration::from_millis(16));
            }
        });
        assert!(live.menu().is_some(), "{rows} rows: the menu opened");
        assert_eq!(
            live.builds.get(),
            built,
            "{rows} rows: opening the menu built no row of the page"
        );
        let report = measured
            .report()
            .expect("a headless window reads its totals")
            .clone();
        costs.push((rows, report));
    }
    let (small, large) = (&costs[0].1, &costs[1].1);
    assert!(
        small.build.builds_run > 0 && small.pipeline.nodes_laid_out > 0,
        "the window measured the opening: {small:#?}"
    );
    assert_eq!(
        small.build.builds_run, large.build.builds_run,
        "builds: {small:#?} {large:#?}"
    );
    assert_eq!(
        small.build.elements_built, large.build.elements_built,
        "elements: {small:#?} {large:#?}"
    );
    assert_eq!(
        small.pipeline.nodes_laid_out, large.pipeline.nodes_laid_out,
        "layout: {small:#?} {large:#?}"
    );
    assert_eq!(
        small.pipeline.nodes_painted, large.pipeline.nodes_painted,
        "paint: {small:#?} {large:#?}"
    );
}

/// A menu with no room below its button flips above it and keeps the
/// offset's gap there, as it does below.
///
/// Red-check: translate the anchor by the offset instead of widening it
/// (the flipped menu overlaps the button by the gap).
/// ```diff
/// src/popup_menu.rs
/// -            shifted.top() - self.offset.dy,
/// +            shifted.top() + self.offset.dy,
/// ```
#[test]
fn a_flipped_menu_keeps_its_gap_above_the_button() {
    let mut live = Scene::new().top(240.0).offset(0.0, 4.0).mount();
    let button = live.t.rect(&find::button("Export"));
    live.press_export();
    let menu = live.menu().expect("the press opened the menu");
    assert!(
        (menu.y + menu.height - (button.y - 4.0)).abs() < 0.5,
        "the menu stands 4 above the button: {menu:?} {button:?}"
    );
}

/// Right to left, the menu starts at the button's right edge and the
/// offset's `dx` moves it to the left.
///
/// Red-check: apply `dx` the same way in both directions (the menu moves
/// right, past the button's edge).
/// ```diff
/// src/popup_menu.rs
/// -            TextDirection::Rtl => -self.offset.dx,
/// +            TextDirection::Rtl => self.offset.dx,
/// ```
#[test]
fn the_offset_follows_the_reading_direction() {
    let mut live = Scene::new().rtl().offset(6.0, 4.0).mount();
    let button = live.t.rect(&find::button("Export"));
    live.press_export();
    let menu = live.menu().expect("the press opened the menu");
    assert!(
        (menu.x + menu.width - (button.x + button.width - 6.0)).abs() < 0.5,
        "the menu's right edge is 6 left of the button's: {menu:?} {button:?}"
    );
    assert!(
        (menu.y - (button.y + button.height + 4.0)).abs() < 0.5,
        "{menu:?} {button:?}"
    );
}

/// An anchor with no items opens nothing, and its builder keeps seeing it
/// closed.
///
/// Red-check: drop the check for an empty menu (an empty panel opens).
/// ```diff
/// src/menu_anchor.rs
/// -        if menu.items.is_empty() {
/// +        if false {
/// ```
#[test]
fn a_menu_with_no_items_does_not_open() {
    let mut live = Scene::new().no_items().mount();
    live.press_export();
    assert!(live.menu().is_none(), "no menu opened");
    assert_eq!(live.builder_saw_open(), Some(false));
}

/// Each setter of `MenuStyle` keeps the value it is given, and a width,
/// item height or padding that is not finite and positive leaves the
/// style as it was; a label style without a colour keeps the menu's.
///
/// Red-check: keep any width `width` is given (a NaN width is kept).
/// ```diff
/// src/popup_menu.rs
/// -        self.width = (width.is_finite() && width > 0.0).then_some(width);
/// +        self.width = Some(width);
/// ```
#[test]
fn a_menu_style_keeps_its_values_and_refuses_the_rest() {
    let plain = MenuStyle::new();
    let red = Color::rgb(200, 0, 0);
    let rows: [(&str, MenuStyle, bool); 18] = [
        ("default", MenuStyle::default(), true),
        (
            "surface",
            plain.clone().surface(BoxDecoration::with_color(red)),
            false,
        ),
        (
            "padding",
            plain.clone().padding(EdgeInsets::all(2.0)),
            false,
        ),
        (
            "negative padding",
            plain
                .clone()
                .padding(EdgeInsets::all(-2.0))
                .padding(EdgeInsets::symmetric(4.0, 0.0)),
            true,
        ),
        (
            "NaN padding",
            plain
                .clone()
                .padding(EdgeInsets::new(f64::NAN, 0.0, 4.0, 0.0))
                .padding(EdgeInsets::symmetric(4.0, 0.0)),
            true,
        ),
        ("width", plain.clone().width(160.0), false),
        ("NaN width", plain.clone().width(f64::NAN), true),
        ("zero width", plain.clone().width(0.0), true),
        ("item height", plain.clone().item_height(36.0), false),
        (
            "infinite item height",
            plain.clone().item_height(f64::INFINITY),
            true,
        ),
        (
            "item padding",
            plain.clone().item_padding(EdgeInsets::all(2.0)),
            false,
        ),
        ("hover", plain.clone().hover(red), false),
        ("hover label", plain.clone().hover_label(red), false),
        (
            "backdrop",
            plain
                .clone()
                .backdrop(ImageFilter::blur(FilterLength::new(2.0))),
            false,
        ),
        (
            "item radius",
            plain.clone().item_radius(BorderRadius::circular(6.0)),
            false,
        ),
        (
            "label without a colour",
            plain.clone().label(TextStyle::default()),
            true,
        ),
        (
            "label with a colour",
            plain.clone().label(TextStyle::default().with_color(red)),
            false,
        ),
        (
            "label size",
            plain
                .clone()
                .label(TextStyle::default().with_font_size(20.0)),
            false,
        ),
    ];
    for (name, style, same) in rows {
        assert_eq!(style == plain, same, "{name}: {style:?}");
    }
    let padded = plain
        .clone()
        .padding(EdgeInsets::new(f64::NAN, -1.0, 4.0, 3.0));
    assert_eq!(
        padded,
        plain.padding(EdgeInsets::new(0.0, 0.0, 4.0, 3.0)),
        "each refused side is none, the others are kept"
    );
}

/// An item takes the style's hover colour, in its own bounds, while the
/// mouse is over it, and gives it up when the mouse leaves.
///
/// Red-check: never wrap the row in its mouse region (no hover colour is
/// drawn).
/// ```diff
/// src/popup_menu.rs
/// -        let row = if style.hover.is_some() || view.pointed.is_some() {
/// +        let row = if false {
/// ```
#[test]
fn an_item_takes_the_hover_colour_under_the_mouse() {
    let hover = Color::rgb(1, 2, 3);
    let style = MenuStyle::new().width(160.0).item_height(36.0).hover(hover);
    let mut live = Scene::new().style(style).mount();
    live.press_export();
    let csv = live.item(CSV);
    let mouse = HeldPointer::mouse();
    mouse.move_to(&mut live.t, center(csv));
    live.settle();
    let drawn = live
        .t
        .frame()
        .draw_commands(&find::root())
        .expect("the window is drawn")
        .rects_of(hover);
    let [rect] = drawn.as_slice() else {
        panic!("one item takes the hover colour: {drawn:?}");
    };
    assert!(
        (rect.top() - csv.y).abs() < 0.5 && (rect.height() - csv.height).abs() < 0.5,
        "the hovered item is the one under the mouse: {rect:?} {csv:?}"
    );
    mouse.move_to(&mut live.t, LogicalPoint::new(390.0, 290.0));
    live.settle();
    let drawn = live
        .t
        .frame()
        .draw_commands(&find::root())
        .expect("the window is drawn")
        .rects_of(hover);
    assert!(drawn.is_empty(), "the item gave the colour up: {drawn:?}");
}

/// The label of the item under the mouse takes the style's hover label colour
/// with the hover colour, and no other label does.
///
/// Red-check: colour every label as if under the mouse; none.
/// ```diff
/// src/popup_menu.rs
/// -            self.hover_label.filter(|_| lit)
/// +            self.hover_label
/// ```
/// ```diff
/// src/popup_menu.rs
/// -            self.hover_label.filter(|_| lit)
/// +            None
/// ```
#[test]
fn the_label_under_the_mouse_takes_its_own_colour() {
    let (plain, lit) = (Color::rgb(4, 5, 6), Color::rgb(7, 8, 9));
    let style = MenuStyle::new()
        .hover(Color::rgb(1, 2, 3))
        .hover_label(lit)
        .label(TextStyle::default().with_color(plain));
    let mut live = Scene::new().style(style).mount();
    live.press_export();
    let csv = live.item(CSV);
    let labels = |live: &mut Live| {
        let drawn = live
            .t
            .frame()
            .draw_commands(&find::role(Role::Menu))
            .expect("the menu is drawn");
        let mut counts = (0, 0);
        for command in &drawn {
            if let DrawOp::Paragraph { fill, .. } = &command.op {
                counts.0 += usize::from(fill.color() == Some(plain));
                counts.1 += usize::from(fill.color() == Some(lit));
            }
        }
        counts
    };
    assert_eq!(labels(&mut live), (2, 0), "no item is under the mouse");
    let mouse = HeldPointer::mouse();
    mouse.move_to(&mut live.t, center(csv));
    live.settle();
    assert_eq!(labels(&mut live), (1, 1), "one is");
}

/// A row taller than the style's item height keeps its label whole: the height is
/// the least a row takes.
///
/// Red-check: hold the row to the height.
/// ```diff
/// src/popup_menu.rs
/// -        let height = BoxConstraints::new(0.0, f64::INFINITY, height, f64::INFINITY);
/// +        let height = BoxConstraints::new(0.0, f64::INFINITY, height, height);
/// ```
#[test]
fn a_row_grows_with_a_label_taller_than_its_height() {
    let style = MenuStyle::new()
        .item_height(20.0)
        .item_padding(EdgeInsets::symmetric(4.0, 8.0))
        .label(TextStyle::default().with_font_size(40.0));
    let mut live = Scene::new().style(style).mount();
    live.press_export();
    let csv = live.item(CSV);
    assert!(csv.height > 40.0 + 2.0 * 4.0, "{csv:?}");
}

/// A menu with a backdrop filters what lies under its surface, within the
/// surface's corners, and casts its shadow outside that clip.
///
/// Red-check: leave the filter unclipped; leave the shadow inside the clip.
/// ```diff
/// src/popup_menu.rs
/// -            .border_radius(radius.unwrap_or(BorderRadius::ZERO))
/// +            .border_radius(BorderRadius::ZERO)
/// ```
/// ```diff
/// src/popup_menu.rs
/// -    let shadow = pane.box_shadow.take();
/// +    let shadow = None;
/// ```
#[test]
fn a_backdrop_is_filtered_within_the_surface_s_corners() {
    let shadow = BoxShadow::new(Color::rgb(9, 9, 9), Offset::ZERO, 4.0, 0.0);
    let surface = BoxDecoration::with_color(Color::rgba(250, 250, 250, 100))
        .set_border_radius(Some(BorderRadius::circular(8.0)))
        .set_box_shadow(Some(vec![shadow]));
    let style = MenuStyle::new()
        .surface(surface)
        .backdrop(ImageFilter::blur(FilterLength::new(2.0)));
    let mut live = Scene::new().style(style).mount();
    live.press_export();
    let menu = live.menu().expect("the press opened the menu");
    let mut frame = live.t.frame();
    let glass = frame
        .only::<Mounted<RenderBackdropFilter>>()
        .expect("one backdrop is filtered");
    assert_eq!(
        glass.size.map(|size| (size.width, size.height)),
        Some((menu.width, menu.height)),
        "the filter covers the menu"
    );
    let clips = frame.read_all::<Mounted<RenderClipRRect>, f64>(|clip| {
        clip.configuration().shape().0.top_left.x
    });
    assert_eq!(
        clips
            .iter()
            .map(|(_, radius)| *radius)
            .collect::<Vec<f64>>(),
        [8.0],
        "the filter ends at the surface's corners"
    );
    let decorations = frame.read_all::<Mounted<RenderDecoratedBox>, (bool, bool)>(|decorated| {
        let decoration = decorated.configuration().decoration();
        (decoration.color.is_some(), decoration.box_shadow.is_some())
    });
    assert!(
        decorations.iter().any(|(_, seen)| *seen == (false, true))
            && decorations.iter().any(|(_, seen)| *seen == (true, false)),
        "the shadow is cast around the clip and the surface drawn inside: {decorations:?}"
    );
}

/// The application closes a menu as it hears that the menu takes the focus,
/// and panics: the page of the menu, which is not built yet, does not stay.
///
/// Red-check: build the page of a menu nobody has open.
/// ```diff
/// src/popup_menu.rs
/// -        if !self.session.is_current(&self.menu)
/// +        if false
/// ```
#[test]
fn a_menu_closed_as_it_opens_does_not_stay_after_a_panic() {
    let menu: Rc<RefCell<Option<MenuHandle>>> = Rc::default();
    let armed = Rc::new(Cell::new(false));
    let (handle, fails) = (Rc::clone(&menu), Rc::clone(&armed));
    let anchor = MenuAnchor::new(move |menu, _ctx| {
        handle.replace(Some(menu.clone()));
        SizedBox::new(100.0, 40.0)
            .child(RawButton::new(Text::new("Export")).on_pressed(move |ctx| menu.open(ctx)))
    })
    .item(GestureCommand::new(CSV, ExportCsv));
    let page = Focus::new(anchor)
        .can_request_focus(false)
        .on_focus_change(move |ctx, _has| {
            if fails.take() {
                menu.borrow().as_ref().expect("built").close(ctx);
                panic!("the application's");
            }
        });
    let mut t = Tester::mount_in(
        WidgetsApp::new(page),
        TestWindow::new(WindowSpec::new(400, 300)),
    );
    t.pump_for(Duration::from_millis(16));
    t.press_keys(&["Tab"]);
    armed.set(true);
    let _ = flui_foundation::panic::catch(|| t.press_keys(&["Enter"]));
    assert!(!armed.get(), "the listener ran");
    for _ in 0..4 {
        t.pump_for(Duration::from_millis(16));
    }
    let item = Find::from_locator(Locator::role(Role::MenuItem).name(CSV));
    let shown = t.find_all(&item.all()).len();
    assert_eq!(shown, 0);
    t.finish_unchecked("the application's own panic is in the log");
}

/// A menu closes as the user goes to another window, and the focus is where it
/// was as they come back.
///
/// Red-check: leave the menu's page without a word of its window.
/// ```diff
/// src/popup_menu.rs
/// -            _window: as_the_user_leaves(ctx, left),
/// +            _window: None,
/// ```
#[test]
fn a_menu_closes_as_the_user_leaves_the_window() {
    let mut live = Scene::new().mount();
    live.t.press_keys(&["Tab", "Enter"]);
    live.settle();
    assert!(live.menu().is_some());
    live.t.platform().set_window_focused(false);
    live.settle();
    assert!(live.menu().is_none());
    live.t.platform().set_window_focused(true);
    live.t.press_keys(&["Enter"]);
    live.settle();
    assert!(live.menu().is_some(), "the button has the focus again");
    live.t.press_keys(&["Escape"]);
    live.t.finish();
}
