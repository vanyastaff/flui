//! What a running application's window reports of a popup reaches what opened
//! it (ADR-0536 §4).

use std::cell::RefCell;
use std::rc::Rc;

use flui_app::Application;
use flui_app::testing::{HeadlessPlatform, HeadlessRun};
use flui_foundation::geometry::{Offset, Rect, Size};
use flui_interaction::events::{PointerKind, make_down_event};
use flui_platform::popup::{
    PlacementSide, PopupDismissal, PopupEvent, PopupGeneration, PopupPage, PopupPlacement,
};
use flui_platform::{PlatformInput, PlatformWindow as _};
use flui_view::prelude::*;
use flui_view::{NewWindow, WindowHandle};
use flui_widgets::SizedBox;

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

/// Red-check: leave `route_popup` out of `observe_window`, or
/// send no close on a dismissal.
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

/// A press in one window of an application takes away the popups of its other windows, each of which
/// is a UI runtime of its own, and leaves the pressed window's.
///
/// Red-check: leave `queue_press_of` out of `RuntimeWork::run`.
#[test]
fn a_press_in_a_window_dismisses_the_popups_of_the_others() {
    let window = Rc::new(RefCell::new(None));
    let other = Rc::new(RefCell::new(None));
    let opened = Rc::new(RefCell::new(None));
    let (keep, root) = (Rc::clone(&opened), Root(Rc::clone(&other)));
    let application = Application::new().on_ready(move |_, windows| {
        let windows = windows.expect("the desktop runner opens windows");
        let window = windows.open(NewWindow::new().title("Other"), root.clone());
        keep.replace(Some(window.expect("the runner admits the open")));
    });
    let platform = HeadlessPlatform::new().with_window_placement();
    let run = HeadlessRun::start_on(application, Root(Rc::clone(&window)), platform);
    for _ in 0..8 {
        run.run_owner_turn();
    }
    let heard = Rc::new(RefCell::new(Vec::new()));
    let open = |window: &RefCell<Option<WindowHandle>>, name: &'static str| {
        let handle = window.borrow().clone().expect("the root has a window");
        let log = Rc::clone(&heard);
        let popup = handle.open_popup(move |event| log.borrow_mut().push((name, event)));
        let popup = popup.expect("the window shows popups");
        let page = PopupPage::new(
            flui_platform::WindowExtent::try_new(Size::new(120.0, 80.0)).expect("an extent"),
            Rect::from_ltrb(10.0, 10.0, 60.0, 30.0),
            PopupPlacement::new(PlacementSide::Below),
        );
        popup.show(page).expect("the window takes the request");
        popup
    };
    let _popups = (open(&window, "main"), open(&other, "other"));
    run.run_owner_turn();
    let windows = run.open_windows();
    let native = |title: &str| {
        let mut windows = windows.iter();
        windows
            .find(|window| window.state().title.as_deref() == Some(title))
            .expect("the window is open")
    };
    let pressed = native("Other");
    assert_eq!(pressed.popups().len(), 1);

    let press = make_down_event(Offset::new(5.0, 5.0), PointerKind::Mouse).expect("finite");
    pressed.inject_event(PlatformInput::Pointer(press));
    run.run_owner_turn();
    let gone = PopupEvent::Dismissed(PopupDismissal::PressOutside);
    assert_eq!(*heard.borrow(), [("main", gone)]);
    let shown: usize = windows.iter().map(|window| window.popups().len()).sum();
    assert_eq!((pressed.popups().len(), shown), (1, 1));
}
