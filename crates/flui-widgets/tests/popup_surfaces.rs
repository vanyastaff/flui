//! Pages that hang from an anchor, a menu's among them, on popups of their
//! window past its edge, where the window has a screen around it (ADR-0536).
//! Their places inside the window are in `menu_anchor`, `context_menu_area`
//! and `anchored_placement`.

use std::cell::{Cell, RefCell};
use std::num::NonZeroU32;
use std::rc::Rc;
use std::time::Duration;

use flui_foundation::geometry::{EdgeInsets, Offset, Point, Rect, Size, Vec2};
use flui_foundation::{IdMint, PopupId, PressId, TextDirection};
use flui_interaction::events::{
    PointerButton, PointerEvent, PointerEventExt as _, PointerKind, make_down_event_for_id,
    make_down_event_for_id_with_button, make_move_event, make_move_event_for_id,
    make_up_event_for_id, make_up_event_for_id_with_button,
};
use flui_interaction::focus::FocusNode;
use flui_interaction::gesture::MultiTapCount;
use flui_interaction::ids::PointerId;
use flui_interaction::pointer::{EventPropagation, HitTestBehavior, PointerDispatch};
use flui_interaction::testing::input::KeyEventBuilder;
use flui_objects::{RenderBackdropFilter, RenderDecoratedBox};
use flui_painting::paint::{FilterLength, ImageFilter};
use flui_painting::styling::{BoxDecoration, Color};
use flui_painting::typography::TextSpan;
use flui_platform::input::keyboard::{Code, Key, KeyPress, KeyState, Modifiers, NamedKey};
use flui_platform::input::pointer::{
    PointerButtons, PointerMove, PointerPosition, PointerSample, PointerSource, ScrollEvent,
};
use flui_platform::popup::{PopupArea, PopupDismissal, PopupEvent, PopupShow, WorkAreas};
use flui_platform::{EventTime, PlatformInput, TargetPlatform, WindowExtent, WindowMode};
use flui_protocol::geometry::LogicalPoint;
use flui_protocol::input::{JournalParams, PointerDevice, ScrollPhase};
use flui_protocol::method::InputJournal;
use flui_protocol::wire::Role;
use flui_rendering::layout::Mounted;
use flui_testing::fixture::SharedSignal;
use flui_testing::host::{HeadlessHost, HeadlessWindow};
use flui_testing::scenario::gesture::{Gesture, Wheel};
use flui_testing::scenario::{Connection as _, HeldPointer, TestWindow, Tester, WindowSpec, find};
use flui_view::environment::PlatformConvention;
use flui_view::prelude::*;
use flui_view::{BoxedView, WindowHandle};
use flui_widgets::{
    Actions, Align, CallbackAction, ContextMenuArea, DefaultTextStyle, Directionality, DragSlot,
    EditableText, GestureCommand, GestureDetector, Intent, LayoutBuilder, Listener, MenuAnchor,
    MenuBar, MenuEntry, MenuStyle, MouseRegion, Padding, PageHandle, PlacementSide, PopupPlacement,
    PopupRoute, RawButton, SelectionArea, SelectionController, SizedBox, Stack, TapRegion, Text,
    TextEditingController, WidgetsApp,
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
fn open(page: impl IntoView, area: Option<PopupArea>) -> Tester {
    mount(WidgetsApp::new(page), area)
}

fn mount(app: impl IntoView, area: Option<PopupArea>) -> Tester {
    let mut window = TestWindow::new(WindowSpec::new(WINDOW.0, WINDOW.1));
    if let Some(area) = area {
        window = window.popups(area);
    }
    let mut t = Tester::mount_in(app, window);
    settle(&mut t);
    t
}

fn settle(t: &mut Tester) {
    for _ in 0..4 {
        t.pump_for(TICK);
    }
}

/// A tap at (`x`, `y`) of `surface`.
fn tap(t: &mut Tester, surface: Option<PopupId>, x: f64, y: f64) {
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
            Some(popup) => {
                t.platform().deliver_to_popup(popup, event);
            }
            None => {
                t.platform().deliver(event);
            }
        }
    }
}

/// The one popup the window shows.
fn shown(t: &mut Tester) -> PopupShow {
    let mut popups = t.platform().popups();
    assert_eq!(popups.len(), 1, "{popups:?}");
    popups.remove(0)
}

fn shows_none(t: &mut Tester) -> bool {
    t.platform().popups().is_empty()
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

fn press_button(t: &mut Tester) {
    tap(t, None, 50.0, 80.0);
}

/// Red-check: clamp the page to the overlay, or ask the window for it a frame late.
/// ```diff
/// src/overlay/placement.rs
/// -            return on.room.around(self.anchor);
/// +            let _ = on;
/// ```
/// ```diff
/// /crates/flui-view/src/window_handle/popup.rs
/// +        if entry.taken.replace(Some(size)).is_none() {
/// +            return;
/// +        }
///          let moved = page.at.map_or(Vec2::ZERO, |at| corner - at);
/// ```
#[test]
fn a_menu_at_the_window_edge_opens_past_it() {
    let (page, exports) = menu();
    let mut t = open(page, Some(screen()));
    press_button(&mut t);
    t.pump_for(TICK);
    let show = shown(&mut t);
    assert_eq!(show.page.anchor, BUTTON);
    let menu = rect(&show);
    assert_eq!((menu.left(), menu.top()), (0.0, 100.0), "under the button");
    assert!(menu.height() >= 96.0, "both items whole: {menu:?}");

    // A press past the window's edge hits the second item.
    tap(&mut t, Some(show.id), 20.0, menu.height() - 20.0);
    settle(&mut t);
    assert_eq!(exports.get(), 1);
    assert!(shows_none(&mut t), "choosing closes the menu");

    press_button(&mut t);
    settle(&mut t);
    assert_ne!(shown(&mut t).id, show.id, "a popup of its own");
    // The barrier is in the window.
    tap(&mut t, None, 150.0, 10.0);
    settle(&mut t);
    assert!(shows_none(&mut t));
    assert_eq!(exports.get(), 1);
    t.finish();
}

/// A scenario aims at an item by what it says, wherever the item is shown: its
/// press goes to the popup, as the system's would.
///
/// Red-check: send every input of the agent to the window.
/// ```diff
/// /crates/flui-runtime/src/ui_runtime/agent_surfaces.rs
/// +        let on: Option<(PopupId, Offset)> = None;
///          let popup = on.map(|(popup, _)| popup);
/// ```
#[test]
fn a_scenario_taps_an_item_past_the_window_edge() {
    let (page, exports) = menu();
    let mut t = open(page, Some(screen()));
    t.tap(&find::text("Export"));
    settle(&mut t);
    let show = shown(&mut t);
    assert_eq!(rect(&show).top(), 100.0, "past the window's edge");
    t.tap(&find::text("Export PDF"));
    settle(&mut t);
    assert_eq!(exports.get(), 1);
    assert!(shows_none(&mut t), "choosing closes the menu");
    t.finish();
}

/// What the window and the page of a popup under [`BUTTON`] heard, in its own coordinates.
type Heard = Rc<RefCell<Vec<String>>>;

/// A window showing a page of 50 by 50 on a popup, and what the two hear of a pointer.
fn heard_page(area: PopupArea) -> (Tester, Heard) {
    let log = Heard::default();
    let region = |name: &'static str, child: BoxedView| {
        let (enters, exits) = (Rc::clone(&log), Rc::clone(&log));
        MouseRegion::new()
            .on_enter(move |_, _, _| enters.borrow_mut().push(format!("{name} enter")))
            .on_exit(move |_, _, _| exits.borrow_mut().push(format!("{name} exit")))
            .child(child)
    };
    let hears = |name: &'static str| {
        let log = Rc::clone(&log);
        move |_: &mut EventContext<'_>, heard: PointerDispatch<'_>| {
            let at = heard.local.position();
            let at = at.map_or_else(String::new, |at| format!(" {} {}", at.dx, at.dy));
            log.borrow_mut().push(format!("{name}{at}"));
        }
    };
    let turns = |name: &'static str| {
        let log = Rc::clone(&log);
        move |scroll: &ScrollEvent| {
            let at = scroll.position.get();
            log.borrow_mut().push(format!("{name} {} {}", at.x, at.y));
            EventPropagation::Stop
        }
    };
    let page = Listener::new()
        .behavior(HitTestBehavior::Opaque)
        .on_pointer_down(hears("down"))
        .on_pointer_move(hears("move"))
        .on_pointer_up(hears("up"))
        .on_pointer_cancel(hears("cancel"))
        .on_scroll_claim(turns("scroll"))
        .child(SizedBox::new(50.0, 50.0));
    let page = region("page", page.boxed()).boxed();
    let opener = Opener::new(move || {
        let page = page.clone();
        below(move |_| page.clone())
    });
    let window = Listener::new()
        .on_scroll_claim(turns("window scroll"))
        .child(WidgetsApp::new(opener.clone()));
    let mut t = mount(region("window", window.boxed()), Some(area));
    opener.push();
    settle(&mut t);
    (t, log)
}

/// A point of the window, and one of the page where [`heard_page`] stands: 20 by 30 on it.
const IN_WINDOW: LogicalPoint = LogicalPoint::new(150.0, 20.0);
const ON_PAGE: LogicalPoint = LogicalPoint::new(45.0, 130.0);

/// A pointer of a scenario is on the surface under it, as a system's is. A mouse that goes from the
/// window to a popup leaves the window, and back again, after a cancelled press and whatever its
/// source is named; a wheel moves no mouse. A contact and a scroll in phases that began on the
/// popup stay its own wherever they go, in the coordinates of its page, a scroll without its `Began` too.
///
/// Red-check: send no `Leave` to the surface a pointer goes from; send a contact, or a scroll in
/// phases, to the surface under each of its events; forget the mouse at a cancel.
/// ```diff
/// /crates/flui-runtime/src/ui_runtime/agent_surfaces.rs
/// -                reported.push((surface_of(before), PlatformInput::Pointer(leave)));
/// +                let _ = (before, leave);
/// ```
/// ```diff
/// /crates/flui-runtime/src/ui_runtime/agent_surfaces.rs
/// -            && step != Step::Begins
/// +            && step != Step::Begins && course != Course::Contact
/// ```
/// ```diff
/// /crates/flui-runtime/src/ui_runtime/agent_surfaces.rs
/// -            && step != Step::Begins
/// +            && step != Step::Begins && course != Course::Scroll
/// ```
/// ```diff
/// /crates/flui-runtime/src/ui_runtime/agent_surfaces.rs
/// -        if matches!(event, PointerEvent::Leave(_)) {
/// +        if matches!(event, PointerEvent::Leave(_) | PointerEvent::Cancel(_)) {
/// ```
#[test]
fn a_scenario_pointer_is_on_the_surface_under_it() {
    let (mut t, log) = heard_page(screen());
    let corner = rect(&shown(&mut t)).min;
    assert_eq!(corner, Point::new(25.0, 100.0), "premise");
    let mut hears_of = |step: &dyn Fn(&mut Tester)| {
        step(&mut t);
        settle(&mut t);
        log.take()
    };
    let mouse = HeldPointer::mouse();
    let other = HeldPointer::named("another mouse", PointerDevice::Mouse);
    let onto_page = ["window exit", "page enter"];
    let onto_window = ["page exit", "window enter"];
    assert_eq!(hears_of(&|t| mouse.move_to(t, IN_WINDOW)), ["window enter"]);
    assert_eq!(hears_of(&|t| mouse.move_to(t, ON_PAGE)), onto_page);
    assert_eq!(hears_of(&|t| other.move_to(t, IN_WINDOW)), onto_window);
    assert_eq!(hears_of(&|t| other.move_to(t, ON_PAGE)), onto_page);
    let _ = hears_of(&|t| other.press(t, ON_PAGE));
    assert_eq!(hears_of(&|t| other.cancel(t)), ["cancel"]);
    let wheel = |at| Gesture::new().wheel(Wheel::at(at).scroll(0.0, 5.0)).build();
    let turned = hears_of(&|t| t.perform(&wheel(IN_WINDOW)));
    assert_eq!(turned, ["window scroll 150 20"]);
    assert_eq!(hears_of(&|t| other.move_to(t, IN_WINDOW)), onto_window);

    let finger = HeldPointer::touch();
    for ends in [HeldPointer::release, HeldPointer::cancel] {
        let pressed = hears_of(&|t| finger.press(t, ON_PAGE));
        assert_eq!(pressed, ["down 20 30"]);
        let dragged = hears_of(&|t| finger.move_to(t, IN_WINDOW));
        assert_eq!(dragged, ["move 125 -80"]);
        let ended = hears_of(&|t| ends(&finger, t));
        assert!(ended == ["up 125 -80"] || ended == ["cancel"], "{ended:?}");
    }

    let phase = |at, phase| {
        let wheel = Wheel::at(at).in_phase(phase, 0.0, 5.0);
        Gesture::new().wheel(wheel).build()
    };
    for (at, step, heard) in [
        (ON_PAGE, ScrollPhase::Began, "scroll 20 30"),
        (IN_WINDOW, ScrollPhase::Changed, "scroll 125 -80"),
        (IN_WINDOW, ScrollPhase::Ended, "scroll 125 -80"),
        (IN_WINDOW, ScrollPhase::Began, "window scroll 150 20"),
        (ON_PAGE, ScrollPhase::Ended, "window scroll 45 130"),
        (ON_PAGE, ScrollPhase::Changed, "scroll 20 30"),
        (IN_WINDOW, ScrollPhase::Changed, "scroll 125 -80"),
        (IN_WINDOW, ScrollPhase::Cancelled, "scroll 125 -80"),
    ] {
        let heard_of = hears_of(&|t| t.perform(&phase(at, step)));
        assert_eq!(heard_of, [heard], "{step:?}");
    }
    t.finish();
}

/// A contact is told where it is on the page as the page stands now, and the agent's journal where
/// it was in the window.
///
/// Red-check: count from the corner the page had when the contact began; journal what the popup
/// was told.
/// ```diff
/// /crates/flui-runtime/src/ui_runtime/agent_input.rs
/// -            (popup, now.flatten().unwrap_or(last))
/// +            let _ = now;
/// +            (popup, last)
/// ```
/// ```diff
/// /crates/flui-runtime/src/ui_runtime/agent_journal.rs
/// -                        .map(|(at, corner)| LogicalPoint::new(at.x + corner.dx, at.y + corner.dy));
/// +                        .map(|(at, _)| LogicalPoint::new(at.x, at.y));
/// ```
#[test]
fn a_contact_on_a_page_that_moves_is_where_it_is_on_it() {
    let (mut t, log) = heard_page(output());
    let asked = shown(&mut t);
    let at = |x, y| Rect::from_ltwh(x, y, 50.0, 50.0);
    place(&mut t, &asked, at(25.0, 100.0), PlacementSide::Below);
    let finger = HeldPointer::touch();
    finger.press(&mut t, ON_PAGE);
    settle(&mut t);
    place(&mut t, &asked, at(35.0, 110.0), PlacementSide::Below);
    finger.move_to(&mut t, LogicalPoint::new(46.0, 131.0));
    settle(&mut t);
    assert_eq!(log.take(), ["down 20 30", "move 11 21"]);

    let window = t.window();
    let journal = t
        .connection_mut()
        .call::<InputJournal>(JournalParams::new(window))
        .expect("the agent answers");
    let points: Vec<_> = journal
        .entries
        .iter()
        .filter_map(|entry| entry.at)
        .collect();
    assert_eq!(points.first(), Some(&ON_PAGE));
    assert_eq!(points.last(), Some(&LogicalPoint::new(46.0, 131.0)));
    t.finish();
}

/// Red-check: show the page only where it got a popup.
/// ```diff
/// src/navigator/anchored_page.rs
/// -        let Some(on) = &self.on_popup else {
/// -            return CustomSingleChildLayout::new(layout).child(view.page.clone());
/// +        let Some(on) = &self.on_popup else {
/// +            return CustomSingleChildLayout::new(layout).child(crate::SizedBox::new(0.0, 0.0));
/// ```
#[test]
fn a_menu_falls_back_into_the_overlay_where_no_surface_is_offered() {
    let (page, exports) = menu();
    let mut t = open(page, None);
    press_button(&mut t);
    settle(&mut t);
    assert!(shows_none(&mut t));
    // The menu, too tall for the window, hangs over the button.
    tap(&mut t, None, 20.0, 50.0);
    settle(&mut t);
    assert_eq!(exports.get(), 1, "an item inside the window");
    t.finish();
}

/// From title to title a menu bar keeps the popup, and with it the grab of
/// the press that opened the first menu.
///
/// Red-check: close the menu of one title before the next one opens.
/// ```diff
/// src/menu_bar/strip.rs
/// -            self.session.is_open().then_some(now)
/// +            let _ = now;
/// +            self.session.close_current();
/// +            None::<(Rc<OpenPage>, CloseMenu, Rc<Submenus>)>
/// ```
#[test]
fn a_menu_bar_goes_from_title_to_title_on_one_popup() {
    let command = |label: &str| GestureCommand::new(label, Export).into();
    let bar = MenuBar::new(SizedBox::new(10.0, 10.0))
        .file([command("Export")])
        .edit([command("Copy"), command("Cut"), command("Paste")]);
    let mut t = open(Directionality::new(TextDirection::Ltr, bar), Some(screen()));
    t.press_keys(&["F10"]);
    t.press_keys(&["ArrowDown"]);
    let file = shown(&mut t);
    t.press_keys(&["ArrowRight"]);
    let edit = shown(&mut t);
    assert_eq!(edit.id, file.id);
    assert!(
        rect(&edit).left() > rect(&file).left(),
        "below the next title"
    );
    assert!(
        rect(&edit).height() > rect(&file).height(),
        "with its entries"
    );
    t.finish();
}

/// Alt with a letter of a layout without Latin ones opens the title by the
/// key's place, unless a title begins with the letter itself.
#[test]
fn alt_on_a_cyrillic_layout_opens_the_latin_title() {
    let command = |label: &str| GestureCommand::new(label, Export).into();
    let bar = MenuBar::new(SizedBox::new(10.0, 10.0))
        .file([command("Export")])
        .menu("Окно", [command("Copy"), command("Cut")]);
    let page = Directionality::new(TextDirection::Ltr, bar);
    let app = PlatformConvention::new(TargetPlatform::Linux, WidgetsApp::new(page));
    let mut t = mount(app, Some(screen()));
    // The key of F types "а", and that of J "о".
    let lines = [(Code::KeyF, "а"), (Code::KeyJ, "о")].map(|(code, typed)| {
        let event = KeyEventBuilder::new(code)
            .key(Key::character(typed))
            .modifiers(Modifiers::ALT)
            .build();
        t.platform().deliver(PlatformInput::Keyboard(event));
        settle(&mut t);
        rect(&shown(&mut t)).height()
    });
    assert!(lines[1] > lines[0], "one entry, then two: {lines:?}");
    t.finish();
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
/// Red-check: build the page where the window's text style does not reach it.
/// ```diff
/// src/navigator/anchored_page.rs
/// -            page: Child::some(OnPopupSurface(view.page.clone())),
/// +            page: Child::some(crate::DefaultTextStyle::new(Default::default(), view.page.clone())),
/// ```
#[test]
fn the_popup_page_reads_the_theme_and_focus_of_its_window() {
    let (page, exports) = menu();
    let mut t = open(page, Some(screen()));
    press_button(&mut t);
    settle(&mut t);
    for (code, key) in [
        (Code::ArrowDown, NamedKey::ArrowDown),
        (Code::Enter, NamedKey::Enter),
    ] {
        t.platform().deliver(PlatformInput::Keyboard(
            KeyEventBuilder::new(code).key(Key::Named(key)).build(),
        ));
        settle(&mut t);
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
    let app = DefaultTextStyle::new(style, WidgetsApp::new(opener.clone()));
    t.finish();
    let mut t = mount(app, Some(screen()));
    opener.push();
    settle(&mut t);
    assert_eq!(rect(&shown(&mut t)).size(), Size::new(50.0, 50.0));
    assert_eq!(size.get(), Some(37.0));
    t.finish();
}

/// Red-check: pop the page on top at a dismissal, whatever it is.
/// ```diff
/// src/navigator/anchored_page.rs
/// -            (None, Rc::new(move || route.remove()) as Rc<dyn Fn()>)
/// +            let _ = route;
/// +            let navigator = crate::navigator::NavigatorHandle::maybe_of(ctx)?;
/// +            (
/// +                None,
/// +                Rc::new(move || {
/// +                    navigator.pop();
/// +                }) as Rc<dyn Fn()>,
/// +            )
/// ```
#[test]
fn two_dismissals_pop_the_route_once() {
    let opener = Opener::new(|| sized(50.0, 50.0));
    let mut t = open(opener.clone(), Some(screen()));
    opener.push();
    settle(&mut t);
    let under = shown(&mut t).id;
    let result = opener.result.borrow_mut().take().expect("pushed");
    opener.push();
    settle(&mut t);
    let over = t.platform().popups()[1].id;

    let gone = PopupEvent::Dismissed(PopupDismissal::PressOutside);
    t.platform().report_popup(under, gone);
    t.platform().report_popup(under, gone);
    settle(&mut t);
    assert_eq!(shown(&mut t).id, over, "the route over it stays");
    assert!(!opener.is_on_top());
    assert_eq!(result.try_take(), Some(None), "popped with no value");

    t.platform().report_popup(over, gone);
    opener.set_mode(WindowMode::Minimized);
    settle(&mut t);
    assert!(shows_none(&mut t));
    assert!(opener.is_on_top(), "the page under both is left");
    t.finish();
}

/// Red-check: let the window drop its popups without a word.
/// ```diff
/// /crates/flui-view/src/window_handle/popup.rs
/// -                heard(PopupEvent::Dismissed(dismissal));
/// +                let _ = (heard, dismissal);
/// ```
#[test]
fn a_window_minimized_and_back_dismisses_its_popups() {
    let opener = Opener::new(|| sized(50.0, 50.0));
    let mut t = open(opener.clone(), Some(screen()));
    opener.push();
    settle(&mut t);
    // Both before the UI runtime reads the window's state again.
    opener.set_mode(WindowMode::Minimized);
    opener.set_mode(WindowMode::Normal);
    settle(&mut t);
    assert!(shows_none(&mut t));
    assert!(opener.is_on_top(), "no route is left over a popup gone");
    t.finish();
}

/// A press in another window of the application takes the route of a popup away; a pointer that
/// moves there does not.
///
/// Red-check: dismiss for no press, or for a move.
/// ```diff
/// /crates/flui-runtime/src/ui_runtime/input.rs
/// -            committed.absorb(self.dismiss_popups_for_a_press(popups));
/// +            let _ = popups;
/// ```
/// ```diff
/// /crates/flui-runtime/src/ui_runtime/input.rs
/// +        let outside = self.popups_outside(Some(target_id));
/// +        let _ = self.dismiss_popups_for_a_press(outside);
///          if !begins_contact(&input) {
/// ```
#[test]
fn a_press_in_another_window_dismisses_the_menu() {
    // Two windows of one runtime, which a scenario's tester does not open.
    let opener = Opener::new(|| sized(50.0, 50.0));
    let mut host = HeadlessHost::new(HeadlessWindow::new(WINDOW.0, WINDOW.1).with_popups(screen()));
    host.attach(&WidgetsApp::new(opener.clone()))
        .expect("a fresh host has no root");
    let other = host.open_window(HeadlessWindow::new(80, 80));
    let frames = |host: &mut HeadlessHost| {
        for _ in 0..4 {
            let _ = host.pump(TICK);
        }
    };
    frames(&mut host);
    opener.push();
    frames(&mut host);
    let there = Offset::new(5.0, 5.0);
    let moved = make_move_event(there, PointerKind::Mouse).expect("finite");
    host.dispatch_to(other, PlatformInput::Pointer(moved));
    frames(&mut host);
    assert_eq!(host.window().popups().len(), 1, "a move leaves it");
    assert!(!opener.is_on_top());

    let pointer = PointerId::try_from(9_u64).expect("nonzero pointer");
    let press = make_down_event_for_id(pointer, there, PointerKind::Mouse).expect("finite");
    host.dispatch_to(other, PlatformInput::Pointer(press));
    assert!(
        host.window().popups().is_empty(),
        "with the press, before a frame"
    );
    assert!(opener.is_on_top());
}

/// Red-check: leave the route open over a popup the window lost.
/// ```diff
/// src/navigator/anchored_page.rs
/// -                PopupEvent::Dismissed(_) => dismiss(),
/// +                PopupEvent::Dismissed(_) => {
/// +                    let _ = &dismiss;
/// +                }
/// ```
#[test]
fn a_resized_window_dismisses_its_menus() {
    let (page, _) = menu();
    let mut t = open(page, Some(screen()));
    press_button(&mut t);
    settle(&mut t);
    let first = shown(&mut t).id;
    t.resize(210, 100, NonZeroU32::MIN);
    settle(&mut t);
    assert!(shows_none(&mut t));
    // The button takes presses again: no barrier is left over it.
    press_button(&mut t);
    settle(&mut t);
    assert_ne!(shown(&mut t).id, first);
    t.finish();
}

/// Red-check: ask for the size of the first layout alone, or for one with no area.
/// ```diff
/// /crates/flui-view/src/window_handle/popup.rs
/// -        self.entry.laid_out.replace(Some(page));
/// +        self.entry.laid_out.borrow_mut().get_or_insert(page);
/// ```
/// ```diff
/// /crates/flui-view/src/window_handle/popup.rs
/// -        if size.width <= 0.0 || size.height <= 0.0 {
/// +        if false {
/// ```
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
    let mut t = open(opener.clone(), Some(screen()));
    opener.push();
    settle(&mut t);
    let first = shown(&mut t);
    height.set(400.0);
    settle(&mut t);
    let grown = shown(&mut t);
    assert_eq!(rect(&grown).size(), Size::new(80.0, 400.0));
    assert_eq!(grown.generation, first.generation.next(), "asked once more");
    height.set(0.0);
    settle(&mut t);
    assert!(shows_none(&mut t), "nothing to show");
    assert!(!opener.is_on_top(), "and the route stays");
    height.set(60.0);
    settle(&mut t);
    assert_eq!(rect(&shown(&mut t)).size(), Size::new(80.0, 60.0));
    t.finish();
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
fn place(t: &mut Tester, asked: &PopupShow, rect: Rect, side: PlacementSide) {
    let placed = PopupEvent::Placed {
        generation: asked.generation,
        rect,
        side,
    };
    t.platform().report_popup(asked.id, placed);
    settle(t);
}

/// Red-check: show the page before it has its place, or ask again for where it was put.
/// ```diff
/// src/navigator/anchored_page.rs
/// -            shown: !matches!(room, PopupRoom::Output { placed: None, .. }),
/// +            shown: true,
/// ```
/// ```diff
/// /crates/flui-view/src/window_handle/popup.rs
/// -        page.at = matches!(state.popup_area, PopupArea::Screen(_)).then_some(corner);
/// +        page.at = Some(corner);
/// ```
#[test]
fn a_menu_the_compositor_places_waits_for_its_place() {
    let (page, exports) = menu();
    let mut t = open(page, Some(output()));
    press_button(&mut t);
    settle(&mut t);
    let asked = shown(&mut t);
    let size = asked.page.size.get();
    assert_eq!((asked.page.at, asked.page.anchor), (None, BUTTON));
    assert!(size.height >= 96.0, "both items whole: {size:?}");
    let last_item = size.height - 20.0;
    tap(&mut t, Some(asked.id), 20.0, last_item);
    settle(&mut t);
    assert_eq!(exports.get(), 0, "nothing is there yet");

    let below = Rect::from_ltwh(30.0, 100.0, size.width, size.height);
    place(&mut t, &asked, below, PlacementSide::Below);
    assert_eq!(shown(&mut t), asked, "it has what it asked for");
    tap(&mut t, Some(asked.id), 20.0, last_item);
    settle(&mut t);
    assert_eq!(exports.get(), 1);
    assert!(shows_none(&mut t), "choosing closes the menu");
    t.finish();
}

/// A submenu is a popup of its menu's popup, beside its line, also after the
/// window system moved the menu, and one dismissal of the menu ends both.
///
/// Red-check: ask for the submenu from the window's corner, or leave its anchor where the line was.
/// ```diff
/// /crates/flui-view/src/window_handle/popup.rs
/// -        page.anchor = page.anchor.translate(moved + (Point::ZERO - parent));
/// +        let _ = parent;
/// +        page.anchor = page.anchor.translate(moved);
/// ```
/// ```diff
/// src/popup_menu/submenus.rs
/// -                level.anchor.move_to(level.on_page.translate_offset(corner));
/// +                let _ = (level, corner);
/// ```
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
        let mut t = open(page, Some(area));
        press_button(&mut t);
        settle(&mut t);
        let menu = shown(&mut t);
        let size = menu.page.size.get();
        let below = Rect::from_ltwh(0.0, 100.0, size.width, size.height);
        if placed_by_system {
            place(&mut t, &menu, below, PlacementSide::Below);
        }
        tap(&mut t, Some(menu.id), 20.0, size.height - 20.0);
        settle(&mut t);
        let popups = t.platform().popups();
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
            place(&mut t, &menu, moved, PlacementSide::Below);
            assert_eq!(t.platform().popups()[1], *submenu, "nothing is asked");
            let right = Rect::from_ltwh(60.0 + size.width, 120.0 + line, 100.0, 56.0);
            place(&mut t, submenu, right, PlacementSide::End);
        } else {
            let at = submenu.page.at.expect("placed in the frame");
            assert_eq!(at, Point::new(size.width, 100.0 + line));
        }
        tap(&mut t, Some(submenu.id), 20.0, 20.0);
        settle(&mut t);
        assert_eq!(exports.get(), 1, "placed by the system: {placed_by_system}");
        assert!(shows_none(&mut t), "choosing closes both");

        // The mouse opens it as well, by its place on the menu's own surface.
        press_button(&mut t);
        settle(&mut t);
        let menu = shown(&mut t);
        if placed_by_system {
            place(&mut t, &menu, below, PlacementSide::Below);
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
            t.platform()
                .deliver_to_popup(menu.id, PlatformInput::Pointer(moved));
            settle(&mut t);
        }
        assert_eq!(t.platform().popups().len(), 1, "not at once");
        for _ in 0..16 {
            t.pump_for(TICK);
        }
        let submenu = t.platform().popups()[1].id;
        let gone = PopupEvent::Dismissed(PopupDismissal::PressOutside);
        t.platform().report_popup(submenu, gone);
        settle(&mut t);
        assert_eq!(shown(&mut t).id, menu.id, "the menu stays");

        tap(&mut t, Some(menu.id), 20.0, size.height - 20.0);
        settle(&mut t);
        assert_eq!(t.platform().popups().len(), 2);
        t.platform().report_popup(menu.id, gone);
        settle(&mut t);
        assert!(shows_none(&mut t));

        // Both go as the user leaves the window, though a press opened them.
        press_button(&mut t);
        settle(&mut t);
        let menu = shown(&mut t);
        if placed_by_system {
            place(&mut t, &menu, below, PlacementSide::Below);
        }
        tap(&mut t, Some(menu.id), 20.0, size.height - 20.0);
        settle(&mut t);
        assert_eq!(t.platform().popups().len(), 2);
        t.platform().set_window_focused(false);
        settle(&mut t);
        assert!(shows_none(&mut t));
        t.finish();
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
/// ```diff
/// src/overlay/placement.rs
/// -            limit = page.limit(limit);
/// +            let _ = page;
/// ```
/// ```diff
/// /crates/flui-view/src/window_handle/popup.rs
/// -            let wanted = place.wanted(size, first, output.get());
/// +            let _ = (place, first);
/// +            let wanted = size;
/// ```
/// ```diff
/// src/navigator/anchored_page.rs
/// -                    placed.schedule(RebuildReason::StateChange);
/// +                    let _ = &placed;
/// ```
#[test]
fn a_page_fills_the_rectangle_the_compositor_gives_it() {
    let height = SharedSignal::new(400.0);
    let (opener, pressed) = counted(&height);
    let mut t = open(opener.clone(), Some(output()));
    opener.push();
    settle(&mut t);
    let first = shown(&mut t);
    assert_eq!(first.page.size.get(), Size::new(80.0, 400.0));

    // Presses at the foot of a page `tall` and past it hit it once.
    let ends_at = |t: &mut Tester, x: f64, tall: f64| {
        let before = pressed.get();
        for y in [tall - 1.0, tall + 1.0] {
            tap(t, Some(first.id), x, y);
        }
        assert_eq!(pressed.get(), before + 1, "it is {tall} tall");
    };
    let below = |width, height| Rect::from_ltwh(10.0, 100.0, width, height);
    place(&mut t, &first, below(90.0, 250.0), PlacementSide::Below);
    assert_eq!(shown(&mut t), first, "it does not ask for less");
    ends_at(&mut t, 75.0, 250.0);
    height.set(300.0);
    settle(&mut t);
    assert_eq!(shown(&mut t), first, "what does not show asks for nothing");

    place(&mut t, &first, below(80.0, 400.0), PlacementSide::Below);
    let second = shown(&mut t);
    assert_eq!(second.page.size.get(), Size::new(80.0, 300.0));
    assert_eq!(second.generation, first.generation.next(), "asked once");
    // An answer to the first request says nothing of the second.
    place(&mut t, &first, below(80.0, 20.0), PlacementSide::Below);
    ends_at(&mut t, 75.0, 300.0);
    // The window system counts in whole pixels: this is all the room.
    place(&mut t, &second, below(80.0, 299.5), PlacementSide::Below);

    height.set(500.0);
    settle(&mut t);
    let third = shown(&mut t);
    assert_eq!(third.page.size.get(), Size::new(80.0, 500.0));
    place(&mut t, &third, below(80.0, 299.5), PlacementSide::Below);
    assert_eq!(shown(&mut t), third);
    ends_at(&mut t, 75.0, 299.5);
    t.finish();
}

/// A page that was cut and whose content then fits, or is gone, says so.
///
/// Red-check: ask for what was asked before while the page is cut.
/// ```diff
/// /crates/flui-view/src/window_handle/popup.rs
/// -        if width && taken.width == first.width {
/// +        if width {
/// @@
/// -        if height && taken.height == first.height {
/// +        if height {
/// ```
#[test]
fn a_cut_page_that_shrinks_asks_for_its_new_size() {
    let height = SharedSignal::new(400.0);
    let (opener, _) = counted(&height);
    let mut t = open(opener.clone(), Some(output()));
    opener.push();
    settle(&mut t);
    let cut = Rect::from_ltwh(10.0, 100.0, 80.0, 250.0);
    let first = shown(&mut t);
    place(&mut t, &first, cut, PlacementSide::Below);
    let size_at = |t: &mut Tester, tall: f64| {
        height.set(tall);
        settle(t);
        shown(t).page.size.get()
    };
    assert_eq!(size_at(&mut t, 60.0), Size::new(80.0, 60.0));
    assert_eq!(size_at(&mut t, 400.0), Size::new(80.0, 400.0));
    height.set(0.0);
    settle(&mut t);
    assert!(shows_none(&mut t), "nothing to show");
    assert!(!opener.is_on_top(), "and the route stays");
    assert_eq!(size_at(&mut t, 60.0), Size::new(80.0, 60.0));

    // Its content goes in the frame that learns of the cut.
    assert_eq!(size_at(&mut t, 400.0), Size::new(80.0, 400.0));
    let grown = shown(&mut t);
    height.set(0.0);
    place(&mut t, &grown, cut, PlacementSide::Below);
    assert!(shows_none(&mut t), "nothing to show");
    assert_eq!(size_at(&mut t, 60.0), Size::new(80.0, 60.0));
    t.finish();
}

/// A page of whole rows takes less than it is given, which is no reason to ask again.
///
/// Red-check: ask for the size of the rows that fit.
/// ```diff
/// /crates/flui-view/src/window_handle/popup.rs
/// -            let wanted = place.wanted(size, first, output.get());
/// +            let _ = (place, first);
/// +            let wanted = size;
/// ```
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
    let mut t = open(opener.clone(), Some(output()));
    opener.push();
    settle(&mut t);
    let asked = shown(&mut t);
    assert_eq!(asked.page.size.get(), Size::new(80.0, 400.0));
    let cut = Rect::from_ltwh(10.0, 100.0, 80.0, 250.0);
    place(&mut t, &asked, cut, PlacementSide::Below);
    assert_eq!(shown(&mut t), asked);
    t.finish();
}

/// A page takes and asks for no more than the output it is on, also one that is cut as the output
/// changes.
///
/// Red-check: lay the page out without the output's limit, or ask for what an earlier output held.
/// ```diff
/// src/overlay/placement.rs
/// -                Size::new(limit.width.min(size.width), limit.height.min(size.height))
/// +                let _ = size;
/// +                limit
/// ```
/// ```diff
/// /crates/flui-view/src/window_handle/popup.rs
/// -            wanted.width = self.asked.width.min(output.width);
/// +            wanted.width = self.asked.width;
/// @@
/// -            wanted.height = self.asked.height.min(output.height);
/// +            wanted.height = self.asked.height;
/// ```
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
    let mut t = open(opener.clone(), Some(output()));
    opener.push();
    settle(&mut t);
    let asked = shown(&mut t);
    assert_eq!(asked.page.size.get(), Size::new(1000.0, 800.0));
    let cut = Rect::from_ltwh(0.0, 0.0, 700.0, 500.0);
    place(&mut t, &asked, cut, PlacementSide::Below);
    let smaller = WindowExtent::try_new(Size::new(900.0, 600.0)).expect("an extent");
    t.platform()
        .set_popup_area(PopupArea::Compositor { output: smaller });
    settle(&mut t);
    assert_eq!(shown(&mut t).page.size.get(), smaller.get());
    t.finish();
}

/// A page that builds for the room it has is asked for as its layout says, and keeps that size
/// once it is placed.
///
/// Red-check: ask for the page's dry size, which is nothing for a page that builds in layout.
/// ```diff
/// src/overlay/placement.rs
/// -        self.tell_popup(
/// -            child_size,
/// -            Point::ZERO + placed_popup.offset,
/// -            self.placement,
/// -        );
/// +        self.tell_popup(Size::ZERO, Point::ZERO + placed_popup.offset, self.placement);
/// ```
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
    let mut t = open(opener.clone(), Some(output()));
    opener.push();
    settle(&mut t);
    let asked = shown(&mut t);
    assert_eq!(asked.page.size.get(), Size::new(130.0, 100.0));
    // Whole on the output, then with the 60 it was given less its padding.
    for (tall, room) in [(100.0, 790.0), (60.0, 50.0)] {
        let rect = Rect::from_ltwh(10.0, 100.0, 130.0, tall);
        place(&mut t, &asked, rect, PlacementSide::Below);
        assert_eq!(shown(&mut t), asked, "{tall}");
        assert_eq!(built_for.get(), room, "{tall}");
    }
    t.finish();
}

/// A navigator that does not start at the window's corner puts its page where the window system
/// said, in the window, and asks no more for being put there.
///
/// Red-check: read the rectangle in the navigator's own coordinates.
/// ```diff
/// src/navigator/anchored_page.rs
/// -                    placed.rect = place.rect.translate(-overlay);
/// +                    placed.rect = place.rect;
/// ```
#[test]
fn a_placed_page_of_an_inset_navigator_stands_where_it_was_put() {
    let opener = Opener::new(|| {
        below(|_| {
            let button = RawButton::new(Text::new("Save")).on_pressed(|_| {});
            SizedBox::new(50.0, 50.0).child(button).boxed()
        })
    });

    let inset = Padding::new(EdgeInsets::new(20.0, 0.0, 0.0, 30.0));
    let app = Directionality::new(
        TextDirection::Ltr,
        inset.child(WidgetsApp::new(opener.clone())),
    );
    let mut t = mount(app, Some(output()));
    opener.push();
    settle(&mut t);
    let asked = shown(&mut t);
    assert_eq!(asked.page.anchor, BUTTON.translate(Vec2::new(30.0, 20.0)));
    let rect = Rect::from_ltwh(55.0, 120.0, 50.0, 50.0);
    place(&mut t, &asked, rect, PlacementSide::Below);
    assert_eq!(shown(&mut t), asked, "the anchor stands where it stood");
    let page = t.rect(&find::role(Role::Button));
    assert_eq!(page.center(), LogicalPoint::new(80.0, 145.0));
    t.finish();
}

/// A page the compositor put on its other side asks to stay there.
///
/// Red-check: ask with the sides in the order the route lists them.
/// ```diff
/// src/overlay/placement.rs
/// -            self.placement.starting_on(page.side),
/// +            self.placement,
/// ```
#[test]
fn a_page_the_compositor_flipped_asks_to_stay_on_its_side() {
    let placement = PopupPlacement::new(PlacementSide::Below).fallback(PlacementSide::Above);
    let opener = Opener::new(move || {
        PopupRoute::new(|_, _, _| SizedBox::new(50.0, 50.0).boxed())
            .anchored(BUTTON, placement, TextDirection::Ltr)
            .transition_duration(Duration::ZERO)
    });
    let mut t = open(opener.clone(), Some(output()));
    opener.push();
    settle(&mut t);
    let first = shown(&mut t);
    assert_eq!(first.page.placement, placement);
    let above = Rect::from_ltwh(25.0, 10.0, 50.0, 50.0);
    place(&mut t, &first, above, PlacementSide::Above);
    let second = shown(&mut t);
    let stays = PopupPlacement::new(PlacementSide::Above).fallback(PlacementSide::Below);
    assert_eq!(second.page.placement, stays);
    place(&mut t, &second, above, PlacementSide::Above);
    assert_eq!(shown(&mut t), second, "and asks no more");
    t.finish();
}

/// Red-check: keep the popup past its page.
/// ```diff
/// src/navigator/anchored_page.rs
/// -        drop(self.on_popup.take());
/// +        std::mem::forget(self.on_popup.take());
/// ```
#[test]
fn a_removed_route_closes_its_surface_after_its_transition() {
    let opener = Opener::new(|| {
        sized(50.0, 50.0)
            .barrier_dismissible(true)
            .reverse_transition_duration(TICK * 10)
    });
    let mut t = open(opener.clone(), Some(screen()));
    opener.push();
    settle(&mut t);
    let id = shown(&mut t).id;
    tap(&mut t, None, 150.0, 10.0);
    settle(&mut t);
    assert!(opener.is_on_top(), "popped");
    assert_eq!(shown(&mut t).id, id, "its page is leaving");
    for _ in 0..10 {
        t.pump_for(TICK);
    }
    assert!(shows_none(&mut t));
    t.finish();
}

/// Red-check: ignore `inside_window`.
/// ```diff
/// src/navigator/anchored_page.rs
/// -            on_popup: (!self.inside_window)
/// +            on_popup: (self.inside_window || !self.inside_window)
/// ```
#[test]
fn a_page_kept_inside_its_window_opens_no_popup() {
    let opener = Opener::new(|| sized(50.0, 50.0).inside_window());
    let mut t = open(opener.clone(), Some(screen()));
    opener.push();
    settle(&mut t);
    assert!(shows_none(&mut t));
    assert!(!opener.is_on_top(), "the route is open");
    t.finish();
}

/// A route pushed while its window is minimized is shown once the window is
/// back.
///
/// Red-check: count a request the minimized window dropped as asked.
/// ```diff
/// /crates/flui-view/src/window_handle/popup.rs
/// -        if !on_screen(&state) {
/// +        if false {
/// ```
#[test]
fn a_popup_opened_while_minimized_is_shown_on_return() {
    let opener = Opener::new(|| sized(50.0, 50.0));
    let mut t = open(opener.clone(), Some(screen()));
    opener.set_mode(WindowMode::Minimized);
    settle(&mut t);
    opener.push();
    settle(&mut t);
    assert!(shows_none(&mut t));
    opener.set_mode(WindowMode::Normal);
    settle(&mut t);
    assert_eq!(rect(&shown(&mut t)).size(), Size::new(50.0, 50.0));
    t.finish();
}

/// The page is placed on the monitors as they are: around a window that came
/// back elsewhere, and as a dock takes room from one that stands still.
///
/// Red-check: keep the monitors of the page's first build, or leave the
/// monitor out of what lays the page out again.
/// ```diff
/// src/navigator/anchored_page.rs
/// -                    known.replace(state.popup_area.clone());
/// +                    let _ = &known;
/// ```
/// ```diff
/// src/overlay/placement.rs
/// -                    || old.room() != self.room()
/// ```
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
    let top = |t: &mut Tester| rect(&shown(t)).top();
    let mut t = open(opener.clone(), Some(screen()));
    opener.set_mode(WindowMode::Minimized);
    settle(&mut t);
    opener.push();
    settle(&mut t);
    t.platform().set_popup_area(ending_at(120.0));
    opener.set_mode(WindowMode::Normal);
    t.pump_for(TICK);
    assert_eq!(
        top(&mut t),
        10.0,
        "above the button, from the first request"
    );
    let generation = shown(&mut t).generation;
    assert_eq!(generation, flui_platform::popup::PopupGeneration::FIRST);

    t.platform().set_popup_area(screen());
    settle(&mut t);
    assert_eq!(top(&mut t), 100.0, "room below again");
    t.platform().set_popup_area(ending_at(140.0));
    settle(&mut t);
    assert_eq!(top(&mut t), 10.0, "a dock took the room");
    t.finish();
}

/// A press of `pointer` on `surface` at (`x`, `y`), held for `held`.
fn press_for(
    t: &mut Tester,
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
            Some(popup) => {
                t.platform().deliver_to_popup(popup, event);
            }
            None => {
                t.platform().deliver(event);
            }
        }
        t.pump_for(pump);
    };
    send(
        make_down_event_for_id_with_button(id, at, pointer, button),
        held,
    );
    send(
        make_up_event_for_id_with_button(id, at, pointer, button),
        TICK,
    );
    settle(t);
}

/// `page` in the window's top left corner, or on a popup that stands 20 to the right of it and
/// 100 down, and the popup it is on.
fn page_on(page: &BoxedView, in_popup: bool) -> (Tester, Option<PopupId>) {
    if !in_popup {
        let page = Align::new(flui_painting::Alignment::TOP_LEFT).child(page.clone());
        let t = open(
            Directionality::new(TextDirection::Ltr, page),
            Some(screen()),
        );
        return (t, None);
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
    let mut t = open(opener.clone(), Some(screen()));
    opener.push();
    settle(&mut t);
    let show = shown(&mut t);
    let page = rect(&show);
    assert_eq!((page.left(), page.top()), (20.0, 100.0), "premise");
    (t, Some(show.id))
}

const WORDS: &str = "one two three four";
const FINGER: (PointerKind, PointerButton) = (PointerKind::Touch, PointerButton::PRIMARY);

/// A press in a text on a popup's page finds the character under it, as it does in the window: a
/// tap puts a field's caret there, and a long press selects that word, of a field and of a text in
/// a `SelectionArea`.
///
/// Red-check: read the pointer's position as the window's, and each is found 20 to the left.
/// ```diff
/// src/surface_point.rs
/// -    let (x, y) = to_root.transform_point(at.dx, at.dy);
/// +    let _ = to_root;
/// +    let (x, y) = (at.dx, at.dy);
/// ```
#[test]
fn a_press_in_a_popups_text_finds_what_is_under_it() {
    let places = [1.0, 30.0, 55.0, 80.0];
    let field = |along: f64, held: Duration, in_popup: bool| {
        let controller = TextEditingController::with_text(WORDS);
        let node = FocusNode::with_debug_label("field");
        let page = SizedBox::new(120.0, 30.0)
            .child(EditableText::new(controller.clone(), node).semantic_label("Field"))
            .boxed();
        let (mut t, surface) = page_on(&page, in_popup);
        press_for(&mut t, surface, (along, 5.0), FINGER, held);
        let selection = controller.selection();
        t.finish();
        selection
    };
    let area = |along: f64, held: Duration, in_popup: bool| {
        let controller = SelectionController::new();
        let texts = SelectionArea::new(Text::new(WORDS)).controller(controller.clone());
        let page = SizedBox::new(120.0, 30.0).child(texts).boxed();
        let (mut t, surface) = page_on(&page, in_popup);
        press_for(&mut t, surface, (along, 5.0), FINGER, held);
        let selected = controller
            .selected_text()
            .map(|text| text.text.as_str().to_owned());
        t.finish();
        selected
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
/// ```diff
/// src/popup_menu.rs
/// -                .and_then(|owner| surface_point_in_root(owner, &self.anchor, at))
/// +                .and_then(|_| None::<Offset<f64>>)
/// ```
#[test]
fn a_menu_a_popups_page_opens_hangs_from_the_click() {
    let page = ContextMenuArea::try_new(GestureCommand::new("Export CSV", Export), [])
        .expect("an item")
        .child(SizedBox::new(120.0, 30.0))
        .boxed();
    let (mut t, surface) = page_on(&page, true);
    let click = (PointerKind::Mouse, PointerButton::SECONDARY);
    press_for(&mut t, surface, (10.0, 5.0), click, TICK);
    let popups = t.platform().popups();
    let menu = popups.last().expect("the page and the menu");
    assert_ne!(Some(menu.id), surface, "a menu of its own");
    assert_eq!(menu.page.anchor, Rect::from_ltwh(30.0, 105.0, 0.0, 0.0));
    t.finish();
}

/// A press of `pointer` at (`x`, `y`) of the window, as a host that names it `press` reports it:
/// `down`, or up again.
fn named(
    t: &mut Tester,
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
    t.platform().deliver(PlatformInput::Pointer(event));
}

/// A menu tells its window the press that opened it: a button's, a secondary click's, and a long
/// press's, whose timer opens it while a newer press is held elsewhere. One no press opened names
/// none, a press before it or not.
///
/// Red-check: name no press, or leave a press named after its callback.
/// ```diff
/// /crates/flui-view/src/window_handle/popup.rs
/// -        show.opened_by = entry.opened_by.get();
/// +        show.opened_by = None;
/// ```
/// ```diff
/// /crates/flui-view/src/reactive/writer.rs
/// -        self.graph.inner.borrow_mut().answered_press = self.before;
/// +        let _ = self.before;
/// ```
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
        let mut t = open(page, Some(screen()));
        let [first, second] = [(); 2].map(|()| mint.next().expect("fresh mint"));
        named(&mut t, first, 4, on_the_button, by, true);
        named(&mut t, second, 5, (150.0, 20.0), FINGER, true);
        t.pump_for(held);
        named(&mut t, first, 4, on_the_button, by, false);
        settle(&mut t);
        assert_eq!(shown(&mut t).opened_by, Some(first), "{name}");
        // A menu closes when its commands are built again, as `FLUI_TEST_RECOMPUTE` has them be.
        t.press_keys(&["Escape"]);
        settle(&mut t);
        t.finish();
    }

    // The press runs a button's callback, and the push comes after it.
    let opener = Opener::new(|| sized(50.0, 50.0));
    let idle = SizedBox::new(BUTTON.width(), BUTTON.height())
        .child(RawButton::new(Text::new("Save")).on_pressed(|_| {}));
    let page = Stack::new((opener.clone(), in_the_corner(idle)));
    let mut t = open(
        Directionality::new(TextDirection::Ltr, page),
        Some(screen()),
    );
    let press = mint.next().expect("fresh mint");
    for down in [true, false] {
        named(&mut t, press, 4, on_the_button, MOUSE, down);
    }
    opener.push();
    settle(&mut t);
    assert_eq!(shown(&mut t).opened_by, None, "no press opened it");

    let opener = Opener::new(|| sized(50.0, 50.0));
    let opens = opener.clone();
    let link = Text::rich(TextSpan::new("terms and conditions").with_link("app://terms"))
        .on_link(move |_ctx, _link| opens.push());
    let page = Directionality::new(TextDirection::Ltr, Stack::new((opener, link)));
    t.finish();
    let mut t = open(page, Some(screen()));
    let press = mint.next().expect("fresh mint");
    for down in [true, false] {
        named(&mut t, press, 4, (12.0, 8.0), MOUSE, down);
    }
    settle(&mut t);
    assert_eq!(shown(&mut t).opened_by, Some(press), "a link");
    t.finish();
}

/// A menu names the key that opened it, as it went down or was let go, and none once the key was
/// answered.
///
/// Red-check: dispatch a key without its press, or leave the press named after it.
/// ```diff
/// /crates/flui-runtime/src/ui_runtime/input.rs
/// -                        handled = flui_view::__runtime::answer_press(&graph, press, || {
/// +                        let _ = press;
/// +                        handled = flui_view::__runtime::answer_press(&graph, None, || {
/// ```
/// ```diff
/// /crates/flui-view/src/reactive/writer.rs
/// -        self.graph.inner.borrow_mut().answered_press = self.before;
/// +        let _ = self.before;
/// ```
#[test]
fn a_menu_names_the_key_that_opened_it() {
    let mint = IdMint::<PressId>::new();
    let keys = [
        (Code::Enter, Key::Named(NamedKey::Enter)),
        (Code::Space, Key::character(" ")),
    ];
    for (code, key) in keys {
        let mut t = open(menu().0, Some(screen()));
        let tab = KeyEventBuilder::new(Code::Tab).key(Key::Named(NamedKey::Tab));
        let press = mint.next().expect("fresh mint");
        for state in [KeyState::Down(KeyPress::First), KeyState::Up] {
            let tab = tab.clone().state(state).build().with_press(press);
            t.platform().deliver(PlatformInput::Keyboard(tab));
        }
        settle(&mut t);
        let press = mint.next().expect("fresh mint");
        for state in [KeyState::Down(KeyPress::First), KeyState::Up] {
            let key = KeyEventBuilder::new(code).key(key.clone()).state(state);
            t.platform()
                .deliver(PlatformInput::Keyboard(key.build().with_press(press)));
        }
        settle(&mut t);
        assert_eq!(shown(&mut t).opened_by, Some(press), "{key:?}");
        t.finish();
    }

    let opener = Opener::new(|| sized(50.0, 50.0));
    let mut t = open(opener.clone(), Some(screen()));
    let key = KeyEventBuilder::new(Code::Enter).key(Key::Named(NamedKey::Enter));
    let press = mint.next().expect("fresh mint");
    t.platform()
        .deliver(PlatformInput::Keyboard(key.build().with_press(press)));
    opener.push();
    settle(&mut t);
    assert_eq!(shown(&mut t).opened_by, None, "no key opened it");
    t.finish();
}

/// A menu names the press of the gesture that opened it: a drag as its contact lands, as it starts and as it ends, a tap of
/// several fingers, whose first contact stands for it, and a tap a region hears.
///
/// Red-check: run one of these callbacks under no press, or take a tap's newest contact.
/// ```diff
/// src/interaction/tap_region.rs
/// -        self.writer.write_for_press(event.press, |ctx| {
/// +        self.writer.write_for_press(None, |ctx| {
/// ```
/// ```diff
/// /crates/flui-interaction/src/gesture/recognizers/multi_tap.rs
/// +            sequence.press = data.press();
///              sequence.contacts.insert(
/// ```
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
        let mut t = open(
            Directionality::new(TextDirection::Ltr, page),
            Some(screen()),
        );
        let [press, second] = [(); 2].map(|()| mint.next().expect("fresh mint"));
        named(&mut t, press, 4, DRAG[0], FINGER, true);
        match moves {
            1 => {
                let id = PointerId::try_from(4_u64).expect("nonzero pointer");
                let to = Offset::new(DRAG[1].0, DRAG[1].1);
                let moved = make_move_event_for_id(id, to, PointerKind::Touch).expect("finite");
                t.platform().deliver(PlatformInput::Pointer(moved));
                named(&mut t, press, 4, DRAG[1], FINGER, false);
            }
            fingers => {
                if fingers == 2 {
                    named(&mut t, second, 5, DRAG[1], FINGER, true);
                    named(&mut t, second, 5, DRAG[1], FINGER, false);
                }
                named(&mut t, press, 4, DRAG[0], FINGER, false);
            }
        }
        settle(&mut t);
        assert_eq!(shown(&mut t).opened_by, Some(press), "{name}");
        t.finish();
    }
}

/// A menu whose style filters its backdrop does so in the window; past the
/// window's edge nothing lies behind it to filter, and its translucent colour is
/// drawn opaque.
///
/// Red-check: filter on the popup's surface too, and leave its colour as it is.
/// ```diff
/// src/popup_menu.rs
/// -            Some(_) if OnPopupSurface::of(ctx) => {
/// +            Some(_) if false => {
/// ```
/// ```diff
/// src/popup_menu.rs
/// -                surface.color = surface.color.map(|color| color.with_alpha(u8::MAX));
/// +
/// ```
#[test]
fn a_backdrop_menu_past_the_window_is_opaque() {
    let pane = Color::rgba(10, 20, 30, 0xB2);
    let opaque = Color::rgb(10, 20, 30);
    for (area, color, filters) in [(None, pane, 1), (Some(screen()), opaque, 0)] {
        let anchor = MenuAnchor::new(|menu, _ctx| {
            SizedBox::new(BUTTON.width(), BUTTON.height())
                .child(RawButton::new(Text::new("Export")).on_pressed(move |ctx| menu.toggle(ctx)))
        })
        .style(
            MenuStyle::new()
                .surface(BoxDecoration::with_color(pane))
                .backdrop(ImageFilter::blur(FilterLength::new(2.0))),
        )
        .item(GestureCommand::new("Export CSV", Export));
        let past = area.is_some();
        let page =
            Actions::new(in_the_corner(anchor)).action(CallbackAction::new(|_ctx, _: &Export| {}));
        let mut t = open(page, area);
        press_button(&mut t);
        settle(&mut t);
        assert_eq!(!shows_none(&mut t), past);
        let mut frame = t.frame();
        assert_eq!(
            frame
                .read_all::<Mounted<RenderBackdropFilter>, ()>(|_| ())
                .len(),
            filters,
            "past the window: {past}"
        );
        let colors = frame.read_all::<Mounted<RenderDecoratedBox>, Option<Color>>(|decorated| {
            decorated.configuration().decoration().color
        });
        assert!(
            colors.iter().any(|(_, seen)| *seen == Some(color)),
            "past the window: {past}: {colors:?}"
        );
        t.finish();
    }
}
