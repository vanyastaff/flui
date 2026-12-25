//! The kit's window shows popups where a test gives it a screen, and its
//! reports reach what opened them (ADR-0536 §2, §4).

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use flui_foundation::geometry::{Offset, Rect, Size};
use flui_foundation::{IdMint, PopupId};
use flui_interaction::events::{PointerKind, make_down_event_for_id, make_up_event_for_id};
use flui_interaction::ids::{InputSurface, PointerId};
use flui_interaction::pointer::HitTestBehavior;
use flui_objects::RenderPopup;
use flui_platform::PlatformInput;
use flui_platform::popup::{
    PlacementSide, PopupArea, PopupDismissal, PopupEvent, PopupPage, PopupPlacement, WorkAreas,
};
use flui_platform::{WindowExtent, WindowMode};
use flui_rendering::protocol::BoxProtocol;
use flui_testing::host::{HeadlessHost, HeadlessWindow};
use flui_testing::recording::{
    Privacy, RecordingReader, RecordingWriter, ReplayableRecording, record,
};
use flui_view::prelude::*;
use flui_view::{
    Child, ConfiguredView, RebuildHandle, RebuildReason, RenderObjectContext, WindowHandle,
};
use flui_widgets::{GestureDetector, Positioned, SizedBox, Stack};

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
            .show(PopupPage::new(extent, anchor, below))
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

/// The page of a popup, over `child`.
#[derive(Clone)]
struct Page {
    popup: PopupId,
    child: Child,
}

impl ConfiguredView for Page {
    type Protocol = BoxProtocol;
    type Render = RenderPopup;

    fn configure(&self, _: &RenderObjectContext<'_>, _: Option<&RenderPopup>) -> RenderPopup {
        RenderPopup::new(self.popup)
    }

    flui_view::single_child_view_children!();
}

flui_view::impl_render_view!(Page);

/// A window that shows the popup its state names, past its own edge, over a page that hears presses.
#[derive(Clone, StatefulView)]
struct Opener {
    shown: Rc<Cell<Option<PopupId>>>,
    rebuild: Rc<RefCell<Option<RebuildHandle>>>,
    heard: Rc<RefCell<Vec<&'static str>>>,
}

struct OpenerState;

impl StatefulView for Opener {
    type State = OpenerState;
    fn create_state(&self, ctx: &dyn LifecycleContext) -> OpenerState {
        self.rebuild.replace(Some(ctx.rebuild_handle()));
        OpenerState
    }
}

impl ViewState<Opener> for OpenerState {
    fn build(&self, view: &Opener, _: &dyn BuildContext) -> impl IntoView {
        let (taps, cancels) = (Rc::clone(&view.heard), Rc::clone(&view.heard));
        let page = view.shown.get().map(|popup| {
            let pressed = GestureDetector::new()
                .behavior(HitTestBehavior::Opaque)
                .on_tap(move |_| taps.borrow_mut().push("tap"))
                .on_tap_cancel(move |_, _| cancels.borrow_mut().push("cancel"))
                .child(SizedBox::new(60.0, 60.0));
            Positioned::new(Page {
                popup,
                child: Child::some(pressed.into_view()),
            })
            .left(200.0)
            .top(200.0)
        });
        Stack::new(
            page.map(IntoView::into_view)
                .into_iter()
                .collect::<Vec<_>>(),
        )
    }
}

/// A touch down, or its up, at (50, 50) of `surface`.
fn press(host: &HeadlessHost, surface: InputSurface, down: bool) {
    let id = PointerId::try_from(4_u64).expect("nonzero pointer");
    let at = Offset::new(50.0, 50.0);
    let event = if down {
        make_down_event_for_id(id, at, PointerKind::Touch)
    } else {
        make_up_event_for_id(id, at, PointerKind::Touch)
    };
    host.dispatch_on(surface, PlatformInput::Pointer(event.expect("finite")));
}

/// A popup's page takes presses in its own coordinates from the frame that commits it, though it
/// lies past its window, until the frame that commits a tree without it. That frame cancels the
/// press in flight and forgets the surface, and a page that takes the popup over later is given
/// another.
///
/// Red-check: keep the surface of a page that left the tree, or end none of its input.
#[test]
fn a_released_popup_surface_takes_no_input() {
    let ids = IdMint::<PopupId>::new();
    let (first, second) = (ids.next().expect("an id"), ids.next().expect("an id"));
    let opener = Opener {
        shown: Rc::new(Cell::new(None)),
        rebuild: Rc::default(),
        heard: Rc::default(),
    };
    let mut host = HeadlessHost::new(HeadlessWindow::new(40, 40));
    host.attach(&opener).expect("a fresh host has no root");
    let tick = std::time::Duration::from_millis(16);
    let _ = host.pump(tick);
    let show = |host: &mut HeadlessHost, popup| {
        opener.shown.set(popup);
        let rebuild = opener.rebuild.borrow().clone().expect("mounted");
        rebuild.schedule(RebuildReason::StateChange);
        let _ = host.pump(tick);
    };
    assert_eq!(host.popup_surface(first), None, "no page yet");

    show(&mut host, Some(first));
    let on_first = host
        .popup_surface(first)
        .expect("the committed page has a surface");
    press(&host, on_first, true);
    press(&host, on_first, false);
    assert_eq!(opener.heard.take(), ["tap"]);

    // The same page for another popup, with a press on it.
    press(&host, on_first, true);
    show(&mut host, Some(second));
    assert_eq!(opener.heard.take(), ["cancel"], "the press in flight");
    assert_eq!(host.popup_surface(first), None);
    press(&host, on_first, true);
    press(&host, on_first, false);
    assert!(opener.heard.take().is_empty(), "nothing is shown there");
    let on_second = host
        .popup_surface(second)
        .expect("the page is the second popup's");
    press(&host, on_second, true);
    press(&host, on_second, false);
    assert_eq!(opener.heard.take(), ["tap"]);

    show(&mut host, None);
    assert_eq!(host.popup_surface(second), None);
    show(&mut host, Some(second));
    let again = host.popup_surface(second).expect("the page is back");
    assert_ne!(again, on_second, "a surface's identity is not used again");
}

/// A press on a popup is recorded on its surface, and a replay, whose frames commit the same page,
/// finds the surface though no embedder made it.
///
/// Red-check: look a recorded surface up among those the host embedded alone.
#[test]
fn a_press_on_a_popup_replays_to_its_page() {
    let popup = IdMint::<PopupId>::new().next().expect("an id");
    let mount = || {
        let opener = Opener {
            shown: Rc::new(Cell::new(Some(popup))),
            rebuild: Rc::default(),
            heard: Rc::default(),
        };
        let mut host = HeadlessHost::new(HeadlessWindow::new(40, 40));
        host.attach(&opener).expect("a fresh host has no root");
        let _ = host.pump(std::time::Duration::from_millis(16));
        (host, opener.heard)
    };
    let (mut host, _heard) = mount();
    let header = host.recording_header(Privacy::Redact);
    let writer = RecordingWriter::try_new(Vec::new(), &header).expect("the header writes");
    let recording = record(host.input_taps(), writer).expect("first tap registration");
    let surface = host.popup_surface(popup).expect("a committed page");
    press(&host, surface, true);
    let _ = host.pump(std::time::Duration::from_millis(16));
    press(&host, surface, false);
    let bytes = recording.finish().expect("a complete recording");
    let recording = RecordingReader::try_new(&bytes[..]).expect("a recording");
    let recording = ReplayableRecording::read(recording).expect("a whole recording");

    let (mut fresh, heard) = mount();
    let _ = fresh.replay(&recording);
    assert_eq!(heard.take(), ["tap"]);
}
