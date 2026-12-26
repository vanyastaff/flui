//! Pages that hang from an anchor, a menu's among them, on popups of their
//! window past its edge, where the window has a screen around it (ADR-0536).
//! Their places inside the window are in `menu_anchor`, `context_menu_area`
//! and `anchored_placement`.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use flui_foundation::geometry::{Offset, Point, Rect, Size};
use flui_foundation::{PopupId, TextDirection};
use flui_interaction::events::{PointerKind, make_down_event_for_id, make_up_event_for_id};
use flui_interaction::ids::{InputSurface, PointerId};
use flui_interaction::testing::input::KeyEventBuilder;
use flui_platform::input::keyboard::{Code, Key, NamedKey};
use flui_platform::popup::{PopupArea, PopupDismissal, PopupEvent, PopupShow, WorkAreas};
use flui_platform::{PlatformInput, WindowExtent, WindowMode};
use flui_testing::host::{HeadlessHost, HeadlessWindow};
use flui_testing::widgets::SharedSignal;
use flui_view::prelude::*;
use flui_view::{BoxedView, WindowHandle};
use flui_widgets::{
    Actions, Align, CallbackAction, DefaultTextStyle, Directionality, GestureCommand, Intent,
    MenuAnchor, PageHandle, PlacementSide, PopupPlacement, PopupRoute, RawButton, SizedBox, Text,
    WidgetsApp,
};

const TICK: Duration = Duration::from_millis(16);
/// The window's size, and the button in its bottom left corner.
const WINDOW: (u32, u32) = (200, 100);
const BUTTON: Rect = Rect {
    min: Point::new(0.0, 60.0),
    max: Point::new(100.0, 100.0),
};

/// A screen of 1000 by 800 around the window, 100 to its left and above it.
fn screen() -> PopupArea {
    let area = Rect::from_ltrb(-100.0, -100.0, 900.0, 700.0);
    PopupArea::Screen(WorkAreas::try_new([area]).expect("an area"))
}

/// A window of [`WINDOW`]'s size showing `page`, with the area around
/// it reports.
fn open(page: impl IntoView, area: Option<PopupArea>) -> HeadlessHost {
    let mut window = HeadlessWindow::new(WINDOW.0, WINDOW.1);
    if let Some(area) = area {
        window = window.with_popups(area);
    }
    let mut host = HeadlessHost::new(window);
    host.attach(&WidgetsApp::new(page))
        .expect("a fresh host has no root");
    settle(&mut host);
    host
}

fn settle(host: &mut HeadlessHost) {
    for _ in 0..4 {
        let _ = host.pump(TICK);
    }
}

/// A tap at (`x`, `y`) of `surface`.
fn tap(host: &mut HeadlessHost, surface: Option<PopupId>, x: f64, y: f64) {
    let (id, at) = (
        PointerId::try_from(4_u64).expect("nonzero pointer"),
        Offset::new(x, y),
    );
    for event in [
        make_down_event_for_id(id, at, PointerKind::Touch),
        make_up_event_for_id(id, at, PointerKind::Touch),
    ] {
        let event = PlatformInput::Pointer(event.expect("finite"));
        match surface {
            Some(popup) => host.dispatch_on(InputSurface::Popup(popup), event),
            None => host.dispatch(event),
        }
    }
}

/// The one popup the window shows.
fn shown(host: &HeadlessHost) -> PopupShow {
    let mut popups = host.window().popups();
    assert_eq!(popups.len(), 1, "{popups:?}");
    popups.remove(0)
}

fn shows_none(host: &HeadlessHost) -> bool {
    host.window().popups().is_empty()
}

/// The page's rectangle in the window, as the window was asked for it.
fn rect(show: &PopupShow) -> Rect {
    let at = show.page.at.expect("placed in the frame");
    let size = show.page.size.get();
    Rect::from_ltwh(at.x, at.y, size.width, size.height)
}

#[derive(Clone, Copy, Debug)]
struct Export;
impl Intent for Export {}

/// A button in the window's bottom left corner with a menu of two items, and
/// what choosing one did.
fn menu() -> (impl IntoView, Rc<Cell<u32>>) {
    let exports = Rc::new(Cell::new(0));
    let count = Rc::clone(&exports);
    let anchor = MenuAnchor::new(|menu, _ctx| {
        SizedBox::new(BUTTON.width(), BUTTON.height())
            .child(RawButton::new(Text::new("Export")).on_pressed(move |ctx| menu.toggle(ctx)))
    })
    .item(GestureCommand::new("Export CSV", Export))
    .item(GestureCommand::new("Export PDF", Export));
    let page =
        Actions::new(in_the_corner(anchor)).action(CallbackAction::new(move |_ctx, _: &Export| {
            count.set(count.get() + 1);
        }));
    (page, exports)
}

fn in_the_corner(child: impl IntoView) -> BoxedView {
    let corner = Align::new(flui_painting::Alignment::BOTTOM_LEFT).child(child);
    Directionality::new(TextDirection::Ltr, corner).boxed()
}

fn press_button(host: &mut HeadlessHost) {
    tap(host, None, 50.0, 80.0);
}

/// Red-check: clamp the page to the overlay, or show it a frame late.
#[test]
fn a_menu_at_the_window_edge_opens_past_it() {
    let (page, exports) = menu();
    let mut host = open(page, Some(screen()));
    press_button(&mut host);
    let _ = host.pump(TICK);
    let show = shown(&host);
    assert_eq!(show.page.anchor, BUTTON);
    let menu = rect(&show);
    assert_eq!((menu.left(), menu.top()), (0.0, 100.0), "under the button");
    assert!(menu.height() >= 96.0, "both items whole: {menu:?}");

    // A press past the window's edge hits the second item.
    tap(&mut host, Some(show.id), 20.0, menu.height() - 20.0);
    settle(&mut host);
    assert_eq!(exports.get(), 1);
    assert!(shows_none(&host), "choosing closes the menu");

    press_button(&mut host);
    settle(&mut host);
    assert_ne!(shown(&host).id, show.id, "a popup of its own");
    // The barrier is in the window.
    tap(&mut host, None, 150.0, 10.0);
    settle(&mut host);
    assert!(shows_none(&host));
    assert_eq!(exports.get(), 1);
}

/// Red-check: open the popup without asking the window for its area.
#[test]
fn a_menu_falls_back_into_the_overlay_where_no_surface_is_offered() {
    let output = WindowExtent::try_new(Size::new(1000.0, 800.0)).expect("an extent");
    for area in [None, Some(PopupArea::Compositor { output })] {
        let (page, exports) = menu();
        let mut host = open(page, area.clone());
        press_button(&mut host);
        settle(&mut host);
        assert!(shows_none(&host), "{area:?}");
        // The menu, too tall for the window, hangs over the button.
        tap(&mut host, None, 20.0, 50.0);
        settle(&mut host);
        assert_eq!(exports.get(), 1, "{area:?}: an item inside the window");
    }
}

/// The window's page: what it opens and where it says so.
#[derive(Clone, StatefulView)]
struct Opener {
    route: Rc<dyn Fn() -> PopupRoute<u32>>,
    window: Rc<RefCell<Option<WindowHandle>>>,
    page: Rc<RefCell<Option<PageHandle>>>,
    result: Rc<RefCell<Option<flui_widgets::RouteResult<u32>>>>,
}

struct OpenerState;

impl StatefulView for Opener {
    type State = OpenerState;
    fn create_state(&self, ctx: &dyn LifecycleContext) -> OpenerState {
        self.window.replace(ctx.window());
        OpenerState
    }
}

impl ViewState<Opener> for OpenerState {
    fn build(&self, view: &Opener, ctx: &dyn BuildContext) -> impl IntoView {
        view.page.replace(PageHandle::of(ctx));
        in_the_corner(SizedBox::new(BUTTON.width(), BUTTON.height()))
    }
}

impl Opener {
    fn new(route: impl Fn() -> PopupRoute<u32> + 'static) -> Self {
        Self {
            route: Rc::new(route),
            window: Rc::default(),
            page: Rc::default(),
            result: Rc::default(),
        }
    }

    fn push(&self) {
        let page = self.page.borrow().clone().expect("built");
        let result = page.push_popup((self.route)()).expect("the page is up");
        self.result.replace(Some(result));
    }

    fn is_on_top(&self) -> bool {
        self.page.borrow().as_ref().expect("built").is_current()
    }

    fn set_mode(&self, mode: WindowMode) {
        let window = self.window.borrow().clone().expect("a window");
        window.set_mode(mode).expect("the window takes it");
    }
}

/// A route whose page hangs below [`BUTTON`], with no transition.
fn below(page: impl Fn(&dyn BuildContext) -> BoxedView + 'static) -> PopupRoute<u32> {
    PopupRoute::new(move |ctx, _, _| page(ctx))
        .anchored(
            BUTTON,
            PopupPlacement::new(PlacementSide::Below),
            TextDirection::Ltr,
        )
        .transition_duration(Duration::ZERO)
}

fn sized(width: f64, height: f64) -> PopupRoute<u32> {
    below(move |_| SizedBox::new(width, height).boxed())
}

/// A popup's page is in its window's tree: it reads what is above the
/// navigator, and takes the keys the window is sent.
///
/// Red-check: build the page under a root of its own.
#[test]
fn the_popup_page_reads_the_theme_and_focus_of_its_window() {
    let (page, exports) = menu();
    let mut host = open(page, Some(screen()));
    press_button(&mut host);
    settle(&mut host);
    for (code, key) in [
        (Code::ArrowDown, NamedKey::ArrowDown),
        (Code::Enter, NamedKey::Enter),
    ] {
        host.dispatch(PlatformInput::Keyboard(
            KeyEventBuilder::new(code).key(Key::Named(key)).build(),
        ));
        settle(&mut host);
    }
    assert_eq!(exports.get(), 1, "the keys reached the menu");

    let size = Rc::new(Cell::new(None));
    let read = Rc::clone(&size);
    let opener = Opener::new(move || {
        let read = Rc::clone(&read);
        below(move |ctx| {
            read.set(
                ctx.depend_on::<DefaultTextStyle, _>(|style| style.data().font_size())
                    .flatten(),
            );
            SizedBox::new(50.0, 50.0).boxed()
        })
    });
    let style = flui_painting::typography::TextStyle::default().with_font_size(37.0);
    let mut window =
        HeadlessHost::new(HeadlessWindow::new(WINDOW.0, WINDOW.1).with_popups(screen()));
    window
        .attach(&DefaultTextStyle::new(
            style,
            WidgetsApp::new(opener.clone()),
        ))
        .expect("a fresh host has no root");
    settle(&mut window);
    opener.push();
    settle(&mut window);
    assert_eq!(rect(&shown(&window)).size(), Size::new(50.0, 50.0));
    assert_eq!(size.get(), Some(37.0));
}

/// Red-check: pop the page on top at a dismissal, whatever it is.
#[test]
fn two_dismissals_pop_the_route_once() {
    let opener = Opener::new(|| sized(50.0, 50.0));
    let mut host = open(opener.clone(), Some(screen()));
    opener.push();
    settle(&mut host);
    let under = shown(&host).id;
    let result = opener.result.borrow_mut().take().expect("pushed");
    opener.push();
    settle(&mut host);
    let over = host.window().popups()[1].id;

    let gone = PopupEvent::Dismissed(PopupDismissal::PressOutside);
    let window = host.primary_window();
    host.report_popup(window, under, gone);
    host.report_popup(window, under, gone);
    settle(&mut host);
    assert_eq!(shown(&host).id, over, "the route over it stays");
    assert!(!opener.is_on_top());
    assert_eq!(result.try_take(), Some(Ok(None)), "popped with no value");

    host.report_popup(window, over, gone);
    opener.set_mode(WindowMode::Minimized);
    settle(&mut host);
    assert!(shows_none(&host));
    assert!(opener.is_on_top(), "the page under both is left");
}

/// Red-check: let the window drop its popups without a word.
#[test]
fn a_window_minimized_and_back_dismisses_its_popups() {
    let opener = Opener::new(|| sized(50.0, 50.0));
    let mut host = open(opener.clone(), Some(screen()));
    opener.push();
    settle(&mut host);
    // Both before the UI runtime reads the window's state again.
    opener.set_mode(WindowMode::Minimized);
    opener.set_mode(WindowMode::Normal);
    settle(&mut host);
    assert!(shows_none(&host));
    assert!(opener.is_on_top(), "no route is left over a popup gone");
}

/// Red-check: leave the route open over a popup the window lost.
#[test]
fn a_resized_window_dismisses_its_menus() {
    let (page, _) = menu();
    let mut host = open(page, Some(screen()));
    press_button(&mut host);
    settle(&mut host);
    let first = shown(&host).id;
    let size = WindowExtent::try_new(Size::new(210.0, 100.0)).expect("an extent");
    host.set_logical_size(host.primary_window(), size);
    settle(&mut host);
    assert!(shows_none(&host));
    // The button takes presses again: no barrier is left over it.
    press_button(&mut host);
    settle(&mut host);
    assert_ne!(shown(&host).id, first);
}

/// Red-check: ask for the size of the first layout alone, or for one with no
/// area.
#[test]
fn a_grown_page_asks_for_its_new_size() {
    let height = SharedSignal::new(50.0);
    let page = Grows {
        height: height.clone(),
    };
    let opener = Opener::new(move || {
        let page = page.clone();
        below(move |_| page.clone().boxed())
    });
    let mut host = open(opener.clone(), Some(screen()));
    opener.push();
    settle(&mut host);
    let first = shown(&host);
    height.set(400.0);
    settle(&mut host);
    let grown = shown(&host);
    assert_eq!(rect(&grown).size(), Size::new(80.0, 400.0));
    assert_eq!(grown.generation, first.generation.next(), "asked once more");
    height.set(0.0);
    settle(&mut host);
    assert!(shows_none(&host), "nothing to show");
    assert!(!opener.is_on_top(), "and the route stays");
    height.set(60.0);
    settle(&mut host);
    assert_eq!(rect(&shown(&host)).size(), Size::new(80.0, 60.0));
}

/// A page as tall as its signal says.
#[derive(Clone, StatefulView)]
struct Grows {
    height: SharedSignal<f64>,
}

struct GrowsState(Signal<f64>);

impl StatefulView for Grows {
    type State = GrowsState;
    fn create_state(&self, ctx: &dyn LifecycleContext) -> GrowsState {
        GrowsState(self.height.bind(ctx))
    }
}

impl ViewState<Grows> for GrowsState {
    fn build(&self, _: &Grows, ctx: &dyn BuildContext) -> impl IntoView {
        SizedBox::new(80.0, self.0.get(ctx))
    }
}

/// Red-check: close the popup as its route pops, or keep it past its page.
#[test]
fn a_removed_route_closes_its_surface_after_its_transition() {
    let opener = Opener::new(|| {
        sized(50.0, 50.0)
            .barrier_dismissible(true)
            .reverse_transition_duration(TICK * 10)
    });
    let mut host = open(opener.clone(), Some(screen()));
    opener.push();
    settle(&mut host);
    let id = shown(&host).id;
    tap(&mut host, None, 150.0, 10.0);
    settle(&mut host);
    assert!(opener.is_on_top(), "popped");
    assert_eq!(shown(&host).id, id, "its page is leaving");
    for _ in 0..10 {
        let _ = host.pump(TICK);
    }
    assert!(shows_none(&host));
}

/// Red-check: ignore `inside_window`.
#[test]
fn a_page_kept_inside_its_window_opens_no_popup() {
    let opener = Opener::new(|| sized(50.0, 50.0).inside_window());
    let mut host = open(opener.clone(), Some(screen()));
    opener.push();
    settle(&mut host);
    assert!(shows_none(&host));
    assert!(!opener.is_on_top(), "the route is open");
}

/// A route pushed while its window is minimized is shown once the window is
/// back.
///
/// Red-check: count a request the minimized window dropped as asked.
#[test]
fn a_popup_opened_while_minimized_is_shown_on_return() {
    let opener = Opener::new(|| sized(50.0, 50.0));
    let mut host = open(opener.clone(), Some(screen()));
    opener.set_mode(WindowMode::Minimized);
    settle(&mut host);
    opener.push();
    settle(&mut host);
    assert!(shows_none(&host));
    opener.set_mode(WindowMode::Normal);
    settle(&mut host);
    assert_eq!(rect(&shown(&host)).size(), Size::new(50.0, 50.0));
}

/// The page is placed on the monitors as they are: around a window that came
/// back elsewhere, and as a dock takes room from one that stands still.
///
/// Red-check: keep the monitors of the page's first build, or leave the
/// monitor out of what lays the page out again.
#[test]
fn a_popup_follows_the_monitors_around_its_window() {
    let opener = Opener::new(|| {
        PopupRoute::new(|_, _, _| SizedBox::new(50.0, 50.0).boxed())
            .anchored(
                BUTTON,
                PopupPlacement::new(PlacementSide::Below).fallback(PlacementSide::Above),
                TextDirection::Ltr,
            )
            .transition_duration(Duration::ZERO)
    });
    let ending_at = |bottom| {
        let area = Rect::from_ltrb(-100.0, -100.0, 900.0, bottom);
        PopupArea::Screen(WorkAreas::try_new([area]).expect("an area"))
    };
    let top = |host: &HeadlessHost| rect(&shown(host)).top();
    let mut host = open(opener.clone(), Some(screen()));
    let window = host.primary_window();
    opener.set_mode(WindowMode::Minimized);
    settle(&mut host);
    opener.push();
    settle(&mut host);
    host.set_popup_area(window, ending_at(120.0));
    opener.set_mode(WindowMode::Normal);
    let _ = host.pump(TICK);
    assert_eq!(top(&host), 10.0, "above the button, from the first request");
    let generation = shown(&host).generation;
    assert_eq!(generation, flui_platform::popup::PopupGeneration::FIRST);

    host.set_popup_area(window, screen());
    settle(&mut host);
    assert_eq!(top(&host), 100.0, "room below again");
    host.set_popup_area(window, ending_at(140.0));
    settle(&mut host);
    assert_eq!(top(&host), 10.0, "a dock took the room");
}

/// A press in a text field of a popup's page puts the caret where it landed, wherever the page
/// stands in the window.
#[test]
fn r11b_a_press_in_a_popups_field_puts_the_caret_under_it() {
    let caret = |along: f64, in_popup: bool| {
        let controller = flui_widgets::TextEditingController::with_text("hello world");
        let node = flui_interaction::focus::FocusNode::with_debug_label("field");
        let field = {
            let controller = controller.clone();
            move || {
                SizedBox::new(120.0, 30.0)
                    .child(flui_widgets::EditableText::new(
                        controller.clone(),
                        Rc::clone(&node),
                    ))
                    .boxed()
            }
        };
        if in_popup {
            let opener = Opener::new(move || {
                let field = field.clone();
                PopupRoute::new(move |_, _, _| field())
                    .anchored(
                        Rect::from_ltrb(60.0, 60.0, 100.0, 100.0),
                        PopupPlacement::new(PlacementSide::Below),
                        TextDirection::Ltr,
                    )
                    .transition_duration(Duration::ZERO)
            });
            let mut host = open(opener.clone(), Some(screen()));
            opener.push();
            settle(&mut host);
            let show = shown(&host);
            assert_eq!(
                rect(&show).left(),
                20.0,
                "premise: the page stands to the right"
            );
            tap(&mut host, Some(show.id), along, 5.0);
            settle(&mut host);
        } else {
            let page = Align::new(flui_painting::Alignment::TOP_LEFT).child(field());
            let mut host = open(
                Directionality::new(TextDirection::Ltr, page),
                Some(screen()),
            );
            tap(&mut host, None, along, 5.0);
            settle(&mut host);
        }
        controller.caret_byte_offset()
    };
    let places = [1.0, 15.0, 30.0, 45.0, 60.0, 75.0];
    let in_window = places.map(|along| caret(along, false));
    let in_popup = places.map(|along| caret(along, true));
    assert_ne!(in_window[0], in_window[5], "premise: the presses differ");
    assert_eq!(in_popup, in_window);
}
