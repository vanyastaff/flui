//! The native views of an AppKit window (ADR-0577 §4): views of AppKit's that stand under the one
//! FLUI draws on, in the window's root, and show through the holes its frames leave.
//!
//! A frame that moves one is presented inside the Core Animation transaction that moves the view
//! ([`MacOSWindow::native_views_of_frame`]), so the hole and the view reach the screen together.

// Key-value observing is reached through Objective-C messages, which have no safe wrapper; every
// `unsafe` block states the invariant it relies on.
#![expect(
    unsafe_code,
    reason = "key-value observing is reached through Objective-C messages, which have no safe wrapper"
)]

use std::cell::{Cell, OnceCell, RefCell};
use std::ffi::c_void;
use std::sync::Arc;

use flui_foundation::NativeViewId;
use flui_foundation::geometry::Size;
use flui_foundation::panic::FirstPanic;
use flui_platform::native_view::{
    FocusSide, NativeContainer, NativeViewCommand, NativeViewError, NativeViewEvent,
    NativeViewHost, NativeViewLayer, NativeViewPlacement, NativeViewPlaces, NativeViewTransforms,
    NativeViews, NativeViewsOfFrame,
};
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{MainThreadMarker, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::{NSColor, NSView, NSWindow};
use objc2_foundation::{
    NSKeyValueObservingOptions, NSObject, NSObjectNSKeyValueObserverRegistration as _,
    NSObjectProtocol, NSString, ns_string,
};

use super::{FluiWindow, MacOSWindow};
use crate::owner::apple::macos::content_view;
use crate::owner::apple::macos::native_views::{FluiNativeViews, ViewBox};
use crate::owner::panic_boundary::{AfterPanic, os_entry};
use crate::owner::signal::WindowWake;
use crate::window::apple::geometry::native_view::UprightPlace;

/// What a window holds of its native views.
pub(super) struct WindowViews {
    places: Arc<NativeViewPlaces>,
    views: NativeViews<ViewBox>,
    /// Under FLUI's view in the window's root, from the first view on.
    holder: OnceCell<Retained<FluiNativeViews>>,
    /// Asks for [`MacOSWindow::follow_native_views`] at the owner's next turn; set as the window
    /// is shown.
    wake: OnceCell<WindowWake>,
    /// How many views the frame placed so far.
    placed: Cell<u32>,
    /// The boxes are to be put in another order.
    is_out_of_order: Cell<bool>,
    /// From the first view until the window closes.
    keyboard: RefCell<Option<KeyboardWatch>>,
    /// What the window's frames clear to, once one told it.
    color: RefCell<Option<Retained<NSColor>>>,
}

impl Default for WindowViews {
    fn default() -> Self {
        // AppKit gives a view no transform but the scale of its bounds.
        let layer = NativeViewLayer::new(NativeViewTransforms::Upright);
        let places = Arc::new(NativeViewPlaces::new(layer));
        Self {
            views: NativeViews::new(Arc::clone(&places)),
            places,
            holder: OnceCell::new(),
            wake: OnceCell::new(),
            placed: Cell::new(0),
            is_out_of_order: Cell::new(false),
            keyboard: RefCell::new(None),
            color: RefCell::new(None),
        }
    }
}

impl WindowViews {
    /// Where a view has nothing yet it shows `color` from now on.
    pub(super) fn set_uncovered_color(&self, color: Retained<NSColor>) {
        self.views.each_container(|held| held.back_with(&color));
        self.color.replace(Some(color));
    }
}

/// The key-value observation of a window's first responder, removed when dropped: a view may lose
/// the keyboard, or take it, by no call of the window's that FLUI could answer in AppKit's place.
struct KeyboardWatch {
    window: Retained<NSWindow>,
    observer: Retained<KeyboardObserver>,
}

impl KeyboardWatch {
    fn of(window: Retained<NSWindow>, main: MainThreadMarker) -> Self {
        let observer = KeyboardObserver::alloc(main).set_ivars(());
        // SAFETY: `init` is `NSObject`'s designated initializer, sent once to the instance just
        // allocated.
        let observer: Retained<KeyboardObserver> = unsafe { msg_send![super(observer), init] };
        // SAFETY: `observer` implements `observeValueForKeyPath:ofObject:change:context:` and is
        // removed before it is released (`Drop`), and the window lives as long, held here. The
        // context is null: the observer has no other observation.
        unsafe {
            window.addObserver_forKeyPath_options_context(
                &observer,
                ns_string!("firstResponder"),
                NSKeyValueObservingOptions::empty(),
                std::ptr::null_mut(),
            );
        }
        Self { window, observer }
    }
}

impl Drop for KeyboardWatch {
    fn drop(&mut self) {
        // SAFETY: `of` added the observer for this key path, and this drop removes it once.
        unsafe {
            (self.window).removeObserver_forKeyPath(&self.observer, ns_string!("firstResponder"));
        }
    }
}

define_class!(
    // SAFETY: `NSObject` has no subclassing requirements, and the class adds no ivars.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "FLUIKeyboardObserver"]
    #[ivars = ()]
    /// Tells a window that its first responder changes. AppKit may go through several on the way
    /// to the one it comes to, and runs code of the views' in between, so the window looks at its
    /// owner's next turn.
    struct KeyboardObserver;

    // SAFETY: `NSObjectProtocol` has no requirements of its own.
    unsafe impl NSObjectProtocol for KeyboardObserver {}

    impl KeyboardObserver {
        #[unsafe(method(observeValueForKeyPath:ofObject:change:context:))]
        fn observe_value(
            &self,
            _key_path: Option<&NSString>,
            window: Option<&AnyObject>,
            _change: Option<&AnyObject>,
            _context: *mut c_void,
        ) {
            os_entry("observeValueForKeyPath: firstResponder", (), AfterPanic::Answer(|()| ()), || {
                if let Some(window) = window.and_then(|window| window.downcast_ref::<FluiWindow>()) {
                    window.tell_of_the_keyboard();
                }
            });
        }
    }
);

impl WindowViews {
    /// Where its surface answers the renderer from.
    pub(super) fn places(&self) -> Arc<NativeViewPlaces> {
        Arc::clone(&self.places)
    }

    /// Has the views followed in turns of the owner that `wake` asks for.
    pub(super) fn follow_through(&self, wake: WindowWake) {
        let is_first = self.wake.set(wake).is_ok();
        debug_assert!(is_first, "BUG: a window opens once");
    }
}

impl MacOSWindow {
    pub(super) fn ask_native_view(&self, command: NativeViewCommand) {
        self.native_views.views.ask(self, command);
    }

    /// The owner's turn a view asked for. The first panic of a source's code resumes at its end.
    pub(super) fn follow_native_views(&self) {
        let first = self.ns_window.firstResponder();
        if first.is_some_and(|first| std::ptr::addr_eq(&raw const *first, self.ns_window())) {
            // A view lost the keyboard to nobody, so the page has it.
            let _ = self.ns_window.makeFirstResponder(Some(&self.view));
        }
        self.see_the_keyboard();
        let mut failure = FirstPanic::new();
        self.native_views.views.follow(self, &mut failure);
        failure.resume();
    }

    /// Something of the window changed: a view that goes waits for no frame of a window that
    /// shows none.
    pub(super) fn native_views_follow(&self) {
        if self.native_views.places.layer().is_some() && !self.is_on_screen() {
            self.waker()();
        }
    }

    /// The window closes, and its views before its surface.
    pub(super) fn close_native_views(&self, failure: &mut FirstPanic) {
        self.native_views.keyboard.take();
        self.native_views.views.close(self, failure);
    }

    /// Whether the keyboard is in `held`.
    fn has_the_keyboard(&self, held: &ViewBox) -> bool {
        held.holds(self.ns_window.firstResponder().as_deref())
    }

    /// The first responder may be another at the owner's next turn.
    pub(super) fn keyboard_moves(&self) {
        if self.native_views.places.layer().is_some() {
            self.waker()();
        }
    }

    /// Takes in where the keyboard is.
    fn see_the_keyboard(&self) {
        let first = self.ns_window.firstResponder();
        self.native_views.views.keyboard_moved(self, |held| {
            let is_in = held.holds(first.as_deref());
            held.guard(is_in);
            is_in
        });
        let Some(first) = first else { return };
        for (end, side) in [FocusSide::Start, FocusSide::End].into_iter().enumerate() {
            let is_guard = |held: &ViewBox| held.is_guard(end, &first);
            self.native_views.views.left(self, is_guard, side);
        }
    }

    /// Answers [`SurfaceTarget::native_views_of_frame`](flui_platform::SurfaceTarget), before the
    /// frame takes its drawable.
    pub(super) fn native_views_of_frame(&self, frame: NativeViewsOfFrame<'_>) {
        self.native_views.places.announce(frame);
        if self.native_views.places.is_moving() {
            content_view::present_with_transaction(&self.view);
        }
    }

    /// Answers [`SurfaceTarget::native_views_settled`](flui_platform::SurfaceTarget), in the
    /// transaction the frame was presented in.
    pub(super) fn native_views_settled(&self, presented: bool) {
        let held = &self.native_views;
        held.placed.set(0);
        held.views.frame_settled(self, presented);
        if held.is_out_of_order.replace(false)
            && let Some(holder) = held.holder.get()
        {
            holder.put_in_order();
        }
    }
}

impl NativeViewHost for MacOSWindow {
    type Container = ViewBox;

    fn open_container(
        &self,
        _view: NativeViewId,
        size: Size<f64>,
    ) -> Result<ViewBox, NativeViewError> {
        let holder = self.native_views.holder.get_or_init(|| {
            let watch = KeyboardWatch::of(Retained::clone(&self.ns_window), self.main);
            self.native_views.keyboard.replace(Some(watch));
            FluiNativeViews::under(&self.view, &self.root)
        });
        content_view::let_what_is_under_show(&self.view);
        let told = self.native_views.color.borrow().clone();
        let color = told.unwrap_or_else(|| self.ns_window.backgroundColor());
        Ok(ViewBox::hidden_in(holder, size, &color))
    }

    fn native(&self, held: &ViewBox) -> NativeContainer {
        NativeContainer::new(held.container())
    }

    fn place(&self, held: &ViewBox, place: Option<&NativeViewPlacement>) {
        let Some(place) = place else {
            held.hide(self.has_the_keyboard(held));
            return;
        };
        let over = self.native_views.placed.get();
        self.native_views.placed.set(over.saturating_add(1));
        let stands = UprightPlace::of(place, self.state.borrow().scale_factor);
        if held.stand(&stands, place.size, over) {
            self.native_views.is_out_of_order.set(true);
        }
    }

    fn show_to_readers(&self, held: &ViewBox, does: bool) {
        held.show_to_readers(does);
    }

    fn close_container(&self, held: ViewBox) {
        self.take_keyboard(&held);
        held.take_out();
    }

    fn take_keyboard(&self, held: &ViewBox) -> bool {
        let was_there = self.has_the_keyboard(held);
        if was_there && !self.ns_window.makeFirstResponder(Some(&self.view)) {
            // The view would rather finish its edit, and is asked no more.
            // SAFETY: a plain message, whose object may be nil: whoever edits stops.
            unsafe { self.ns_window.endEditingFor(None) };
            let _ = self.ns_window.makeFirstResponder(Some(&self.view));
        }
        was_there
    }

    fn look_for_keyboard(&self) {
        self.keyboard_moves();
    }

    fn scale(&self) -> f64 {
        self.state.borrow().scale_factor.get()
    }

    fn is_on_screen(&self) -> bool {
        self.snapshot.presents_frames()
    }

    fn report(&self, view: NativeViewId, event: NativeViewEvent) {
        self.delivery.dispatch_native_view(view, event);
    }

    fn waker(&self) -> WindowWake {
        (self.native_views.wake.get()).map_or_else(|| Arc::new(|| {}) as _, Arc::clone)
    }
}

/// What the extensions of a window call its root by.
impl MacOSWindow {
    /// The view that holds FLUI's, the native ones under it and a material under those: the
    /// window's content view, or what glass holds.
    pub(super) fn root(&self) -> &NSView {
        &self.root
    }
}
