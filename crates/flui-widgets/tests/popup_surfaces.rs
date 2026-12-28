//! Pages that hang from an anchor, a menu's among them, on popups of their
//! window past its edge, where the window has a screen around it (ADR-0536).
//! Their places inside the window are in `menu_anchor`, `context_menu_area`
//! and `anchored_placement`.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use flui_foundation::geometry::{EdgeInsets, Offset, Point, Rect, Size, Vec2};
use flui_foundation::{IdMint, PopupId, PressId, TextDirection};
use flui_interaction::events::{
    PointerButton, PointerEvent, PointerKind, make_down_event_for_id,
    make_down_event_for_id_with_button, make_move_event, make_move_event_for_id,
    make_up_event_for_id, make_up_event_for_id_with_button,
};
use flui_interaction::focus::FocusNode;
use flui_interaction::gesture::MultiTapCount;
use flui_interaction::ids::{InputSurface, PointerId};
use flui_interaction::pointer::HitTestBehavior;
use flui_interaction::testing::input::KeyEventBuilder;
use flui_painting::typography::TextSpan;
use flui_platform::input::keyboard::{Code, Key, KeyPress, KeyState, NamedKey};
use flui_platform::input::pointer::{
    PointerButtons, PointerMove, PointerPosition, PointerSample, PointerSource,
};
use flui_platform::popup::{PopupArea, PopupDismissal, PopupEvent, PopupShow, WorkAreas};
use flui_platform::{EventTime, PlatformInput, WindowExtent, WindowMode};
use flui_testing::host::{HeadlessHost, HeadlessWindow};
use flui_testing::widgets::SharedSignal;
use flui_view::prelude::*;
use flui_view::{BoxedView, WindowHandle};
use flui_widgets::{
    Actions, Align, CallbackAction, ContextMenuArea, DefaultTextStyle, Directionality, DragSlot,
    EditableText, GestureCommand, GestureDetector, Intent, LayoutBuilder, Listener, MenuAnchor,
    MenuBar, MenuEntry, Padding, PageHandle, PlacementSide, PopupPlacement, PopupRoute, RawButton,
    SelectionArea, SelectionController, SizedBox, Stack, TapRegion, Text, TextEditingController,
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
    let (page, exports) = menu();
    let mut host = open(page, None);
    press_button(&mut host);
    settle(&mut host);
    assert!(shows_none(&host));
    // The menu, too tall for the window, hangs over the button.
    tap(&mut host, None, 20.0, 50.0);
    settle(&mut host);
    assert_eq!(exports.get(), 1, "an item inside the window");
}

/// From title to title a menu bar keeps the popup, and with it the grab of
/// the press that opened the first menu.
///
/// Red-check: close the menu of one title before the next one opens.
#[test]
fn a_menu_bar_goes_from_title_to_title_on_one_popup() {
    let command = |label: &str| GestureCommand::new(label, Export).into();
    let bar = MenuBar::new(SizedBox::new(10.0, 10.0))
        .file([command("Export")])
        .edit([command("Copy"), command("Cut"), command("Paste")]);
    let mut host = open(Directionality::new(TextDirection::Ltr, bar), Some(screen()));
    let mut press = |keys: &[(Code, NamedKey)]| {
        for &(code, key) in keys {
            let event = KeyEventBuilder::new(code).key(Key::Named(key)).build();
            host.dispatch(PlatformInput::Keyboard(event));
            settle(&mut host);
        }
        shown(&host)
    };
    let file = press(&[
        (Code::F10, NamedKey::F10),
        (Code::ArrowDown, NamedKey::ArrowDown),
    ]);
    let edit = press(&[(Code::ArrowRight, NamedKey::ArrowRight)]);
    assert_eq!(edit.id, file.id);
    assert!(
        rect(&edit).left() > rect(&file).left(),
        "below the next title"
    );
    assert!(
        rect(&edit).height() > rect(&file).height(),
        "with its entries"
    );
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
    assert_eq!(result.try_take(), Some(None), "popped with no value");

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

/// A press in another window of the application takes the route of a popup away; a pointer that
/// moves there does not.
///
/// Red-check: dismiss for no press, or for a move.
#[test]
fn a_press_in_another_window_dismisses_the_menu() {
    let opener = Opener::new(|| sized(50.0, 50.0));
    let mut host = open(opener.clone(), Some(screen()));
    let other = host.open_window(HeadlessWindow::new(80, 80));
    opener.push();
    settle(&mut host);
    let id = shown(&host).id;
    let there = Offset::new(5.0, 5.0);
    let moved = make_move_event(there, PointerKind::Mouse).expect("finite");
    host.dispatch_to(other, PlatformInput::Pointer(moved));
    settle(&mut host);
    assert_eq!(shown(&host).id, id, "a move leaves it");
    assert!(!opener.is_on_top());

    let pointer = PointerId::try_from(9_u64).expect("nonzero pointer");
    let press = make_down_event_for_id(pointer, there, PointerKind::Mouse).expect("finite");
    host.dispatch_to(other, PlatformInput::Pointer(press));
    assert!(shows_none(&host), "with the press, before a frame");
    assert!(opener.is_on_top());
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

/// An output of 1000 by 800, on which the window system places a popup and
/// does not say where the window is.
fn output() -> PopupArea {
    let output = WindowExtent::try_new(Size::new(1000.0, 800.0)).expect("an extent");
    PopupArea::Compositor { output }
}

/// The window system puts what `asked` for at `rect`, on `side` of its anchor.
fn place(host: &mut HeadlessHost, asked: &PopupShow, rect: Rect, side: PlacementSide) {
    let placed = PopupEvent::Placed {
        generation: asked.generation,
        rect,
        side,
    };
    host.report_popup(host.primary_window(), asked.id, placed);
    settle(host);
}

/// Red-check: show the page before it has its place, or ask again for where it was put.
#[test]
fn a_menu_the_compositor_places_waits_for_its_place() {
    let (page, exports) = menu();
    let mut host = open(page, Some(output()));
    press_button(&mut host);
    settle(&mut host);
    let asked = shown(&host);
    let size = asked.page.size.get();
    assert_eq!((asked.page.at, asked.page.anchor), (None, BUTTON));
    assert!(size.height >= 96.0, "both items whole: {size:?}");
    let last_item = size.height - 20.0;
    tap(&mut host, Some(asked.id), 20.0, last_item);
    settle(&mut host);
    assert_eq!(exports.get(), 0, "nothing is there yet");

    let below = Rect::from_ltwh(30.0, 100.0, size.width, size.height);
    place(&mut host, &asked, below, PlacementSide::Below);
    assert_eq!(shown(&host), asked, "it has what it asked for");
    tap(&mut host, Some(asked.id), 20.0, last_item);
    settle(&mut host);
    assert_eq!(exports.get(), 1);
    assert!(shows_none(&host), "choosing closes the menu");
}

/// A submenu is a popup of its menu's popup, beside its line, also after the
/// window system moved the menu, and one dismissal of the menu ends both.
///
/// Red-check: ask for the submenu from the window's corner, or leave its anchor
/// where the line was.
#[test]
fn a_submenu_stands_on_a_popup_of_its_menu() {
    let command = |label: &str| GestureCommand::new(label, Export);
    for area in [screen(), output()] {
        let placed_by_system = area == output();
        let anchor = MenuAnchor::new(|menu, _ctx| {
            SizedBox::new(BUTTON.width(), BUTTON.height())
                .child(RawButton::new(Text::new("Export")).on_pressed(move |ctx| menu.toggle(ctx)))
        })
        .item(command("Export CSV"))
        .item(MenuEntry::submenu("More", [command("Export PDF").into()]));
        let exports = Rc::new(Cell::new(0));
        let count = Rc::clone(&exports);
        let page = Actions::new(in_the_corner(anchor)).action(CallbackAction::new(
            move |_ctx, _: &Export| count.set(count.get() + 1),
        ));
        let mut host = open(page, Some(area));
        press_button(&mut host);
        settle(&mut host);
        let menu = shown(&host);
        let size = menu.page.size.get();
        let below = Rect::from_ltwh(0.0, 100.0, size.width, size.height);
        if placed_by_system {
            place(&mut host, &menu, below, PlacementSide::Below);
        }
        tap(&mut host, Some(menu.id), 20.0, size.height - 20.0);
        settle(&mut host);
        let popups = host.window().popups();
        let [_, submenu] = popups.as_slice() else {
            panic!("a popup for each menu: {popups:?}");
        };
        assert_eq!(submenu.parent, Some(menu.id));
        // The second of two lines, from as much above it as the panel has.
        let line = size.height / 2.0 - 4.0;
        let beside = Rect::from_ltwh(0.0, line, size.width, line + 4.0);
        assert_eq!(submenu.page.anchor, beside, "from the menu's corner");
        if placed_by_system {
            let moved = below.translate(Vec2::new(60.0, 20.0));
            place(&mut host, &menu, moved, PlacementSide::Below);
            assert_eq!(host.window().popups()[1], *submenu, "nothing is asked");
            let right = Rect::from_ltwh(60.0 + size.width, 120.0 + line, 100.0, 56.0);
            place(&mut host, submenu, right, PlacementSide::End);
        } else {
            let at = submenu.page.at.expect("placed in the frame");
            assert_eq!(at, Point::new(size.width, 100.0 + line));
        }
        tap(&mut host, Some(submenu.id), 20.0, 20.0);
        settle(&mut host);
        assert_eq!(exports.get(), 1, "placed by the system: {placed_by_system}");
        assert!(shows_none(&host), "choosing closes both");

        // The mouse opens it as well, by its place on the menu's own surface.
        press_button(&mut host);
        settle(&mut host);
        let menu = shown(&host);
        if placed_by_system {
            place(&mut host, &menu, below, PlacementSide::Below);
        }
        for x in [20.0, 21.0] {
            let at = Point::new(x, size.height - 20.0);
            let at = PointerPosition::try_new(at).expect("finite");
            let moved = PointerEvent::Move(PointerMove::new(
                PointerSource::new(
                    PointerId::try_from(5_u64).expect("nonzero pointer"),
                    PointerKind::Mouse,
                ),
                PointerButtons::NONE,
                PointerSample::new(EventTime::from_nanos(0), at),
            ));
            host.dispatch_on(InputSurface::Popup(menu.id), PlatformInput::Pointer(moved));
            settle(&mut host);
        }
        assert_eq!(host.window().popups().len(), 1, "not at once");
        for _ in 0..16 {
            let _ = host.pump(TICK);
        }
        let submenu = host.window().popups()[1].id;
        let gone = PopupEvent::Dismissed(PopupDismissal::PressOutside);
        host.report_popup(host.primary_window(), submenu, gone);
        settle(&mut host);
        assert_eq!(shown(&host).id, menu.id, "the menu stays");

        tap(&mut host, Some(menu.id), 20.0, size.height - 20.0);
        settle(&mut host);
        assert_eq!(host.window().popups().len(), 2);
        host.report_popup(host.primary_window(), menu.id, gone);
        settle(&mut host);
        assert!(shows_none(&host));
    }
}

/// A page `height` tall that fills what it is given, and what counts the
/// presses on it.
fn counted(height: &SharedSignal<f64>) -> (Opener, Rc<Cell<u32>>) {
    let pressed = Rc::new(Cell::new(0));
    let (height, count) = (height.clone(), Rc::clone(&pressed));
    let opener = Opener::new(move || {
        let (height, count) = (height.clone(), Rc::clone(&count));
        below(move |_| {
            let (page, count) = (
                Grows {
                    height: height.clone(),
                },
                Rc::clone(&count),
            );
            Listener::new()
                .behavior(HitTestBehavior::Opaque)
                .on_pointer_down(move |_, _| count.set(count.get() + 1))
                .child(page)
                .boxed()
        })
    });
    (opener, pressed)
}

/// A page with less room than it asked for ends where its rectangle does and asks
/// for the same still, so that it has its size once there is room; then it asks
/// as it changes, and one whose growth is refused is cut again.
///
/// Red-check: lay the page out at its own size, ask for the size it was given, or miss an
/// answer that leaves the page where it was.
#[test]
fn a_page_fills_the_rectangle_the_compositor_gives_it() {
    let height = SharedSignal::new(400.0);
    let (opener, pressed) = counted(&height);
    let mut host = open(opener.clone(), Some(output()));
    opener.push();
    settle(&mut host);
    let first = shown(&host);
    assert_eq!(first.page.size.get(), Size::new(80.0, 400.0));

    // Presses at the foot of a page `tall` and past it hit it once.
    let ends_at = |host: &mut HeadlessHost, x: f64, tall: f64| {
        let before = pressed.get();
        for y in [tall - 1.0, tall + 1.0] {
            tap(host, Some(first.id), x, y);
        }
        assert_eq!(pressed.get(), before + 1, "it is {tall} tall");
    };
    let below = |width, height| Rect::from_ltwh(10.0, 100.0, width, height);
    place(&mut host, &first, below(90.0, 250.0), PlacementSide::Below);
    assert_eq!(shown(&host), first, "it does not ask for less");
    ends_at(&mut host, 75.0, 250.0);
    height.set(300.0);
    settle(&mut host);
    assert_eq!(shown(&host), first, "what does not show asks for nothing");

    place(&mut host, &first, below(80.0, 400.0), PlacementSide::Below);
    let second = shown(&host);
    assert_eq!(second.page.size.get(), Size::new(80.0, 300.0));
    assert_eq!(second.generation, first.generation.next(), "asked once");
    // An answer to the first request says nothing of the second.
    place(&mut host, &first, below(80.0, 20.0), PlacementSide::Below);
    ends_at(&mut host, 75.0, 300.0);
    // The window system counts in whole pixels: this is all the room.
    place(&mut host, &second, below(80.0, 299.5), PlacementSide::Below);

    height.set(500.0);
    settle(&mut host);
    let third = shown(&host);
    assert_eq!(third.page.size.get(), Size::new(80.0, 500.0));
    place(&mut host, &third, below(80.0, 299.5), PlacementSide::Below);
    assert_eq!(shown(&host), third);
    ends_at(&mut host, 75.0, 299.5);
}

/// A page that was cut and whose content then fits, or is gone, says so.
///
/// Red-check: ask for what was asked before while the page is cut.
#[test]
fn a_cut_page_that_shrinks_asks_for_its_new_size() {
    let height = SharedSignal::new(400.0);
    let (opener, _) = counted(&height);
    let mut host = open(opener.clone(), Some(output()));
    opener.push();
    settle(&mut host);
    let cut = Rect::from_ltwh(10.0, 100.0, 80.0, 250.0);
    let first = shown(&host);
    place(&mut host, &first, cut, PlacementSide::Below);
    let size_at = |host: &mut HeadlessHost, tall: f64| {
        height.set(tall);
        settle(host);
        shown(host).page.size.get()
    };
    assert_eq!(size_at(&mut host, 60.0), Size::new(80.0, 60.0));
    assert_eq!(size_at(&mut host, 400.0), Size::new(80.0, 400.0));
    height.set(0.0);
    settle(&mut host);
    assert!(shows_none(&host), "nothing to show");
    assert!(!opener.is_on_top(), "and the route stays");
    assert_eq!(size_at(&mut host, 60.0), Size::new(80.0, 60.0));

    // Its content goes in the frame that learns of the cut.
    assert_eq!(size_at(&mut host, 400.0), Size::new(80.0, 400.0));
    let grown = shown(&host);
    height.set(0.0);
    place(&mut host, &grown, cut, PlacementSide::Below);
    assert!(shows_none(&host), "nothing to show");
    assert_eq!(size_at(&mut host, 60.0), Size::new(80.0, 60.0));
}

/// A page of whole rows takes less than it is given, which is no reason to ask again.
///
/// Red-check: ask for the size of the rows that fit.
#[test]
fn a_cut_page_of_whole_rows_asks_once() {
    let opener = Opener::new(|| {
        below(|_| {
            let rows = |_: &dyn BuildContext, room: flui_rendering::constraints::BoxConstraints| {
                let whole = (room.max_height.min(400.0) / 40.0).floor() * 40.0;
                SizedBox::new(80.0, whole).boxed()
            };
            LayoutBuilder::new(rows).boxed()
        })
    });
    let mut host = open(opener.clone(), Some(output()));
    opener.push();
    settle(&mut host);
    let asked = shown(&host);
    assert_eq!(asked.page.size.get(), Size::new(80.0, 400.0));
    let cut = Rect::from_ltwh(10.0, 100.0, 80.0, 250.0);
    place(&mut host, &asked, cut, PlacementSide::Below);
    assert_eq!(shown(&host), asked);
}

/// A page takes and asks for no more than the output it is on, also one that is cut as the output
/// changes.
///
/// Red-check: lay the page out without the output's limit, or ask for what an earlier output held.
#[test]
fn a_page_asks_for_no_more_than_its_output() {
    let opener = Opener::new(|| {
        PopupRoute::new(|_, _, _| SizedBox::new(5000.0, 5000.0).boxed())
            .anchored(
                BUTTON,
                PopupPlacement::new(PlacementSide::Below).no_fit(flui_widgets::NoFit::Overlap),
                TextDirection::Ltr,
            )
            .transition_duration(Duration::ZERO)
    });
    let mut host = open(opener.clone(), Some(output()));
    opener.push();
    settle(&mut host);
    let asked = shown(&host);
    assert_eq!(asked.page.size.get(), Size::new(1000.0, 800.0));
    let cut = Rect::from_ltwh(0.0, 0.0, 700.0, 500.0);
    place(&mut host, &asked, cut, PlacementSide::Below);
    let smaller = WindowExtent::try_new(Size::new(900.0, 600.0)).expect("an extent");
    let window = host.primary_window();
    host.set_popup_area(window, PopupArea::Compositor { output: smaller });
    settle(&mut host);
    assert_eq!(shown(&host).page.size.get(), smaller.get());
}

/// A page that builds for the room it has is asked for as its layout says, and keeps that size
/// once it is placed.
///
/// Red-check: ask for the page's dry size, which such a page does not have.
#[test]
fn a_page_that_builds_in_layout_keeps_its_size_once_placed() {
    let built_for = Rc::new(Cell::new(0.0));
    let room_seen = Rc::clone(&built_for);
    let opener = Opener::new(move || {
        let room_seen = Rc::clone(&room_seen);
        below(move |_| {
            let room_seen = Rc::clone(&room_seen);
            let page = LayoutBuilder::new(move |_, room| {
                room_seen.set(room.max_height);
                SizedBox::new(120.0, room.max_height.min(90.0)).boxed()
            });
            Padding::all(5.0).child(page).boxed()
        })
    });
    let mut host = open(opener.clone(), Some(output()));
    opener.push();
    settle(&mut host);
    let asked = shown(&host);
    assert_eq!(asked.page.size.get(), Size::new(130.0, 100.0));
    // Whole on the output, then with the 60 it was given less its padding.
    for (tall, room) in [(100.0, 790.0), (60.0, 50.0)] {
        let rect = Rect::from_ltwh(10.0, 100.0, 130.0, tall);
        place(&mut host, &asked, rect, PlacementSide::Below);
        assert_eq!(shown(&host), asked, "{tall}");
        assert_eq!(built_for.get(), room, "{tall}");
    }
}

/// A navigator that does not start at the window's corner puts its page where the window system
/// said, in the window, and asks no more for being put there.
///
/// Red-check: read the rectangle in the navigator's own coordinates.
#[test]
fn a_placed_page_of_an_inset_navigator_stands_where_it_was_put() {
    let opener = Opener::new(|| {
        below(|_| {
            let button = RawButton::new(Text::new("Save")).on_pressed(|_| {});
            SizedBox::new(50.0, 50.0).child(button).boxed()
        })
    });
    let window = HeadlessWindow::new(WINDOW.0, WINDOW.1).with_popups(output());
    let mut host = HeadlessHost::new(window);
    let inset = Padding::new(EdgeInsets::new(20.0, 0.0, 0.0, 30.0));
    let app = Directionality::new(
        TextDirection::Ltr,
        inset.child(WidgetsApp::new(opener.clone())),
    );
    host.enable_semantics();
    host.attach(&app).expect("a fresh host has no root");
    settle(&mut host);
    opener.push();
    settle(&mut host);
    let asked = shown(&host);
    assert_eq!(asked.page.anchor, BUTTON.translate(Vec2::new(30.0, 20.0)));
    let rect = Rect::from_ltwh(55.0, 120.0, 50.0, 50.0);
    place(&mut host, &asked, rect, PlacementSide::Below);
    assert_eq!(shown(&host), asked, "the anchor stands where it stood");
    let page = host.find_center(host.primary_window(), accesskit::Role::Button, "Save");
    assert_eq!(page.expect("one page"), Offset::new(80.0, 145.0));
}

/// A page the compositor put on its other side asks to stay there.
///
/// Red-check: ask with the sides in the order the route lists them.
#[test]
fn a_page_the_compositor_flipped_asks_to_stay_on_its_side() {
    let placement = PopupPlacement::new(PlacementSide::Below).fallback(PlacementSide::Above);
    let opener = Opener::new(move || {
        PopupRoute::new(|_, _, _| SizedBox::new(50.0, 50.0).boxed())
            .anchored(BUTTON, placement, TextDirection::Ltr)
            .transition_duration(Duration::ZERO)
    });
    let mut host = open(opener.clone(), Some(output()));
    opener.push();
    settle(&mut host);
    let first = shown(&host);
    assert_eq!(first.page.placement, placement);
    let above = Rect::from_ltwh(25.0, 10.0, 50.0, 50.0);
    place(&mut host, &first, above, PlacementSide::Above);
    let second = shown(&host);
    let stays = PopupPlacement::new(PlacementSide::Above).fallback(PlacementSide::Below);
    assert_eq!(second.page.placement, stays);
    place(&mut host, &second, above, PlacementSide::Above);
    assert_eq!(shown(&host), second, "and asks no more");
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

/// A press of `pointer` on `surface` at (`x`, `y`), held for `held`.
fn press_for(
    host: &mut HeadlessHost,
    surface: Option<PopupId>,
    (x, y): (f64, f64),
    (pointer, button): (PointerKind, PointerButton),
    held: Duration,
) {
    let (id, at) = (
        PointerId::try_from(4_u64).expect("nonzero pointer"),
        Offset::new(x, y),
    );
    let mut send = |event: Result<PointerEvent, _>, pump: Duration| {
        let event = PlatformInput::Pointer(event.expect("finite"));
        match surface {
            Some(popup) => host.dispatch_on(InputSurface::Popup(popup), event),
            None => host.dispatch(event),
        }
        let _ = host.pump(pump);
    };
    send(
        make_down_event_for_id_with_button(id, at, pointer, button),
        held,
    );
    send(
        make_up_event_for_id_with_button(id, at, pointer, button),
        TICK,
    );
    settle(host);
}

/// `page` in the window's top left corner, or on a popup that stands 20 to the right of it and
/// 100 down, and the popup it is on.
fn page_on(page: &BoxedView, in_popup: bool) -> (HeadlessHost, Option<PopupId>) {
    if !in_popup {
        let page = Align::new(flui_painting::Alignment::TOP_LEFT).child(page.clone());
        let host = open(
            Directionality::new(TextDirection::Ltr, page),
            Some(screen()),
        );
        return (host, None);
    }
    let page = page.clone();
    let opener = Opener::new(move || {
        let page = page.clone();
        PopupRoute::new(move |_, _, _| page.clone())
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
    let page = rect(&show);
    assert_eq!((page.left(), page.top()), (20.0, 100.0), "premise");
    (host, Some(show.id))
}

const WORDS: &str = "one two three four";
const FINGER: (PointerKind, PointerButton) = (PointerKind::Touch, PointerButton::PRIMARY);

/// A press in a text on a popup's page finds the character under it, as it does in the window: a
/// tap puts a field's caret there, and a long press selects that word, of a field and of a text in
/// a `SelectionArea`.
///
/// Red-check: read the pointer's position as the window's, and each is found 20 to the left.
#[test]
fn a_press_in_a_popups_text_finds_what_is_under_it() {
    let places = [1.0, 30.0, 55.0, 80.0];
    let field = |along: f64, held: Duration, in_popup: bool| {
        let controller = TextEditingController::with_text(WORDS);
        let node = FocusNode::with_debug_label("field");
        let page = SizedBox::new(120.0, 30.0)
            .child(EditableText::new(controller.clone(), node))
            .boxed();
        let (mut host, surface) = page_on(&page, in_popup);
        press_for(&mut host, surface, (along, 5.0), FINGER, held);
        controller.selection()
    };
    let area = |along: f64, held: Duration, in_popup: bool| {
        let controller = SelectionController::new();
        let texts = SelectionArea::new(Text::new(WORDS)).controller(controller.clone());
        let page = SizedBox::new(120.0, 30.0).child(texts).boxed();
        let (mut host, surface) = page_on(&page, in_popup);
        press_for(&mut host, surface, (along, 5.0), FINGER, held);
        controller
            .selected_text()
            .map(|text| text.text.as_str().to_owned())
    };

    let long = Duration::from_millis(700);
    let taps = |in_popup| places.map(|along| field(along, TICK, in_popup));
    let words = |in_popup| places.map(|along| field(along, long, in_popup));
    let selected = |in_popup| places.map(|along| area(along, long, in_popup));
    let (carets, field_words, area_words) = (taps(false), words(false), selected(false));
    assert_ne!(carets[0], carets[3], "premise: the taps differ");
    assert_ne!(field_words[0], field_words[3], "premise: the words differ");
    assert_ne!(area_words[0], area_words[3], "premise: the words differ");
    assert_eq!(taps(true), carets, "a field's caret");
    assert_eq!(words(true), field_words, "a field's word");
    assert_eq!(selected(true), area_words, "an area's word");
}

/// A context menu opened by a click on a popup's page hangs from the click, in the window's
/// coordinates.
///
/// Red-check: take the click for a point of the window.
#[test]
fn a_menu_a_popups_page_opens_hangs_from_the_click() {
    let page = ContextMenuArea::try_new(GestureCommand::new("Export CSV", Export), [])
        .expect("an item")
        .child(SizedBox::new(120.0, 30.0))
        .boxed();
    let (mut host, surface) = page_on(&page, true);
    let click = (PointerKind::Mouse, PointerButton::SECONDARY);
    press_for(&mut host, surface, (10.0, 5.0), click, TICK);
    let popups = host.window().popups();
    let menu = popups.last().expect("the page and the menu");
    assert_ne!(Some(menu.id), surface, "a menu of its own");
    assert_eq!(menu.page.anchor, Rect::from_ltwh(30.0, 105.0, 0.0, 0.0));
}

/// A press of `pointer` at (`x`, `y`) of the window, as a host that names it `press` reports it:
/// `down`, or up again.
fn named(
    host: &mut HeadlessHost,
    press: PressId,
    pointer: u64,
    (x, y): (f64, f64),
    (kind, button): (PointerKind, PointerButton),
    down: bool,
) {
    let id = PointerId::try_from(pointer).expect("nonzero pointer");
    let at = Offset::new(x, y);
    let event = if down {
        make_down_event_for_id_with_button(id, at, kind, button)
    } else {
        make_up_event_for_id_with_button(id, at, kind, button)
    };
    let event = match event.expect("finite") {
        PointerEvent::Down(event) => PointerEvent::Down(event.with_press(press)),
        PointerEvent::Up(event) => PointerEvent::Up(event.with_press(press)),
        other => other,
    };
    host.dispatch(PlatformInput::Pointer(event));
}

/// A menu tells its window the press that opened it: a button's, a secondary click's, and a long
/// press's, whose timer opens it while a newer press is held elsewhere. One no press opened names
/// none, a press before it or not.
///
/// Red-check: name the newest press the window saw, or none.
#[test]
fn a_menu_names_the_press_that_opened_it() {
    const CLICK: (PointerKind, PointerButton) = (PointerKind::Mouse, PointerButton::SECONDARY);
    const MOUSE: (PointerKind, PointerButton) = (PointerKind::Mouse, PointerButton::PRIMARY);
    let mint = IdMint::<PressId>::new();
    let area = || {
        ContextMenuArea::try_new(GestureCommand::new("Export CSV", Export), [])
            .expect("an item")
            .child(SizedBox::new(BUTTON.width(), BUTTON.height()))
    };
    let on_the_button = (50.0, 80.0);
    let long = Duration::from_millis(700);
    let words = SelectionArea::new(Text::new("one two three\nfour five six\nseven eight nine"));
    let words = Actions::new(words).action(CallbackAction::new(|_ctx, _: &Export| {}));
    let cases: [(&str, BoxedView, _, Duration); 4] = [
        ("a button", menu().0.into_view().boxed(), MOUSE, TICK),
        ("a click", in_the_corner(area()), CLICK, TICK),
        ("a long press", in_the_corner(area()), FINGER, long),
        ("a click in a text", in_the_corner(words), CLICK, TICK),
    ];
    for (name, page, by, held) in cases {
        let mut host = open(page, Some(screen()));
        let [first, second] = [(); 2].map(|()| mint.next().expect("fresh mint"));
        named(&mut host, first, 4, on_the_button, by, true);
        named(&mut host, second, 5, (150.0, 20.0), FINGER, true);
        let _ = host.pump(held);
        named(&mut host, first, 4, on_the_button, by, false);
        settle(&mut host);
        assert_eq!(shown(&host).opened_by, Some(first), "{name}");
    }

    let opener = Opener::new(|| sized(50.0, 50.0));
    let mut host = open(opener.clone(), Some(screen()));
    let press = mint.next().expect("fresh mint");
    for down in [true, false] {
        named(&mut host, press, 4, on_the_button, MOUSE, down);
    }
    opener.push();
    settle(&mut host);
    assert_eq!(shown(&host).opened_by, None, "no press opened it");

    let opener = Opener::new(|| sized(50.0, 50.0));
    let opens = opener.clone();
    let link = Text::rich(TextSpan::new("terms and conditions").with_link("app://terms"))
        .on_link(move |_ctx, _link| opens.push());
    let page = Directionality::new(TextDirection::Ltr, Stack::new((opener, link)));
    let mut host = open(page, Some(screen()));
    let press = mint.next().expect("fresh mint");
    for down in [true, false] {
        named(&mut host, press, 4, (12.0, 8.0), MOUSE, down);
    }
    settle(&mut host);
    assert_eq!(shown(&host).opened_by, Some(press), "a link");
}

/// A menu names the key that opened it, as it went down or was let go, and none once the key was
/// answered.
///
/// Red-check: dispatch a key without its press, or leave the press named after it.
#[test]
fn a_menu_names_the_key_that_opened_it() {
    let mint = IdMint::<PressId>::new();
    let keys = [
        (Code::Enter, Key::Named(NamedKey::Enter)),
        (Code::Space, Key::character(" ")),
    ];
    for (code, key) in keys {
        let mut host = open(menu().0, Some(screen()));
        let tab = KeyEventBuilder::new(Code::Tab).key(Key::Named(NamedKey::Tab));
        let press = mint.next().expect("fresh mint");
        for state in [KeyState::Down(KeyPress::First), KeyState::Up] {
            let tab = tab.clone().state(state).build().with_press(press);
            host.dispatch(PlatformInput::Keyboard(tab));
        }
        settle(&mut host);
        let press = mint.next().expect("fresh mint");
        for state in [KeyState::Down(KeyPress::First), KeyState::Up] {
            let key = KeyEventBuilder::new(code).key(key.clone()).state(state);
            host.dispatch(PlatformInput::Keyboard(key.build().with_press(press)));
        }
        settle(&mut host);
        assert_eq!(shown(&host).opened_by, Some(press), "{key:?}");
    }

    let opener = Opener::new(|| sized(50.0, 50.0));
    let mut host = open(opener.clone(), Some(screen()));
    let key = KeyEventBuilder::new(Code::Enter).key(Key::Named(NamedKey::Enter));
    let press = mint.next().expect("fresh mint");
    host.dispatch(PlatformInput::Keyboard(key.build().with_press(press)));
    opener.push();
    settle(&mut host);
    assert_eq!(shown(&host).opened_by, None, "no key opened it");
}

/// A menu names the press of the gesture that opened it: a drag as its contact lands, as it starts and as it ends, a tap of
/// several fingers, whose first contact stands for it, and a tap a region hears.
///
/// Red-check: run one of these callbacks under no press, or take a tap's newest contact.
#[test]
fn a_menu_names_the_gesture_that_opened_it() {
    const DRAG: [(f64, f64); 2] = [(20.0, 20.0), (120.0, 20.0)];
    let mint = IdMint::<PressId>::new();
    let surface = || SizedBox::new(200.0, 100.0);
    let two = MultiTapCount::TWO;
    let opaque = move || GestureDetector::new().behavior(HitTestBehavior::Opaque);
    type Page = Box<dyn Fn(Opener) -> BoxedView>;
    let cases: [(&str, usize, Page); 5] = [
        (
            "a drag's contact",
            1,
            Box::new(move |opens| {
                let slot = DragSlot::horizontal().on_down(move |_ctx, _| opens.push());
                opaque().drag(slot).child(surface()).boxed()
            }),
        ),
        (
            "a drag's start",
            1,
            Box::new(move |opens| {
                let slot = DragSlot::horizontal().on_start(move |_ctx, _| opens.push());
                opaque().drag(slot).child(surface()).boxed()
            }),
        ),
        (
            "a drag's end",
            1,
            Box::new(move |opens| {
                let slot = DragSlot::horizontal().on_end(move |_ctx, _| opens.push());
                opaque().drag(slot).child(surface()).boxed()
            }),
        ),
        (
            "a tap of two fingers",
            2,
            Box::new(move |opens| {
                let taps = opaque().on_multi_tap(two, move |_ctx, _| opens.push());
                taps.child(surface()).boxed()
            }),
        ),
        (
            "a tap outside a region",
            0,
            Box::new(move |opens| {
                let region = TapRegion::new(SizedBox::new(10.0, 10.0));
                region.on_tap_outside(move |_ctx, _| opens.push()).boxed()
            }),
        ),
    ];
    for (name, moves, page) in cases {
        let opener = Opener::new(|| sized(50.0, 50.0));
        let page = Stack::new((opener.clone(), page(opener)));
        let mut host = open(
            Directionality::new(TextDirection::Ltr, page),
            Some(screen()),
        );
        let [press, second] = [(); 2].map(|()| mint.next().expect("fresh mint"));
        named(&mut host, press, 4, DRAG[0], FINGER, true);
        match moves {
            1 => {
                let id = PointerId::try_from(4_u64).expect("nonzero pointer");
                let to = Offset::new(DRAG[1].0, DRAG[1].1);
                let moved = make_move_event_for_id(id, to, PointerKind::Touch).expect("finite");
                host.dispatch(PlatformInput::Pointer(moved));
                named(&mut host, press, 4, DRAG[1], FINGER, false);
            }
            fingers => {
                if fingers == 2 {
                    named(&mut host, second, 5, DRAG[1], FINGER, true);
                    named(&mut host, second, 5, DRAG[1], FINGER, false);
                }
                named(&mut host, press, 4, DRAG[0], FINGER, false);
            }
        }
        settle(&mut host);
        assert_eq!(shown(&host).opened_by, Some(press), "{name}");
    }
}
