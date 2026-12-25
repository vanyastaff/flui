//! The kit's window shows popups where a test gives it a screen, and its
//! reports reach what opened them (ADR-0536 §2, §4).

use std::cell::RefCell;
use std::rc::Rc;

use flui_foundation::geometry::{Rect, Size};
use flui_platform::popup::{
    PlacementSide, PopupArea, PopupDismissal, PopupEvent, PopupPlacement, PopupShow, WorkAreas,
};
use flui_platform::{WindowExtent, WindowMode};
use flui_testing::host::{HeadlessHost, HeadlessWindow};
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

/// Red-check: leave the area out of `HeadlessWindow::state`, the popups on a
/// minimized window, or the report undelivered.
#[test]
fn a_window_with_a_screen_shows_popups_and_reports_of_them() {
    let area = PopupArea::Screen(
        WorkAreas::try_new([Rect::from_ltrb(-100.0, -100.0, 900.0, 700.0)]).expect("an area"),
    );
    let mut host = HeadlessHost::new(HeadlessWindow::new(40, 40).with_popups(area.clone()));
    let window = Rc::new(RefCell::new(None::<WindowHandle>));
    host.attach(&Root(Rc::clone(&window)))
        .expect("a fresh host has no root");
    let _ = host.pump(std::time::Duration::from_millis(16));
    let handle = window.borrow().clone().expect("the root has a window");
    assert_eq!(handle.state().expect("open").popup_area, area);

    let heard = Rc::new(RefCell::new(Vec::new()));
    let open = || {
        let log = Rc::clone(&heard);
        let popup = handle
            .open_popup(move |event| log.borrow_mut().push(event))
            .expect("the window shows popups");
        let anchor = Rect::from_ltrb(10.0, 10.0, 30.0, 30.0);
        let extent = WindowExtent::try_new(Size::new(120.0, 80.0)).expect("an extent");
        let below = PopupPlacement::new(PlacementSide::Below);
        popup
            .show(PopupShow::new(popup.id(), extent, anchor, below))
            .expect("the window takes the request");
        popup
    };
    let on_screen = |host: &HeadlessHost| -> Vec<_> {
        let shown = host.window().popups();
        shown.iter().map(|shown| shown.id).collect()
    };
    let (menu, submenu) = (open(), open());
    assert_eq!(on_screen(&host), [menu.id(), submenu.id()]);

    let gone = PopupEvent::Dismissed(PopupDismissal::PressOutside);
    let primary = host.primary_window();
    host.report_popup(primary, submenu.id(), gone);
    host.report_popup(primary, submenu.id(), gone);
    assert_eq!(*heard.borrow(), [gone]);
    assert_eq!(on_screen(&host), [menu.id()]);

    handle
        .set_mode(WindowMode::Minimized)
        .expect("the window minimizes");
    assert_eq!(on_screen(&host), []);
    let _late = open();
    assert_eq!(on_screen(&host), [], "a minimized window keeps no request");
}
