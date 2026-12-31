//! The kit's window shows popups where a test gives it a screen, and its
//! reports reach what opened them (ADR-0536 §2, §4).

use std::cell::RefCell;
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

/// Red-check: leave the area out of `HeadlessWindow::state`.
/// ```diff
/// src/host/window.rs
/// -            .with_capabilities(self.capabilities())
/// -            .with_popup_area(self.popup_area.borrow().clone());
/// +            .with_capabilities(self.capabilities());
/// ```
/// Red-check: leave the popups on a minimized window.
/// ```diff
/// src/host/window.rs
/// -                    self.popups.borrow_mut().leave();
/// ```
/// Red-check: leave the report undelivered.
/// ```diff
/// src/host/window_lifecycle.rs
/// -            self.ui_runtime().handle_popup(window.0, id, event);
/// ```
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

/// A window minimized and restored before the UI runtime reads its state tells of every popup it
/// took away or did not show, though the first to hear fails.
///
/// Red-check: report a popup outside the containment.
/// ```diff
/// src/host.rs
/// -                unheard.contain(|| self.ui_runtime().handle_popup(presentation, popup, gone));
/// +                self.ui_runtime().handle_popup(presentation, popup, gone);
/// ```
#[test]
fn every_popup_a_window_left_behind_is_told_of() {
    let area = PopupArea::Screen(
        WorkAreas::try_new([Rect::from_ltrb(-100.0, -100.0, 900.0, 700.0)]).expect("an area"),
    );
    let mut host = HeadlessHost::new(HeadlessWindow::new(40, 40).with_popups(area));
    let window = Rc::new(RefCell::new(None::<WindowHandle>));
    host.attach(&Root(Rc::clone(&window)))
        .expect("a fresh host has no root");
    let _ = host.pump(TICK);
    let handle = window.borrow().clone().expect("the root has a window");
    let heard = Rc::new(RefCell::new(Vec::new()));
    let open = |name: &'static str| {
        let log = Rc::clone(&heard);
        let popup = handle.open_popup(move |event| {
            log.borrow_mut().push((name, event));
            assert_ne!(name, "failing", "no luck");
        });
        let popup = popup.expect("the window shows popups");
        let page = PopupPage::new(
            WindowExtent::try_new(Size::new(120.0, 80.0)).expect("an extent"),
            Rect::from_ltrb(10.0, 10.0, 30.0, 30.0),
            PopupPlacement::new(PlacementSide::Below),
        );
        popup.show(page).expect("the window takes the request");
        popup
    };
    let _shown = (open("failing"), open("shown"));
    handle.set_mode(WindowMode::Minimized).expect("minimizes");
    let _refused = open("refused");
    handle.set_mode(WindowMode::Normal).expect("restores");
    let pump = std::panic::AssertUnwindSafe(|| host.pump(TICK));
    assert!(flui_foundation::panic::catch(pump).is_err(), "it is raised");
    let _ = host.pump(TICK);
    let gone = PopupEvent::Dismissed(PopupDismissal::WindowChanged);
    assert_eq!(
        *heard.borrow(),
        [("refused", gone), ("failing", gone), ("shown", gone)]
    );
}

/// A window whose observer of its state fails still tells of its popups, and the failure of the
/// window before it is the one raised.
///
/// Red-check: deliver the state outside the containment.
/// ```diff
/// src/host.rs
/// -                unheard.contain(|| self.observe(presentation, state));
/// +                self.observe(presentation, state);
/// ```
#[test]
fn a_failed_state_observer_costs_no_popup_its_report() {
    let area = PopupArea::Screen(
        WorkAreas::try_new([Rect::from_ltrb(-100.0, -100.0, 900.0, 700.0)]).expect("an area"),
    );
    let mut host = HeadlessHost::new(HeadlessWindow::new(40, 40).with_popups(area.clone()));
    let other = host.open_window(HeadlessWindow::new(40, 40).with_popups(area));
    let windows = [host.primary_window(), other].map(|id| {
        let window = Rc::new(RefCell::new(None::<WindowHandle>));
        host.attach_to(id, &Root(Rc::clone(&window)))
            .expect("a new window has no root");
        window
    });
    let _ = host.pump(TICK);
    let heard = Rc::new(RefCell::new(Vec::new()));
    let left = windows.map(|window| {
        let handle = window.borrow().clone().expect("the root has a window");
        handle.set_mode(WindowMode::Minimized).expect("minimizes");
        let log = Rc::clone(&heard);
        let popup = handle.open_popup(move |event| {
            log.borrow_mut().push(event);
            std::panic::panic_any("a popup");
        });
        let popup = popup.expect("the window shows popups");
        let extent = WindowExtent::try_new(Size::new(120.0, 80.0)).expect("an extent");
        let anchor = Rect::from_ltrb(10.0, 10.0, 30.0, 30.0);
        let below = PopupPlacement::new(PlacementSide::Below);
        popup
            .show(PopupPage::new(extent, anchor, below))
            .expect("the window takes the request");
        (handle, popup)
    });
    let (_, observer) = left[1]
        .0
        .subscribe(|_| std::panic::panic_any("a state"))
        .expect("the window is open");
    let pump = std::panic::AssertUnwindSafe(|| host.pump(TICK));
    let raised = flui_foundation::panic::catch(pump).expect_err("it is raised");
    drop(observer);
    assert_eq!(raised.payload().downcast_ref(), Some(&"a popup"));
    let gone = PopupEvent::Dismissed(PopupDismissal::WindowChanged);
    assert_eq!(*heard.borrow(), [gone, gone]);
}

/// A press in one window tells every popup of another, the last opened first, though one fails to
/// hear, and still reaches what it was made on. A popup opened as another goes stays.
///
/// Red-check: stop at the first failure.
/// ```diff
/// /crates/flui-runtime/src/ui_runtime/popups.rs
///          for (presentation, popup) in popups {
/// +            if first.is_held() {
/// +                break;
/// +            }
///              let window = self.presentations.get(presentation);
/// ```
/// Red-check: walk the popups as they opened.
/// ```diff
/// /crates/flui-runtime/src/ui_runtime/popups.rs
/// -                let popups = window.open_popups().into_iter();
/// +                let popups = window.open_popups().into_iter().rev();
/// ```
/// Red-check: let the failure end the press.
/// ```diff
/// /crates/flui-runtime/src/ui_runtime/input.rs
/// -            committed.absorb(self.dismiss_popups_for_a_press(popups));
/// +            self.dismiss_popups_for_a_press(popups).resume();
/// ```
#[test]
fn a_press_elsewhere_survives_a_popup_that_fails_to_hear() {
    let area = PopupArea::Screen(
        WorkAreas::try_new([Rect::from_ltrb(-100.0, -100.0, 900.0, 700.0)]).expect("an area"),
    );
    let mut host = HeadlessHost::new(HeadlessWindow::new(40, 40));
    let other = host.open_window(HeadlessWindow::new(40, 40).with_popups(area));
    let window = Rc::new(RefCell::new(None::<WindowHandle>));
    host.attach_to(other, &Root(Rc::clone(&window)))
        .expect("a new window has no root");
    let _ = host.pump(TICK);
    let heard = Rc::new(RefCell::new(Vec::new()));
    let log = Rc::clone(&heard);
    let pressed = GestureDetector::new()
        .behavior(HitTestBehavior::Opaque)
        .on_tap_down(move |_, _| log.borrow_mut().push("press"))
        .child(SizedBox::new(40.0, 40.0));
    host.attach(&pressed).expect("a fresh host has no root");
    let _ = host.pump(TICK);
    let handle = window.borrow().clone().expect("the root has a window");
    let later = Rc::new(RefCell::new(None));
    let open = |name: &'static str| {
        let (log, later, opener) = (Rc::clone(&heard), Rc::clone(&later), handle.clone());
        let popup = handle.open_popup(move |_| {
            log.borrow_mut().push(name);
            if name == "under" {
                later.replace(
                    opener
                        .open_popup(|event| panic!("the press was before it: {event:?}"))
                        .ok(),
                );
            }
            assert_ne!(name, "top", "no luck");
        });
        popup.expect("the window shows popups")
    };
    let _popups = (open("under"), open("top"));

    let id = PointerId::try_from(4_u64).expect("nonzero pointer");
    let at = Offset::new(5.0, 5.0);
    let down = make_down_event_for_id(id, at, PointerKind::Touch).expect("finite");
    let up = make_up_event_for_id(id, at, PointerKind::Touch).expect("finite");
    let press = std::panic::AssertUnwindSafe(|| host.dispatch(PlatformInput::Pointer(down)));
    assert!(
        flui_foundation::panic::catch(press).is_err(),
        "it is raised"
    );
    host.dispatch(PlatformInput::Pointer(up));
    assert_eq!(*heard.borrow(), ["top", "under", "press"]);
    assert!(later.borrow().is_some(), "opened as another went");
}

/// The page of a popup, over `child`.
#[derive(Clone)]
pub(crate) struct Page {
    pub(crate) popup: PopupId,
    pub(crate) child: Child,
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

/// A window that holds a page that hears presses for each popup its state names, past its own edge,
/// and, where `closes` is set, takes the popup away at a tap.
#[derive(Clone, StatefulView)]
struct Opener {
    shown: Rc<RefCell<Vec<PopupId>>>,
    rebuild: Rc<RefCell<Option<RebuildHandle>>>,
    heard: Rc<RefCell<Vec<&'static str>>>,
    closes: bool,
}

impl Opener {
    fn show(&self, popups: impl IntoIterator<Item = PopupId>) {
        self.shown.replace(popups.into_iter().collect());
        let rebuild = self.rebuild.borrow().clone().expect("mounted");
        rebuild.schedule(RebuildReason::StateChange);
    }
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
        let page = |&popup: &PopupId| {
            let (taps, cancels) = (Rc::clone(&view.heard), Rc::clone(&view.heard));
            let opener = view.clone();
            let pressed = GestureDetector::new()
                .behavior(HitTestBehavior::Opaque)
                .on_tap(move |_| {
                    taps.borrow_mut().push("tap");
                    if opener.closes {
                        opener.show(None);
                    }
                })
                .on_tap_cancel(move |_, _| cancels.borrow_mut().push("cancel"))
                .child(SizedBox::new(60.0, 60.0));
            let child = Child::some(pressed.into_view());
            Positioned::new(Page { popup, child })
                .left(200.0)
                .top(200.0)
        };
        let shown = view.shown.borrow();
        Stack::new(shown.iter().map(page).collect::<Vec<_>>())
    }
}

const TICK: std::time::Duration = std::time::Duration::from_millis(16);

/// A touch down, or its up, at (50, 50) of the page of `popup`.
fn press(host: &HeadlessHost, popup: PopupId, down: bool) {
    let id = PointerId::try_from(4_u64).expect("nonzero pointer");
    let at = Offset::new(50.0, 50.0);
    let event = if down {
        make_down_event_for_id(id, at, PointerKind::Touch)
    } else {
        make_up_event_for_id(id, at, PointerKind::Touch)
    };
    host.dispatch_on(
        InputSurface::Popup(popup),
        PlatformInput::Pointer(event.expect("finite")),
    );
}

/// A popup's page takes presses in its own coordinates from the frame that commits it, though it
/// lies past its window, until the frame that commits a tree without it. That frame cancels the
/// press in flight, and the popup takes input again once a page of it is back.
///
/// Red-check: keep the surface of a page that left the tree.
/// ```diff
/// /crates/flui-runtime/src/presentation/popup_surfaces.rs
/// -            let stays = now.is_some_and(|root| root.node == *page);
/// +            let stays = now.is_none_or(|root| root.node == *page);
/// ```
/// Red-check: end none of the input of a page that left.
/// ```diff
/// /crates/flui-runtime/src/presentation/popup_surfaces.rs
/// -                self.held_pointer_input()
/// -                    .borrow_mut()
/// -                    .drop_surface(InputSurface::Popup(popup));
/// -                self.gestures.withdraw_popup(popup);
/// ```
#[test]
fn a_released_popup_surface_takes_no_input() {
    let ids = IdMint::<PopupId>::new();
    let (first, second) = (ids.next().expect("an id"), ids.next().expect("an id"));
    let opener = Opener {
        shown: Rc::default(),
        rebuild: Rc::default(),
        heard: Rc::default(),
        closes: false,
    };
    let mut host = HeadlessHost::new(HeadlessWindow::new(40, 40));
    host.attach(&opener).expect("a fresh host has no root");
    let show = |host: &mut HeadlessHost, popup| {
        opener.show(popup);
        let _ = host.pump(TICK);
    };
    let tap = |host: &HeadlessHost, popup| {
        press(host, popup, true);
        press(host, popup, false);
        opener.heard.take()
    };
    let _ = host.pump(TICK);
    assert!(tap(&host, first).is_empty(), "no page yet");

    show(&mut host, Some(first));
    assert_eq!(tap(&host, first), ["tap"]);

    // The same page for another popup, with a press on it.
    press(&host, first, true);
    show(&mut host, Some(second));
    assert_eq!(opener.heard.take(), ["cancel"], "the press in flight");
    assert!(tap(&host, first).is_empty(), "nothing is shown there");
    assert_eq!(tap(&host, second), ["tap"]);

    show(&mut host, None);
    assert!(tap(&host, second).is_empty(), "its page is gone");
    show(&mut host, Some(second));
    assert_eq!(tap(&host, second), ["tap"], "its page is back");
}

/// A press on a popup is recorded by the popup, and a replay, whose frames commit the same page,
/// delivers it there, though the replaying host embedded a surface first; a press reported after the
/// tap that closed the popup was refused, and is again.
///
/// Red-check: look a recorded popup up among the surfaces a host embedded.
/// ```diff
/// src/host/window_lifecycle.rs
/// -            flui_runtime::RecordedSurface::Popup(popup) => {
/// -                flui_interaction::ids::InputSurface::Popup(popup)
/// -            }
/// +            flui_runtime::RecordedSurface::Popup(popup) => {
/// +                self.surface_of(presentation, flui_runtime::RecordedSurface::Embedded(std::num::NonZeroU64::new(popup.get()).expect("a popup id")))
/// +            }
/// ```
#[test]
fn a_press_on_a_popup_replays_to_its_page() {
    let popup = IdMint::<PopupId>::new().next().expect("an id");
    let mount = || {
        let opener = Opener {
            shown: Rc::new(RefCell::new(vec![popup])),
            rebuild: Rc::default(),
            heard: Rc::default(),
            closes: true,
        };
        let mut host = HeadlessHost::new(HeadlessWindow::new(40, 40));
        host.attach(&opener).expect("a fresh host has no root");
        let _ = host.pump(TICK);
        (host, opener.heard)
    };
    let (mut host, heard) = mount();
    let header = host.recording_header(Privacy::Redact);
    let writer = RecordingWriter::try_new(Vec::new(), &header).expect("the header writes");
    let recording = record(host.input_taps(), writer).expect("first tap registration");
    for _ in 0..2 {
        press(&host, popup, true);
        let _ = host.pump(TICK);
        press(&host, popup, false);
        let _ = host.pump(TICK);
    }
    assert_eq!(heard.take(), ["tap"], "the tap closed the popup");
    let bytes = recording.finish().expect("a complete recording");
    let recording = RecordingReader::try_new(&bytes[..]).expect("a recording");
    let recording = ReplayableRecording::read(recording).expect("a whole recording");

    let (mut fresh, heard) = mount();
    let root = fresh.render_root().expect("a mounted tree");
    fresh.embed_surface(root).expect("a surface identity");
    let _ = fresh.replay(&recording);
    assert_eq!(heard.take(), ["tap"]);
}

/// A page mounted for a popup that has one takes the popup over: the press held on the last page
/// ends there, and the next reaches the new page.
///
/// Red-check: keep the page a popup shows for as long as the tree holds any
/// page of it.
/// ```diff
/// /crates/flui-runtime/src/presentation/popup_surfaces.rs
/// -            let stays = now.is_some_and(|root| root.node == *page);
/// +            let stays = roots.iter().any(|root| root.popup == popup && root.node == *page);
/// @@
/// -            shown.insert(InputSurface::Popup(root.popup), root.node);
/// +            shown.entry(InputSurface::Popup(root.popup)).or_insert(root.node);
/// ```
#[test]
fn a_page_that_takes_a_popup_over_ends_the_press_on_the_last() {
    let popup = IdMint::<PopupId>::new().next().expect("an id");
    let opener = Opener {
        shown: Rc::new(RefCell::new(vec![popup])),
        rebuild: Rc::default(),
        heard: Rc::default(),
        closes: false,
    };
    let mut host = HeadlessHost::new(HeadlessWindow::new(40, 40));
    host.attach(&opener).expect("a fresh host has no root");
    let _ = host.pump(TICK);
    press(&host, popup, true);
    opener.show([popup, popup]);
    let _ = host.pump(TICK);
    assert_eq!(opener.heard.take(), ["cancel"]);
    press(&host, popup, false);
    assert!(opener.heard.take().is_empty(), "the press ended");
    press(&host, popup, true);
    press(&host, popup, false);
    assert_eq!(opener.heard.take(), ["tap"]);
}
