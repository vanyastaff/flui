//! What a running application's window reports of a popup reaches what opened
//! it (ADR-0536 §4).

use std::cell::RefCell;
use std::rc::Rc;

use flui_app::Application;
use flui_app::testing::{HeadlessPlatform, HeadlessRun};
use flui_foundation::geometry::{Rect, Size};
use flui_platform::popup::{
    PlacementSide, PopupDismissal, PopupEvent, PopupGeneration, PopupPage, PopupPlacement,
};
use flui_view::WindowHandle;
use flui_view::prelude::*;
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
