//! The content view of every AppKit window: `FLUIContentView`, the `NSView`
//! subclass each window installs as its content view and first responder.
//!
//! The class is the owner's, as FLUI's Win32 window class is (ADR-0151 §10):
//! several features answer what reaches it, so it names none of them. Each
//! view keeps its window's callbacks and the parts the host's table made for
//! it ([`ViewHooks`]): the input ([`ViewInput`]), which converts the mouse,
//! trackpad and keyboard events, and the text input ([`ViewText`]), which
//! answers the `NSTextInputClient` methods from the focused field. Each part
//! keeps its state of the window in itself, one per view, made with the view
//! and dropped with it, as the class's ivars.
//!
//! The view routes a key press between them: to the input method
//! (`interpretKeyEvents:`) while a field has focus, to the input
//! otherwise, and a key the input method declines (`doCommandBySelector:`)
//! back to the input; a release that lands inside an open composition reaches
//! neither. It hears a key equivalent before the menu bar does, and offers the
//! bar what is left ([`KeyRoute`], ADR-0535). Its `updateLayer` asks the window for a frame inside a display pass
//! ([`display_pass`](super::display_pass)), and it reports its hover and its
//! appearance through the window's callbacks. Its backing layer is a
//! `FluiMetalLayer`, which tells when its frames reached the screen: the window
//! starts its next one by that ([`FrameRoom`]).
//!
//! A click into a window that is not key first activates it; whether AppKit
//! also delivers that click (`acceptsFirstMouse:`) is the input's answer
//! ([`ViewInput::accepts_first_mouse`]).

// AppKit's classes are reached through Objective-C messages, which have no
// safe wrapper; every `unsafe` block states the invariant it relies on.
#![expect(
    unsafe_code,
    reason = "AppKit's classes are reached through Objective-C messages, which have no safe wrapper"
)]

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};
use std::sync::Arc;

use flui_foundation::geometry::{Bounds, Point};
use flui_foundation::panic::FirstPanic;
use flui_foundation::{PopupId, PressId};
use flui_platform::text::store::utf16::{Utf16Offset, Utf16Range};
use flui_platform::text::store::{EditCommand, TextStoreHost};
use flui_platform::transfer::data::DragTransport;
use flui_platform::transfer::drag::PlatformDragSource;
use flui_platform::{Brightness, PlatformInput};
use objc2::rc::{Retained, Weak as ViewWeak};
use objc2::runtime::{AnyObject, ProtocolObject, Sel};
use objc2::{
    ClassType, DefinedClass, MainThreadMarker, MainThreadOnly, Message, define_class, msg_send,
};
use objc2_app_kit::{
    NSAppearanceCustomization, NSAppearanceNameAqua, NSAppearanceNameDarkAqua, NSApplication,
    NSCursor, NSDragOperation, NSDraggingDestination, NSDraggingInfo, NSEvent,
    NSEventModifierFlags, NSEventType, NSMenuItem, NSResponder, NSTextInputClient, NSTrackingArea,
    NSTrackingAreaOptions, NSView, NSViewLayerContentsPlacement, NSViewLayerContentsRedrawPolicy,
};
use objc2_foundation::{
    NSArray, NSAttributedString, NSAttributedStringKey, NSNotFound, NSObject, NSObjectProtocol,
    NSPoint, NSRange, NSRect, NSSize, NSString, NSUInteger, NSUserDefaults,
};
use objc2_quartz_core::CALayer;
use web_time::Instant;

use super::popup_view::OnPopup;
use crate::owner::apple::key_route::{KeyEquivalent, KeyKind, KeyRoute, Press};
use crate::owner::apple::layer_frames::{FrameRoom, LayerFrames, LayerStart};
use crate::owner::apple::low_power::LowPowerMode;
use crate::owner::apple::metal_layer::FluiMetalLayer;
use crate::owner::apple::standard_menus::EditEntry;
use crate::owner::frame_hold::FrameHold;
use crate::owner::panic_boundary::{AfterPanic, ContainedIvars, os_entry};
use crate::owner::window_delivery::WindowDelivery;

/// What the host's table makes for the content views: the input and the text
/// input, each one per view, and the drops, one for all.
#[derive(Clone)]
pub(crate) struct ViewHooks {
    /// The input of a view made now.
    pub(crate) input: fn() -> Box<dyn ViewInput>,
    /// The text input of a view made now.
    pub(crate) text: fn() -> Box<dyn ViewText>,
    /// The drag and drop of every view.
    pub(crate) drops: Rc<dyn HostDrops>,
}

impl std::fmt::Debug for ViewHooks {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ViewHooks").finish_non_exhaustive()
    }
}

/// The input's part of one content view: the events AppKit delivers to it.
pub(crate) trait ViewInput {
    /// `event` reached `view` (a mouse, trackpad or keyboard event, or a key
    /// the input method declined): convert it and dispatch what it carries
    /// through the view.
    fn event(&self, view: &ContentView<'_>, event: &NSEvent);

    /// `event` reached the view of a popup of the window: as [`Self::event`], from the corner of
    /// its page, for the popup.
    fn popup_event(&self, view: &ContentView<'_>, popup: OnPopup, event: &NSEvent);

    /// The window lost key status: cancel active contacts and gestures on its
    /// primary surface and reset held native input state.
    fn focus_lost(&self, view: &ContentView<'_>);

    /// The popup `id` leaves the screen: what is held or touched on it ends as cancelled.
    fn popup_closed(&self, view: &ContentView<'_>, id: PopupId);

    /// Whether the press `event`, which makes the view's window key, is also
    /// delivered (`acceptsFirstMouse:`); `false` only activates the window.
    fn accepts_first_mouse(&self, view: &ContentView<'_>, event: &NSEvent) -> bool;

    /// The last event of the press `press`, on the view or on a popup of its window, while the press is
    /// held; of whatever is held where `press` is `None`.
    fn press_event(&self, press: Option<PressId>) -> Option<Retained<NSEvent>>;

    /// AppKit took the held press for a drag, and sends its release to nobody: it ends as cancelled.
    fn press_taken(&self, view: &ContentView<'_>);

    /// Press and release the key of `entry`, chosen from the Edit menu, through the
    /// view.
    fn press_entry(&self, view: &ContentView<'_>, entry: EditEntry);

    /// The window's input regions, in its logical coordinates, at its `scale`:
    /// what a press on a title bar the application draws is answered from.
    fn set_input_regions(
        &self,
        regions: &[flui_platform::input::regions::InputRegion],
        scale: flui_foundation::geometry::DevicePixelRatio,
    );

    /// Whether the mouse at `at`, from the top left of the view, is over a part of a native view:
    /// a press there is that view's (ADR-0577 §6). Never while the pointer is locked.
    fn is_over_a_native_view(&self, at: Point<f64>) -> bool;

    /// Whether the mouse went into a native view by its last move, and shows that view's cursor.
    fn is_in_a_native_view(&self) -> bool;

    /// The mouse is in no native view any more, by another way than a move over the page. `true`
    /// where it was in one.
    fn left_the_native_view(&self) -> bool;

    /// The window holds the pointer locked (`CursorGrab::Locked`), or no
    /// longer does: while it does, the mouse's motion is raw motion, and no
    /// move is delivered.
    fn set_pointer_locked(&self, locked: bool);
}

/// The drops' part of the content views: what AppKit asks as a drag passes over one
/// (`NSDraggingDestination`), one part for every view of the loop, since a drag goes from one to
/// another. `popup` is the popup of the window whose view the drag is over.
pub(crate) trait ViewDrops {
    /// `view`, a window's or a popup's, takes drags from now on.
    fn register(&self, view: &NSView);

    /// `draggingEntered:`.
    fn entered(
        &self,
        view: &ContentView<'_>,
        popup: Option<PopupId>,
        drag: &ProtocolObject<dyn NSDraggingInfo>,
    ) -> NSDragOperation;

    /// `draggingUpdated:`.
    fn updated(
        &self,
        view: &ContentView<'_>,
        popup: Option<PopupId>,
        drag: &ProtocolObject<dyn NSDraggingInfo>,
    ) -> NSDragOperation;

    /// `draggingExited:` and `draggingEnded:`, and a popup that leaves the screen: no drag is over
    /// the view. Nothing for one that is over another view.
    fn left(&self, view: &ContentView<'_>, popup: Option<PopupId>);

    /// `performDragOperation:`: whether the drop is taken.
    fn performed(
        &self,
        view: &ContentView<'_>,
        popup: Option<PopupId>,
        drag: &ProtocolObject<dyn NSDraggingInfo>,
    ) -> bool;
}

/// The host's drag and drop: what its views ask, and the transport of its table's drag position.
pub(crate) trait HostDrops: ViewDrops + DragTransport {
    /// What starts the drags of the window of `view`.
    fn drag_source(self: Rc<Self>, view: ViewWeak<FluiContentView>) -> Rc<dyn PlatformDragSource>;
}

/// The text input's part of one content view: the document AppKit's input
/// method reads and edits through the view's `NSTextInputClient` methods, and
/// the window's store host, through which the presentation names the field it
/// is. Ranges are UTF-16 code units, as `NSRange` counts; `None` stands for
/// `NSNotFound`. Coordinates are the window's logical ones (top-left origin).
pub(crate) trait ViewText {
    /// The view exists: the text input may now reach its input context. The
    /// pointer stays valid until the text input is dropped, with the view's
    /// ivars.
    fn bind(&self, view: *mut AnyObject);

    /// The window's store host, for the presentation.
    fn store_host(&self) -> Rc<dyn TextStoreHost>;

    /// Whether a key press goes to the input method: a field has focus. A
    /// window without one takes every key as a key event.
    fn takes_key_presses(&self) -> bool;

    /// Whether a key release still belongs to the input: `false` exactly
    /// while a composition is open, since the press that opened it went to
    /// the input method.
    fn reports_key_release(&self) -> bool;

    /// The view's window became or stopped being the key window.
    fn key_window_changed(&self);

    /// Whether the focused field would perform `command` now; `None` when no field has
    /// focus.
    fn edit_command_enabled(&self, command: EditCommand) -> Option<bool>;

    /// `insertText:replacementRange:`.
    fn insert_text(&self, text: String, replacement: Option<Utf16Range>);

    /// `setMarkedText:selectedRange:replacementRange:`; `selected` is the
    /// selection within `text`.
    fn set_marked_text(&self, text: String, selected: Utf16Range, replacement: Option<Utf16Range>);

    /// `unmarkText`.
    fn unmark_text(&self);

    /// `markedRange`; `None` when nothing is marked.
    fn marked_range(&self) -> Option<Utf16Range>;

    /// `selectedRange`; `None` when no field has focus.
    fn selected_range(&self) -> Option<Utf16Range>;

    /// `attributedSubstringForProposedRange:actualRange:`: the text and the
    /// range it covers.
    fn substring(&self, range: Utf16Range) -> Option<(String, Utf16Range)>;

    /// `firstRectForCharacterRange:actualRange:`: the rectangle and the
    /// range it covers.
    fn first_rect(&self, range: Option<Utf16Range>) -> Option<(Bounds<f64>, Utf16Range)>;

    /// `characterIndexForPoint:`, the point converted to the window.
    fn character_index(&self, point: Point<f64>) -> Option<Utf16Offset>;
}

/// One live content view, as the parts it dispatches to reach it.
pub(crate) struct ContentView<'a> {
    view: &'a FluiContentView,
}

impl ContentView<'_> {
    /// The view's context.
    fn context(&self) -> &ViewContext {
        self.view.ivars()
    }

    /// Dispatch `input` through the window's callbacks: the one throat every
    /// event of the view takes, so the text input's are ordered against the
    /// pointer's and the keyboard's.
    pub(crate) fn dispatch_input(&self, input: PlatformInput) {
        let Some(delivery) = self.context().delivery.upgrade() else {
            tracing::trace!("Input event received after window delivery were dropped");
            return;
        };
        let press = self.context().keys.press();
        let composing = self.context().text.marked_range().is_some()
            || press.as_ref().is_some_and(|p| p.composing);
        let input = match input {
            PlatformInput::Keyboard(key) if composing => PlatformInput::Keyboard(
                key.with_composition(flui_platform::input::keyboard::ImeComposition::Active),
            ),
            other => other,
        };
        match (input, press) {
            (PlatformInput::Keyboard(key), Some(press)) if press.given(&key) => {
                let view = self.view.retain();
                let left = move || {
                    if press.left() {
                        view.offer_late(&press);
                    }
                };
                delivery.dispatch_key(key, Box::new(left));
            }
            (input, _) => {
                let _result = delivery.dispatch_input(input);
            }
        }
    }

    /// Dispatch `input` of the popup `id` through the window's callbacks.
    pub(crate) fn dispatch_popup_input(&self, id: PopupId, input: PlatformInput) {
        if let Some(delivery) = self.context().delivery.upgrade() {
            let _result = delivery.dispatch_popup_input(id, input);
        }
    }

    /// The window's callbacks.
    pub(crate) fn delivery(&self) -> Weak<WindowDelivery> {
        Weak::clone(&self.context().delivery)
    }

    /// Where `drag`, over this view or a popup of its window, is on the view, from its top left.
    pub(crate) fn position_of(&self, drag: &ProtocolObject<dyn NSDraggingInfo>) -> Point<f64> {
        let mut at = drag.draggingLocation();
        // Counted from the window it is over, which a popup has of its own.
        if let (Some(over), Some(window)) = (drag.draggingDestinationWindow(), self.view.window()) {
            at = window.convertPointFromScreen(over.convertPointToScreen(at));
        }
        let at = self.view.convertPoint_fromView(at, None);
        Point::new(at.x, self.height() - at.y)
    }

    /// The view's height, which AppKit's bottom-left coordinates are flipped
    /// by.
    pub(crate) fn height(&self) -> f64 {
        self.view.bounds().size.height
    }

    /// The view's text input.
    pub(crate) fn text(&self) -> &dyn ViewText {
        &*self.context().text
    }

    pub(crate) fn focus_lost(&self) {
        self.context().input.focus_lost(self);
    }

    /// The user pressed where no part of the application hears it: a title bar it draws, for the
    /// window, or a press that only activates the window.
    pub(crate) fn pressed_outside(&self) {
        (self.context().pressed_outside)();
    }

    /// Move the window for the press `event` starts, as its system title bar
    /// does: AppKit tracks the drag until the button goes up, snapping to the
    /// screen's edges and between Spaces. The press reaches nobody else.
    pub(crate) fn drag_window(&self, event: &NSEvent) {
        if let Some(window) = self.view.window() {
            window.performWindowDragWithEvent(event);
        }
    }

    /// The mouse came back from a native view, whose cursor AppKit still shows.
    pub(crate) fn show_cursor_again(&self) {
        let cursor = self.context().cursor.borrow().clone();
        cursor.unwrap_or_else(NSCursor::arrowCursor).set();
    }

    /// Zoom the window, or put it back, as the system title bar's
    /// double-click does.
    pub(crate) fn zoom_window(&self) {
        if let Some(window) = self.view.window() {
            window.performZoom(None);
        }
    }

    /// Minimize the window into the Dock, as the system title bar's
    /// double-click does when the user set it so.
    pub(crate) fn minimize_window(&self) {
        if let Some(window) = self.view.window() {
            window.performMiniaturize(None);
        }
    }

    /// What the user set a double-click on a title bar to do, in System
    /// Settings: `AppleActionOnDoubleClick` (`Maximize`, `Minimize` or
    /// `None`), and the older `AppleMiniaturizeOnDoubleClick` where it is set.
    pub(crate) fn title_bar_double_click_setting() -> (Option<String>, Option<bool>) {
        let defaults = NSUserDefaults::standardUserDefaults();
        let action = defaults
            .stringForKey(&NSString::from_str("AppleActionOnDoubleClick"))
            .map(|action| action.to_string());
        let minimize_key = NSString::from_str("AppleMiniaturizeOnDoubleClick");
        let minimize = defaults
            .objectForKey(&minimize_key)
            .map(|_| defaults.boolForKey(&minimize_key));
        (action, minimize)
    }
}

/// What one content view keeps, as its ivars, from its creation to its
/// `dealloc`.
pub(crate) struct ViewContext {
    delivery: Weak<WindowDelivery>,
    /// Whether the window is seen, by its last snapshot.
    seen: Box<dyn Fn() -> bool>,
    /// What a press on the window that no part of the application hears is told to.
    pressed_outside: Box<dyn Fn()>,
    /// The window's frames, which the view's layer tells of, and their wait for it.
    frames: Arc<LayerFrames>,
    room: FrameRoom,
    /// The cursor the window showed last.
    cursor: RefCell<Option<Retained<NSCursor>>>,
    /// Native views or a backdrop have stood under the view, so its frames may show what is there.
    shows_what_is_under: Cell<bool>,
    /// `None` on a system without one (macOS 11).
    low_power: Option<LowPowerMode>,
    input: Box<dyn ViewInput>,
    text: Box<dyn ViewText>,
    drops: Rc<dyn HostDrops>,
    /// The keys on their way through the view: the one the input method has is what
    /// `doCommandBySelector:`, which it calls meanwhile, hands back to the input.
    keys: KeyRoute<KeyDown>,
    /// The appearance last reported to the window's snapshot; AppKit also
    /// re-resolves the effective appearance for changes that keep the theme,
    /// such as the accent colour.
    appearance: Cell<Brightness>,
}

define_class!(
    // SAFETY: `NSView` may be subclassed; the ivars are Rust values the class
    // drops in its `dealloc` (`ContainedIvars`), and `MainThreadOnly` is
    // `NSView`'s own thread kind.
    #[unsafe(super(NSView, NSResponder, NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "FLUIContentView"]
    #[ivars = ContainedIvars<ViewContext>]
    /// What every window draws FLUI on, and its first responder.
    pub(crate) struct FluiContentView;

    // SAFETY: `NSObjectProtocol` has no requirements of its own.
    unsafe impl NSObjectProtocol for FluiContentView {}

    /// Constant answers run no code, so they need no boundary.
    impl FluiContentView {
        #[unsafe(method(acceptsFirstResponder))]
        fn accepts_first_responder(&self) -> bool {
            true
        }

        #[unsafe(method(becomeFirstResponder))]
        fn become_first_responder(&self) -> bool {
            true
        }

        #[unsafe(method(resignFirstResponder))]
        fn resign_first_responder(&self) -> bool {
            true
        }

        #[unsafe(method(isOpaque))]
        fn is_opaque(&self) -> bool {
            !self.ivars().shows_what_is_under.get()
        }

        #[unsafe(method(acceptsTouchEvents))]
        fn accepts_touch_events(&self) -> bool {
            true
        }

        /// The view draws by updating its layer, never through `drawRect:`:
        /// the bitmap AppKit would give a `drawRect:` view would cover the
        /// Metal drawable after every display pass.
        #[unsafe(method(wantsUpdateLayer))]
        fn wants_update_layer(&self) -> bool {
            true
        }
    }

    /// Input routing.
    impl FluiContentView {
        /// Answers nothing where a press is a native view's, so that AppKit goes on to what lies
        /// under this view. After a panic the press is FLUI's.
        #[unsafe(method_id(hitTest:))]
        fn hit_test(&self, point: NSPoint) -> Option<Retained<NSView>> {
            // SAFETY: `NSView`'s own method, with the point it was asked about.
            let hit: Option<Retained<NSView>> = unsafe { msg_send![super(self), hitTest: point] };
            let is_a_native_views = os_entry("hitTest:", (), AfterPanic::Answer(|()| false), || {
                // SAFETY: a plain query of the live view, in whose superview the point is.
                let around = unsafe { self.superview() };
                let at = self.convertPoint_fromView(point, around.as_deref());
                self.is_over_a_native_view(at)
            });
            hit.filter(|_| !is_a_native_views)
        }

        /// A click into a window that is not key: the input decides whether
        /// it is delivered as well as activating the window. After a panic
        /// AppKit's own default holds: it only activates.
        #[unsafe(method(acceptsFirstMouse:))]
        fn accepts_first_mouse(&self, event: Option<&NSEvent>) -> bool {
            os_entry(
                "acceptsFirstMouse:",
                (),
                AfterPanic::Answer(|()| false),
                || {
                    event.is_some_and(|event| {
                        self.ivars()
                            .input
                            .accepts_first_mouse(&ContentView { view: self }, event)
                    })
                },
            )
        }

        #[unsafe(method(keyDown:))]
        fn key_down(&self, event: &NSEvent) {
            os_entry("keyDown:", (), AfterPanic::Answer(|()| ()), || {
                let composing = self.ivars().text.marked_range().is_some();
                (self.ivars().keys).key_down(KeyDown(event.retain()), composing, || {
                    self.give_key(event);
                });
            });
        }

        /// AppKit asks before the menu bar and before `keyDown:`. After a panic the
        /// key is the view's: the bar does not act for a key the content half heard.
        #[unsafe(method(performKeyEquivalent:))]
        fn perform_key_equivalent(&self, event: &NSEvent) -> bool {
            os_entry("performKeyEquivalent:", (), AfterPanic::Answer(|()| true), || {
                self.answer_key_equivalent(event)
            })
        }

        #[unsafe(method(undo:))]
        fn undo(&self, _sender: Option<&AnyObject>) {
            self.edit(EditEntry::Undo);
        }

        #[unsafe(method(redo:))]
        fn redo(&self, _sender: Option<&AnyObject>) {
            self.edit(EditEntry::Redo);
        }

        #[unsafe(method(cut:))]
        fn cut(&self, _sender: Option<&AnyObject>) {
            self.edit(EditEntry::Cut);
        }

        #[unsafe(method(copy:))]
        fn copy(&self, _sender: Option<&AnyObject>) {
            self.edit(EditEntry::Copy);
        }

        #[unsafe(method(paste:))]
        fn paste(&self, _sender: Option<&AnyObject>) {
            self.edit(EditEntry::Paste);
        }

        #[unsafe(method(selectAll:))]
        fn select_all(&self, _sender: Option<&AnyObject>) {
            self.edit(EditEntry::SelectAll);
        }

        #[unsafe(method(validateMenuItem:))]
        fn validate_menu_item(&self, item: &NSMenuItem) -> bool {
            os_entry("validateMenuItem:", (), AfterPanic::Answer(|()| false), || {
                item.action().is_none_or(|action| self.enables(action))
            })
        }

        #[unsafe(method(keyUp:))]
        fn key_up(&self, event: &NSEvent) {
            os_entry("keyUp:", (), AfterPanic::Answer(|()| ()), || {
                // The input's, except while a composition is open: the press
                // was the input method's, so a release reported then
                // describes a key the application never saw go down. A
                // commit closes the composition before the release arrives,
                // so a typed character still reports its release.
                if self.ivars().text.reports_key_release() {
                    self.deliver(event);
                }
            });
        }

        // A modifier key is a key event of its own (the input reads whether
        // it went down from the flags).
        #[unsafe(method(flagsChanged:))]
        fn flags_changed(&self, event: &NSEvent) {
            Self::input(self, "flagsChanged:", event);
        }

        // Takes a press back.
        #[unsafe(method(mouseCancelled:))]
        fn mouse_cancelled(&self, event: &NSEvent) {
            Self::input(self, "mouseCancelled:", event);
        }

        // The smart zoom.
        #[unsafe(method(smartMagnifyWithEvent:))]
        fn smart_magnify_with_event(&self, event: &NSEvent) {
            Self::input(self, "smartMagnifyWithEvent:", event);
        }

        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, event: &NSEvent) {
            Self::input(self, "mouseDown:", event);
        }

        #[unsafe(method(mouseUp:))]
        fn mouse_up(&self, event: &NSEvent) {
            Self::input(self, "mouseUp:", event);
        }

        #[unsafe(method(mouseMoved:))]
        fn mouse_moved(&self, event: &NSEvent) {
            Self::input(self, "mouseMoved:", event);
        }

        #[unsafe(method(mouseDragged:))]
        fn mouse_dragged(&self, event: &NSEvent) {
            Self::input(self, "mouseDragged:", event);
        }

        #[unsafe(method(rightMouseDown:))]
        fn right_mouse_down(&self, event: &NSEvent) {
            Self::input(self, "rightMouseDown:", event);
        }

        #[unsafe(method(rightMouseUp:))]
        fn right_mouse_up(&self, event: &NSEvent) {
            Self::input(self, "rightMouseUp:", event);
        }

        #[unsafe(method(rightMouseDragged:))]
        fn right_mouse_dragged(&self, event: &NSEvent) {
            Self::input(self, "rightMouseDragged:", event);
        }

        #[unsafe(method(otherMouseDown:))]
        fn other_mouse_down(&self, event: &NSEvent) {
            Self::input(self, "otherMouseDown:", event);
        }

        #[unsafe(method(otherMouseUp:))]
        fn other_mouse_up(&self, event: &NSEvent) {
            Self::input(self, "otherMouseUp:", event);
        }

        #[unsafe(method(otherMouseDragged:))]
        fn other_mouse_dragged(&self, event: &NSEvent) {
            Self::input(self, "otherMouseDragged:", event);
        }

        #[unsafe(method(scrollWheel:))]
        fn scroll_wheel(&self, event: &NSEvent) {
            Self::input(self, "scrollWheel:", event);
        }

        #[unsafe(method(magnifyWithEvent:))]
        fn magnify_with_event(&self, event: &NSEvent) {
            Self::input(self, "magnifyWithEvent:", event);
        }

        #[unsafe(method(rotateWithEvent:))]
        fn rotate_with_event(&self, event: &NSEvent) {
            Self::input(self, "rotateWithEvent:", event);
        }

        #[unsafe(method(pressureChangeWithEvent:))]
        fn pressure_change_with_event(&self, event: &NSEvent) {
            Self::input(self, "pressureChangeWithEvent:", event);
        }

        #[unsafe(method(tabletPoint:))]
        fn tablet_point(&self, event: &NSEvent) {
            Self::input(self, "tabletPoint:", event);
        }

        #[unsafe(method(tabletProximity:))]
        fn tablet_proximity(&self, event: &NSEvent) {
            Self::input(self, "tabletProximity:", event);
        }

        #[unsafe(method(beginGestureWithEvent:))]
        fn begin_gesture_with_event(&self, event: &NSEvent) {
            Self::input(self, "beginGestureWithEvent:", event);
        }

        #[unsafe(method(endGestureWithEvent:))]
        fn end_gesture_with_event(&self, event: &NSEvent) {
            Self::input(self, "endGestureWithEvent:", event);
        }

        /// Report hover gained, then forward the pointer event.
        #[unsafe(method(mouseEntered:))]
        fn mouse_entered(&self, event: &NSEvent) {
            os_entry("mouseEntered:", (), AfterPanic::Answer(|()| ()), || {
                self.report_hover(true);
                self.deliver(event);
            });
        }

        /// Report hover lost, then forward the pointer event.
        #[unsafe(method(mouseExited:))]
        fn mouse_exited(&self, event: &NSEvent) {
            os_entry("mouseExited:", (), AfterPanic::Answer(|()| ()), || {
                self.report_hover(false);
                self.deliver(event);
            });
        }

        /// AppKit asks which cursor the view under the mouse shows: as the mouse comes to the
        /// view, and once a menu closed over it or a view under it came or went. `NSResponder`'s
        /// own answer is the arrow, in place of the one the page chose last.
        #[unsafe(method(cursorUpdate:))]
        fn cursor_update(&self, event: &NSEvent) {
            os_entry("cursorUpdate:", (), AfterPanic::Answer(|()| ()), || {
                self.show_cursor_at(event);
            });
        }
    }

    /// Drawing and appearance.
    impl FluiContentView {
        /// The layer AppKit backs the view with: a [`FluiMetalLayer`], which
        /// wgpu draws into directly (it takes a view's root layer that is a
        /// `CAMetalLayer`) and whose drawables report when they reached the
        /// screen.
        #[unsafe(method_id(makeBackingLayer))]
        fn make_backing_layer(&self) -> Retained<CALayer> {
            os_entry("makeBackingLayer", (), AfterPanic::Abort, || {
                let frames = Arc::clone(&self.ivars().frames);
                Retained::into_super(Retained::into_super(FluiMetalLayer::new(frames)))
            })
        }

        /// AppKit asks for content: the window's frame request.
        ///
        /// `request_redraw()` marks the view dirty via `setNeedsDisplay:`;
        /// AppKit then calls this method on the next display pass, which is
        /// where the per-window `WindowHandler::frame_requested` contract
        /// fires (the macOS analogue of the Win32 window's `WM_PAINT`). The
        /// frame runs inside this callback, so a redraw the frame asks for is
        /// asked for while AppKit is displaying this view — the one moment a
        /// `setNeedsDisplay:` is discarded; the display pass marks this thread
        /// for the duration, so the window defers only that case.
        #[unsafe(method(updateLayer))]
        fn update_layer(&self) {
            os_entry("updateLayer", (), AfterPanic::Answer(|()| ()), || {
                let _display_pass = super::display_pass::DisplayPassGuard::enter();
                self.present_with_transaction_while_resizing();
                let context = self.ivars();
                if let Some(delivery) = context.delivery.upgrade() {
                    tracing::trace!("FLUIContentView updateLayer: dispatching frame request");
                    let starts = LayerStart {
                        waits: self.waits_for_room(),
                        saves: context.low_power.is_some_and(LowPowerMode::is_on),
                    };
                    let now = Instant::now();
                    let request = (context.room).start_frame(&context.frames, starts, now);
                    let _runs_now = delivery.dispatch_frame(request);
                } else {
                    // The window's callbacks are gone (torn down, or the view
                    // outlived its window): why a frame that AppKit asked for
                    // produced no frame request, which is otherwise
                    // indistinguishable from AppKit never asking at all.
                    tracing::trace!(
                        "FLUIContentView updateLayer: no live delivery; frame request dropped"
                    );
                }
            });
        }

        /// AppKit re-resolved this view's appearance: the system theme
        /// flipped, or something that keeps it did.
        #[unsafe(method(viewDidChangeEffectiveAppearance))]
        fn view_did_change_effective_appearance(&self) {
            os_entry(
                "viewDidChangeEffectiveAppearance",
                (),
                AfterPanic::Answer(|()| ()),
                || {
                    // SAFETY: NSView's own (empty) implementation, sent to
                    // this view on the main thread AppKit messaged it on.
                    let () = unsafe { msg_send![super(self), viewDidChangeEffectiveAppearance] };
                    let appearance = effective_appearance(self.as_super());
                    let context = self.ivars();
                    if context.appearance.replace(appearance) != appearance
                        && let Some(delivery) = context.delivery.upgrade()
                    {
                        delivery.publish_state();
                    }
                },
            );
        }
    }


    // SAFETY: each method has the signature `NSDraggingDestination` declares for its selector.
    unsafe impl NSDraggingDestination for FluiContentView {
        #[unsafe(method(draggingEntered:))]
        fn dragging_entered(&self, drag: &ProtocolObject<dyn NSDraggingInfo>) -> NSDragOperation {
            self.drag_over("draggingEntered:", |drops, view| drops.entered(view, None, drag))
        }

        #[unsafe(method(draggingUpdated:))]
        fn dragging_updated(&self, drag: &ProtocolObject<dyn NSDraggingInfo>) -> NSDragOperation {
            self.drag_over("draggingUpdated:", |drops, view| drops.updated(view, None, drag))
        }

        #[unsafe(method(draggingExited:))]
        fn dragging_exited(&self, _drag: Option<&ProtocolObject<dyn NSDraggingInfo>>) {
            self.drag_left("draggingExited:");
        }

        #[unsafe(method(performDragOperation:))]
        fn perform_drag_operation(&self, drag: &ProtocolObject<dyn NSDraggingInfo>) -> bool {
            os_entry("performDragOperation:", (), AfterPanic::Answer(|()| false), || {
                self.with_drops(|drops, view| drops.performed(view, None, drag))
            })
        }

        /// The drag is over, wherever it was dropped.
        #[unsafe(method(draggingEnded:))]
        fn dragging_ended(&self, _drag: &ProtocolObject<dyn NSDraggingInfo>) {
            self.drag_left("draggingEnded:");
        }
    }

    // SAFETY: each method has the signature `NSTextInputClient` declares for
    // its selector. Conformance, not just the methods: AppKit's
    // `NSTextInputContext` asks `conformsToProtocol:` before it routes a key
    // event through the input method at all.
    unsafe impl NSTextInputClient for FluiContentView {
        /// The input method committed text.
        #[unsafe(method(insertText:replacementRange:))]
        fn insert_text(&self, string: &AnyObject, replacement_range: NSRange) {
            os_entry(
                "insertText:replacementRange:",
                replacement_range,
                AfterPanic::Answer(|_| ()),
                || {
                    let Some(text) = text_of(string) else {
                        tracing::trace!("insertText: carried no readable string; commit dropped");
                        return;
                    };
                    self.input_method_used_key();
                    self.ivars()
                        .text
                        .insert_text(text, utf16_range(replacement_range));
                },
            );
        }

        /// The composition changed. `selectedRange` is the selection within
        /// the marked text.
        #[unsafe(method(setMarkedText:selectedRange:replacementRange:))]
        fn set_marked_text(
            &self,
            string: &AnyObject,
            selected_range: NSRange,
            replacement_range: NSRange,
        ) {
            os_entry(
                "setMarkedText:selectedRange:replacementRange:",
                (selected_range, replacement_range),
                AfterPanic::Answer(|_| ()),
                || {
                    self.input_method_used_key();
                    let text = text_of(string).unwrap_or_default();
                    let selected = utf16_range(selected_range).unwrap_or_else(|| {
                        let end = Utf16Offset::new(text.encode_utf16().count());
                        Utf16Range::collapsed(end)
                    });
                    self.ivars().text.set_marked_text(
                        text,
                        selected,
                        utf16_range(replacement_range),
                    );
                },
            );
        }

        /// The composition ends, keeping its text.
        #[unsafe(method(unmarkText))]
        fn unmark_text(&self) {
            os_entry("unmarkText", (), AfterPanic::Answer(|()| ()), || {
                self.ivars().text.unmark_text();
            });
        }

        /// Is a composition in progress?
        #[unsafe(method(hasMarkedText))]
        fn has_marked_text(&self) -> bool {
            os_entry("hasMarkedText", (), AfterPanic::Answer(|()| false), || {
                self.ivars().text.marked_range().is_some()
            })
        }

        /// The composition's span in the field, `{NSNotFound, 0}` for none.
        #[unsafe(method(markedRange))]
        fn marked_range(&self) -> NSRange {
            os_entry("markedRange", (), AfterPanic::Answer(|()| not_found()), || {
                ns_range(self.ivars().text.marked_range())
            })
        }

        /// The field's selection, `{NSNotFound, 0}` when no field has focus
        /// or the field cannot be read now.
        #[unsafe(method(selectedRange))]
        fn selected_range(&self) -> NSRange {
            os_entry(
                "selectedRange",
                (),
                AfterPanic::Answer(|()| not_found()),
                || ns_range(self.ivars().text.selected_range()),
            )
        }

        /// Empty: the composing text is rendered by the framework's own
        /// client, not by AppKit's text system, so an attributed composition
        /// has nothing to describe.
        #[unsafe(method_id(validAttributesForMarkedText))]
        fn valid_attributes_for_marked_text(&self) -> Retained<NSArray<NSAttributedStringKey>> {
            os_entry(
                "validAttributesForMarkedText",
                (),
                AfterPanic::Abort,
                NSArray::new,
            )
        }

        /// The field's text of `range`, as far as the field reaches, with
        /// `actualRange` the range it covers; `nil` and `{NSNotFound, 0}`
        /// when it cannot be read (a password field, no focus, a range that
        /// splits a character).
        #[unsafe(method_id(attributedSubstringForProposedRange:actualRange:))]
        fn attributed_substring_for_proposed_range(
            &self,
            range: NSRange,
            actual_range: *mut NSRange,
        ) -> Option<Retained<NSAttributedString>> {
            os_entry(
                "attributedSubstringForProposedRange:actualRange:",
                range,
                AfterPanic::Answer(|_| None),
                || {
                    let read = utf16_range(range)
                        .and_then(|range| self.ivars().text.substring(range));
                    let Some((text, covered)) = read else {
                        // SAFETY: AppKit's own out-parameter for this call.
                        unsafe { write_actual_range(actual_range, not_found()) };
                        return None;
                    };
                    // SAFETY: as above.
                    unsafe { write_actual_range(actual_range, ns_range(Some(covered))) };
                    Some(NSAttributedString::from_nsstring(&NSString::from_str(&text)))
                },
            )
        }

        /// Where to place candidates: the rectangle of `range` (the
        /// composition, else the selection, when it is `NSNotFound`),
        /// converted to screen coordinates. The Y axis is flipped on the way:
        /// the field's coordinates have their origin at the top-left,
        /// AppKit's at the bottom-left, and without the flip the candidate
        /// window would sit mirrored about the view's vertical centre. A view
        /// with no window (mid-teardown) has no screen rectangle to answer
        /// with.
        #[unsafe(method(firstRectForCharacterRange:actualRange:))]
        fn first_rect_for_character_range(
            &self,
            range: NSRange,
            actual_range: *mut NSRange,
        ) -> NSRect {
            os_entry(
                "firstRectForCharacterRange:actualRange:",
                range,
                AfterPanic::Answer(|_| zero_rect()),
                || {
                    // SAFETY: AppKit's own out-parameter for this call.
                    unsafe { write_actual_range(actual_range, not_found()) };
                    let Some((area, covered)) = self.ivars().text.first_rect(utf16_range(range))
                    else {
                        return zero_rect();
                    };
                    let Some(window) = self.window() else {
                        return zero_rect();
                    };
                    let height = self.bounds().size.height;
                    let view_rect = NSRect::new(
                        NSPoint::new(area.origin.x, height - (area.origin.y + area.size.height)),
                        NSSize::new(area.size.width, area.size.height),
                    );
                    let window_rect = self.convertRect_toView(view_rect, None);
                    // SAFETY: as above.
                    unsafe { write_actual_range(actual_range, ns_range(Some(covered))) };
                    window.convertRectToScreen(window_rect)
                },
            )
        }

        /// The field's character boundary nearest `point`, a screen point;
        /// `NSNotFound` when no field has focus or the view has no window.
        #[unsafe(method(characterIndexForPoint:))]
        fn character_index_for_point(&self, point: NSPoint) -> NSUInteger {
            os_entry(
                "characterIndexForPoint:",
                (point.x, point.y),
                AfterPanic::Answer(|_| NSNotFound as NSUInteger),
                || {
                    let Some(window) = self.window() else {
                        return NSNotFound as NSUInteger;
                    };
                    let in_window = window.convertPointFromScreen(point);
                    let in_view = self.convertPoint_fromView(in_window, None);
                    let at = Point::new(in_view.x, self.bounds().size.height - in_view.y);
                    self.ivars()
                        .text
                        .character_index(at)
                        .map_or(NSNotFound as NSUInteger, |index| index.get() as NSUInteger)
                },
            )
        }

        /// A key the input method declined goes back to the input, exactly
        /// the path it would have taken without a composing text input, and
        /// once, however many commands the method binds to it. Outside an
        /// `interpretKeyEvents:` call there is no key press to convert, so the
        /// command is dropped rather than invented.
        #[unsafe(method(doCommandBySelector:))]
        fn do_command_by_selector(&self, _command: Sel) {
            os_entry("doCommandBySelector:", (), AfterPanic::Answer(|()| ()), || {
                let Some(press) = self.ivars().keys.press() else {
                    tracing::trace!(
                        "doCommandBySelector: outside a pending key press; command dropped"
                    );
                    return;
                };
                if press.was_given() {
                    return;
                }
                let event = &press.event.0;
                if crate::input::apple::keys::ends_marked_text(
                    crate::input::apple::macos::keyboard::physical_key(event),
                    press.composing,
                ) {
                    tracing::trace!(
                        "doCommandBySelector: Enter ended a dead-key composition; key press dropped"
                    );
                    return;
                }
                self.deliver(event);
            });
        }
    }
);

impl std::fmt::Debug for FluiContentView {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FluiContentView").finish_non_exhaustive()
    }
}

impl FluiContentView {
    /// The view as the parts it dispatches to reach it.
    pub(crate) fn content(&self) -> ContentView<'_> {
        ContentView { view: self }
    }

    /// The last event of the held press `press`, which AppKit starts a drag from.
    pub(crate) fn press_event(&self, press: Option<PressId>) -> Option<Retained<NSEvent>> {
        self.ivars().input.press_event(press)
    }

    /// What starts the drags of this view's window.
    pub(crate) fn drag_source(this: &Retained<Self>) -> Rc<dyn PlatformDragSource> {
        Rc::clone(&this.ivars().drops).drag_source(ViewWeak::from_retained(this))
    }

    /// AppKit took the held press for a drag.
    pub(crate) fn press_taken(&self) {
        self.ivars().input.press_taken(&self.content());
    }

    /// Ask the drops of a drag over this view or a popup of its window.
    pub(super) fn with_drops<R>(
        &self,
        ask: impl FnOnce(&dyn ViewDrops, &ContentView<'_>) -> R,
    ) -> R {
        ask(&*self.ivars().drops, &self.content())
    }

    fn drag_over(
        &self,
        selector: &'static str,
        ask: impl FnOnce(&dyn ViewDrops, &ContentView<'_>) -> NSDragOperation,
    ) -> NSDragOperation {
        os_entry(
            selector,
            (),
            AfterPanic::Answer(|()| NSDragOperation::None),
            || self.with_drops(ask),
        )
    }

    fn drag_left(&self, selector: &'static str) {
        os_entry(selector, (), AfterPanic::Answer(|()| ()), || {
            self.with_drops(|drops, view| drops.left(view, None));
        });
    }

    /// An input event AppKit sent as `selector`, delivered to the input
    /// inside the panic boundary.
    fn input(&self, selector: &'static str, event: &NSEvent) {
        os_entry(selector, (), AfterPanic::Answer(|()| ()), || {
            self.deliver(event);
        });
    }

    /// The input converts `event` and dispatches what it carries.
    fn deliver(&self, event: &NSEvent) {
        self.ivars().input.event(&self.content(), event);
    }

    /// `event` reached the view of `popup`, a popup of this view's window.
    pub(super) fn popup_input(&self, popup: OnPopup, event: &NSEvent) {
        self.ivars()
            .input
            .popup_event(&self.content(), popup, event);
    }

    /// The popup `id` of this view's window leaves the screen.
    pub(crate) fn popup_closed(&self, id: PopupId) {
        // Two deliveries: a panic on the first keeps no drag over a popup that is gone.
        let mut failure = FirstPanic::new();
        failure.contain(|| self.ivars().input.popup_closed(&self.content(), id));
        failure.contain(|| self.with_drops(|drops, view| drops.left(view, Some(id))));
        failure.resume();
    }

    /// Give a key press to the content: the input method while a field has
    /// focus, the input otherwise.
    ///
    /// The gate's default is the load-bearing part: until a presentation
    /// focuses a field, every press goes straight to the input. Only while
    /// one has focus does the press take AppKit's input method, through
    /// `interpretKeyEvents:`, which comes back into the view's
    /// `NSTextInputClient` methods (`setMarkedText:` while composing,
    /// `insertText:` on commit); a press delivered to both routes would reach
    /// the field twice. `doCommandBySelector:` is the way back for the keys
    /// the input method declines.
    fn give_key(&self, event: &NSEvent) {
        if self.ivars().text.takes_key_presses() {
            self.interpretKeyEvents(&NSArray::from_slice(&[event]));
        } else {
            self.deliver(event);
        }
    }

    /// The input method changed the text for the key it has, if it has one.
    fn input_method_used_key(&self) {
        if let Some(press) = self.ivars().keys.press() {
            press.used();
        }
    }

    /// `performKeyEquivalent:`: the content of the key window hears the key first,
    /// then the menu bar.
    fn answer_key_equivalent(&self, event: &NSEvent) -> bool {
        if event.r#type() != NSEventType::KeyDown || !self.has_the_keys() {
            // SAFETY: `NSView`'s own method, with the event it was asked with.
            return unsafe { msg_send![super(self), performKeyEquivalent: event] };
        }
        let current = NSApplication::sharedApplication(self.mtm())
            .currentEvent()
            .map(KeyDown);
        let kind = KeyKind::of(
            event
                .modifierFlags()
                .contains(NSEventModifierFlags::Function),
            &event
                .charactersIgnoringModifiers()
                .map_or_default(|text| text.to_string()),
        );
        let composing = self.ivars().text.marked_range().is_some();
        self.ivars().keys.key_equivalent(
            KeyEquivalent {
                event: KeyDown(event.retain()),
                kind,
                repeats: event.isARepeat(),
                composing,
            },
            current.as_ref(),
            || self.give_key(event),
            // A handler that closed its window or gave the keyboard to another says that
            // it left the key: Close would close the other one too.
            |event| !self.has_the_keys() || self.offer_to_menu_bar(event),
        )
    }

    /// Whether the keyboard is this view's: it is the first responder of the key
    /// window. AppKit asks other views and the main window as well.
    fn has_the_keys(&self) -> bool {
        self.window().is_some_and(|window| {
            window.isKeyWindow()
                && window.firstResponder().is_some_and(|first| {
                    std::ptr::addr_eq(Retained::as_ptr(&first), std::ptr::from_ref(self))
                })
        })
    }

    /// Whether the menu bar is offered a key that this view's content left or hears next.
    pub(crate) fn offers_the_handlers_key(&self) -> bool {
        self.ivars().keys.offers_the_handlers_key()
    }

    /// Whether an entry of the menu bar took the key.
    fn offer_to_menu_bar(&self, event: &KeyDown) -> bool {
        NSApplication::sharedApplication(self.mtm())
            .mainMenu()
            .is_some_and(|bar| bar.performKeyEquivalent(&event.0))
    }

    /// Offer the menu bar a key the handler left after the question about it was
    /// answered. Another window may be the key one by now, which Close would close.
    fn offer_late(&self, press: &Press<KeyDown>) {
        if self.has_the_keys() {
            self.ivars()
                .keys
                .offer_late(press, |event| self.offer_to_menu_bar(event));
        }
    }

    /// An entry of the Edit menu was chosen: its key is pressed. Not for the main
    /// window behind a key panel, which AppKit asks next.
    fn edit(&self, entry: EditEntry) {
        os_entry(entry.selector(), (), AfterPanic::Answer(|()| ()), || {
            if self.has_the_keys() && self.ivars().keys.may_press(&entry.chord()) {
                self.ivars().input.press_entry(&self.content(), entry);
            }
        });
    }

    /// Whether the entry of a menu that sends `action` to this view is enabled.
    fn enables(&self, action: Sel) -> bool {
        let Some(entry) = action.name().to_str().ok().and_then(EditEntry::of) else {
            return true;
        };
        self.has_the_keys()
            && entry
                .command()
                .and_then(|command| self.ivars().text.edit_command_enabled(command))
                .unwrap_or(true)
    }

    /// Dispatch a hover status change through the window's callbacks.
    fn report_hover(&self, is_hovered: bool) {
        if let Some(delivery) = self.ivars().delivery.upgrade() {
            delivery.report_hover(is_hovered);
        }
    }

    /// Whether the mouse at `at`, a point of this view's, is over a part of a native view.
    fn is_over_a_native_view(&self, at: NSPoint) -> bool {
        let at = Point::new(at.x, self.bounds().size.height - at.y);
        self.ivars().input.is_over_a_native_view(at)
    }

    /// Show the page's cursor again for `event`, a `cursorUpdate:`, unless the mouse is over a native
    /// view, which shows its own.
    fn show_cursor_at(&self, event: &NSEvent) {
        if !self.is_over_a_native_view(self.convertPoint_fromView(event.locationInWindow(), None)) {
            self.content().show_cursor_again();
        }
    }

    /// The view's backing layer, a [`FluiMetalLayer`] (`makeBackingLayer`).
    fn backing_layer(&self) -> Option<Retained<AnyObject>> {
        // SAFETY: `layer` takes no argument and answers the view's backing
        // layer or nil.
        unsafe { msg_send![self, layer] }
    }

    /// Whether the window's frames wait for room in its layer: not those of a window that is
    /// not seen, which present nothing, nor of one whose edge the user drags, which are drawn
    /// in the pass that lays each size out ([`FrameRoom::hold`]).
    fn waits_for_room(&self) -> bool {
        (self.ivars().seen)() && !self.inLiveResize()
    }

    /// Through a live resize the layer presents inside the Core Animation
    /// transaction that carries the new window frame, so the edge never
    /// shows a stretched old frame or a strip of background; otherwise it
    /// presents as soon as Metal is done.
    ///
    /// The frame renders on this thread, inside this display pass (the raster
    /// lane is inline on macOS), and wgpu reads the flag when it takes the
    /// drawable: with it set, it waits until the command buffer is scheduled
    /// and presents the drawable in the current transaction. That wait holds
    /// the main thread, which is why the flag is set only while the user
    /// drags an edge.
    fn present_with_transaction_while_resizing(&self) {
        self.present_with_transaction(self.inLiveResize());
    }

    fn present_with_transaction(&self, does: bool) {
        if let Some(layer) = self
            .backing_layer()
            .and_then(|layer| layer.downcast::<FluiMetalLayer>().ok())
        {
            layer.setPresentsWithTransaction(does);
        }
    }
}

/// A key's `NSEvent`, equal to itself alone: two keys AppKit makes can have one
/// timestamp.
#[derive(Clone, Debug)]
struct KeyDown(Retained<NSEvent>);

impl PartialEq for KeyDown {
    fn eq(&self, other: &Self) -> bool {
        std::ptr::eq(Retained::as_ptr(&self.0), Retained::as_ptr(&other.0))
    }
}

/// Create the content view of a window whose callbacks are `delivery` and
/// which is on the screen while `seen` says so, telling `pressed_outside` of a press that no part of
/// the application hears, with
/// the parts `hooks` make, on the main thread `main` proves: it becomes the
/// window's content view and first responder, and receives its keyboard,
/// mouse and scroll events. The caller owns the view; dropping the last
/// reference frees it, and its context with it.
pub(crate) fn create(
    frame: NSRect,
    delivery: Weak<WindowDelivery>,
    seen: impl Fn() -> bool + 'static,
    pressed_outside: impl Fn() + 'static,
    hooks: ViewHooks,
    main: MainThreadMarker,
) -> Retained<FluiContentView> {
    let frames = LayerFrames::default();
    if let Some(delivery) = delivery.upgrade() {
        frames.report_to(delivery.presentation_reports());
    }
    let context = ViewContext {
        delivery,
        seen: Box::new(seen),
        pressed_outside: Box::new(pressed_outside),
        frames: Arc::new(frames),
        room: FrameRoom::default(),
        cursor: RefCell::default(),
        shows_what_is_under: Cell::new(false),
        low_power: LowPowerMode::of_this_system(),
        input: (hooks.input)(),
        text: (hooks.text)(),
        drops: hooks.drops,
        keys: KeyRoute::default(),
        // Read from the view once it exists, below.
        appearance: Cell::new(Brightness::Light),
    };
    let this = FluiContentView::alloc(main).set_ivars(ContainedIvars::new(context));
    // SAFETY: `initWithFrame:` is `NSView`'s designated initializer, sent once
    // to the instance just allocated with its ivars set.
    let view: Retained<FluiContentView> = unsafe { msg_send![super(this), initWithFrame: frame] };
    view.ivars()
        .appearance
        .set(effective_appearance(view.as_super()));
    view.ivars()
        .text
        .bind(Retained::as_ptr(&view).cast_mut().cast());
    // Layer-backed from the start, so the view's `FluiMetalLayer` is there
    // before a renderer builds a surface on the view, and it reports to this
    // window. A view that makes its own backing layer is not redrawn unless it
    // says when: on `setNeedsDisplay:` and through a live resize
    // (`NSViewLayerContentsRedrawDuringViewResize`), as a `drawRect:` view is.
    view.setWantsLayer(true);
    view.setLayerContentsRedrawPolicy(NSViewLayerContentsRedrawPolicy::DuringViewResize);
    // A drawable of another size than the layer (a frame not drawn in time
    // for a step of a live resize) keeps its own size at the view's top-left
    // corner, clipped or with a strip beside it, where AppKit's default
    // stretches it to the layer and the next frame snaps it back. The
    // placement is AppKit's name for the backing layer's `contentsGravity`,
    // which it owns on a layer-backed view. Contents that are not stretched
    // are laid out by the layer's `contentsScale`, which the window keeps at
    // its backing scale (`set_layer_contents_scale`).
    view.setLayerContentsPlacement(NSViewLayerContentsPlacement::TopLeft);
    view.ivars().drops.register(&view);
    view
}

/// Run `body` with the content view `view`, a view reached through a raw
/// handle (a feature's [`ContentViewRef`](super::super::macos::ContentViewRef));
/// `None` for anything that is not a view this class built, so a caller needs
/// no check of its own. The view is handed to `body` rather than returned, so
/// the borrow cannot outlive the call that established the view was alive.
///
/// # Safety
///
/// `view` must be null or a live `NSView*`, on the main thread.
pub(crate) unsafe fn with_content_view<R>(
    view: *mut AnyObject,
    body: impl FnOnce(&ContentView<'_>) -> R,
) -> Option<R> {
    // SAFETY: per the function contract `view` is null or a live object.
    let view = unsafe { view.as_ref() }?;
    view.downcast_ref::<FluiContentView>()
        .map(|view| body(&view.content()))
}

/// Hand the input of `view` the window's input regions in its logical
/// coordinates, at the window's `scale`.
pub(crate) fn set_input_regions(
    view: &FluiContentView,
    regions: &[flui_platform::input::regions::InputRegion],
    scale: flui_foundation::geometry::DevicePixelRatio,
) {
    let input = &view.ivars().input;
    input.set_input_regions(regions, scale);
    // What came over the native view the mouse rests in takes its cursor back at once: the mouse
    // may not move for long.
    if input.is_in_a_native_view()
        && let Some(window) = view.window()
        && let at = view.convertPoint_fromView(window.mouseLocationOutsideOfEventStream(), None)
        && !view.is_over_a_native_view(at)
        && input.left_the_native_view()
    {
        view.content().show_cursor_again();
    }
}

/// Tell the input of `view` whether its window holds the pointer locked.
pub(crate) fn set_pointer_locked(view: &FluiContentView, locked: bool) {
    view.ivars().input.set_pointer_locked(locked);
}

/// Has the frame that is drawn now presented in the Core Animation transaction of its display pass,
/// with whatever else that pass moves. The next pass is as every one again.
pub(crate) fn present_with_transaction(view: &FluiContentView) {
    view.present_with_transaction(true);
}

/// Show `cursor` over `view`, and again each time AppKit asks (`cursorUpdate:`) and each time the
/// mouse comes back to it from a native view,
/// which shows its own.
pub(crate) fn show_cursor(view: &FluiContentView, cursor: &NSCursor) {
    let context = view.ivars();
    let replaced = context.cursor.replace(Some(cursor.retain()));
    if !context.input.is_in_a_native_view() {
        cursor.set();
    }
    drop(replaced);
}

/// From now on frames of `view` may show what stands under it, a native view or a backdrop, and AppKit does not count on its
/// covering that.
pub(crate) fn let_what_is_under_show(view: &FluiContentView) {
    view.ivars().shows_what_is_under.set(true);
}

/// The frames of the window of `view`.
pub(crate) fn frames(view: &FluiContentView) -> &Arc<LayerFrames> {
    &view.ivars().frames
}

/// What holds back the frame asked of the window of `view`, at `now`; `None` with none asked
/// for.
pub(crate) fn frame_hold(view: &FluiContentView, now: Instant) -> Option<FrameHold> {
    let context = view.ivars();
    (context.room).hold(&context.frames, view.waits_for_room(), now)
}

/// Lay the contents of `view`'s layer out at `scale`, the scale its window's
/// drawables are sized by: device pixels per point.
///
/// The layer places its contents at their own size (`create`), which is the
/// drawable's pixels over this scale; at another scale a frame would show
/// larger or smaller than the view. The window calls this when it is made and
/// whenever its backing scale changes; wgpu sizes the drawable and leaves the
/// scale of a view's own layer alone.
pub(crate) fn set_layer_contents_scale(
    view: &FluiContentView,
    scale: flui_foundation::geometry::DevicePixelRatio,
) {
    if let Some(layer) = view
        .backing_layer()
        .and_then(|layer| layer.downcast::<FluiMetalLayer>().ok())
    {
        layer.setContentsScale(scale.get());
    }
}

/// The light/dark half of `object`'s effective appearance: the system theme,
/// unless the app or a window overrides it.
pub(crate) fn effective_appearance(
    object: &(impl NSAppearanceCustomization + objc2::Message),
) -> Brightness {
    // SAFETY: AppKit exports both names as constant strings that live for the
    // process; reading the extern statics only copies those references.
    let (aqua, dark) = unsafe { (NSAppearanceNameAqua, NSAppearanceNameDarkAqua) };
    let names = NSArray::from_slice(&[aqua, dark]);
    match object
        .effectiveAppearance()
        .bestMatchFromAppearancesWithNames(&names)
    {
        Some(name) if &*name == dark => Brightness::Dark,
        _ => Brightness::Light,
    }
}

/// Whether `event` is a button press, of any button: the events `acceptsFirstMouse:` is asked
/// about, and the only ones whose `eventNumber` AppKit defines.
pub(crate) fn is_press(event: &NSEvent) -> bool {
    matches!(
        event.r#type(),
        NSEventType::LeftMouseDown | NSEventType::RightMouseDown | NSEventType::OtherMouseDown
    )
}

/// Have AppKit deliver mouse-moved, entered, exited and cursor events to `view` while
/// its window is key. The view retains the tracking area for its life.
pub(crate) fn enable_mouse_tracking(view: &NSView) {
    let active = NSTrackingAreaOptions::ActiveInKeyWindow | NSTrackingAreaOptions::CursorUpdate;
    track_the_mouse(view, active);
}

/// Have AppKit deliver the mouse's moves over `view`, and its coming and going, while `active`
/// says so. The view retains the tracking area for its life.
pub(super) fn track_the_mouse(view: &NSView, active: NSTrackingAreaOptions) {
    let options = NSTrackingAreaOptions::MouseMoved
        | active
        | NSTrackingAreaOptions::MouseEnteredAndExited
        | NSTrackingAreaOptions::InVisibleRect;
    // SAFETY: the owner is the view the area is added to, which outlives it,
    // and no user info is passed.
    let area = unsafe {
        NSTrackingArea::initWithRect_options_owner_userInfo(
            <NSTrackingArea as objc2::AnyThread>::alloc(),
            view.bounds(),
            options,
            Some(view),
            None,
        )
    };
    view.addTrackingArea(&area);
    tracing::debug!("Enabled mouse tracking for view");
}

// ============================================================================
// NSTextInputClient arguments and answers
// ============================================================================

/// The `string` argument of `insertText:replacementRange:` and
/// `setMarkedText:…` as Rust text. AppKit documents it as an `NSString`, but
/// an `NSAttributedString` arrives on the same path; anything else carries no
/// text.
fn text_of(string: &AnyObject) -> Option<String> {
    if let Some(attributed) = string.downcast_ref::<NSAttributedString>() {
        Some(attributed.string().to_string())
    } else {
        string.downcast_ref::<NSString>().map(NSString::to_string)
    }
}

/// The range AppKit is answered with for "nothing there".
fn not_found() -> NSRange {
    NSRange::new(NSNotFound as usize, 0)
}

/// The empty rect AppKit is answered with when no cursor area has been set.
fn zero_rect() -> NSRect {
    NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(0.0, 0.0))
}

/// Write `range` through an `actualRange:` out-parameter.
///
/// # Safety
///
/// Either null — AppKit may pass a null `actualRange:` — or a valid, writable
/// `NSRange*` for the duration of the call, as AppKit documents.
unsafe fn write_actual_range(actual_range: *mut NSRange, range: NSRange) {
    // SAFETY: per this function's contract.
    if let Some(slot) = unsafe { actual_range.as_mut() } {
        *slot = range;
    }
}

/// `range` as a span of the document; `None` for `NSNotFound` or a range
/// whose end overflows.
fn utf16_range(range: NSRange) -> Option<Utf16Range> {
    if range.location == NSNotFound as usize {
        return None;
    }
    let end = range.location.checked_add(range.length)?;
    Utf16Range::try_new(Utf16Offset::new(range.location), Utf16Offset::new(end))
}

/// `range` as AppKit's, `{NSNotFound, 0}` for none.
fn ns_range(range: Option<Utf16Range>) -> NSRange {
    range.map_or_else(not_found, |range| {
        NSRange::new(range.start().get(), range.len())
    })
}
