//! What a running application's window reports of a popup reaches what opened
//! it (ADR-0536 §4).

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use flui_app::Application;
use flui_app::testing::{AppRun, HeadlessPlatform, HeadlessRun, HeadlessRunHandle};
use flui_foundation::TextDirection;
use flui_foundation::geometry::{Offset, Rect, Size};
use flui_interaction::events::{PointerKind, make_down_event, make_up_event};
use flui_interaction::pointer::HitTestBehavior;
use flui_native::testing::HeadlessHostWindow;
use flui_platform::popup::{
    PlacementSide, PopupDismissal, PopupEvent, PopupGeneration, PopupPage, PopupPlacement,
};
use flui_platform::{PlatformInput, PlatformWindow as _};
use flui_testing::scenario::{Tester, find};
use flui_view::prelude::*;
use flui_view::{NewWindow, OpenWindow, WindowHandle, WindowPopup};
use flui_widgets::{
    Actions, CallbackAction, Directionality, GestureCommand, Intent, Listener, MenuAnchor,
    RawButton, SizedBox, Text, WidgetsApp,
};

/// A root that hands its window out.
#[derive(Clone, StatefulView)]
struct Root(Rc<RefCell<Option<WindowHandle>>>);

struct RootState;

impl StatefulView for Root {
    type State = RootState;
    fn create_state(&self, ctx: &dyn LifecycleContext) -> RootState {
        self.0.replace(ctx.window());
        RootState
    }
}

impl ViewState<Root> for RootState {
    fn build(&self, _: &Root, _: &dyn BuildContext) -> impl IntoView {
        SizedBox::new(10.0, 10.0)
    }
}

/// Red-check: leave `route_popup` out of `observe_window`.
/// ```diff
/// src/app/runner/window_install.rs
/// -            let _ = dispatch_platform_ui_runtime(
/// -                dispatcher,
/// -                RuntimeTask::Event(RuntimeEvent::Popup(id, event)),
/// -            );
/// +            let _ = (dispatcher, id, event);
/// ```
/// Red-check: send no close on a dismissal.
/// ```diff
/// /crates/flui-view/src/window_handle/popup.rs
/// -            first.contain(|| self.close_popup(entry.id));
/// +            first.contain(|| false);
/// ```
#[test]
fn a_report_of_a_popup_reaches_what_opened_it() {
    let window = Rc::new(RefCell::new(None));
    let platform = HeadlessPlatform::new().with_window_placement();
    let run = HeadlessRun::start_on(Application::new(), Root(Rc::clone(&window)), platform);
    run.run_owner_turn();
    let handle = window.borrow().clone().expect("the root has a window");
    let [native] = &run.open_windows()[..] else {
        panic!("the application opened one window");
    };

    let heard = Rc::new(RefCell::new(Vec::new()));
    let log = Rc::clone(&heard);
    let popup = handle
        .open_popup(move |event| log.borrow_mut().push(event))
        .expect("the window shows popups");
    let anchor = Rect::from_ltrb(10.0, 10.0, 60.0, 30.0);
    let page = PopupPage::new(
        flui_platform::WindowExtent::try_new(Size::new(120.0, 80.0)).expect("an extent"),
        anchor,
        PopupPlacement::new(PlacementSide::Below),
    );
    popup
        .show(page.clone())
        .expect("the window takes the request");
    run.run_owner_turn();
    let shown = native.popups();
    assert_eq!(shown.len(), 1, "{shown:?}");
    assert_eq!((shown[0].id, shown[0].page.anchor), (popup.id(), anchor));

    let placed = PopupEvent::Placed {
        generation: PopupGeneration::FIRST,
        rect: Rect::from_ltrb(10.0, 30.0, 130.0, 110.0),
        side: PlacementSide::Below,
    };
    let dismissed = PopupEvent::Dismissed(PopupDismissal::PressOutside);
    native.simulate_popup(popup.id(), placed);
    // Queued behind the dismissal, which it must not undo.
    popup.show(page).expect("the window takes the request");
    native.simulate_popup(popup.id(), dismissed);
    run.run_owner_turn();
    assert_eq!(*heard.borrow(), [placed, dismissed]);
    assert_eq!(native.popups(), [], "the move opened it again");
}

/// A window's root that hands its window out and runs code at a press.
#[derive(Clone, StatefulView)]
struct Pressable {
    window: Rc<RefCell<Option<WindowHandle>>>,
    pressed: Rc<dyn Fn()>,
}

struct PressableState;

impl StatefulView for Pressable {
    type State = PressableState;
    fn create_state(&self, ctx: &dyn LifecycleContext) -> PressableState {
        self.window.replace(ctx.window());
        PressableState
    }
}

impl ViewState<Pressable> for PressableState {
    fn build(&self, view: &Pressable, _: &dyn BuildContext) -> impl IntoView {
        let pressed = Rc::clone(&view.pressed);
        Listener::new()
            .behavior(HitTestBehavior::Opaque)
            .on_pointer_down(move |_, _| pressed())
            .child(SizedBox::new(40.0, 40.0))
    }
}

/// What the next press runs, once.
type OnceAtAPress = Rc<RefCell<Option<Box<dyn FnOnce()>>>>;

/// Two windows of an application, each a UI runtime of its own, with what became of their popups
/// and presses, in order.
struct TwoWindows {
    run: HeadlessRunHandle,
    handles: [Rc<RefCell<Option<WindowHandle>>>; 2],
    log: Rc<RefCell<Vec<String>>>,
    at_a_press: OnceAtAPress,
    _second: Rc<RefCell<Option<OpenWindow>>>,
}

const NAMES: [&str; 2] = ["main", "other"];

impl TwoWindows {
    fn open() -> Self {
        let handles: [Rc<RefCell<Option<WindowHandle>>>; 2] = Default::default();
        let log = Rc::new(RefCell::new(Vec::new()));
        let at_a_press: OnceAtAPress = Rc::default();
        let root = |index: usize| {
            let (log, once) = (Rc::clone(&log), Rc::clone(&at_a_press));
            Pressable {
                window: Rc::clone(&handles[index]),
                pressed: Rc::new(move || {
                    log.borrow_mut().push(format!("{} pressed", NAMES[index]));
                    let once = once.borrow_mut().take();
                    if let Some(once) = once {
                        once();
                    }
                }),
            }
        };
        let second = Rc::new(RefCell::new(None));
        let (keep, content) = (Rc::clone(&second), root(1));
        let application = Application::new().on_ready(move |_, windows| {
            let windows = windows.expect("the desktop runner opens windows");
            let window = windows.open(NewWindow::new().title(NAMES[1]), content.clone());
            keep.replace(Some(window.expect("the runner admits the open")));
        });
        let platform = HeadlessPlatform::new().with_window_placement();
        let run = HeadlessRun::start_on(application, root(0), platform);
        for _ in 0..8 {
            run.run_owner_turn();
        }
        Self {
            run,
            handles,
            log,
            at_a_press,
            _second: second,
        }
    }

    fn native(&self, index: usize) -> HeadlessHostWindow {
        let is_second =
            |window: &HeadlessHostWindow| window.state().title.as_deref() == Some(NAMES[1]);
        let mut windows = self.run.open_windows().into_iter();
        windows
            .find(|window| is_second(window) == (index == 1))
            .expect("the window is open")
    }

    /// What shows a popup named `name` in window `index`, for a caller to keep.
    fn opener(&self, index: usize, name: &'static str) -> impl Fn() -> WindowPopup + use<> {
        let (handle, log) = (self.handles[index].borrow().clone(), Rc::clone(&self.log));
        let handle = handle.expect("the root has a window");
        move || {
            let log = Rc::clone(&log);
            let popup = handle.open_popup(move |event| {
                assert_eq!(event, PopupEvent::Dismissed(PopupDismissal::PressOutside));
                log.borrow_mut().push(format!("{name} gone"));
            });
            let popup = popup.expect("the window shows popups");
            let page = PopupPage::new(
                flui_platform::WindowExtent::try_new(Size::new(120.0, 80.0)).expect("an extent"),
                Rect::from_ltrb(10.0, 10.0, 60.0, 30.0),
                PopupPlacement::new(PlacementSide::Below),
            );
            popup.show(page).expect("the window takes the request");
            popup
        }
    }
}

fn press(window: &HeadlessHostWindow) {
    let press = make_down_event(Offset::new(5.0, 5.0), PointerKind::Mouse).expect("finite");
    window.inject_event(PlatformInput::Pointer(press));
}

/// A press in one window of an application takes away the popups of its other windows and leaves
/// the pressed window's, and one its own handler opens in another window.
///
/// Red-check: leave `dismiss_next` out of `RuntimeWork::run`.
/// ```diff
/// /crates/flui-runtime/src/owner/runtime_dispatch.rs
/// -            core.dismiss_next(popups);
/// +            let _ = popups;
/// ```
/// Red-check: read the popups after the work.
/// ```diff
/// /crates/flui-runtime/src/owner/runtime_dispatch.rs
/// -        let popups = if self.may_press(runtime) {
/// -            core.popups_elsewhere(runtime.id())
/// -        } else {
/// -            Vec::new()
/// -        };
/// -        first.contain(|| self.run_in_turn(core, runtime, effects));
/// +        let presses = self.may_press(runtime);
/// +        first.contain(|| self.run_in_turn(core, runtime, effects));
/// +        let popups = if presses {
/// +            core.popups_elsewhere(runtime.id())
/// +        } else {
/// +            Vec::new()
/// +        };
/// ```
#[test]
fn a_press_in_a_window_dismisses_the_popups_of_the_others() {
    let windows = TwoWindows::open();
    let _popups = [
        windows.opener(0, "main's")(),
        windows.opener(1, "other's")(),
    ];
    let kept = Rc::new(RefCell::new(None));
    let (keep, open) = (Rc::clone(&kept), windows.opener(0, "new"));
    let opens = move || drop(keep.replace(Some(open())));
    windows.at_a_press.replace(Some(Box::new(opens)));
    windows.run.run_owner_turn();

    press(&windows.native(1));
    windows.run.run_owner_turn();
    assert_eq!(*windows.log.borrow(), ["other pressed", "main's gone"]);
    let new = kept.borrow().as_ref().map(WindowPopup::id);
    let shown: Vec<_> = windows.native(0).popups().iter().map(|p| p.id).collect();
    assert_eq!(shown, Vec::from_iter(new), "what the press opened stays");
    assert_eq!(windows.native(1).popups().len(), 1);
}

/// Input accepted for a window behind the press finds the window's popups gone.
///
/// Red-check: queue the dismissal behind the accepted work.
/// ```diff
/// /crates/flui-runtime/src/owner/delivery.rs
/// -            state.queue.push_front(OwnerWork::Runtime(work));
/// +            state.queue.push_back(OwnerWork::Runtime(work));
/// ```
#[test]
fn a_press_elsewhere_closes_a_popup_before_the_input_that_follows() {
    let windows = TwoWindows::open();
    let _popup = windows.opener(0, "main's")();
    let main = windows.native(0);
    windows
        .at_a_press
        .replace(Some(Box::new(move || press(&main))));
    windows.run.run_owner_turn();

    press(&windows.native(1));
    windows.run.run_owner_turn();
    assert_eq!(
        *windows.log.borrow(),
        ["other pressed", "main's gone", "main pressed"]
    );
}

/// A press the development agent makes, which plays inside a frame of the pressed window and not as
/// input of its own, takes away the popups of the other windows as the user's does.
///
/// Red-check: let `RuntimeWork::may_press` answer for input alone.
/// ```diff
/// /crates/flui-runtime/src/owner/runtime_dispatch.rs
/// -            _ => runtime.may_inject_input(),
/// +            _ => false,
/// ```
#[test]
fn a_press_of_the_agent_dismisses_the_popups_of_the_others() {
    let (window, second) = (Rc::new(RefCell::new(None)), Rc::new(RefCell::new(None)));
    let (keep, root) = (Rc::clone(&second), Root(Rc::clone(&window)));
    let application = Application::new().on_ready(move |_, windows| {
        let windows = windows.expect("the desktop runner opens windows");
        let window = windows.open(NewWindow::new().title("Other"), root.clone());
        keep.replace(Some(window.expect("the runner admits the open")));
    });
    let taps = Rc::new(Cell::new(0));
    let count = Rc::clone(&taps);
    let button = RawButton::new(Text::new("Press")).on_pressed(move |_| count.set(count.get() + 1));
    let platform = HeadlessPlatform::new().with_window_placement();
    let run = AppRun::try_start(application, button, platform).expect("it starts");
    let mut t = Tester::attach_any(run);
    let other = t.connection_mut().next_window().expect("the second window");

    let heard = Rc::new(RefCell::new(Vec::new()));
    let log = Rc::clone(&heard);
    let handle = window.borrow().clone().expect("the root has a window");
    let _popup = handle
        .open_popup(move |event| log.borrow_mut().push(event))
        .expect("the window shows popups");
    t.tap(&find::button("Press"));
    assert_eq!(taps.get(), 1);
    let gone = PopupEvent::Dismissed(PopupDismissal::PressOutside);
    assert_eq!(*heard.borrow(), [gone]);
    drop(other);
    t.finish();
}

/// The page of a menu is drawn on the surface its window gave the popup, and the renderer lets go
/// of the surface as the popup is taken away.
///
/// Red-check: leave `route_popup_surface` out of `follow_surface`.
/// ```diff
/// src/app/runner/window_install.rs
/// -        WindowRoutes::of(&**self.window.native()).route_popup_surface(move |popup, change| {
/// -            raster_of_popups.change_popup(address, popup, change);
/// -        });
/// +        let _ = (raster_of_popups, address);
/// ```
#[test]
fn a_menu_is_drawn_on_the_surface_of_its_popup() {
    let button = MenuAnchor::new(|menu, _| {
        SizedBox::new(100.0, 40.0)
            .child(RawButton::new(Text::new("Export")).on_pressed(move |ctx| menu.toggle(ctx)))
    })
    .item(GestureCommand::new("Export CSV", Export));
    let page = Directionality::new(TextDirection::Ltr, button);
    let platform = HeadlessPlatform::new().with_window_placement();
    let run = HeadlessRun::start_on(Application::new(), WidgetsApp::new(page), platform);
    let turns = || (0..8).for_each(|_| run.run_owner_turn());
    turns();
    let native = run.open_windows().remove(0);
    let renderer = run.renderer(&native).expect("the window has a renderer");
    assert_eq!(native.popups(), []);

    let at = Offset::new(50.0, 20.0);
    for event in [
        make_down_event(at, PointerKind::Mouse),
        make_up_event(at, PointerKind::Mouse),
    ] {
        native.inject_event(PlatformInput::Pointer(event.expect("finite")));
    }
    turns();
    let shown = native.popups();
    let [menu] = &shown[..] else {
        panic!("the menu is on a popup: {shown:?}");
    };
    let drawn = renderer.popup_frames_presented(menu.id);
    assert!(drawn.is_some_and(|frames| frames > 0), "{drawn:?}");

    native.simulate_popup(menu.id, PopupEvent::Dismissed(PopupDismissal::PressOutside));
    assert_eq!(renderer.popup_frames_presented(menu.id), None, "let go of");
    turns();
    assert_eq!(renderer.popup_frames_presented(menu.id), None);
}

/// What a host reports on a popup reaches the page there, at a point of the page, and leaves the
/// popup shown; the item it chooses closes it.
///
/// Red-check: deliver the input of a popup to `InputSurface::Window`.
/// ```diff
/// src/app/runner/owner_dispatch.rs
/// -    let surface = popup.map_or(InputSurface::Window, InputSurface::Popup);
/// +    let _ = popup;
/// +    let surface = InputSurface::Window;
/// ```
#[test]
fn a_press_on_a_popup_chooses_the_item_under_it() {
    let chosen = Rc::new(Cell::new(0));
    let count = Rc::clone(&chosen);
    let button = MenuAnchor::new(|menu, _| {
        SizedBox::new(100.0, 40.0)
            .child(RawButton::new(Text::new("Export")).on_pressed(move |ctx| menu.toggle(ctx)))
    })
    .item(GestureCommand::new("Export CSV", Export));
    let menu = Actions::new(button).action(CallbackAction::new(move |_ctx, _: &Export| {
        count.set(count.get() + 1);
    }));
    let page = Directionality::new(TextDirection::Ltr, menu);
    let platform = HeadlessPlatform::new().with_window_placement();
    let run = HeadlessRun::start_on(Application::new(), WidgetsApp::new(page), platform);
    let turns = || (0..30).for_each(|_| run.run_owner_turn());
    turns();
    let native = run.open_windows().remove(0);
    let click = |x: f64, y: f64| {
        let at = Offset::new(x, y);
        [
            make_down_event(at, PointerKind::Mouse),
            make_up_event(at, PointerKind::Mouse),
        ]
        .map(|event| PlatformInput::Pointer(event.expect("finite")))
    };
    for event in click(50.0, 20.0) {
        native.inject_event(event);
    }
    turns();
    let menu = native.popups().remove(0);

    let size = menu.page.size.get();
    let [down, up] = click(size.width / 2.0, size.height / 2.0);
    native.inject_popup_event(menu.id, down);
    turns();
    assert_eq!((native.popups().len(), chosen.get()), (1, 0), "pressed");
    native.inject_popup_event(menu.id, up);
    turns();
    assert_eq!((native.popups().len(), chosen.get()), (0, 1), "chosen");
}

#[derive(Clone, Copy, Debug)]
struct Export;
impl Intent for Export {}
