//! The panel and the view of a popup (ADR-0536 §5, §6, §11): `FLUIPopupPanel`, which never becomes
//! key, and `FLUIPopupView`, whose input and accessibility are those of its window's content view.
//!
//! The page of a popup is part of its window's tree, so the view keeps no state of its own but
//! where the page is on it.

// AppKit's classes are reached through Objective-C messages, which have no safe wrapper; every
// `unsafe` block states the invariant it relies on.
#![expect(
    unsafe_code,
    reason = "AppKit's classes are reached through Objective-C messages, which have no safe wrapper"
)]

use std::cell::Cell;
use std::sync::Arc;

use flui_foundation::PopupId;
use flui_foundation::geometry::{Bounds, DevicePixelRatio, Point};
use objc2::rc::{Retained, Weak};
use objc2::runtime::{AnyObject, ProtocolObject};
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::{
    NSBackingStoreType, NSColor, NSDragOperation, NSDraggingDestination, NSDraggingInfo, NSEvent,
    NSPanel, NSResponder, NSTrackingAreaOptions, NSView, NSViewLayerContentsPlacement,
    NSViewLayerContentsRedrawPolicy, NSWindow, NSWindowCollectionBehavior, NSWindowStyleMask,
};
use objc2_foundation::{NSObject, NSObjectProtocol, NSPoint, NSRect};
use objc2_quartz_core::CALayer;

use super::content_view::{self, ContentView, FluiContentView, ViewDrops, is_press};
use crate::owner::apple::layer_frames::LayerFrames;
use crate::owner::apple::metal_layer::FluiMetalLayer;
use crate::owner::panic_boundary::{AfterPanic, ContainedIvars, os_entry};

define_class!(
    // SAFETY: `NSPanel` may be subclassed; the class adds no ivars, and `MainThreadOnly` is
    // `NSPanel`'s own thread kind.
    #[unsafe(super(NSPanel, NSWindow, NSResponder, NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "FLUIPopupPanel"]
    /// The window of a popup, which leaves the keyboard with the window it belongs to.
    pub(crate) struct FluiPopupPanel;

    // Constant answers run no code, so they need no boundary.
    impl FluiPopupPanel {
        #[unsafe(method(canBecomeKeyWindow))]
        fn can_become_key_window(&self) -> bool {
            false
        }

        #[unsafe(method(canBecomeMainWindow))]
        fn can_become_main_window(&self) -> bool {
            false
        }
    }
);

/// A hidden panel over `frame` of the desktop that shows `view`.
pub(crate) fn create_panel(
    frame: NSRect,
    view: &FluiPopupView,
    main: MainThreadMarker,
) -> Option<Retained<FluiPopupPanel>> {
    let allocated = FluiPopupPanel::alloc(main).set_ivars(());
    // SAFETY: `NSWindow`'s designated initializer, sent once to the instance just allocated, on the
    // main thread `main` proves; it takes plain values.
    let panel: Option<Retained<FluiPopupPanel>> = unsafe {
        msg_send![
            super(allocated),
            initWithContentRect: frame,
            styleMask: NSWindowStyleMask::Borderless | NSWindowStyleMask::NonactivatingPanel,
            backing: NSBackingStoreType::Buffered,
            defer: false
        ]
    };
    let panel = panel?;
    // SAFETY: the panel is released by its `Retained` alone.
    unsafe { panel.setReleasedWhenClosed(false) };
    panel.setHidesOnDeactivate(false);
    // The page draws its own shadow, on the room around it.
    panel.setOpaque(false);
    panel.setBackgroundColor(Some(&NSColor::clearColor()));
    panel.setHasShadow(false);
    // Over a window that has a Space of its own too, and in no list of windows.
    panel.setCollectionBehavior(
        NSWindowCollectionBehavior::FullScreenAuxiliary
            | NSWindowCollectionBehavior::Transient
            | NSWindowCollectionBehavior::IgnoresCycle,
    );
    panel.setExcludedFromWindowsMenu(true);
    panel.setContentView(Some(view));
    Some(panel)
}

/// What the view of a popup keeps.
pub(crate) struct PopupViewContext {
    /// The content view of its window.
    window: Weak<FluiContentView>,
    id: PopupId,
    /// The page on the view, in points from its top left.
    page: Cell<Bounds<f64>>,
    /// The popup left the screen: AppKit may still send its view the release of a press.
    gone: Cell<bool>,
    /// Of its window, which its page is drawn at on every display.
    scale: DevicePixelRatio,
    /// The user pressed the room around the page.
    pressed_outside: Box<dyn Fn()>,
    /// Told of the drawables of the view's layer, for nobody: a popup's frames are its window's.
    frames: Arc<LayerFrames>,
}

define_class!(
    // SAFETY: `NSView` may be subclassed; the ivars are Rust values the class drops in its
    // `dealloc` (`ContainedIvars`), and `MainThreadOnly` is `NSView`'s own thread kind.
    #[unsafe(super(NSView, NSResponder, NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "FLUIPopupView"]
    #[ivars = ContainedIvars<PopupViewContext>]
    /// What a popup's page is drawn on.
    pub(crate) struct FluiPopupView;

    // SAFETY: `NSObjectProtocol` has no requirements of its own.
    unsafe impl NSObjectProtocol for FluiPopupView {}

    // Constant answers run no code, so they need no boundary.
    impl FluiPopupView {
        /// A panel that is never key takes every press as a first one.
        #[unsafe(method(acceptsFirstMouse:))]
        fn accepts_first_mouse(&self, _event: Option<&NSEvent>) -> bool {
            true
        }

        #[unsafe(method(wantsUpdateLayer))]
        fn wants_update_layer(&self) -> bool {
            true
        }

        /// The renderer draws into the layer with the frames of the window.
        #[unsafe(method(updateLayer))]
        fn update_layer(&self) {}
    }

    impl FluiPopupView {
        /// AppKit gives the layer the scale of the display the panel went to.
        #[unsafe(method(viewDidChangeBackingProperties))]
        fn view_did_change_backing_properties(&self) {
            let selector = "a popup's viewDidChangeBackingProperties";
            os_entry(selector, (), AfterPanic::Answer(|()| ()), || {
                // SAFETY: `NSView`'s own method, which takes nothing.
                let () = unsafe { msg_send![super(self), viewDidChangeBackingProperties] };
                self.keep_scale();
            });
        }

        #[unsafe(method_id(makeBackingLayer))]
        fn make_backing_layer(&self) -> Retained<CALayer> {
            os_entry("a popup's makeBackingLayer", (), AfterPanic::Abort, || {
                let frames = Arc::clone(&self.ivars().frames);
                Retained::into_super(Retained::into_super(FluiMetalLayer::new(frames)))
            })
        }

        /// The page is in the tree of its window, whose content view answers for it.
        #[unsafe(method(accessibilityHitTest:))]
        fn accessibility_hit_test(&self, point: NSPoint) -> *mut AnyObject {
            os_entry(
                "a popup's accessibilityHitTest:",
                (),
                AfterPanic::Answer(|()| std::ptr::null_mut()),
                || {
                    let window = self.ivars().window.load();
                    window.map_or(std::ptr::null_mut(), |view| {
                        // SAFETY: `NSView` answers `accessibilityHitTest:`, which takes a point of the
                        // screen and answers an autoreleased object or nil.
                        unsafe { msg_send![&*view, accessibilityHitTest: point] }
                    })
                },
            )
        }

        #[unsafe(method(mouseEntered:))]
        fn mouse_entered(&self, event: &NSEvent) {
            Self::input(self, "a popup's mouseEntered:", event);
        }

        #[unsafe(method(mouseExited:))]
        fn mouse_exited(&self, event: &NSEvent) {
            Self::input(self, "a popup's mouseExited:", event);
        }

        /// The page shows the cursor of its window: `NSResponder`'s own answer is the arrow.
        #[unsafe(method(cursorUpdate:))]
        fn cursor_update(&self, _event: &NSEvent) {
            let selector = "a popup's cursorUpdate:";
            os_entry(selector, (), AfterPanic::Answer(|()| ()), || {
                let popup = self.ivars();
                if !popup.gone.get()
                    && let Some(window) = popup.window.load()
                {
                    window.content().show_cursor_again();
                }
            });
        }

        #[unsafe(method(mouseMoved:))]
        fn mouse_moved(&self, event: &NSEvent) {
            Self::input(self, "a popup's mouseMoved:", event);
        }

        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, event: &NSEvent) {
            Self::input(self, "a popup's mouseDown:", event);
        }

        #[unsafe(method(mouseUp:))]
        fn mouse_up(&self, event: &NSEvent) {
            Self::input(self, "a popup's mouseUp:", event);
        }

        #[unsafe(method(mouseDragged:))]
        fn mouse_dragged(&self, event: &NSEvent) {
            Self::input(self, "a popup's mouseDragged:", event);
        }

        #[unsafe(method(mouseCancelled:))]
        fn mouse_cancelled(&self, event: &NSEvent) {
            Self::input(self, "a popup's mouseCancelled:", event);
        }

        #[unsafe(method(rightMouseDown:))]
        fn right_mouse_down(&self, event: &NSEvent) {
            Self::input(self, "a popup's rightMouseDown:", event);
        }

        #[unsafe(method(rightMouseUp:))]
        fn right_mouse_up(&self, event: &NSEvent) {
            Self::input(self, "a popup's rightMouseUp:", event);
        }

        #[unsafe(method(rightMouseDragged:))]
        fn right_mouse_dragged(&self, event: &NSEvent) {
            Self::input(self, "a popup's rightMouseDragged:", event);
        }

        #[unsafe(method(otherMouseDown:))]
        fn other_mouse_down(&self, event: &NSEvent) {
            Self::input(self, "a popup's otherMouseDown:", event);
        }

        #[unsafe(method(otherMouseUp:))]
        fn other_mouse_up(&self, event: &NSEvent) {
            Self::input(self, "a popup's otherMouseUp:", event);
        }

        #[unsafe(method(otherMouseDragged:))]
        fn other_mouse_dragged(&self, event: &NSEvent) {
            Self::input(self, "a popup's otherMouseDragged:", event);
        }

        #[unsafe(method(scrollWheel:))]
        fn scroll_wheel(&self, event: &NSEvent) {
            Self::input(self, "a popup's scrollWheel:", event);
        }

        #[unsafe(method(magnifyWithEvent:))]
        fn magnify_with_event(&self, event: &NSEvent) {
            Self::input(self, "a popup's magnifyWithEvent:", event);
        }

        #[unsafe(method(rotateWithEvent:))]
        fn rotate_with_event(&self, event: &NSEvent) {
            Self::input(self, "a popup's rotateWithEvent:", event);
        }

        #[unsafe(method(smartMagnifyWithEvent:))]
        fn smart_magnify_with_event(&self, event: &NSEvent) {
            Self::input(self, "a popup's smartMagnifyWithEvent:", event);
        }

        #[unsafe(method(pressureChangeWithEvent:))]
        fn pressure_change_with_event(&self, event: &NSEvent) {
            Self::input(self, "a popup's pressureChangeWithEvent:", event);
        }

        #[unsafe(method(tabletPoint:))]
        fn tablet_point(&self, event: &NSEvent) {
            Self::input(self, "a popup's tabletPoint:", event);
        }

        #[unsafe(method(tabletProximity:))]
        fn tablet_proximity(&self, event: &NSEvent) {
            Self::input(self, "a popup's tabletProximity:", event);
        }

        #[unsafe(method(beginGestureWithEvent:))]
        fn begin_gesture_with_event(&self, event: &NSEvent) {
            Self::input(self, "a popup's beginGestureWithEvent:", event);
        }

        #[unsafe(method(endGestureWithEvent:))]
        fn end_gesture_with_event(&self, event: &NSEvent) {
            Self::input(self, "a popup's endGestureWithEvent:", event);
        }
    }

    // SAFETY: each method has the signature `NSDraggingDestination` declares for its selector.
    unsafe impl NSDraggingDestination for FluiPopupView {
        #[unsafe(method(draggingEntered:))]
        fn dragging_entered(&self, drag: &ProtocolObject<dyn NSDraggingInfo>) -> NSDragOperation {
            self.drag("a popup's draggingEntered:", NSDragOperation::None, |drops, view, popup| {
                drops.entered(view, popup, drag)
            })
        }

        #[unsafe(method(draggingUpdated:))]
        fn dragging_updated(&self, drag: &ProtocolObject<dyn NSDraggingInfo>) -> NSDragOperation {
            self.drag("a popup's draggingUpdated:", NSDragOperation::None, |drops, view, popup| {
                drops.updated(view, popup, drag)
            })
        }

        #[unsafe(method(draggingExited:))]
        fn dragging_exited(&self, _drag: Option<&ProtocolObject<dyn NSDraggingInfo>>) {
            self.drag("a popup's draggingExited:", (), |drops, view, popup| {
                drops.left(view, popup);
            });
        }

        #[unsafe(method(performDragOperation:))]
        fn perform_drag_operation(&self, drag: &ProtocolObject<dyn NSDraggingInfo>) -> bool {
            self.drag("a popup's performDragOperation:", false, |drops, view, popup| {
                drops.performed(view, popup, drag)
            })
        }

        #[unsafe(method(draggingEnded:))]
        fn dragging_ended(&self, _drag: &ProtocolObject<dyn NSDraggingInfo>) {
            self.drag("a popup's draggingEnded:", (), |drops, view, popup| {
                drops.left(view, popup);
            });
        }
    }
);

impl std::fmt::Debug for FluiPopupView {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FluiPopupView").finish_non_exhaustive()
    }
}

/// Where an event of a popup's view is read: from the corner of the popup's page.
#[derive(Clone, Copy)]
pub(crate) struct OnPopup {
    pub(crate) id: PopupId,
    /// The page's corner on the view, in points from its top left.
    pub(crate) corner: Point<f64>,
    pub(crate) view_height: f64,
}

impl FluiPopupView {
    /// The view of popup `id` over `frame`, drawn at `scale`, whose page is at `page`.
    pub(crate) fn create(
        window: &Retained<FluiContentView>,
        id: PopupId,
        (frame, page): (NSRect, Bounds<f64>),
        scale: DevicePixelRatio,
        pressed_outside: impl Fn() + 'static,
        main: MainThreadMarker,
    ) -> Retained<Self> {
        let context = PopupViewContext {
            window: Weak::from_retained(window),
            id,
            page: Cell::new(page),
            scale,
            gone: Cell::new(false),
            pressed_outside: Box::new(pressed_outside),
            frames: Arc::default(),
        };
        let this = Self::alloc(main).set_ivars(ContainedIvars::new(context));
        // SAFETY: `NSView`'s designated initializer, sent once to the instance just allocated with
        // its ivars set.
        let view: Retained<Self> = unsafe { msg_send![super(this), initWithFrame: frame] };
        view.setWantsLayer(true);
        view.setLayerContentsRedrawPolicy(NSViewLayerContentsRedrawPolicy::OnSetNeedsDisplay);
        // As a window's own content is laid out (`content_view::create`).
        view.setLayerContentsPlacement(NSViewLayerContentsPlacement::TopLeft);
        view.keep_scale();
        window.with_drops(|drops, _| drops.register(&view));
        // Its panel is never the key window.
        content_view::track_the_mouse(&view, NSTrackingAreaOptions::ActiveAlways);
        view
    }

    /// Show what is drawn at the scale of the window, whatever display the panel is on.
    pub(crate) fn keep_scale(&self) {
        // SAFETY: `layer` takes no argument and answers the view's backing layer or nil.
        let layer: Option<Retained<AnyObject>> = unsafe { msg_send![self, layer] };
        if let Some(layer) = layer.and_then(|layer| layer.downcast::<FluiMetalLayer>().ok()) {
            layer.setContentsScale(self.ivars().scale.get());
        }
    }

    /// The page is at `page` from now on.
    pub(crate) fn place(&self, page: Bounds<f64>) {
        self.ivars().page.set(page);
    }

    /// The popup leaves the screen, and hears no more.
    pub(crate) fn leave(&self) {
        self.ivars().gone.set(true);
    }

    /// Ask the window's drops of a drag over this popup; `refused` once it left the screen.
    fn drag<R: Copy + std::fmt::Debug>(
        &self,
        selector: &'static str,
        refused: R,
        ask: impl FnOnce(&dyn ViewDrops, &ContentView<'_>, Option<PopupId>) -> R,
    ) -> R {
        os_entry(
            selector,
            refused,
            AfterPanic::Answer(|refused| refused),
            || {
                let popup = self.ivars();
                let window = (!popup.gone.get()).then(|| popup.window.load()).flatten();
                window.map_or(refused, |window| {
                    window.with_drops(|drops, view| ask(drops, view, Some(popup.id)))
                })
            },
        )
    }

    fn input(&self, selector: &'static str, event: &NSEvent) {
        os_entry(selector, (), AfterPanic::Answer(|()| ()), || {
            let popup = self.ivars();
            if popup.gone.get() {
                return;
            }
            let height = self.bounds().size.height;
            let page = popup.page.get();
            if is_press(event) && !holds(page, event.locationInWindow(), height) {
                // It goes at the next turn: the rest of this press is nobody's.
                popup.gone.set(true);
                return (popup.pressed_outside)();
            }
            if let Some(window) = popup.window.load() {
                window.popup_input(
                    OnPopup {
                        id: popup.id,
                        corner: page.origin,
                        view_height: height,
                    },
                    event,
                );
            }
        });
    }
}

/// Whether `at`, a point of a view `height` tall counted from its bottom left, is on `page`.
fn holds(page: Bounds<f64>, at: NSPoint, height: f64) -> bool {
    let (x, y) = (at.x - page.origin.x, height - at.y - page.origin.y);
    (0.0..page.size.width).contains(&x) && (0.0..page.size.height).contains(&y)
}
