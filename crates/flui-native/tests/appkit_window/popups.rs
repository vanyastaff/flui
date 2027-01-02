//! The popups of an AppKit window, in panels of their own past its edge (ADR-0536).
//!
//! These are cases of `appkit_window`, whose harness gives them the main thread.

use std::num::NonZeroU64;

use flui_foundation::PopupId;
use flui_foundation::geometry::{Point, Rect, Size};
use flui_native::Platform as _;
use flui_native::testing::appkit;
use flui_platform::input::pointer::PointerEvent;
use flui_platform::popup::{
    PlacementSide, PopupArea, PopupCommand, PopupDismissal, PopupEvent, PopupGeneration, PopupPage,
    PopupPlacement, PopupShow, PopupSurface, PopupSurfaceChange,
};
use flui_platform::{
    PlatformInput, WindowCommand, WindowExtent, WindowMode, WindowOptions, WindowPosition,
};
use flui_testing::window_handler::HandlerCall;
use objc2::rc::Retained;
use objc2_app_kit::{
    NSApplicationDidResignActiveNotification, NSEvent, NSEventModifierFlags, NSEventType,
    NSPopUpMenuWindowLevel, NSView, NSWindow, NSWindowDidResignKeyNotification,
};
use objc2_foundation::{NSNotificationCenter, NSPoint, NSString};
use objc2_quartz_core::CALayer;
use raw_window_handle::{HasWindowHandle as _, RawWindowHandle};

use super::cases::{AppKitFixture, command, ns_view_of, open_with, run_until};

fn popup(raw: u64) -> PopupId {
    PopupId::from_wire(NonZeroU64::new(raw).expect("counted from one"))
}

fn dismissed(id: u64, why: PopupDismissal) -> HandlerCall {
    HandlerCall::Popup(popup(id), PopupEvent::Dismissed(why))
}

fn released(id: u64) -> HandlerCall {
    HandlerCall::PopupSurfaceChanged(popup(id), PopupSurfaceChange::Release)
}

/// Where a page is on the content of its window, past its edge.
pub(super) const AT: Point<f64> = Point::new(300.0, 250.0);

/// A window of 400 by 300 on the screen, with room around it.
pub(super) struct PopupWindow(pub(super) AppKitFixture);

impl PopupWindow {
    pub(super) fn open() -> Self {
        let fixture = open_with(|platform| {
            let displays = platform.display_snapshot().expect("a display snapshot");
            let display = displays.primary().expect("a primary display").id;
            let at = WindowPosition::try_new(display, Point::new(100.0, 80.0)).expect("a point");
            WindowOptions::default()
                .title("with a menu")
                .size(WindowExtent::try_new(Size::new(400.0, 300.0)).expect("an extent"))
                .position(Some(at))
        });
        Self(fixture)
    }

    /// Show the popup `id`, its page of 180 by 90 at [`AT`], and run AppKit until it has a surface.
    pub(super) fn show(&self, id: u64) -> PopupSurface {
        self.show_at(id, PopupGeneration::FIRST, AT, Size::new(180.0, 90.0))
    }

    /// Show the popup `id`, its page of `size` at `at` of the window's content, and run AppKit until
    /// it has a surface of that size.
    fn show_at(
        &self,
        id: u64,
        generation: PopupGeneration,
        at: Point<f64>,
        size: Size<f64>,
    ) -> PopupSurface {
        self.0.handler.take_calls();
        let size = WindowExtent::try_new(size).expect("an extent");
        let anchor = Rect::from_ltrb(20.0, 30.0, 120.0, 54.0);
        let page = PopupPage::new(size, anchor, PopupPlacement::new(PlacementSide::Below)).at(at);
        let show = Box::new(PopupShow::new(popup(id), page).generation(generation));
        command(&self.0, WindowCommand::Popup(PopupCommand::Show(show)));
        assert!(run_until(|| self.surface(id).is_some()), "the menu opens");
        self.surface(id).expect("a surface")
    }

    pub(super) fn close(&self, id: u64) {
        let close = PopupCommand::Close(popup(id));
        command(&self.0, WindowCommand::Popup(close));
    }

    fn surface(&self, id: u64) -> Option<PopupSurface> {
        let calls = self.0.handler.calls();
        calls.into_iter().rev().find_map(|call| match call {
            HandlerCall::PopupSurfaceChanged(on, PopupSurfaceChange::Shown(surface))
                if on == popup(id) =>
            {
                Some(surface)
            }
            _ => None,
        })
    }

    /// What the handler heard of popups and of its close, once it heard `count` of them.
    fn heard(&self, count: usize) -> Vec<HandlerCall> {
        let of_popups = || {
            let calls = self.0.handler.calls().into_iter();
            let heard: Vec<_> = calls
                .filter(|call| {
                    matches!(
                        call,
                        HandlerCall::Popup(..)
                            | HandlerCall::PopupSurfaceChanged(..)
                            | HandlerCall::Closed
                    )
                })
                .collect();
            heard
        };
        run_until(|| of_popups().len() >= count);
        let heard = of_popups();
        self.0.handler.take_calls();
        heard
    }

    /// The page on `view` is at `at` of the content.
    fn assert_page_at(&self, at: Point<f64>, view: &NSView, surface: &PopupSurface) {
        let window = &self.0.ns_window;
        let content = window.contentRectForFrameRect(window.frame());
        let panel = panel_of(view).frame();
        let left = panel.origin.x + surface.corner.x - content.origin.x;
        let top = (content.origin.y + content.size.height)
            - (panel.origin.y + panel.size.height - surface.corner.y);
        assert!(
            (left - at.x).abs() <= 1.0 && (top - at.y).abs() <= 1.0,
            "the page is at ({left}, {top})"
        );
    }
}

/// The view behind the surface of a popup on the screen.
#[expect(unsafe_code, reason = "the view behind a live popup's raw handle")]
pub(super) fn view_of(surface: &PopupSurface) -> Retained<NSView> {
    let handle = (surface.target.window_handle()).expect("a popup on the screen");
    let RawWindowHandle::AppKit(handle) = handle.as_raw() else {
        panic!("an AppKit popup hands out an AppKit handle");
    };
    // SAFETY: the target keeps the view alive, on the main thread the cases run on.
    unsafe { Retained::retain(handle.ns_view.as_ptr().cast::<NSView>()) }.expect("a view")
}

pub(super) fn panel_of(view: &NSView) -> Retained<NSWindow> {
    view.window().expect("the view is in its panel")
}

/// A mouse event of `kind` for `window`, at `at` counted from its bottom left.
pub(super) fn mouse(kind: NSEventType, window: &NSWindow, at: NSPoint) -> Retained<NSEvent> {
    mouse_under(NSEventModifierFlags::empty(), kind, window, at)
}

/// [`mouse`] with the keys of `held` down.
pub(super) fn mouse_under(
    held: NSEventModifierFlags,
    kind: NSEventType,
    window: &NSWindow,
    at: NSPoint,
) -> Retained<NSEvent> {
    NSEvent::mouseEventWithType_location_modifierFlags_timestamp_windowNumber_context_eventNumber_clickCount_pressure(
        kind,
        at,
        held,
        1.0,
        window.windowNumber(),
        None,
        1,
        1,
        1.0,
    )
    .expect("AppKit makes a mouse event")
}

/// The event a tracking area of `window` sends as the mouse crosses its edge.
pub(super) fn crossing(kind: NSEventType, window: &NSWindow) -> Retained<NSEvent> {
    // SAFETY: an enter or exit event with no context and no user data.
    #[expect(unsafe_code, reason = "an event of AppKit's with no safe maker")]
    let event = unsafe {
        NSEvent::enterExitEventWithType_location_modifierFlags_timestamp_windowNumber_context_eventNumber_trackingNumber_userData(
            kind,
            NSPoint::new(10.0, 10.0),
            NSEventModifierFlags::empty(),
            0.0,
            window.windowNumber(),
            None,
            0,
            0,
            std::ptr::null_mut(),
        )
    };
    event.expect("AppKit makes an enter or exit event")
}

/// The point `(x, y)` of the page, in the coordinates of the panel's events.
pub(super) fn on_page(view: &NSView, surface: &PopupSurface, x: f64, y: f64) -> NSPoint {
    let height = view.bounds().size.height;
    NSPoint::new(surface.corner.x + x, height - surface.corner.y - y)
}

pub(super) fn a_menu_goes_past_the_edge_in_a_panel_that_is_never_key() {
    let popup_window = PopupWindow::open();
    let window = &popup_window.0.ns_window;
    let state = popup_window.0.window.state();
    let PopupArea::Screen(areas) = &state.popup_area else {
        panic!(
            "a window on a screen has room around it: {:?}",
            state.popup_area
        );
    };
    assert_ne!(areas.areas(), []);
    let key = window.isKeyWindow();
    let surface = popup_window.show(7);
    let view = view_of(&surface);
    let panel = panel_of(&view);
    assert!(panel.isVisible());
    popup_window.assert_page_at(AT, &view, &surface);
    assert!(surface.corner.x > 0.0, "a popup has room for its shadow");
    let parent = panel.parentWindow().expect("a child of its window");
    assert_eq!(Retained::as_ptr(&parent), Retained::as_ptr(window));
    assert_eq!(panel.level(), NSPopUpMenuWindowLevel);
    assert!(!panel.isOpaque() && !panel.hasShadow());
    assert!(!panel.canBecomeKeyWindow() && !panel.canBecomeMainWindow());
    assert_eq!(window.isKeyWindow(), key, "the keyboard stays where it was");
}

/// A press on the page is the popup's input, from the corner of its page.
pub(super) fn a_press_on_a_menu_is_its_input() {
    let popup_window = PopupWindow::open();
    let surface = popup_window.show(7);
    let view = view_of(&surface);
    let panel = panel_of(&view);
    popup_window.0.handler.take_calls();
    let at = on_page(&view, &surface, 130.0, 70.0);
    view.mouseDown(&mouse(NSEventType::LeftMouseDown, &panel, at));
    view.mouseUp(&mouse(NSEventType::LeftMouseUp, &panel, at));
    let calls = popup_window.0.handler.take_calls().into_iter();
    let heard: Vec<_> = calls
        .filter_map(|call| match call {
            HandlerCall::PopupInput(on, PlatformInput::Pointer(event)) => match event {
                PointerEvent::Down(down) => Some((on, "down", down.sample.position.get())),
                PointerEvent::Up(up) => Some((on, "up", up.sample.position.get())),
                _ => None,
            },
            HandlerCall::Input(PlatformInput::Pointer(
                event @ (PointerEvent::Down(_) | PointerEvent::Up(_)),
            )) => panic!("the window heard {event:?}"),
            _ => None,
        })
        .collect();
    let at = Point::new(130.0, 70.0);
    assert_eq!(heard, [(popup(7), "down", at), (popup(7), "up", at)]);
}

/// A press, by where it is, made with the view of the menu on the screen.
type Press<'a> = (&'static str, &'a dyn Fn(&NSView));

/// The room around the page, the title bar, a menu of AppKit's and another application each take the
/// menus away, and the window hears no press.
#[expect(
    unsafe_code,
    reason = "posting notifications, and reading AppKit's names of them"
)]
pub(super) fn a_press_outside_takes_a_menu_away() {
    let post = |name: &NSString| {
        // SAFETY: the notice carries no object and no user info.
        unsafe { NSNotificationCenter::defaultCenter().postNotificationName_object(name, None) };
    };
    let popup_window = PopupWindow::open();
    let window = &popup_window.0.ns_window;
    // SAFETY: AppKit's immutable notification-name constant.
    let left = unsafe { NSApplicationDidResignActiveNotification };
    // SAFETY: as above.
    let not_key = unsafe { NSWindowDidResignKeyNotification };
    let presses: [Press<'_>; 6] = [
        ("on the shadow", &|view| {
            let at = NSPoint::new(1.0, 1.0);
            view.mouseDown(&mouse(NSEventType::LeftMouseDown, &panel_of(view), at));
        }),
        // Of the right button, which starts no drag of the window.
        ("on the title bar", &|_| {
            let size = window.frame().size;
            let at = NSPoint::new(size.width / 2.0, size.height - 5.0);
            window.sendEvent(&mouse(NSEventType::RightMouseDown, window, at));
        }),
        ("on the menu bar", &|_| {
            post(&NSString::from_str("NSMenuDidBeginTrackingNotification"));
        }),
        ("in another application", &|_| post(left)),
        // AppKit asks about a press into a window that is not key, and keeps it to itself.
        ("that only activates the window", &|_| {
            let content = ns_view_of(&*popup_window.0.window);
            let at = NSPoint::new(20.0, 20.0);
            let press = mouse(NSEventType::LeftMouseDown, window, at);
            assert!(!content.acceptsFirstMouse(Some(&press)));
        }),
        ("in another window", &|_| {
            // SAFETY: a notice AppKit sends about a live window, without user info.
            unsafe {
                NSNotificationCenter::defaultCenter()
                    .postNotificationName_object(not_key, Some(window));
            }
        }),
    ];
    for (place, press) in presses {
        let view = view_of(&popup_window.show(1));
        let panel = panel_of(&view);
        popup_window.0.handler.take_calls();
        press(&view);
        let gone = [released(1), dismissed(1, PopupDismissal::PressOutside)];
        assert_eq!(popup_window.heard(gone.len()), gone, "a press {place}");
        assert!(!panel.isVisible(), "a press {place}");
        assert!(panel.parentWindow().is_none(), "a press {place}");
    }
}

pub(super) fn a_press_held_on_a_menu_ends_with_it() {
    let popup_window = PopupWindow::open();
    let surface = popup_window.show(7);
    let view = view_of(&surface);
    let panel = panel_of(&view);
    let at = on_page(&view, &surface, 10.0, 10.0);
    view.mouseDown(&mouse(NSEventType::LeftMouseDown, &panel, at));
    popup_window.0.handler.take_calls();
    popup_window.close(7);
    let ended = || {
        let calls = popup_window.0.handler.calls();
        let cancelled = |call: &HandlerCall| {
            matches!(
                call,
                HandlerCall::PopupInput(on, PlatformInput::Pointer(PointerEvent::Cancel(_)))
                    if *on == popup(7)
            )
        };
        calls.iter().filter(|call| cancelled(call)).count()
    };
    assert!(run_until(|| ended() == 1), "the press ends with the menu");
    // AppKit still sends the release to the view the button went down on.
    let calls = popup_window.0.handler.calls().len();
    view.mouseUp(&mouse(NSEventType::LeftMouseUp, &panel, at));
    let since = &popup_window.0.handler.calls()[calls..];
    assert!(
        !since
            .iter()
            .any(|call| matches!(call, HandlerCall::PopupInput(..))),
        "{since:?}"
    );
}

pub(super) fn a_menu_moves_and_hides_with_its_window() {
    let popup_window = PopupWindow::open();
    let window = &popup_window.0.ns_window;
    let surface = popup_window.show(1);
    let view = view_of(&surface);
    let panel = panel_of(&view);
    let mut at = window.frame().origin;
    at.x += 40.0;
    at.y -= 30.0;
    window.setFrameOrigin(at);
    appkit::run_for(std::time::Duration::from_millis(200));
    popup_window.assert_page_at(AT, &view, &surface);
    popup_window.0.handler.take_calls();
    command(&popup_window.0, WindowCommand::Hide);
    let gone = [released(1), dismissed(1, PopupDismissal::WindowChanged)];
    assert_eq!(popup_window.heard(gone.len()), gone);
    assert!(!panel.isVisible());
    command(&popup_window.0, WindowCommand::Show);
    // A window in the Dock has no menu, whichever notice of it comes first.
    let _surface = popup_window.show(4);
    popup_window.0.handler.take_calls();
    command(
        &popup_window.0,
        WindowCommand::SetMode(WindowMode::Minimized),
    );
    let heard = popup_window.heard(2);
    assert!(
        matches!(
            &heard[..],
            [gone, HandlerCall::Popup(id, PopupEvent::Dismissed(_))]
                if *gone == released(4) && *id == popup(4)
        ),
        "{heard:?}"
    );
    command(&popup_window.0, WindowCommand::SetMode(WindowMode::Normal));
    assert!(run_until(|| window.isVisible() && !window.isMiniaturized()));
    // A window back within one turn has none of them left.
    let _surface = popup_window.show(3);
    popup_window.0.handler.take_calls();
    command(&popup_window.0, WindowCommand::Hide);
    command(&popup_window.0, WindowCommand::Show);
    let gone = [released(3), dismissed(3, PopupDismissal::WindowChanged)];
    assert_eq!(popup_window.heard(gone.len()), gone);
    let _surface = popup_window.show(2);
    popup_window.0.handler.take_calls();
    command(&popup_window.0, WindowCommand::Close);
    assert_eq!(popup_window.heard(2), [released(2), HandlerCall::Closed]);
}

/// A page asked for elsewhere and at another size takes the same panel there, and is shown at the scale
/// of its window whatever the display under the panel says.
#[expect(unsafe_code, reason = "the layer behind a view of the harness")]
pub(super) fn a_menu_is_moved_and_keeps_the_scale_of_its_window() {
    let popup_window = PopupWindow::open();
    let first = popup_window.show(1);
    let view = view_of(&first);
    let to = Point::new(250.0, 200.0);
    let second = popup_window.show_at(
        1,
        PopupGeneration::FIRST.next(),
        to,
        Size::new(200.0, 120.0),
    );
    assert_eq!(view_of(&second), view);
    popup_window.assert_page_at(to, &view, &second);
    let (was, is) = (panel_of(&view).frame().size, view.bounds().size);
    assert_eq!((was.width, was.height), (is.width, is.height));
    // SAFETY: `layer` takes no argument and answers the view's backing layer or nil.
    let layer: Option<Retained<CALayer>> = unsafe { objc2::msg_send![&*view, layer] };
    let layer = layer.expect("a layer");
    let scale = layer.contentsScale();
    assert_eq!(scale, popup_window.0.ns_window.backingScaleFactor());
    layer.setContentsScale(scale + 1.0);
    view.viewDidChangeBackingProperties();
    assert_eq!(layer.contentsScale(), scale);
}

/// A renderer that did not let go of the surface keeps the view, off the screen, and the target
/// names it no more.
pub(super) fn a_kept_menu_outlives_its_window() {
    let popup_window = PopupWindow::open();
    let surface = popup_window.show(1);
    let view = objc2::rc::Weak::from_retained(&view_of(&surface));
    surface.target.keep_past_close();
    popup_window.0.handler.take_calls();
    command(&popup_window.0, WindowCommand::Close);
    assert_eq!(popup_window.heard(2), [released(1), HandlerCall::Closed]);
    assert!(surface.target.window_handle().is_err());
    drop(surface);
    popup_window.0.handler.take_calls();
    appkit::run_for(std::time::Duration::from_millis(200));
    assert!(
        view.load().is_some(),
        "the view of a kept menu is never freed"
    );
}
