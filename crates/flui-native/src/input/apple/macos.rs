//! The macOS input: the mouse, trackpad and keyboard events each window's
//! content view (the owner's `content_view`) hands its input, translated
//! into the owned pointer vocabulary (`events`). A left press on a move
//! area of a title bar the application draws moves the window instead
//! (`title_bar`). The keyboard layout and its change, the table's input
//! position, are the loop's (`keyboard_layout`).

use std::cell::{Cell, RefCell};
use std::num::NonZeroU64;

use flui_foundation::geometry::Point;
use flui_foundation::{PopupId, PressId};
use flui_platform::PlatformInput;
use flui_platform::input::regions::InputRegion;
use objc2::Message;
use objc2::rc::Retained;
use objc2_app_kit::{NSEvent, NSEventType};

use crate::input::apple::held::HeldPresses;
use crate::input::apple::title_bar::{self, DoubleClick, Press};
use crate::input::assembly::NativeSurface;
use crate::input::regions::ProjectedInputRegions;
use crate::owner::apple::macos::content_view::{ContentView, ViewInput, is_press};
use crate::owner::apple::macos::popup_view::OnPopup;
use crate::owner::apple::standard_menus::EditEntry;
use events::{MacInputState, ReadIn};

/// The input of one content view: its pointer contacts, its trackpad
/// gesture session and its scrolling, the window's chrome regions a
/// left press is answered from, and whether the window holds the pointer
/// locked, made with the view and dropped with it.
#[derive(Default)]
pub(crate) struct ViewInputs {
    state: RefCell<MacInputState>,
    chrome: RefCell<ChromeRegions>,
    /// The mouse is over a native view, and left the page for it.
    is_over_a_native_view: Cell<bool>,
    /// Set by the window while it holds the pointer locked: the mouse's
    /// motion is then raw motion, and no move is delivered.
    locked: Cell<bool>,
    /// The press `acceptsFirstMouse:` last delivered as a first click.
    first_click: title_bar::FirstClickTicket,
    /// The mouse presses held on the view and on the popups of its window.
    held: RefCell<HeldPresses<Retained<NSEvent>>>,
}

/// The window's input regions in device pixels, and the scale they were
/// projected at, which a press is projected at too.
#[derive(Default)]
struct ChromeRegions {
    projected: ProjectedInputRegions,
    scale: flui_foundation::geometry::DevicePixelRatio,
}

/// Which press `event` is; `None` for any other event, whose
/// `eventNumber` AppKit leaves undefined (and may raise for).
fn press_stamp(event: &NSEvent) -> Option<title_bar::PressStamp> {
    is_press(event).then(|| title_bar::PressStamp::new(event.eventNumber(), event.timestamp()))
}

impl ViewInputs {
    /// How the view reads `event` if it is a press, of any button, every
    /// value read from AppKit before the regions are borrowed: no borrow
    /// is held across a message. `None` for any other event: the view
    /// hears every mouse event through here, the tracking area's
    /// `mouseEntered:` and `mouseExited:` too, and AppKit raises
    /// `NSInternalInconsistencyException` for `clickCount` on those.
    fn press_reading(view: &ContentView<'_>, event: &NSEvent) -> Option<title_bar::PressReading> {
        if !is_press(event) {
            return None;
        }
        let location = event.locationInWindow();
        Some(title_bar::PressReading {
            left: event.r#type() == NSEventType::LeftMouseDown,
            x: location.x,
            y: view.height() - location.y,
            click_count: event.clickCount(),
        })
    }

    /// Keep `event` as the last of the press it belongs to, or let go of the press it ends.
    fn note_held(&self, event: &NSEvent, surface: NativeSurface) {
        match event.r#type() {
            NSEventType::LeftMouseDown
            | NSEventType::LeftMouseDragged
            | NSEventType::RightMouseDown
            | NSEventType::RightMouseDragged
            | NSEventType::OtherMouseDown
            | NSEventType::OtherMouseDragged => {
                let button = event.buttonNumber();
                let event = event.retain();
                self.held.borrow_mut().pressed(button, event, surface);
            }
            NSEventType::LeftMouseUp | NSEventType::RightMouseUp | NSEventType::OtherMouseUp => {
                self.held.borrow_mut().released(event.buttonNumber());
            }
            _ => {}
        }
    }

    /// What `event`, if it is a move with no button held or one into the window or out of it,
    /// crosses. A press that began on the page keeps its moves.
    fn crosses_a_native_view(&self, view: &ContentView<'_>, event: &NSEvent) -> Option<Crossing> {
        let kind = event.r#type();
        if kind == NSEventType::MouseExited {
            // Whatever is under it now shows its own cursor.
            return self.left_the_native_view().then_some(Crossing::Over);
        }
        if kind != NSEventType::MouseMoved && kind != NSEventType::MouseEntered {
            return None;
        }
        let at = event.locationInWindow();
        let is_over = self.is_over_a_native_view(Point::new(at.x, view.height() - at.y));
        let was_over = self.is_over_a_native_view.replace(is_over);
        if kind == NSEventType::MouseEntered && is_over {
            // The page has not had it yet.
            return Some(Crossing::Over);
        }
        match (was_over, is_over) {
            (false, false) => None,
            (false, true) => Some(Crossing::In),
            (true, true) => Some(Crossing::Over),
            (true, false) => Some(Crossing::Out),
        }
    }

    /// What `event` does: a left press on a move area of a title bar the
    /// application draws moves the window, and reaches nobody. Any other
    /// event reaches the application.
    fn title_bar_press(&self, view: &ContentView<'_>, event: &NSEvent) -> Press {
        let Some(reading) = Self::press_reading(view, event) else {
            return Press::App;
        };
        let chrome = self.chrome.borrow();
        title_bar::press_of(chrome.projected.sent(), chrome.scale.get(), reading)
    }
}

impl ViewInput for ViewInputs {
    fn event(&self, view: &ContentView<'_>, event: &NSEvent) {
        // A press spends the first-click ticket, whatever it does next.
        let first_click = press_stamp(event).is_some_and(|stamp| self.first_click.redeem(stamp));
        // Each AppKit call below runs with no borrow held: the drag runs a
        // tracking loop of its own, and the window's callbacks may re-enter.
        match self.title_bar_press(view, event) {
            Press::App => {}
            Press::Drag => {
                view.pressed_outside();
                return view.drag_window(event);
            }
            Press::DoubleClick => {
                view.pressed_outside();
                let (action, minimize) = ContentView::title_bar_double_click_setting();
                match title_bar::double_click(action.as_deref(), minimize) {
                    DoubleClick::Zoom => view.zoom_window(),
                    DoubleClick::Minimize => view.minimize_window(),
                    DoubleClick::Nothing => {}
                }
                return;
            }
        }
        let content = ReadIn {
            surface: NativeSurface::default(),
            corner: Point::ZERO,
            view_height: view.height(),
        };
        self.note_held(event, content.surface);
        let crossed = self.crosses_a_native_view(view, event);
        if crossed == Some(Crossing::Over) {
            return;
        }
        if crossed == Some(Crossing::Out) {
            view.show_cursor_again();
        }
        // Converted before anything is dispatched, with the borrow
        // released: a callback may re-enter the view.
        let inputs = {
            let mut state = self.state.borrow_mut();
            if crossed == Some(Crossing::In) {
                state.convert_as_left(event, content)
            } else {
                state.convert(event, content, self.locked.get())
            }
        };
        for input in inputs {
            view.dispatch_input(if first_click {
                marked_first_click(input)
            } else {
                input
            });
        }
    }

    fn popup_event(&self, view: &ContentView<'_>, popup: OnPopup, event: &NSEvent) {
        let page = ReadIn {
            surface: surface_of(popup.id),
            corner: popup.corner,
            view_height: popup.view_height,
        };
        self.note_held(event, page.surface);
        // The mouse may have come to a native view before the popup hears that it left.
        if event.r#type() != NSEventType::MouseExited && self.left_the_native_view() {
            view.show_cursor_again();
        }
        // No window holds the pointer locked while a menu is open.
        let inputs = self.state.borrow_mut().convert(event, page, false);
        for input in inputs {
            view.dispatch_popup_input(popup.id, input);
        }
    }

    fn focus_lost(&self, view: &ContentView<'_>) {
        let surface = NativeSurface::default();
        self.held.borrow_mut().closed(surface);
        let ended = self.state.borrow_mut().focus_lost(surface);
        for input in ended {
            view.dispatch_input(input);
        }
    }

    fn popup_closed(&self, view: &ContentView<'_>, id: PopupId) {
        self.held.borrow_mut().closed(surface_of(id));
        let ended = self.state.borrow_mut().cancel_surface(surface_of(id));
        for input in ended {
            view.dispatch_popup_input(id, input);
        }
    }

    fn accepts_first_mouse(&self, view: &ContentView<'_>, event: &NSEvent) -> bool {
        // AppKit asks about presses; anything else only activates.
        let Some(reading) = Self::press_reading(view, event) else {
            return false;
        };
        let answer = {
            let chrome = self.chrome.borrow();
            title_bar::first_mouse(chrome.projected.sent(), chrome.scale.get(), reading)
        };
        // Read from AppKit only for a press it will deliver marked, with
        // the regions let go.
        if answer == title_bar::FirstMouse::Delivered
            && let Some(stamp) = press_stamp(event)
        {
            self.first_click.issue(stamp);
        }
        let delivered = answer.delivers();
        if !delivered {
            // AppKit keeps the press to itself, and no barrier hears it.
            view.pressed_outside();
        }
        delivered
    }

    fn press_event(&self, press: Option<PressId>) -> Option<Retained<NSEvent>> {
        if press.is_some_and(|press| !self.state.borrow().holds(press)) {
            return None;
        }
        self.held.borrow().last().cloned()
    }

    fn press_taken(&self, view: &ContentView<'_>) {
        // Each ends before any is told of: a callback may re-enter the view.
        let surfaces = self.held.borrow_mut().take();
        let ended: Vec<_> = surfaces
            .into_iter()
            .map(|surface| (surface, self.state.borrow_mut().cancel_surface(surface)))
            .collect();
        for (surface, inputs) in ended {
            for input in inputs {
                match popup_of(surface) {
                    Some(popup) => view.dispatch_popup_input(popup, input),
                    None => view.dispatch_input(input),
                }
            }
        }
    }

    fn press_entry(&self, view: &ContentView<'_>, entry: EditEntry) {
        let [down, up] = self.state.borrow().presses(&entry.chord(), entry.code());
        view.dispatch_input(PlatformInput::Keyboard(down));
        view.dispatch_input(PlatformInput::Keyboard(up));
    }

    fn set_input_regions(
        &self,
        regions: &[InputRegion],
        scale: flui_foundation::geometry::DevicePixelRatio,
    ) {
        // A press reads the projection; nothing is handed to AppKit.
        let _changed = ProjectedInputRegions::update_in(
            &self.chrome,
            |chrome| &mut chrome.projected,
            regions,
            scale,
            None,
        );
        self.chrome.borrow_mut().scale = scale;
    }

    fn is_over_a_native_view(&self, at: Point<f64>) -> bool {
        if self.locked.get() {
            return false;
        }
        let chrome = self.chrome.borrow();
        title_bar::native_view_holds(chrome.projected.sent(), chrome.scale.get(), at.x, at.y)
    }

    fn is_in_a_native_view(&self) -> bool {
        self.is_over_a_native_view.get() && !self.locked.get()
    }

    fn left_the_native_view(&self) -> bool {
        self.is_over_a_native_view.replace(false)
    }

    fn set_pointer_locked(&self, locked: bool) {
        self.locked.set(locked);
    }
}

/// What a move of the mouse has to do with the native views under the page. AppKit tells the page
/// of every move over it, whoever the press there is.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Crossing {
    /// It came over one: to the page it left.
    In,
    /// It moves over one, or goes from it out of the window, which the page has nothing of.
    Over,
    /// It came back from one.
    Out,
}

/// The surface of a popup beside the window's own, which is zero.
fn surface_of(popup: PopupId) -> NativeSurface {
    NativeSurface(popup.get())
}

/// The popup [`surface_of`] made `surface` of; `None` for the window's own.
fn popup_of(surface: NativeSurface) -> Option<PopupId> {
    NonZeroU64::new(surface.0).map(PopupId::from_wire)
}

/// `input` with its press marked as the click that brought the window
/// forward; anything but a press unchanged.
fn marked_first_click(input: flui_platform::PlatformInput) -> flui_platform::PlatformInput {
    use flui_platform::PlatformInput;
    use flui_platform::input::pointer::PointerEvent;
    match input {
        PlatformInput::Pointer(PointerEvent::Down(press)) => {
            PlatformInput::Pointer(PointerEvent::Down(press.with_first_click()))
        }
        other => other,
    }
}

mod events;
pub(crate) mod keyboard;
mod keyboard_layout;
