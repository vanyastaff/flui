//! iOS window implementation (UIKit), with its system chrome: the status-bar
//! style its content asks for ([`status_bar`]).
//!
//! `IOSWindow` wraps a `UIWindow` whose root view controller hosts a
//! [`FluiView`] — an `NSObject`-rooted `UIView` subclass that receives the
//! touch events and forwards them as `PlatformInput`. The window's own
//! metrics come from the view (points) and the screen (scale), so a rotation
//! or split-view resize is just a new `bounds` read.
//!
//! # Raw window handle
//!
//! The window's surface target (`IOSSurface`) hands wgpu the content `UIView` through
//! `raw_window_handle::UiKitWindowHandle`; `wgpu-hal`'s Metal backend derives
//! a `CAMetalLayer` from it (`raw_window_metal::Layer::from_ui_view`), so no
//! layer is created here — the same shape macOS uses with `NSView`.

// Some screen and geometry APIs the window reads remain deprecated in SDK 26.2.
#![expect(
    deprecated,
    reason = "some screen and geometry APIs the window reads remain deprecated in SDK 26.2"
)]
// Direct UIKit Objective-C calls have no safe wrapper: the window is one of the
// crate's `unsafe` FFI islands, opted out at its module boundary.
#![expect(
    unsafe_code,
    reason = "direct UIKit Objective-C calls have no safe wrapper"
)]

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::rc::Rc;
use std::sync::Arc;

use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::runtime::ProtocolObject;
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, Message, define_class, msg_send, sel};
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_foundation::{
    NSArray, NSBundle, NSNotification, NSNotificationCenter, NSNumber, NSObjectProtocol, NSPoint,
    NSRunLoop, NSRunLoopCommonModes, NSSet, NSString, NSValue,
};
use objc2_quartz_core::{CADisplayLink, CALayer, CAMetalLayer};
use objc2_ui_kit::{
    NSValueUIGeometryExtensions, UIColor, UIEvent, UIGestureRecognizer,
    UIGestureRecognizerDelegate, UIGestureRecognizerState, UIHoverGestureRecognizer,
    UIKeyboardAnimationCurveUserInfoKey, UIKeyboardAnimationDurationUserInfoKey,
    UIKeyboardDidChangeFrameNotification, UIKeyboardFrameEndUserInfoKey,
    UIKeyboardWillChangeFrameNotification, UIKeyboardWillHideNotification,
    UIKeyboardWillShowNotification, UIPanGestureRecognizer, UIPinchGestureRecognizer, UIPress,
    UIPressesEvent, UIRectEdge, UIRotationGestureRecognizer, UIScreen, UIScrollTypeMask,
    UITextFieldTextDidBeginEditingNotification, UITextFieldTextDidEndEditingNotification,
    UITextViewTextDidBeginEditingNotification, UITextViewTextDidEndEditingNotification, UITouch,
    UITouchType, UITraitCollection, UITraitEnvironment, UIUserInterfaceStyle, UIView, UIWindow,
    UIWindowScene,
};

use crate::drag::apple::{DragOut, DropTarget, LiftedDragSource, UIKitDrops};
use crate::host;
use crate::host::{Host, WindowFacets, WindowPositions};
use crate::host_window::HostWindow;
use crate::input::apple::ios_keys::{HardwareKeys, PressPhase};
use crate::owner::OpenWindowError;
use crate::owner::accessibility_slot::{ViewAccessibility, ViewPoint};
use crate::owner::apple::IOSLoop;
use crate::owner::apple::ios::{
    HostDisplays, NativeOwner, ScreenIdentity, TouchPhase, TrackpadGesture, ViewRef, ViewTouches,
};
use crate::owner::apple::ios::{
    IOSSceneAttachmentId, IOSSceneSessionId, LifecycleGeneration, LifecycleGenerations,
    LifecycleObservation, SceneConsumer, SceneDelivery, SceneInstallation, SceneWindow,
    SceneWindows,
};
use crate::owner::panic_boundary::{AfterPanic, ContainedIvars, os_entry};
use crate::owner::signal::OwnerSignal;
use crate::owner::window_delivery::{Retirement, WindowDelivery};
use crate::platform::HostPlatform;
use crate::text::TextInput;
use crate::version::gate::apple::AppleVersion;
use crate::window::apple::scene_screen::{SceneScreen, package_orientations};
use crate::window::capabilities::{SceneFacts, pointer_absence, scene_capabilities};
use crate::window::installation::{PendingWindowInstallation, WindowInstallation};
use crate::window::keyboard;
use crate::window::screen_on::ScreenOn;
use crate::window::state::{ReportedFacts, Sample, SampledGeometry, WindowStateCell};
use crate::{BootstrapError, PlatformError, PlatformProxy};
use flui_foundation::PressId;
use flui_foundation::geometry::{EdgeInsets, Rect, Size};
use flui_platform::PlatformInput;
use flui_platform::input::pointer::PointerEvent;
use flui_platform::input::regions::InputRegionKind;
use flui_platform::native_view::{NativeViewLayer, NativeViewPlaces, NativeViewsOfFrame};
use flui_platform::{
    AdmittedCommand, ApplyError, Brightness, WindowCapabilities, WindowCommand, WindowGeometry,
    WindowState,
};
use flui_platform::{
    Cursor, CursorError, PlatformWindow, RedrawRequester, SurfaceChange, SurfaceTarget,
    WindowExecutionState, WindowId, WindowMode, WindowOptions,
};
use native_views::WindowViews;
use pointer_lock::PointerLocks;
use status_bar::FluiViewController;
pub(crate) use status_bar::IOSSystemChrome;

mod hardware_keys;
mod native_views;
mod pointer_lock;
mod screen;
#[cfg(target_abi = "sim")]
pub(crate) mod simulator_metal;

/// Where a content view stands between its scene attachments, which decides
/// whether it may report metrics and for which window.
#[derive(Clone, Copy, PartialEq, Eq)]
enum SamplingAdmission {
    Detached,
    Constructing,
    Active {
        token: IOSSceneAttachmentId,
        window: usize,
    },
    Retiring,
}

/// What the content view keeps: its window's delivery, touches and text
/// input, and what it samples for the window.
///
/// The view outlives the window that made it whenever something else still
/// holds it: UIKit's hierarchy, or the autorelease pool each native callback
/// pins it in (`pin_for_native_callback`), which UIKit drains after the
/// callback returned. Its touches belong to it alone. So the view can be the
/// last owner of all of this, and the class declares these ivars as
/// `ContainedIvars`, which destroys them inside the panic boundary.
pub struct FluiViewIvars {
    delivery: Rc<WindowDelivery>,
    /// The window's text input, which keeps the text size captured from the
    /// view's traits; set once, as the window is made after its view.
    text: std::cell::OnceCell<Rc<dyn TextInput>>,
    /// Hears of each press whose finger came up: the drags out of the view.
    released: std::cell::OnceCell<Box<dyn Fn(PressId)>>,
    /// The window's accessibility bridge, which its UIKit container methods
    /// forward to once the bridge has filled it (ADR-0255 decision 12).
    accessibility: crate::owner::accessibility_slot::AccessibilitySlot,
    owner_signal: std::sync::Weak<crate::owner::signal::OwnerSignal>,
    /// The input's part of the view: its touches, as the table made it.
    input: RefCell<Box<dyn ViewTouches>>,
    /// Where this view stands in the attach/detach lifecycle: whether it may
    /// report metrics at all, and which window a report belongs to, so a
    /// callback arriving after a detach is dropped instead of announcing the
    /// metrics of a window this view no longer serves.
    sampling: std::cell::Cell<SamplingAdmission>,
    sampling_active: std::cell::Cell<bool>,
    /// Whether the last content scale read was refused, so a run of refusals
    /// is reported once.
    scale_streak: std::cell::Cell<crate::display::scale::ScaleStreak>,
    sampling_pending: std::cell::Cell<bool>,
    /// The per-frame tick source, created once and paused/resumed around the
    /// app's background transitions. `RefCell` because the view's methods
    /// reach it through a shared `&self`.
    display_link: RefCell<Option<Retained<CADisplayLink>>>,
    /// The frames the window owes: the link runs while one is asked for and pauses on a tick that
    /// finds none (`owner::frame_demand`, ADR-0426), and its requester asks from any thread.
    frame_demand: Arc<crate::owner::frame_demand::FrameDemand>,
    /// Whether the app's lifecycle holds the link paused (background, or no
    /// published attachment): a request then waits for the resume.
    tick_held: std::cell::Cell<bool>,
    /// Whether [`FluiView::with_input_frame`] is running: an input UIKit delivers inside
    /// another leaves the frame to the outer call, so the two never run one each.
    input_dispatching: std::cell::Cell<bool>,
    /// The size `layoutSubviews` last served. Apart from `metrics`, whose size the samples of the safe
    /// area and the keyboard commit too, and those may come before the layout.
    laid_out: std::cell::Cell<Size<f64>>,
    /// The rate the window last asked for; the link asks for it whenever it
    /// starts, changes screens or the hint changes.
    frame_rate_hint: std::cell::Cell<flui_platform::FrameRateHint>,
    /// The platform's display source, which measures the cadence the link's
    /// ticks show and holds the period it publishes.
    displays: Arc<dyn HostDisplays>,
    /// The screen this window's scene is on; shared with the window, which
    /// reads it on the main thread too (`display_id`).
    screen: Rc<Cell<ScreenIdentity>>,
    /// The window this view belongs to; owns the link periods it reports.
    window_id: WindowId,
    metrics: Rc<RefCell<WindowMetrics>>,
    /// Whether the view's `userInterfaceStyle` was dark when last sampled.
    /// Apart from `metrics`: the theme is the system's, so it needs neither a
    /// laid-out size nor an attached window to be reported.
    dark: Rc<Cell<bool>>,
    /// The uptime of the event UIKit last handed the Pencil hover
    /// recognizer, which stamps the hover it reports.
    gesture_stamp: std::cell::Cell<Option<f64>>,
    /// The keyboard notification that stands, its end frame in screen
    /// coordinates, which each metrics sample converts into the view as it
    /// lies then.
    keyboard: std::cell::Cell<Option<keyboard::Note>>,
    /// Where the view tells what the system said of its scene's pointer
    /// lock; `None` on a device that locks no pointer.
    pointer_lock: Option<ViewPointerLock>,
    /// The parts of the window whose presses are its native views', in points (ADR-0577 §6).
    native_parts: RefCell<Vec<Rect<f64>>>,
    /// The window's native views, which hear that the keyboard may have moved.
    native_views: std::cell::OnceCell<std::rc::Weak<WindowViews>>,
    /// A frame of a new size is drawn, which the transaction of the turn shows.
    is_turning: Cell<bool>,
    /// The hardware keyboard: which keys the system's was given, and the one
    /// the window repeats.
    hardware_keys: RefCell<HardwareKeys>,
}

/// The process's lock owner and the window a content view tells it about:
/// the system decides per scene (it locks only a full-screen scene's pointer,
/// and lets it go when the scene leaves full screen or the app goes
/// inactive), and the view hears each decision through UIKit's lock
/// notification.
struct ViewPointerLock {
    locks: Rc<PointerLocks>,
    window: WindowId,
}

define_class!(
    // SAFETY:
    // - `UIView` does not have any subclassing requirements beyond those the
    //   superclass already satisfies.
    // - The class does not implement `Drop`; the `dealloc` objc2 generates
    //   destroys its ivars, which `ContainedIvars` keeps inside the panic
    //   boundary, and then runs the superclass's.
    //
    /// The `UIView` subclass that forwards touches to the window's callbacks.
    #[unsafe(super(UIView))]
    #[thread_kind = MainThreadOnly]
    #[name = "FluiView"]
    #[ivars = ContainedIvars<FluiViewIvars>]
    struct FluiView;

    // Every method runs its body in the panic boundary: a panic answers UIKit
    // as if the event had been handled, rather than unwinding through it.
    impl FluiView {
        #[unsafe(method(traitCollectionDidChange:))]
        fn trait_collection_did_change(&self, previous: Option<&UITraitCollection>) {
            os_entry("traitCollectionDidChange:", (), AfterPanic::Answer(|()| ()), || {
                self.pin_for_native_callback();
                // SAFETY: UIView's implementation receives the borrowed old traits.
                let _: () = unsafe { msg_send![super(self), traitCollectionDidChange: previous] };
                crate::owner::panic_boundary::contain_owner_callback(|| self.invalidate_text_sizing());
                crate::owner::panic_boundary::contain_owner_callback(|| self.sample_appearance());
            });
        }

        #[unsafe(method(didMoveToWindow))]
        fn did_move_to_window(&self) {
            os_entry("didMoveToWindow", (), AfterPanic::Answer(|()| ()), || {
                self.pin_for_native_callback();
                // SAFETY: UIView declares this selector and the receiver is pinned.
                let _: () = unsafe { msg_send![super(self), didMoveToWindow] };
                crate::owner::panic_boundary::contain_owner_callback(|| self.invalidate_text_sizing());
                crate::owner::panic_boundary::contain_owner_callback(|| self.sample_appearance());
                if self.window().is_some() {
                    crate::owner::panic_boundary::contain_owner_callback(|| {
                        if let Some(bridge) = self.ivars().accessibility.get() {
                            bridge.did_move_to_window();
                        }
                    });
                }
            });
        }

        /// Answers that a native view's part is not in this view, so that UIKit goes on to what
        /// lies under it with a touch, a scroll, a hover or a drag. After a panic it is FLUI's.
        #[unsafe(method(pointInside:withEvent:))]
        fn point_inside(&self, point: NSPoint, event: Option<&UIEvent>) -> bool {
            // SAFETY: `UIView`'s own method, with what it was asked with.
            let is_inside: bool = unsafe { msg_send![super(self), pointInside: point, withEvent: event] };
            is_inside
                && !os_entry("pointInside:withEvent:", (), AfterPanic::Answer(|()| false), || {
                    self.is_over_a_native_view(point)
                })
        }

        // UIKit's accessibility container methods, answered by the window's
        // accessibility bridge once it has one, by `UIView` before. Where a
        // native view is touched, the view under this one answers.

        #[unsafe(method(isAccessibilityElement))]
        fn is_accessibility_element(&self) -> bool {
            os_entry("isAccessibilityElement", (), AfterPanic::Answer(|()| false), || {
                self.ivars().accessibility.get().and_then(ViewAccessibility::is_accessibility_element).unwrap_or_else(|| {
                    // SAFETY: UIView declares this selector.
                    unsafe { msg_send![super(self), isAccessibilityElement] }
                })
            })
        }

        #[unsafe(method(accessibilityElements))]
        fn accessibility_elements(&self) -> *mut AnyObject {
            os_entry("accessibilityElements", (), AfterPanic::Answer(|()| std::ptr::null_mut()), || {
                match self.ivars().accessibility.get().and_then(ViewAccessibility::accessibility_elements) {
                    Some(elements) => elements.cast::<AnyObject>(),
                    // SAFETY: UIView declares this selector; its answer is
                    // autoreleased, as the bridge's is.
                    None => unsafe { msg_send![super(self), accessibilityElements] },
                }
            })
        }

        // VoiceOver up to iOS 26 asks the one-argument form and iOS 27 only the
        // two-argument one (AccessKit#888), so the view answers both from the bridge.
        #[unsafe(method(accessibilityHitTest:))]
        fn accessibility_hit_test(&self, point: NSPoint) -> *mut AnyObject {
            os_entry("accessibilityHitTest:", (), AfterPanic::Answer(|()| std::ptr::null_mut()), || {
                if self.is_over_a_native_view(point) {
                    return std::ptr::null_mut();
                }
                match self.bridge_hit_test(point) {
                    Some(element) => element,
                    // SAFETY: UIView declares this selector; its answer is
                    // autoreleased, as the bridge's is.
                    None => unsafe { msg_send![super(self), accessibilityHitTest: point] },
                }
            })
        }

        #[unsafe(method(accessibilityHitTest:withEvent:))]
        fn accessibility_hit_test_with_event(&self, point: NSPoint, event: Option<&UIEvent>) -> *mut AnyObject {
            os_entry("accessibilityHitTest:withEvent:", (), AfterPanic::Answer(|()| std::ptr::null_mut()), || {
                if self.is_over_a_native_view(point) {
                    return std::ptr::null_mut();
                }
                match self.bridge_hit_test(point) {
                    Some(element) => element,
                    // SAFETY: UIKit's `UIAccessibilityHitTest` category on NSObject
                    // declares this selector; its answer is autoreleased, as the bridge's is.
                    None => unsafe { msg_send![super(self), accessibilityHitTest: point, withEvent: event] },
                }
            })
        }

        #[unsafe(method(onPencilHover:))]
        fn on_pencil_hover(&self, recognizer: &UIHoverGestureRecognizer) {
            os_entry("onPencilHover:", (), AfterPanic::Answer(|()| ()), || {
                self.pin_for_native_callback();
                if self.window().is_none() { return; }
                let stamp = self.ivars().gesture_stamp.get();
                let events = self.ivars().input.borrow_mut().hover(recognizer, self, stamp);
                self.with_input_frame(|| {
                    for event in events {
                        if self.window().is_none() { break; }
                        self.delivery().dispatch_input(event);
                    }
                });
            });
        }

        /// A mouse wheel's notches (iOS 13.4).
        #[unsafe(method(onMouseWheel:))]
        fn on_mouse_wheel(&self, recognizer: &UIPanGestureRecognizer) {
            os_entry("onMouseWheel:", (), AfterPanic::Answer(|()| ()), || {
                self.pin_for_native_callback();
                let translation = recognizer.translationInView(Some(self));
                self.dispatch_trackpad(
                    recognizer,
                    TrackpadGesture::Wheel { translation: (translation.x, translation.y) },
                );
            });
        }

        /// The trackpad's two-finger scroll (iOS 13.4).
        #[unsafe(method(onTrackpadScroll:))]
        fn on_trackpad_scroll(&self, recognizer: &UIPanGestureRecognizer) {
            os_entry("onTrackpadScroll:", (), AfterPanic::Answer(|()| ()), || {
                self.pin_for_native_callback();
                let translation = recognizer.translationInView(Some(self));
                self.dispatch_trackpad(
                    recognizer,
                    TrackpadGesture::Scroll { translation: (translation.x, translation.y) },
                );
            });
        }

        /// The trackpad's pinch.
        #[unsafe(method(onTrackpadPinch:))]
        fn on_trackpad_pinch(&self, recognizer: &UIPinchGestureRecognizer) {
            os_entry("onTrackpadPinch:", (), AfterPanic::Answer(|()| ()), || {
                self.pin_for_native_callback();
                self.dispatch_trackpad(recognizer, TrackpadGesture::Pinch { scale: recognizer.scale() });
            });
        }

        /// The trackpad's rotation.
        #[unsafe(method(onTrackpadRotation:))]
        fn on_trackpad_rotation(&self, recognizer: &UIRotationGestureRecognizer) {
            os_entry("onTrackpadRotation:", (), AfterPanic::Answer(|()| ()), || {
                self.pin_for_native_callback();
                self.dispatch_trackpad(
                    recognizer,
                    TrackpadGesture::Rotation { radians: recognizer.rotation() },
                );
            });
        }

        /// The cursor of an iPad's trackpad or mouse, over the view.
        #[unsafe(method(onCursorHover:))]
        fn on_cursor_hover(&self, recognizer: &UIHoverGestureRecognizer) {
            os_entry("onCursorHover:", (), AfterPanic::Answer(|()| ()), || {
                self.pin_for_native_callback();
                self.dispatch_trackpad(recognizer, TrackpadGesture::Hover);
            });
        }

        #[unsafe(method(canBecomeFirstResponder))]
        fn can_become_first_responder(&self) -> bool {
            true
        }

        /// A native view may take the keyboard from this one, by a press or by its own code.
        #[unsafe(method(resignFirstResponder))]
        fn resign_first_responder(&self) -> bool {
            os_entry("FluiView resignFirstResponder", (), AfterPanic::Answer(|()| false), || {
                // SAFETY: UIResponder declares this selector.
                let resigned: bool = unsafe { msg_send![super(self), resignFirstResponder] };
                if resigned {
                    self.keyboard_moves();
                }
                resigned
            })
        }

        #[unsafe(method(pressesBegan:withEvent:))]
        fn presses_began(&self, presses: &NSSet<UIPress>, event: Option<&UIPressesEvent>) {
            os_entry("pressesBegan:withEvent:", (), AfterPanic::Answer(|()| ()), || {
                self.take_presses(presses, PressPhase::Began, |left| {
                    // SAFETY: UIResponder declares this selector; what the
                    // window leaves goes on to the system's keyboard.
                    unsafe { msg_send![super(self), pressesBegan: left, withEvent: event] }
                });
            });
        }

        #[unsafe(method(pressesEnded:withEvent:))]
        fn presses_ended(&self, presses: &NSSet<UIPress>, event: Option<&UIPressesEvent>) {
            os_entry("pressesEnded:withEvent:", (), AfterPanic::Answer(|()| ()), || {
                self.take_presses(presses, PressPhase::Ended, |left| {
                    // SAFETY: as for `pressesBegan:withEvent:`.
                    unsafe { msg_send![super(self), pressesEnded: left, withEvent: event] }
                });
            });
        }

        #[unsafe(method(pressesCancelled:withEvent:))]
        fn presses_cancelled(&self, presses: &NSSet<UIPress>, event: Option<&UIPressesEvent>) {
            os_entry("pressesCancelled:withEvent:", (), AfterPanic::Answer(|()| ()), || {
                self.take_presses(presses, PressPhase::Cancelled, |left| {
                    // SAFETY: as for `pressesBegan:withEvent:`.
                    unsafe { msg_send![super(self), pressesCancelled: left, withEvent: event] }
                });
            });
        }

        #[unsafe(method(touchesBegan:withEvent:))]
        fn touches_began(&self, touches: &NSSet<UITouch>, event: Option<&UIEvent>) {
            os_entry("touchesBegan:withEvent:", (), AfterPanic::Answer(|()| ()), || {
                self.pin_for_native_callback();
                self.with_input_frame(|| self.dispatch_touches(touches, TouchPhase::Down, event));
            });
        }

        #[unsafe(method(touchesMoved:withEvent:))]
        fn touches_moved(&self, touches: &NSSet<UITouch>, event: Option<&UIEvent>) {
            os_entry("touchesMoved:withEvent:", (), AfterPanic::Answer(|()| ()), || {
                self.pin_for_native_callback();
                self.with_input_frame(|| self.dispatch_touches(touches, TouchPhase::Move, event));
            });
        }

        #[unsafe(method(touchesEnded:withEvent:))]
        fn touches_ended(&self, touches: &NSSet<UITouch>, event: Option<&UIEvent>) {
            os_entry("touchesEnded:withEvent:", (), AfterPanic::Answer(|()| ()), || {
                self.pin_for_native_callback();
                self.with_input_frame(|| self.dispatch_touches(touches, TouchPhase::Up, event));
            });
        }

        #[unsafe(method(touchesCancelled:withEvent:))]
        fn touches_cancelled(&self, touches: &NSSet<UITouch>, event: Option<&UIEvent>) {
            os_entry("touchesCancelled:withEvent:", (), AfterPanic::Answer(|()| ()), || {
                self.pin_for_native_callback();
                self.with_input_frame(|| self.dispatch_touches(touches, TouchPhase::Cancel, event));
            });
        }

        /// UIKit lays the view out: the metrics are sampled, and the frame a new size asks for runs here,
        /// not at the next tick. In the first rotation after a launch the system sends no tick for half a
        /// second, and the old frame would be shown stretched meanwhile.
        #[unsafe(method(layoutSubviews))]
        fn layout_subviews(&self) {
            os_entry("layoutSubviews", (), AfterPanic::Answer(|()| ()), || {
                self.pin_for_native_callback();
                // SAFETY: `super` is the `UIView` implementation of
                // `layoutSubviews`; calling it is what a correct override does.
                // The annotation pins the return type, which `msg_send!` cannot
                // infer for a `void` super call.
                let _: () = unsafe { msg_send![super(self), layoutSubviews] };
                crate::owner::panic_boundary::contain_owner_callback(|| {
                    self.sample_metrics();
                    let size = self.ivars().metrics.borrow().size;
                    if self.ivars().laid_out.replace(size) != size {
                        self.run_resized_frame();
                    }
                });
            });
        }

        #[unsafe(method(safeAreaInsetsDidChange))]
        fn safe_area_insets_did_change(&self) {
            os_entry("safeAreaInsetsDidChange", (), AfterPanic::Answer(|()| ()), || {
                self.pin_for_native_callback();
                // SAFETY: `super` resolves to the superclass named in the
                // `#[unsafe(super(UIView))]` declaration above at compile time, so
                // this runs UIKit's implementation rather than re-entering this
                // override — which a plain `self` send would do without bound. The
                // receiver is a live `&FluiView` because the pinning call above
                // retains it first; the annotation pins the `void` return that
                // `msg_send!` cannot infer. `UIView` gained this selector in
                // iOS 11, and no lower deployment target is configured here.
                let _: () = unsafe { msg_send![super(self), safeAreaInsetsDidChange] };
                crate::owner::panic_boundary::contain_owner_callback(|| self.sample_metrics());
            });
        }

        /// `UIKeyboardWillChangeFrameNotification`'s observer: where the
        /// keyboard ends up and how it gets there, which the metrics sample
        /// it runs publishes.
        #[unsafe(method(keyboardWillChangeFrame:))]
        fn keyboard_will_change_frame(&self, note: &NSNotification) {
            os_entry("keyboardWillChangeFrame:", (), AfterPanic::Answer(|()| ()), || {
                self.pin_for_native_callback();
                crate::owner::panic_boundary::contain_owner_callback(|| {
                    self.keyboard_noticed(note, keyboard::Notice::Moving);
                });
            });
        }

        /// `UIKeyboardDidChangeFrameNotification`'s observer: where the
        /// keyboard came to rest, the only notice of where one the user
        /// dragged or undocked ended up.
        #[unsafe(method(keyboardDidChangeFrame:))]
        fn keyboard_did_change_frame(&self, note: &NSNotification) {
            os_entry("keyboardDidChangeFrame:", (), AfterPanic::Answer(|()| ()), || {
                self.pin_for_native_callback();
                crate::owner::panic_boundary::contain_owner_callback(|| {
                    self.keyboard_noticed(note, keyboard::Notice::Moved);
                });
            });
        }

        /// `UIKeyboardWillShowNotification`'s observer: a show at a frame
        /// other than the frame change before it named, which is a shortcuts
        /// bar dropped floating when the frame is UIKit's zero frame.
        #[unsafe(method(keyboardWillShow:))]
        fn keyboard_will_show(&self, note: &NSNotification) {
            os_entry("keyboardWillShow:", (), AfterPanic::Answer(|()| ()), || {
                self.pin_for_native_callback();
                crate::owner::panic_boundary::contain_owner_callback(|| {
                    self.keyboard_noticed(note, keyboard::Notice::Showing);
                    self.keyboard_moves();
                });
            });
        }

        /// `UIKeyboardWillHideNotification`'s observer: the keyboard leaves
        /// its dock however far its end frame says it went.
        #[unsafe(method(keyboardWillHide:))]
        fn keyboard_will_hide(&self, note: &NSNotification) {
            os_entry("keyboardWillHide:", (), AfterPanic::Answer(|()| ()), || {
                self.pin_for_native_callback();
                crate::owner::panic_boundary::contain_owner_callback(|| {
                    self.keyboard_noticed(note, keyboard::Notice::Hiding);
                    self.keyboard_moves();
                });
            });
        }

        /// The observer of UIKit's text fields and text views: one of a native view begins to be
        /// edited or ends, which a keyboard of keys shows by nothing else.
        #[unsafe(method(nativeFieldEdited:))]
        fn native_field_edited(&self, _note: &NSNotification) {
            os_entry("nativeFieldEdited:", (), AfterPanic::Answer(|()| ()), || {
                self.pin_for_native_callback();
                crate::owner::panic_boundary::contain_owner_callback(|| self.keyboard_moves());
            });
        }

        /// `UIPointerLockStateDidChangeNotification`'s observer: the system
        /// locked or let go a scene's pointer, perhaps this view's.
        #[unsafe(method(pointerLockStateDidChange:))]
        fn pointer_lock_state_did_change(&self, _note: &NSNotification) {
            os_entry("pointerLockStateDidChange:", (), AfterPanic::Answer(|()| ()), || {
                self.pin_for_native_callback();
                crate::owner::panic_boundary::contain_owner_callback(|| self.follow_pointer_lock());
            });
        }

        /// The `CADisplayLink` target: a tick delivers the frame the window
        /// was asked for, and a tick that finds none asked for pauses the link
        /// until the next request resumes it. A paused link therefore means a
        /// whole refresh passed with no frame, which is when the frame an input
        /// asks for runs at once (ADR-0426, [`Self::with_input_frame`]).
        #[unsafe(method(onDisplayLink:))]
        fn on_display_link(&self, link: &CADisplayLink) {
            os_entry("onDisplayLink:", (), AfterPanic::Answer(|()| ()), || {
                self.pin_for_native_callback();
                let current = self.ivars().display_link.borrow().as_ref()
                    .is_some_and(|active| std::ptr::eq::<CADisplayLink>(&raw const **active, link));
                if current && !link.isPaused() {
                    self.observe_link_cadence(link);
                    if self.ivars().frame_demand.take() {
                        let (age, until_present) = super::link_timing::tick(
                            objc2_quartz_core::CACurrentMediaTime(),
                            link.timestamp(),
                            link.targetTimestamp(),
                        );
                        self.delivery()
                            .dispatch_frame(crate::frame_request_timed(age, until_present));
                    } else {
                        link.setPaused(true);
                    }
                }
            });
        }
    }

    // SAFETY: NSObjectProtocol has no additional requirements.
    unsafe impl NSObjectProtocol for FluiView {}

    // SAFETY: the view is main-thread-only and answers the optional methods
    // it declares; UIKit holds the delegate weakly, and the view outlives the
    // recognizers it installs.
    unsafe impl UIGestureRecognizerDelegate for FluiView {
        /// A recognizer's event: its uptime stamps what the recognizer
        /// reports, as touches are stamped (a recognizer has no time).
        #[unsafe(method(gestureRecognizer:shouldReceiveEvent:))]
        fn should_receive_event(&self, _recognizer: &UIGestureRecognizer, event: &UIEvent) -> bool {
            os_entry("gestureRecognizer:shouldReceiveEvent:", (), AfterPanic::Answer(|()| true), || {
                self.ivars().gesture_stamp.set(Some(event.timestamp()));
                true
            })
        }

        /// The view's recognizers only report: a trackpad's pinch, rotation
        /// and scroll run together, and none holds another back.
        #[unsafe(method(gestureRecognizer:shouldRecognizeSimultaneouslyWithGestureRecognizer:))]
        fn recognizes_simultaneously(
            &self,
            _recognizer: &UIGestureRecognizer,
            _other: &UIGestureRecognizer,
        ) -> bool {
            os_entry(
                "gestureRecognizer:shouldRecognizeSimultaneouslyWithGestureRecognizer:",
                (),
                AfterPanic::Answer(|()| true),
                || true,
            )
        }
    }
);

/// What a view needs to name its display: the platform's source, the screen
/// slot it shares with its window, and the window that owns its link periods.
struct ViewDisplay {
    displays: Arc<dyn HostDisplays>,
    screen: Rc<Cell<ScreenIdentity>>,
    window: WindowId,
}

impl FluiView {
    /// Build the content view for one window, sized to the screen's bounds,
    /// which hands its touches to `touches`.
    #[expect(
        clippy::too_many_arguments,
        reason = "each argument is a part the window shares with its one view, built by its one caller"
    )]
    fn new(
        mtm: MainThreadMarker,
        delivery: Rc<WindowDelivery>,
        touches: Box<dyn ViewTouches>,
        metrics: Rc<RefCell<WindowMetrics>>,
        dark: Rc<Cell<bool>>,
        owner_signal: std::sync::Weak<crate::owner::signal::OwnerSignal>,
        display: ViewDisplay,
        pointer_lock: Option<ViewPointerLock>,
    ) -> Retained<Self> {
        let bounds = objc2_ui_kit::UIScreen::mainScreen(mtm).bounds();
        let this = mtm.alloc::<Self>();
        let this = this.set_ivars(ContainedIvars::new(FluiViewIvars {
            delivery,
            text: std::cell::OnceCell::new(),
            released: std::cell::OnceCell::new(),
            accessibility: crate::owner::accessibility_slot::AccessibilitySlot::default(),
            owner_signal,
            input: RefCell::new(touches),
            sampling: std::cell::Cell::new(SamplingAdmission::Detached),
            sampling_active: std::cell::Cell::new(false),
            scale_streak: std::cell::Cell::default(),
            sampling_pending: std::cell::Cell::new(false),
            display_link: RefCell::new(None),
            frame_demand: Arc::default(),
            tick_held: std::cell::Cell::new(true),
            input_dispatching: std::cell::Cell::new(false),
            laid_out: std::cell::Cell::new(Size::new(0.0, 0.0)),
            frame_rate_hint: std::cell::Cell::new(flui_platform::FrameRateHint::Default),
            displays: display.displays,
            screen: display.screen,
            window_id: display.window,
            metrics,
            dark,
            gesture_stamp: std::cell::Cell::new(None),
            keyboard: std::cell::Cell::new(None),
            pointer_lock,
            native_parts: RefCell::default(),
            native_views: std::cell::OnceCell::new(),
            is_turning: Cell::new(false),
            hardware_keys: RefCell::default(),
        }));
        // SAFETY: `initWithFrame:` is `UIView`'s designated initializer; the
        // `super(this)` receiver is the partially-initialized allocation with
        // its ivars already set above, which is the `define_class!` idiom.
        let this: Retained<Self> = unsafe { msg_send![super(this), initWithFrame: bounds] };
        // Multi-touch is what a gesture layer needs; without it UIKit reports
        // only the first finger of a chord.
        this.setMultipleTouchEnabled(true);
        // SAFETY: the live view declares onPencilHover: above. UIKit retains
        // the recognizer when installed; its target does not retain the view.
        let hover = unsafe {
            UIHoverGestureRecognizer::initWithTarget_action(
                mtm.alloc(),
                Some(&this),
                Some(sel!(onPencilHover:)),
            )
        };
        hover.setAllowedTouchTypes(&NSArray::from_retained_slice(&[NSNumber::new_isize(
            UITouchType::Stylus.0,
        )]));
        hover.setCancelsTouchesInView(false);
        hover.setDelegate(Some(ProtocolObject::from_ref(&*this)));
        this.addGestureRecognizer(&hover);
        this.install_indirect_recognizers(mtm);
        // SAFETY: the live view declares `keyboardWillChangeFrame:`,
        // `keyboardDidChangeFrame:`, `keyboardWillShow:`,
        // `keyboardWillHide:` and `nativeFieldEdited:` above, each taking the
        // one `NSNotification` argument the center sends, and the names are UIKit's constant
        // strings, set before any code of the app runs and never written. The
        // center does not retain its observer and drops a selector observer
        // when it deallocates (iOS 9 and later, below the floor), so
        // no removal is owed; a `nil` object observes every sender's
        // keyboard.
        unsafe {
            let center = NSNotificationCenter::defaultCenter();
            for (selector, name) in [
                (
                    sel!(keyboardWillChangeFrame:),
                    UIKeyboardWillChangeFrameNotification,
                ),
                (
                    sel!(keyboardDidChangeFrame:),
                    UIKeyboardDidChangeFrameNotification,
                ),
                (sel!(keyboardWillShow:), UIKeyboardWillShowNotification),
                (sel!(keyboardWillHide:), UIKeyboardWillHideNotification),
                (
                    sel!(nativeFieldEdited:),
                    UITextFieldTextDidBeginEditingNotification,
                ),
                (
                    sel!(nativeFieldEdited:),
                    UITextFieldTextDidEndEditingNotification,
                ),
                (
                    sel!(nativeFieldEdited:),
                    UITextViewTextDidBeginEditingNotification,
                ),
                (
                    sel!(nativeFieldEdited:),
                    UITextViewTextDidEndEditingNotification,
                ),
            ] {
                center.addObserver_selector_name_object(&this, selector, Some(name), None);
            }
        }
        // The name is UIKit's own, read at run time by the lock owner; a
        // device without it locks nothing and the view observes nothing. A
        // `nil` object hears every scene's, as the notification names the
        // scene only in its user info: the view reads its own scene's lock.
        if let Some(name) = this
            .ivars()
            .pointer_lock
            .as_ref()
            .and_then(|lock| lock.locks.lock_notification())
        {
            // SAFETY: the live view declares `pointerLockStateDidChange:`
            // above, taking the one `NSNotification` argument the center
            // sends; the center drops the observer when the view deallocates,
            // as for the keyboard's.
            unsafe {
                NSNotificationCenter::defaultCenter().addObserver_selector_name_object(
                    &this,
                    sel!(pointerLockStateDidChange:),
                    Some(name),
                    None,
                );
            }
        }
        // What lies under it, the window's colour or a native view, is seen where the layer it
        // draws on lets it through. That layer says itself while it lets nothing.
        this.setOpaque(false);
        this.sample_appearance();
        this
    }

    /// The recognizers of an iPad's trackpad and mouse: its two-finger
    /// scroll, pinch and rotation, and its cursor's hover. Each takes the
    /// indirect pointer alone, so a finger's touches stay the view's own, and
    /// none cancels them.
    fn install_indirect_recognizers(&self, mtm: MainThreadMarker) {
        let indirect =
            || NSArray::from_retained_slice(&[NSNumber::new_isize(UITouchType::IndirectPointer.0)]);
        let install = |recognizer: &UIGestureRecognizer, touch_types: &NSArray<NSNumber>| {
            recognizer.setAllowedTouchTypes(touch_types);
            recognizer.setCancelsTouchesInView(false);
            recognizer.setDelegate(Some(ProtocolObject::from_ref(self)));
            self.addGestureRecognizer(recognizer);
        };
        // SAFETY: the live view declares the
        // action selector above. UIKit retains the recognizer once installed;
        // its target does not retain the view.
        let scroll = unsafe {
            UIPanGestureRecognizer::initWithTarget_action(
                mtm.alloc(),
                Some(self),
                Some(sel!(onTrackpadScroll:)),
            )
        };
        // SAFETY: as for the scroll.
        let wheel = unsafe {
            UIPanGestureRecognizer::initWithTarget_action(
                mtm.alloc(),
                Some(self),
                Some(sel!(onMouseWheel:)),
            )
        };
        // A scroll is no touch: each pan takes none, only the scroll events
        // (`allowedScrollTypesMask`, iOS 13.4, below the floor). A trackpad's
        // continuous scroll and a wheel's discrete notches get one recognizer
        // each, so the notches never read as fingers.
        scroll.setAllowedScrollTypesMask(UIScrollTypeMask::Continuous);
        install(&scroll, &NSArray::<NSNumber>::new());
        wheel.setAllowedScrollTypesMask(UIScrollTypeMask::Discrete);
        install(&wheel, &NSArray::<NSNumber>::new());
        // SAFETY: as for the scroll.
        let pinch = unsafe {
            UIPinchGestureRecognizer::initWithTarget_action(
                mtm.alloc(),
                Some(self),
                Some(sel!(onTrackpadPinch:)),
            )
        };
        install(&pinch, &indirect());
        // SAFETY: as for the scroll.
        let rotation = unsafe {
            UIRotationGestureRecognizer::initWithTarget_action(
                mtm.alloc(),
                Some(self),
                Some(sel!(onTrackpadRotation:)),
            )
        };
        install(&rotation, &indirect());
        // SAFETY: as for the scroll.
        let cursor = unsafe {
            UIHoverGestureRecognizer::initWithTarget_action(
                mtm.alloc(),
                Some(self),
                Some(sel!(onCursorHover:)),
            )
        };
        install(&cursor, &indirect());
    }

    /// Record the view's light/dark style, reporting it when it changed.
    fn sample_appearance(&self) {
        let traits = self.traitCollection();
        // SAFETY: a plain getter on the immutable trait collection UIKit just
        // returned; `FluiView` is main-thread-only, so this runs on the main
        // thread UIKit requires.
        let dark = unsafe { traits.userInterfaceStyle() } == UIUserInterfaceStyle::Dark;
        if self.ivars().dark.replace(dark) != dark {
            self.delivery().publish_state();
        }
    }

    /// Read the system's pointer lock of this view's scene again and tell the
    /// lock owner, which publishes and moves the mouse's motion; a lock the
    /// system let go of while the window still asks keeps the window's ask,
    /// and UIKit is asked to read its preference again. A view out of its
    /// scene holds no lock.
    fn follow_pointer_lock(&self) {
        let Some(lock) = &self.ivars().pointer_lock else {
            return;
        };
        // UIKit is messaged with nothing of the owner borrowed.
        let locked = self
            .window()
            .and_then(|window| window.windowScene())
            .and_then(|scene| scene.pointerLockState())
            .is_some_and(|state| state.isLocked());
        lock.locks.reported(lock.window, locked, self.mtm());
    }

    /// The locked mouse moved by `delta` (right and down positive), as the
    /// lock owner routes it to the window holding the lock: one raw motion at
    /// the place the pointer rests, delivered once the view's input lets go
    /// of its borrow. A view out of its window delivers nothing.
    fn locked_motion(&self, delta: (f64, f64)) {
        self.pin_for_native_callback();
        if self.window().is_none() {
            return;
        }
        let events = self.ivars().input.borrow_mut().locked_motion(delta);
        self.with_input_frame(|| {
            for event in events {
                self.delivery().dispatch_input(event);
            }
        });
    }

    /// The view's traits changed, or it moved to another window: what the
    /// window's text input captured of them no longer holds.
    fn invalidate_text_sizing(&self) {
        if let Some(text) = self.ivars().text.get() {
            text.invalidate_sizing();
        }
    }

    /// The window's text size, captured by its text input from the view's
    /// traits while the view is attached to the window it serves; a capture
    /// that saw the view move on meanwhile is withdrawn.
    fn capture_text_sizing(
        &self,
    ) -> Result<crate::TextSizingCaptureState, crate::TextSizingCaptureError> {
        let admission = self.ivars().sampling.get();
        let SamplingAdmission::Active {
            window: identity, ..
        } = admission
        else {
            return Err(crate::TextSizingCaptureError::Unavailable);
        };
        let window = self
            .window()
            .ok_or(crate::TextSizingCaptureError::Unavailable)?;
        if std::ptr::from_ref::<UIWindow>(&window) as usize != identity {
            self.invalidate_text_sizing();
            return Err(crate::TextSizingCaptureError::Unavailable);
        }
        let text = self
            .ivars()
            .text
            .get()
            .map(Rc::clone)
            .ok_or(crate::TextSizingCaptureError::Unavailable)?;
        let captured = text.capture_sizing()?;
        let attached = self
            .window()
            .is_some_and(|window| std::ptr::from_ref::<UIWindow>(&window) as usize == identity);
        if self.ivars().sampling.get() != admission || !attached {
            text.invalidate_sizing();
            return Err(crate::TextSizingCaptureError::Unavailable);
        }
        Ok(captured)
    }

    /// Create the per-frame tick, targeting this view's `onDisplayLink:`.
    ///
    /// The link is added to the main run loop, so it fires on the main thread
    /// and therefore on the owner lane, in the common modes: the run loop
    /// `UIApplicationMain` drives leaves the default mode for
    /// `UITrackingRunLoopMode` while UIKit tracks a touch (a native scroll
    /// view or control, an edit menu, an interactive keyboard dismissal), and
    /// a link in the default mode alone would tick again only once the
    /// tracking ends.
    ///
    /// `screen` is the one the window's scene is on: the link is asked for the
    /// rate the window's hint names, the screen's best rate while the
    /// presentation is active and the system's choice otherwise.
    fn start_display_link(&self, screen: &UIScreen) {
        if self.ivars().display_link.borrow().is_some() {
            return;
        }
        // SAFETY: `displayLinkWithTarget:selector:` is the documented
        // constructor; `self` is a live `FluiView` and `onDisplayLink:` is a
        // method this class declares above. `addToRunLoop:forMode:` attaches
        // it to the main run loop.
        let link =
            unsafe { CADisplayLink::displayLinkWithTarget_selector(self, sel!(onDisplayLink:)) };
        // SAFETY: the main run loop is live and `NSRunLoopCommonModes` is
        // Foundation's constant pseudo-mode, set before any code of the app
        // runs and never written.
        unsafe {
            link.addToRunLoop_forMode(&NSRunLoop::mainRunLoop(), NSRunLoopCommonModes);
        }
        self.ivars()
            .displays
            .request_frame_rate(&link, screen, self.ivars().frame_rate_hint.get());
        self.ivars().display_link.replace(Some(link));
    }

    /// Take the window's frame-rate `hint`, and ask the link for it on the
    /// screen the window's scene is on. A view with no link yet, or in no
    /// scene, keeps the hint for the link it starts.
    fn take_frame_rate_hint(&self, hint: flui_platform::FrameRateHint) {
        self.ivars().frame_rate_hint.set(hint);
        let link = self.ivars().display_link.borrow().clone();
        let screen = self
            .window()
            .and_then(|window| window.windowScene())
            .map(|scene| scene.screen());
        if let (Some(link), Some(screen)) = (link, screen) {
            self.ivars()
                .displays
                .request_frame_rate(&link, &screen, hint);
        }
    }

    /// Take `screen` as the one this window is on. A change of screen resets
    /// what the link measured, asks the link for the new screen's best rate,
    /// and tells the owner the display may have changed.
    fn adopt_screen(&self, screen: &UIScreen) {
        let identity = self
            .ivars()
            .displays
            .identify(MainThreadMarker::from(self), screen);
        let moved = self.ivars().displays.move_window(
            MainThreadMarker::from(self),
            self.ivars().window_id,
            &self.ivars().screen,
            identity,
        );
        if !moved {
            return;
        }
        let link = self.ivars().display_link.borrow().clone();
        if let Some(link) = link {
            self.ivars().displays.request_frame_rate(
                &link,
                screen,
                self.ivars().frame_rate_hint.get(),
            );
        }
        self.delivery().publish_state();
    }

    /// The scene is gone: this window names no screen until it is attached
    /// again. Its link's measurement on the old screen is forgotten and, if
    /// the identity was set, the owner is told the display changed. No borrow
    /// is held across the callback.
    fn detach_screen(&self) {
        let moved = self.ivars().displays.move_window(
            MainThreadMarker::from(self),
            self.ivars().window_id,
            &self.ivars().screen,
            ScreenIdentity::default(),
        );
        if moved {
            self.delivery().publish_state();
        }
    }

    /// Hand the cadence one tick shows (the time to the frame it targets) to
    /// the displays, which publish it when it leaves the band around the last
    /// published period.
    fn observe_link_cadence(&self, link: &CADisplayLink) {
        let interval = link.targetTimestamp() - link.timestamp();
        let number = self.ivars().screen.get().number;
        let published = self.ivars().displays.observe_link(
            MainThreadMarker::from(self),
            self.ivars().window_id,
            number,
            interval,
        );
        if !published {
            return;
        }
        if let Some(signal) = self.ivars().owner_signal.upgrade() {
            let _ = signal.wake();
        }
    }

    /// Runs `dispatch`, which hands input to the window, then the frame that input asked for at
    /// once when the link was paused before it: a tick found no frame asked for, so a whole
    /// refresh passed with none and this frame aims at a refresh no other frame holds (ADR-0426).
    /// Otherwise the frame waits for the link's next tick. Input UIKit delivers inside `dispatch`
    /// runs its own `dispatch` only, so one input frame runs per outermost input. The frame is
    /// requested with the reading, since the link reported no vsync for it, and the link runs on,
    /// so its next tick serves a frame this one asked for or pauses it again.
    fn with_input_frame<R>(&self, dispatch: impl FnOnce() -> R) -> R {
        let flag = &self.ivars().input_dispatching;
        let outer = !flag.replace(true);
        let idle = outer
            && !self.ivars().tick_held.get()
            && !self.ivars().frame_demand.pending()
            && self
                .ivars()
                .display_link
                .borrow()
                .as_ref()
                .is_some_and(|link| link.isPaused());
        let dispatched = {
            // Cleared on every exit of the outer call, a panic in `dispatch` included.
            let _outer = outer.then(|| std::mem::DropGuard::new(flag, |flag| flag.set(false)));
            dispatch()
        };
        if idle {
            self.run_asked_frame();
        }
        dispatched
    }

    /// Runs the frame a new size asks for so that the layout pass that brought the size shows it: with
    /// `presentsWithTransaction` set, wgpu waits until Metal scheduled the frame and puts its drawable in
    /// the current transaction, the one a rotation animates. The frame renders on this thread, and the
    /// wait holds it, so the flag is cleared after the frame. The text sizes the frame lacks are answered
    /// on this thread, and the runtime draws it again inside this one delivery (ADR-0183).
    fn run_resized_frame(&self) {
        self.ivars().is_turning.set(true);
        self.present_with_transaction(true);
        let _after = std::mem::DropGuard::new(self, |view| {
            view.ivars().is_turning.set(false);
            view.present_with_transaction(false);
        });
        self.run_asked_frame();
    }

    /// The frame that moved native views is presented. One of a new size may be drawn again in the
    /// same delivery, and goes the way of the first.
    fn native_views_settled(&self) {
        self.present_with_transaction(self.ivars().is_turning.get());
    }

    /// Has the frames presented in the Core Animation transaction they are drawn in, or as soon as
    /// the GPU has drawn them.
    fn present_with_transaction(&self, does: bool) {
        if let Some(metal) = self.metal_layers().pop() {
            metal.setPresentsWithTransaction(does);
        }
    }

    /// Whether `point`, in this view, is on a part of a native view that takes the presses. The far
    /// edges of a part are not in it: what lies there has them.
    fn is_over_a_native_view(&self, point: NSPoint) -> bool {
        let is_in = |part: &Rect<f64>| {
            (part.left()..part.right()).contains(&point.x)
                && (part.top()..part.bottom()).contains(&point.y)
        };
        self.ivars().native_parts.borrow().iter().any(is_in)
    }

    /// The first responder may be another by the owner's next turn.
    fn keyboard_moves(&self) {
        let views = self.ivars().native_views.get();
        if let Some(views) = views.and_then(std::rc::Weak::upgrade) {
            views.keyboard_moves();
        }
    }

    /// The layers wgpu's surfaces draw into, the live one last: each surface adds its own over the
    /// others, and none leaves the view with its surface.
    fn metal_layers(&self) -> Vec<Retained<CAMetalLayer>> {
        // SAFETY: `layer` is a `UIView` property that is never nil; it is sent to this view on the main
        // thread, and the annotation states its type.
        let layer: Retained<CALayer> = unsafe { msg_send![self, layer] };
        // SAFETY: the array is read here, on the main thread, and no layer is added or removed meanwhile.
        let layers = unsafe { layer.sublayers() };
        layers.map_or_else(Vec::new, |layers| {
            layers
                .iter()
                .filter_map(|layer| layer.downcast::<CAMetalLayer>().ok())
                .collect()
        })
    }

    /// Whether the layer of a surface that went is under the live one.
    fn has_covered_layers(&self) -> bool {
        self.metal_layers().len() > 1
    }

    /// Takes out all but the last layer: before a surface is made that is the last picture, which stays
    /// on the screen until the new surface has drawn over it, and after that the live one.
    fn remove_covered_layers(&self) {
        let mut layers = self.metal_layers();
        layers.pop();
        for covered in layers {
            covered.removeFromSuperlayer();
        }
    }

    /// Runs the frame the window was asked for now, if one is wanted and the lifecycle lets the window
    /// draw, instead of at the link's next tick. The request carries the reading, since the link reported
    /// no vsync for it, and the link runs on, so its next tick serves a frame this one asked for or
    /// pauses it again.
    fn run_asked_frame(&self) {
        if self.ivars().tick_held.get()
            || self.window().is_none()
            || !self.ivars().frame_demand.take()
        {
            return;
        }
        let link = self.ivars().display_link.borrow().clone();
        if let Some(link) = link {
            link.setPaused(false);
        }
        self.delivery().dispatch_frame(crate::frame_request_now());
    }

    /// The window's input asks for a frame (a handler took the input): the same demand a redraw
    /// request marks, served by [`Self::with_input_frame`] or the link's next tick.
    fn request_input_frame(&self) {
        if self.ivars().frame_demand.request() {
            self.run_link_if_wanted();
        }
    }

    /// Hold or release the tick — driven by the app's background/foreground
    /// transitions so a suspended app does no work. A release owes a frame
    /// (the surface may be new), so the link runs until it is drawn.
    pub(super) fn set_display_link_paused(&self, paused: bool) {
        self.ivars().tick_held.set(paused);
        if !paused {
            self.ivars().frame_demand.request();
        }
        self.run_link_if_wanted();
    }

    /// Pause the link while the lifecycle holds it, and run it while a frame is asked for.
    /// Otherwise it stays as it is: only a tick that finds no frame asked for pauses it, so a
    /// paused link means a whole refresh passed with no frame (ADR-0426), and a resume that
    /// arrives after the frame it asked for already ran leaves the running link alone.
    fn run_link_if_wanted(&self) {
        let link = self.ivars().display_link.borrow().clone();
        if let Some(link) = link {
            if self.ivars().tick_held.get() {
                link.setPaused(true);
            } else if self.ivars().frame_demand.pending() {
                link.setPaused(false);
            }
        }
    }

    /// The frame demand the window's requester shares.
    fn frame_demand(&self) -> Arc<crate::owner::frame_demand::FrameDemand> {
        Arc::clone(&self.ivars().frame_demand)
    }

    fn invalidate_display_link(&self) {
        let link = self.ivars().display_link.borrow_mut().take();
        if let Some(link) = link {
            link.invalidate();
            // A link that is gone measures nothing: the screen's period is
            // unknown until its replacement ticks.
            let number = self.ivars().screen.get().number;
            self.ivars().displays.forget_link(
                MainThreadMarker::from(self),
                self.ivars().window_id,
                number,
            );
        }
    }

    fn delivery(&self) -> &Rc<WindowDelivery> {
        &self.ivars().delivery
    }

    /// The bridge's element at `point`, autoreleased (null over no element), or
    /// `None` while the view has no bridge, so the caller asks `UIView`.
    fn bridge_hit_test(&self, point: NSPoint) -> Option<*mut AnyObject> {
        let at = ViewPoint {
            x: point.x,
            y: point.y,
        };
        self.ivars()
            .accessibility
            .get()
            .and_then(|bridge| bridge.hit_test(at))
            .map(<*mut std::ffi::c_void>::cast::<AnyObject>)
    }

    fn pin_for_native_callback(&self) {
        // UIKit can keep using the receiver after a Rust observer terminally
        // closes its logical window. Hold it through the outer autorelease pool.
        let _ = Retained::autorelease_ptr(self.retain());
        if let Some(window) = self.window() {
            if let Some(controller) = window.rootViewController() {
                let _ = Retained::autorelease_ptr(controller);
            }
            let _ = Retained::autorelease_ptr(window);
        }
    }

    /// Convert a UIKit touch batch and dispatch each event, then ask for a
    /// frame where a handler took the input, as Android's motion path does;
    /// the caller runs it through [`Self::with_input_frame`].
    fn dispatch_touches(
        &self,
        touches: &NSSet<UITouch>,
        phase: TouchPhase,
        event: Option<&UIEvent>,
    ) {
        let mut batch = Vec::with_capacity(touches.count());
        for touch in touches {
            let current_window = self.window();
            let in_window = current_window.as_ref().is_some_and(|current| {
                touch.window().as_ref().is_some_and(|origin| {
                    std::ptr::eq::<UIWindow>(&raw const **origin, &raw const **current)
                })
            });
            // A cancel retires its contact wherever the view is: one dropped
            // while the view leaves its window would keep the contact, and a
            // Pencil's hover suppression with it, alive.
            if !in_window && phase != TouchPhase::Cancel {
                if current_window.is_none() {
                    break;
                }
                continue;
            }
            let assembled = self.ivars().input.borrow_mut().touch(&touch, phase, event);
            if !assembled.is_empty() {
                batch.push(assembled);
            }
        }
        let events: Vec<PlatformInput> = if batch.len() > 1 {
            crate::input::assembly::framed(
                batch
                    .into_iter()
                    .map(crate::input::assembly::Assembled::from_vec),
            )
            .into_iter()
            .collect()
        } else {
            batch.into_iter().flatten().collect()
        };
        let mut any = false;
        for event in events {
            let mut ups = Vec::new();
            let mut inspect = |pointer_event: &PointerEvent| match pointer_event {
                PointerEvent::Enter(signal)
                    if signal.pointer.kind == flui_platform::input::pointer::PointerKind::Mouse =>
                {
                    self.delivery().report_hover(true);
                }
                PointerEvent::Leave(signal)
                    if signal.pointer.kind == flui_platform::input::pointer::PointerKind::Mouse =>
                {
                    self.delivery().report_hover(false);
                }
                PointerEvent::Up(up) => {
                    if let Some(press) = up.press() {
                        ups.push(press);
                    }
                }
                _ => {}
            };
            match &event {
                PlatformInput::Pointer(pointer_event) => inspect(pointer_event),
                PlatformInput::PointerFrame(frame) => {
                    for pointer_event in frame.events() {
                        inspect(pointer_event);
                    }
                }
                _ => {}
            }
            let mut failure = flui_foundation::panic::FirstPanic::new();
            let result = failure.contain(|| self.delivery().dispatch_input(event));
            any |= result.is_some_and(|result| result.default_prevented);
            if let Some(released) = self.ivars().released.get() {
                for press in ups {
                    failure.contain(|| released(press));
                }
            }
            failure.resume();
        }
        if any {
            self.request_input_frame();
        }
    }

    /// Cancel all open contacts and trackpad gestures on scene deactivation.
    fn focus_lost(&self) {
        let cancels = self.ivars().input.borrow_mut().focus_lost();
        let mut failure = flui_foundation::panic::FirstPanic::new();
        for cancel in cancels {
            failure.contain(|| {
                let _ = self.delivery().dispatch_input(cancel);
            });
        }
        failure.resume();
    }

    /// Convert what an indirect gesture's `recognizer` reports and dispatch
    /// it, as a touch batch is.
    fn dispatch_trackpad(&self, recognizer: &UIGestureRecognizer, gesture: TrackpadGesture) {
        if self.window().is_none() {
            return;
        }
        // SAFETY: UIKit invokes the action with a live gesture recognizer;
        // `state` is its documented enum-valued getter (omitted by the
        // bindings).
        let state: UIGestureRecognizerState = unsafe { msg_send![recognizer, state] };
        let location = recognizer.locationInView(Some(self));
        let stamp = self.ivars().gesture_stamp.get();
        let events = self.ivars().input.borrow_mut().trackpad(
            gesture,
            state.0,
            (location.x, location.y),
            stamp,
            crate::input::apple::keys::modifiers_of_flags(
                recognizer.modifierFlags().0.cast_unsigned(),
            ),
        );
        self.with_input_frame(|| {
            let mut any = false;
            for event in events {
                if self.window().is_none() {
                    break;
                }
                match &event {
                    PlatformInput::Pointer(PointerEvent::Enter(signal))
                        if signal.pointer.kind
                            == flui_platform::input::pointer::PointerKind::Mouse =>
                    {
                        self.delivery().report_hover(true);
                    }
                    PlatformInput::Pointer(PointerEvent::Leave(signal))
                        if signal.pointer.kind
                            == flui_platform::input::pointer::PointerKind::Mouse =>
                    {
                        self.delivery().report_hover(false);
                    }
                    _ => {}
                }
                if self.window().is_none() {
                    break;
                }
                any |= self.delivery().dispatch_input(event).default_prevented;
            }
            if any {
                self.request_input_frame();
            }
        });
    }

    /// Commit one coherent native snapshot, then emit changed fields without
    /// holding storage. Every emission rechecks admission after foreign callbacks.
    fn sample_metrics(&self) {
        self.ivars().sampling_pending.set(true);
        if self.ivars().sampling_active.replace(true) {
            return;
        }
        struct Lease<'a>(&'a std::cell::Cell<bool>);
        impl Drop for Lease<'_> {
            fn drop(&mut self) {
                self.0.set(false);
            }
        }
        let _lease = Lease(&self.ivars().sampling_active);
        while self.ivars().sampling_pending.replace(false) {
            self.sample_metrics_once();
        }
    }

    /// Takes the keyboard notification `note`, a `notice`, starting now from
    /// where the keyboard's inset is, and samples the metrics that publish
    /// it when it changes the note that stood. `keyboard::KeyboardNotification::kept`
    /// decides that: a notification that says nothing new of where the
    /// keyboard ends up (no end frame, UIKit's zero frame while the user
    /// drags a floating keyboard, a later notice of a move already under
    /// way) leaves the note standing and publishes nothing.
    fn keyboard_noticed(&self, note: &NSNotification, notice: keyboard::Notice) {
        let info = note.userInfo();
        let value = |key: &NSString| info.as_ref()?.objectForKey(key.as_ref());
        // SAFETY: the three keys are UIKit's constant strings, set before
        // any code of the app runs and never written.
        let (end_key, duration_key, curve_key) = unsafe {
            (
                UIKeyboardFrameEndUserInfoKey,
                UIKeyboardAnimationDurationUserInfoKey,
                UIKeyboardAnimationCurveUserInfoKey,
            )
        };
        let end = value(end_key)
            .and_then(|end| end.downcast::<NSValue>().ok())
            .map(|end| {
                // SAFETY: UIKit documents the end frame as an `NSValue`
                // holding a `CGRect`, and `CGRectValue` reads no other kind of
                // value than the one it was made of.
                let end = unsafe { end.CGRectValue() };
                keyboard::Frame {
                    x: end.origin.x,
                    y: end.origin.y,
                    width: end.size.width,
                    height: end.size.height,
                }
            });
        let number =
            |key: &NSString| value(key).and_then(|number| number.downcast::<NSNumber>().ok());
        let seconds = number(duration_key).map_or(0.0, |seconds| seconds.doubleValue());
        let curve = number(curve_key).map_or(isize::MAX, |curve| curve.integerValue());
        let start = flui_platform::EventTime::now();
        let from = self.ivars().metrics.borrow().keyboard.at(start);
        let keyboard_notification = keyboard::KeyboardNotification {
            notice,
            end,
            change: keyboard::Change {
                from,
                start,
                seconds,
                curve: keyboard::curve_of(curve),
            },
        };
        let standing = self.ivars().keyboard.get();
        let kept = keyboard_notification.kept(standing);
        if kept == standing {
            return;
        }
        self.ivars().keyboard.set(kept);
        self.sample_metrics();
    }

    /// The keyboard the standing notification puts over this view as it lies
    /// in `window` now, `size` in points; hidden before any.
    fn keyboard_over(&self, window: &UIWindow, size: Size<f64>) -> flui_platform::SoftKeyboard {
        let Some(note) = self.ivars().keyboard.get() else {
            return flui_platform::SoftKeyboard::HIDDEN;
        };
        // The end frame is in screen coordinates: into the window, then into
        // this view.
        let to_view = |end: keyboard::Frame| {
            let screen = CGRect::new(
                CGPoint::new(end.x, end.y),
                CGSize::new(end.width, end.height),
            );
            let view = self.convertRect_fromView(window.convertRect_fromWindow(screen, None), None);
            keyboard::Frame {
                x: view.origin.x,
                y: view.origin.y,
                width: view.size.width,
                height: view.size.height,
            }
        };
        note.keyboard(size, to_view).unwrap_or_else(|| {
            tracing::warn!(
                ?note,
                "UIKit reported a keyboard FLUI cannot publish; none is"
            );
            flui_platform::SoftKeyboard::HIDDEN
        })
    }

    fn sample_metrics_once(&self) {
        let admission = self.ivars().sampling.get();
        // Only `window` is destructured out: the attachment `token` rides
        // along in `admission` and is validated by the whole-variant equality
        // re-checks below (before the commit, and again after the resize
        // dispatch), which is what makes an attachment swap mid-sample drop
        // this snapshot. The address compare that follows covers a different
        // case the token cannot see — UIKit re-hosting this view into another
        // window without going through `attach`, which leaves `admission`
        // untouched while `self.window()` no longer agrees with it.
        let SamplingAdmission::Active {
            window: identity, ..
        } = admission
        else {
            return;
        };
        let Some(window) = self.window() else {
            return;
        };
        if std::ptr::from_ref::<UIWindow>(&window) as usize != identity {
            return;
        }
        // The scene can be shown on another screen without a new attachment;
        // layout and trait changes are where this view learns of it. A change
        // dispatches a callback, so admission is rechecked below as for any
        // other emission.
        if let Some(scene) = window.windowScene() {
            let screen = scene.screen();
            self.adopt_screen(&screen);
            // A view without `drawRect:` keeps a content scale of 1.0 on any
            // screen, and the Metal layer wgpu adds follows this view's layer
            // scale, so a 3x screen would get a 1x drawable stretched three
            // times and a snapshot claiming a pixel ratio of 1. The screen's
            // scale is the one to render and report at.
            if self.contentScaleFactor() != screen.scale() {
                self.setContentScaleFactor(screen.scale());
            }
        }
        let bounds = self.bounds();
        let insets = self.safeAreaInsets();
        let size = Size::new(bounds.size.width, bounds.size.height);
        // The content scale by the hosts' one rule; nothing is borrowed here.
        let mut streak = self.ivars().scale_streak.get();
        let (scale, refused) = streak.read(self.contentScaleFactor(), "UIView contentScaleFactor");
        self.ivars().scale_streak.set(streak);
        if let Some(refused) = refused {
            refused.report();
        }
        let next = WindowMetrics {
            size,
            scale,
            safe_area: EdgeInsets::new(insets.top, insets.right, insets.bottom, insets.left),
            keyboard: self.keyboard_over(&window, size),
        };
        if self.ivars().sampling.get() != admission
            || next.size.width <= 0.0
            || next.size.height <= 0.0
        {
            return;
        }
        let previous = {
            let mut metrics = self.ivars().metrics.borrow_mut();
            std::mem::replace(&mut *metrics, next)
        };
        if previous != next {
            // The size, scale, safe area and keyboard go out in one revision.
            self.delivery().publish_state();
        }
    }
}

/// The scene lifecycle a window keeps on the main thread: what the scene last
/// said of its focus and visibility, the generation that tells a stale
/// observation, and the observations queued while one is applied.
struct IOSLifecycle {
    focused: bool,
    visible: bool,
    /// Exhausted, it moves the generation on no more: an edge that gets none
    /// is refused and never queued, so no stale observation shares a
    /// generation with a later one.
    generations: LifecycleGenerations,
    generation: LifecycleGeneration,
    pending: VecDeque<(LifecycleObservation, LifecycleGeneration)>,
    dispatching: bool,
}

/// What a window's surface targets ask before they hand out a handle, on the
/// main thread: whether the window closed for good, and what its scene lets
/// it run (a detached window has no surface). The window writes both; its
/// targets, which are `Send + Sync` by contract, read them through a
/// [`NativeOwner`], so neither crosses a thread.
struct SurfaceAdmission {
    closed: Cell<bool>,
    execution: Cell<WindowExecutionState>,
}

impl SurfaceAdmission {
    /// Whether a surface may be made from the window now.
    fn admits(&self) -> bool {
        !self.closed.get() && self.execution.get() != WindowExecutionState::Detached
    }
}

#[derive(Clone, Copy, PartialEq)]
struct WindowMetrics {
    size: Size<f64>,
    scale: flui_foundation::geometry::DevicePixelRatio,
    safe_area: EdgeInsets,
    keyboard: flui_platform::SoftKeyboard,
}

/// The orientations the application's package lists, of an iPad or an iPhone:
/// `infoDictionary` already holds the list of the device it runs on.
fn listed_orientations(is_ipad: bool) -> crate::window::apple::scene_screen::Orientations {
    let listed = NSBundle::mainBundle()
        .objectForInfoDictionaryKey(&NSString::from_str("UISupportedInterfaceOrientations"))
        .and_then(|value| value.downcast::<NSArray>().ok());
    let names: Vec<String> = listed
        .iter()
        .flat_map(|names| names.iter())
        .filter_map(|name| name.downcast::<NSString>().ok())
        .map(|name| name.to_string())
        .collect();
    package_orientations(names.iter().map(String::as_str), is_ipad)
}

/// Whether `window` fills its screen, the one scene UIKit locks the pointer of
/// and hides the status bar over
/// ([`crate::window::apple::pointer_lock::fills_its_screen`]).
fn fills_its_screen(window: &UIWindow) -> bool {
    let (own, screen) = (window.bounds().size, window.screen().bounds().size);
    crate::window::apple::pointer_lock::fills_its_screen(
        (own.width, own.height),
        (screen.width, screen.height),
    )
}

/// UIKit's edge set for the edges the exclusion regions reach.
fn rect_edge(edges: crate::window::apple::geometry::screen_edges::DeferredEdges) -> UIRectEdge {
    [
        (edges.top, UIRectEdge::Top),
        (edges.left, UIRectEdge::Left),
        (edges.bottom, UIRectEdge::Bottom),
        (edges.right, UIRectEdge::Right),
    ]
    .into_iter()
    .filter(|(reached, _)| *reached)
    .fold(UIRectEdge::None, |set, (_, edge)| set | edge)
}

struct NativeAttachment {
    window: Retained<UIWindow>,
    controller: Retained<FluiViewController>,
    token: IOSSceneAttachmentId,
    published: bool,
    retiring: bool,
}

struct NativeWindow {
    view: Retained<FluiView>,
    /// The content of each scene's window: it holds the view and, under it, the native views.
    root: Retained<UIView>,
    attachment: RefCell<Option<NativeAttachment>>,
}

impl Drop for NativeWindow {
    fn drop(&mut self) {
        self.view.ivars().sampling.set(SamplingAdmission::Retiring);
        self.view.invalidate_text_sizing();
        self.view.invalidate_display_link();
        self.view.removeFromSuperview();
        self.root.removeFromSuperview();
        if let Some(attachment) = self.attachment.get_mut().take() {
            attachment.window.setHidden(true);
            attachment.window.setRootViewController(None);
        }
    }
}

// Owner-local (ADR-0254 §5): the state the window shares with its view is
// `Rc` and `Cell`, since no other thread can hold either.
static_assertions::assert_not_impl_any!(IOSWindow: Send, Sync);

/// One logical iOS window. Its stable view outlives scene attachments and any
/// raw handle borrowed by a retained renderer. Native access/release is main-only.
pub struct IOSWindow {
    native: NativeOwner<NativeWindow>,
    /// The proof that the window is on the main thread, which made it: the
    /// window is neither `Send` nor `Sync`.
    main: MainThreadMarker,
    /// The status-bar style its content asks for, reported by the root
    /// controller of each attachment.
    status_bar: Arc<status_bar::StatusBar>,
    /// How any thread asks the window for a frame.
    redraw: Arc<IOSRedraw>,
    delivery: Rc<WindowDelivery>,
    /// Whether the window closed for good, set by its close and by its
    /// [`Drop`] before the view is released, and what its scene lets it run;
    /// shared with its surface targets.
    admission: Rc<SurfaceAdmission>,
    /// The last read found a safe area FLUI cannot publish: a run of them is
    /// said once.
    refusing_safe_area: Cell<bool>,
    lifecycle: RefCell<IOSLifecycle>,
    metrics: Rc<RefCell<WindowMetrics>>,
    /// Shared with the view, which samples it on the main thread.
    dark: Rc<Cell<bool>>,
    /// The screen the scene is on, kept by the view; read by `display_id`.
    screen: Rc<Cell<ScreenIdentity>>,
    id: WindowId,
    /// Why the window does not set the pointer's shape on this device; `None`
    /// on an iPad.
    pointer: Option<flui_platform::CapabilityAbsence>,
    /// The `UIPointerInteraction` installed on the view when `pointer.is_none()`.
    pointer_cursor: Option<crate::window::mobile_cursor::ios::uikit::PointerCursor>,
    /// The `UIDropInteraction` installed on the view, whose delegate it keeps.
    _drop_target: DropTarget,
    /// The `UIDragInteraction` installed on the view, whose delegate it keeps.
    drag_out: DragOut,
    /// What this device leaves the window without: the pointer's lock and the
    /// screen's orientation.
    facts: SceneFacts,
    /// UIKit's version, for what it can be asked of the orientation.
    version: AppleVersion,
    /// The process's lock owner, which says whether the system holds this
    /// window's scene's pointer locked.
    locks: Rc<PointerLocks>,
    /// The application's idle timer, off while the window keeps the screen lit.
    idle_timer: Rc<screen::IdleTimer>,
    /// The device's screen it keeps lit.
    screen_on: ScreenOn<screen::LitScreen>,
    /// The input regions last projected, and the screen edges they reach.
    input_regions: RefCell<crate::window::apple::geometry::screen_edges::EdgeDeferral>,
    /// What the table's positions made for this window: its actuator, shared
    /// so its Core Haptics engine lives as long as the window, its system
    /// chrome, its text input and its bridge.
    facets: WindowFacets,
    /// The published window state (ADR-0237).
    snapshot: WindowStateCell,
    /// The native views under its surface (ADR-0577 §4).
    native_views: Rc<WindowViews>,
}

impl IOSWindow {
    /// Allocate a stable view; a scene connection supplies its native container.
    #[expect(
        clippy::too_many_arguments,
        reason = "each argument is a host-owned part the window takes, from the host's one call"
    )]
    fn new(
        mtm: MainThreadMarker,
        id: WindowId,
        signal: std::sync::Weak<crate::owner::signal::OwnerSignal>,
        turn: &Rc<crate::owner::signal::OwnerTurnSlot>,
        displays: Arc<dyn HostDisplays>,
        touches: Box<dyn ViewTouches>,
        drops: &Rc<UIKitDrops>,
        positions: &WindowPositions<ViewRef>,
        handler: SceneDelivery,
        SharedByWindows { locks, idle_timer }: &SharedByWindows,
    ) -> Self {
        let screen = Rc::new(Cell::new(ScreenIdentity::default()));
        let delivery = Rc::new(
            WindowDelivery::counting_frames(
                handler.handler,
                crate::input::availability::ios(),
                handler.frames,
            )
            .after_each_run(crate::owner::apple::ios::after_delivery),
        );
        // What another thread raises for the window waits for an owner turn.
        if let Some(signal) = signal.upgrade() {
            delivery.resume_through_signal(&signal, turn);
        }
        let metrics = Rc::new(RefCell::new(WindowMetrics {
            size: Size::new(0.0, 0.0),
            scale: flui_foundation::geometry::DevicePixelRatio::ONE,
            safe_area: EdgeInsets::ZERO,
            keyboard: flui_platform::SoftKeyboard::HIDDEN,
        }));
        let dark = Rc::new(Cell::new(false));
        let pointer = pointer_absence(displays.shows_a_pointer());
        let version = AppleVersion::read();
        let is_ipad = displays.shows_a_pointer();
        let facts = SceneFacts::of(is_ipad, locks.tells_locks(), version);
        let status_bar = status_bar::StatusBar::new(
            mtm,
            SceneScreen::new(listed_orientations(is_ipad), version),
            facts
                .pointer_lock
                .is_none()
                .then(|| status_bar::PreferredLock {
                    locks: Rc::downgrade(locks),
                    window: id,
                }),
        );
        let view = FluiView::new(
            mtm,
            Rc::clone(&delivery),
            touches,
            Rc::clone(&metrics),
            Rc::clone(&dark),
            signal.clone(),
            ViewDisplay {
                displays,
                screen: Rc::clone(&screen),
                window: id,
            },
            facts.pointer_lock.is_none().then(|| ViewPointerLock {
                locks: Rc::clone(locks),
                window: id,
            }),
        );
        if facts.pointer_lock.is_none() {
            locks.register(
                id,
                objc2::rc::Weak::from_retained(&view),
                Arc::downgrade(&status_bar),
                Rc::downgrade(&delivery),
            );
        }
        let of_keyboard = objc2::rc::Weak::from_retained(&view);
        let this = ViewRef {
            view: Retained::into_super(view.clone()),
            marker: mtm,
            signal: signal.clone(),
            chrome: Rc::new(IOSSystemChrome(Arc::clone(&status_bar))),
            accessibility: view.ivars().accessibility.clone(),
            delivery: Rc::downgrade(&delivery),
            keyboard_moves: Rc::new(move || {
                if let Some(view) = of_keyboard.load() {
                    view.keyboard_moves();
                }
            }),
        };
        let facets = positions.for_window(&this);
        let redraw = Arc::new(IOSRedraw {
            demand: view.frame_demand(),
            view: Arc::new(NativeOwner::new(objc2::rc::Weak::from_retained(&view), mtm)),
        });
        let _ = view.ivars().text.set(Rc::clone(&facets.text));
        let root = native_views::create_root(&view, mtm);
        let admission = Rc::new(SurfaceAdmission {
            closed: Cell::new(false),
            execution: Cell::new(WindowExecutionState::Detached),
        });
        let native_views = WindowViews::new(
            native_views::Window {
                view: view.clone(),
                root: root.clone(),
                delivery: Rc::downgrade(&delivery),
                admission: Rc::clone(&admission),
                metrics: Rc::clone(&metrics),
            },
            signal.upgrade().as_ref(),
            turn,
        );
        let _ = view.ivars().native_views.set(Rc::downgrade(&native_views));
        let pointer_cursor = pointer
            .is_none()
            .then(|| crate::window::mobile_cursor::ios::uikit::PointerCursor::install(&view, mtm));
        let drop_target = DropTarget::install(&view, &delivery, drops, mtm);
        let shown = objc2::rc::Weak::from_retained(&view);
        let drag_out = DragOut::install(
            &view,
            &delivery,
            move |at| shown.load()?.ivars().input.borrow().press_near(at),
            mtm,
        );
        let _ = view.ivars().released.set(Box::new(drag_out.release_hook()));
        Self {
            facets,
            native: NativeOwner::new(
                NativeWindow {
                    view,
                    root,
                    attachment: RefCell::new(None),
                },
                mtm,
            ),
            main: mtm,
            status_bar,
            redraw,
            delivery,
            metrics,
            dark,
            screen,
            id,
            pointer,
            pointer_cursor,
            _drop_target: drop_target,
            drag_out,
            facts,
            version,
            locks: Rc::clone(locks),
            idle_timer: Rc::clone(idle_timer),
            screen_on: ScreenOn::default(),
            input_regions: RefCell::default(),
            snapshot: WindowStateCell::new(WindowState::new(
                WindowGeometry::EMPTY,
                flui_platform::WindowExtent::ZERO,
            )),
            admission,
            native_views,
            refusing_safe_area: Cell::new(false),
            lifecycle: RefCell::new(IOSLifecycle::new()),
        }
    }
}

impl IOSLifecycle {
    /// A window's lifecycle before its scene said anything, at its first
    /// generation.
    fn new() -> Self {
        let generations = LifecycleGenerations::default();
        let generation = generations
            .next()
            .expect("BUG: a fresh mint issues its first generation");
        Self {
            focused: false,
            visible: false,
            generations,
            generation,
            pending: VecDeque::new(),
            dispatching: false,
        }
    }
}

impl SceneWindow for IOSWindow {
    fn attach(&self, scene: &UIWindowScene, token: IOSSceneAttachmentId, marker: MainThreadMarker) {
        let native = self.native.get(marker);
        self.detach_native(marker);
        native
            .view
            .ivars()
            .sampling
            .set(SamplingAdmission::Constructing);
        // Copied out first: no borrow is held across the controller's `init`.
        let edges = self.input_regions.borrow().edges();
        let controller = self.status_bar.attach_controller(marker, rect_edge(edges));
        controller.setView(Some(&native.root));
        let window = UIWindow::initWithWindowScene(marker.alloc(), scene);
        // Behind the view, as in its turns: the colour the view shows, the launch screen's until a frame
        // named the window's own ([`HostWindow::set_uncovered_color`]).
        window.setBackgroundColor(native.root.backgroundColor().as_deref());
        window.setRootViewController(Some(&controller));
        *native.attachment.borrow_mut() = Some(NativeAttachment {
            window: window.clone(),
            controller,
            token,
            published: false,
            retiring: false,
        });
        native.view.ivars().sampling.set(SamplingAdmission::Active {
            token,
            window: std::ptr::from_ref::<UIWindow>(&window) as usize,
        });
        window.layoutIfNeeded();
        native.view.sample_metrics();
        self.admission
            .execution
            .set(WindowExecutionState::Suspended);
        native.view.start_display_link(&scene.screen());
        native.view.set_display_link_paused(true);
    }

    fn publish(&self, token: IOSSceneAttachmentId, marker: MainThreadMarker) {
        let window = self
            .native
            .get(marker)
            .attachment
            .borrow_mut()
            .as_mut()
            .filter(|attachment| {
                attachment.token == token && !attachment.published && !attachment.retiring
            })
            .map(|attachment| {
                attachment.published = true;
                attachment.window.clone()
            });
        if let Some(window) = window {
            window.makeKeyAndVisible();
            window.layoutIfNeeded();
            let view = &self.native.get(marker).view;
            // The field is the application's: the window is shown whether it panics or not.
            let mut failure = flui_foundation::panic::FirstPanic::new();
            if let Some(text) = view.ivars().text.get() {
                failure.contain(|| text.window_shown());
            }
            // The keys of a keyboard go up from the first responder, and this view is under none. A
            // field that already has them keeps them.
            if native_views::first_responder_in(&window).is_none() {
                let _ = view.becomeFirstResponder();
            }
            view.sample_metrics();
            if self.attachment_matches(token, marker)
                && self.execution_now() == WindowExecutionState::Running
            {
                self.set_frame_tick_paused(false);
            }
            failure.resume();
        }
    }

    fn resource_generation(&self) -> LifecycleGeneration {
        self.lifecycle.borrow().generation
    }

    fn attachment_matches(&self, token: IOSSceneAttachmentId, marker: MainThreadMarker) -> bool {
        !self.admission.closed.get()
            && self
                .native
                .get(marker)
                .attachment
                .borrow()
                .as_ref()
                .is_some_and(|attachment| attachment.token == token)
    }

    /// Pause or resume the per-frame tick (delegates to the content view's
    /// `CADisplayLink`). Driven by the app's background/foreground edges.
    fn set_frame_tick_paused(&self, paused: bool) {
        if let Some(marker) = MainThreadMarker::new() {
            let native = self.native.get(marker);
            let published = native
                .attachment
                .borrow()
                .as_ref()
                .is_some_and(|attachment| attachment.published && !attachment.retiring);
            native.view.set_display_link_paused(paused || !published);
        }
    }

    /// Serialize native observations independently of the input/frame FIFO.
    fn observe_lifecycle(&self, observation: LifecycleObservation) {
        use LifecycleObservation::{Background, Detached, Foreground};
        if self.admission.closed.get() {
            return;
        }
        // A callback may pump a nested UIKit run loop before our queue drains.
        // Suspend the physical link immediately, even for a queued observation.
        if matches!(observation, Background | Detached) {
            self.set_frame_tick_paused(true);
        }
        {
            let mut state = self.lifecycle.borrow_mut();
            if matches!(observation, Background | Foreground | Detached) {
                // An edge past the last generation is refused before it is
                // queued: the queue and the drain stay as they were, and the
                // window keeps the state its last applied edge gave it.
                let Ok(next) = state.generations.next() else {
                    return;
                };
                state.generation = next;
            }
            let generation = state.generation;
            state.pending.push_back((observation, generation));
            if state.dispatching {
                return;
            }
            state.dispatching = true;
        }
        // Each borrow below ends within its statement: an observation
        // applied runs the application's code, which may observe another.
        struct Drain<'a>(&'a RefCell<IOSLifecycle>);
        impl Drop for Drain<'_> {
            fn drop(&mut self) {
                self.0.borrow_mut().dispatching = false;
            }
        }
        let drain = Drain(&self.lifecycle);
        // A panicking observation leaves none queued behind it: each one
        // applies whichever one before it panics, so the queue is empty
        // whenever no drain runs, and the first panic resumes once it is.
        let mut failure = flui_foundation::panic::FirstPanic::new();
        loop {
            let next = self.lifecycle.borrow_mut().pending.pop_front();
            let Some((observation, generation)) = next else {
                break;
            };
            if self.admission.closed.get() {
                self.lifecycle.borrow_mut().pending.clear();
                break;
            }
            failure.contain(|| self.apply_lifecycle(observation, generation));
        }
        drop(drain);
        failure.resume();
    }

    /// Fence the physical link before a queued ownership retirement can run.
    /// A callback may pump UIKit or the remaining lifecycle queue in between.
    fn begin_retirement(&self) {
        let marker = MainThreadMarker::new().expect("BUG: scene retirement runs on main");
        self.native
            .get(marker)
            .view
            .ivars()
            .sampling
            .set(SamplingAdmission::Retiring);
        if let Some(attachment) = self.native.get(marker).attachment.borrow_mut().as_mut() {
            attachment.retiring = true;
        }
        self.native.get(marker).view.invalidate_text_sizing();
        self.set_frame_tick_paused(true);
    }

    fn disconnect(&self, marker: MainThreadMarker) {
        // The detach applies (its surface released) and the native window
        // goes whichever of them panics; the first panic resumes after both.
        let mut failure = flui_foundation::panic::FirstPanic::new();
        failure.contain(|| self.observe_lifecycle(LifecycleObservation::Detached));
        failure.contain(|| self.detach_native(marker));
        failure.resume();
    }

    fn close_for_good(&self) {
        if self.admission.closed.replace(true) {
            return;
        }
        // Every step below runs whichever one before it panics (the state
        // publication, the surface release, `closed` and the deliveries
        // queued ahead of it, the handler's release, the facets' detach):
        // `closed` is already set, so nothing later releases what this close
        // skips. The first panic resumes at the end.
        let mut failure = flui_foundation::panic::FirstPanic::new();
        self.screen_on.let_go();
        failure.contain(|| self.begin_retirement());
        // A closed window's snapshot is detached, hidden and unfocused.
        failure.contain(|| self.delivery.publish_state());
        self.native_views.close(&mut failure);
        if let Some(released) = failure
            .contain(|| {
                self.delivery
                    .dispatch_surface_immediate(SurfaceChange::Release)
            })
            .flatten()
        {
            failure.record(released.into_payload());
        }
        failure.contain(|| self.delivery.dispatch_close());
        failure.contain(|| self.clear_then_keep_if_kept());
        failure.contain(|| self.facets.text.detach());
        failure.contain(|| self.facets.accessibility.detach());
        if let Some(marker) = MainThreadMarker::new() {
            failure.contain(|| self.detach_native(marker));
        }
        failure.resume();
    }
}

impl IOSWindow {
    /// Ask UIKit to lock the pointer of the focused scene: its root
    /// controller prefers the lock, and the system grants it later, which the
    /// view hears and the snapshot then publishes. A scene without the focus,
    /// or in no scene, takes no lock and asks for none, as the snapshot says.
    ///
    /// # Errors
    /// [`ApplyError::Platform`] off the main thread, and for a scene that
    /// does not fill its screen (Split View, Slide Over, a Stage Manager
    /// window): UIKit locks only a full-screen scene's pointer, and a
    /// preference left standing would take the pointer whenever the scene
    /// came to fill it, which nobody asked for then.
    fn lock_pointer(&self) -> Result<(), ApplyError> {
        let Some(marker) = MainThreadMarker::new() else {
            return Err(ApplyError::failed(
                "a UIKit window takes commands on the main thread".to_owned(),
            ));
        };
        if !self.lifecycle.borrow().focused {
            return Ok(());
        }
        // Cloned out first: no borrow is held while UIKit is messaged.
        let window = self
            .native
            .get(marker)
            .attachment
            .borrow()
            .as_ref()
            .map(|attachment| attachment.window.clone());
        let Some(window) = window else {
            return Ok(());
        };
        if !fills_its_screen(&window) {
            return Err(ApplyError::failed(
                "UIKit locks the pointer only for a scene that fills its screen".to_owned(),
            ));
        }
        // The scene's lock as UIKit holds it now: one let go of and asked for
        // again before UIKit read the preference in between never ended, and
        // UIKit posts nothing of it.
        let locked_now = window
            .windowScene()
            .and_then(|scene| scene.pointerLockState())
            .is_some_and(|state| state.isLocked());
        self.locks.ask(self.id, locked_now, marker);
        Ok(())
    }

    /// The scene's window now, cloned out: no borrow is held while UIKit is
    /// messaged.
    fn attached_window(&self) -> Option<Retained<UIWindow>> {
        let attachment = self.native.get(self.main).attachment.borrow();
        attachment.as_ref().map(|attached| attached.window.clone())
    }

    /// Which way up the scene stands, 0 while UIKit does not know.
    fn interface_orientation(&self) -> u32 {
        #[expect(
            deprecated,
            reason = "`effectiveGeometry` starts at iOS 16, above the floor"
        )]
        let stands = self
            .attached_window()
            .and_then(|window| window.windowScene())
            .map(|scene| scene.interfaceOrientation());
        stands.map_or(0, |stands| u32::try_from(stands.0).unwrap_or(0))
    }

    /// Whether the window asked for the screen without its bars and has it to
    /// itself. A window out of its scene keeps what it asked.
    fn is_fullscreen(&self) -> bool {
        self.status_bar.screen(self.main).wants_fullscreen()
            && self
                .attached_window()
                .is_none_or(|window| fills_its_screen(&window))
    }

    /// What the scene's lifecycle lets the window run now; a closed window is
    /// detached. Read without publishing, as the snapshot reads it.
    fn execution_now(&self) -> WindowExecutionState {
        if self.admission.closed.get() {
            WindowExecutionState::Detached
        } else {
            self.admission.execution.get()
        }
    }

    /// The scene's size, visibility, focus, metrics and lifecycle, read again.
    /// A closed scene is hidden, unfocused and detached. A view whose bounds
    /// are no extent costs the sample its geometry and nothing else.
    fn sample_state(&self) -> Sample {
        let metrics = *self.metrics.borrow();
        let closed = self.admission.closed.get();
        let (focused, foreground) = {
            let lifecycle = self.lifecycle.borrow();
            (lifecycle.focused && !closed, lifecycle.visible)
        };
        let geometry =
            flui_platform::WindowExtent::try_new(metrics.size).map(|extent| SampledGeometry {
                outer: WindowGeometry::unplaced(extent),
                content: extent,
                normal: None,
            });
        // A safe area FLUI cannot publish is published as none, and said once
        // per run of such reads, in the window's turn: never from inside the
        // read, under the reader's borrows.
        let (safe_area, refused_safe_area) =
            match flui_platform::WindowInsets::ZERO.try_with_safe_area(metrics.safe_area) {
                Ok(insets) => {
                    self.refusing_safe_area.set(false);
                    (insets, None)
                }
                Err(error) => (
                    flui_platform::WindowInsets::ZERO,
                    (!self.refusing_safe_area.replace(true)).then_some(error),
                ),
            };
        let fullscreen = self.is_fullscreen();
        let sample = Sample::read(geometry, |state| {
            let state = state
                // A scene cannot hide its window; in the background the system
                // keeps it from the screen, which is its occlusion.
                .with_visible(!closed)
                .with_mode(if fullscreen {
                    WindowMode::Fullscreen
                } else {
                    WindowMode::Normal
                })
                .with_resizable(false)
                .with_frame(flui_platform::WindowFrame::None)
                .with_display(self.screen.get().id);
            ReportedFacts {
                metrics: flui_foundation::geometry::WindowMetrics::from_logical(
                    metrics.size,
                    metrics.scale,
                )
                .ok(),
                brightness: if self.dark.get() {
                    Brightness::Dark
                } else {
                    Brightness::Light
                },
                insets: safe_area.with_keyboard(metrics.keyboard),
                execution: self.execution_now(),
                occluded: !foreground,
                hovered: self.delivery.hovered(),
                // A scene has no activation apart from its focus.
                focus: flui_platform::WindowFocus::reported(focused, focused),
                capabilities: scene_capabilities(self.facts),
                // The user can resize a scene in Stage Manager or split view,
                // which this host does not read: it cannot tell.
                interaction: flui_platform::WindowInteraction::Unknown,
                // What the system holds, as the lock owner keeps it; the
                // snapshot keeps it only for a focused scene.
                cursor_grab: if self.locks.holds(self.id) {
                    flui_platform::CursorGrab::Locked
                } else {
                    flui_platform::CursorGrab::None
                },
                // The system stacks the scene.
                level: flui_platform::WindowLevel::Normal,
                // No material: the system draws nothing behind the content.
                backdrop: false,
            }
            .onto(state)
        });
        match refused_safe_area {
            Some(error) => sample.noting(move || {
                tracing::warn!(%error, "UIKit reported a safe area FLUI cannot publish; none is");
            }),
            None => sample,
        }
    }

    /// Read the scene again for its state publisher, announcing nothing.
    fn read_state(&self) -> crate::owner::window_delivery::Publication {
        self.snapshot
            .refresh(&self.delivery, || self.sample_state())
    }

    /// Let go of the handler where the window closes (`close_for_good`, or
    /// its drop without one), then settle its fate
    /// ([`super::clear_then_keep_if_kept`]): when a keep was recorded for it
    /// (`SurfaceTarget::keep_past_close`, ADR-0305 §9), its view is hidden
    /// and, with its Metal layer, outlives the window's teardown. The teardown
    /// takes the view out of its window and hides the window as for any close.
    fn clear_then_keep_if_kept(&self) {
        let view = match MainThreadMarker::new() {
            Some(marker) => {
                let view: *const FluiView = Retained::as_ptr(&self.native.get(marker).view);
                // SAFETY: the window holds its view while it lives.
                unsafe { super::MainRetainedView::retain(view.cast_mut().cast::<AnyObject>()) }
            }
            // Off the main thread nothing is retained (nil).
            // SAFETY: nil is a valid argument.
            None => unsafe { super::MainRetainedView::retain(std::ptr::null_mut()) },
        };
        super::clear_then_keep_if_kept(&self.delivery, view, |view| {
            // SAFETY: `view` is a live `UIView`, messaged on the main thread.
            unsafe {
                let _: () = msg_send![view, setHidden: true];
            }
        });
    }

    fn detach_native(&self, marker: MainThreadMarker) {
        let native = self.native.get(marker);
        native
            .view
            .ivars()
            .sampling
            .set(SamplingAdmission::Retiring);
        native.view.invalidate_text_sizing();
        native.view.invalidate_display_link();
        native.view.stop_key_repeat();
        native.root.removeFromSuperview();
        let retired = native.attachment.borrow_mut().take();
        if let Some(retired) = retired {
            retired.window.setHidden(true);
            retired.window.setRootViewController(None);
            drop(retired.controller);
        }
        self.status_bar.detach_controller(marker);
        native
            .view
            .ivars()
            .sampling
            .set(SamplingAdmission::Detached);
        native.view.detach_screen();
        self.drag_out.retire();
        // A window out of its scene holds no lock: the owner lets it go, and
        // takes the mouse's motion back from it, whatever the system says
        // later of the scene it left.
        self.locks.withdraw(self.id, marker);
    }

    fn apply_lifecycle(&self, observation: LifecycleObservation, generation: LifecycleGeneration) {
        use LifecycleObservation::{Active, Background, Detached, Foreground, Inactive};
        {
            let execution = &self.admission.execution;
            let mut state = self.lifecycle.borrow_mut();
            if matches!(observation, Background | Foreground | Detached)
                && state.generation != generation
            {
                return;
            }
            match observation {
                Active => {
                    if execution.get() != WindowExecutionState::Running {
                        return;
                    }
                    state.focused = true;
                }
                Inactive => state.focused = false,
                Background | Detached => {
                    execution.set(if matches!(observation, Detached) {
                        WindowExecutionState::Detached
                    } else {
                        WindowExecutionState::Suspended
                    });
                    state.visible = false;
                    state.focused = false;
                }
                Foreground => {
                    state.visible = true;
                    if execution.get() != WindowExecutionState::Running {
                        state.focused = false;
                    }
                }
            }
        }
        // Each step below runs whichever one before it panics (a state
        // publication's announcement, the handler's surface change): a
        // background or detach releases the surface even when its snapshot's
        // announcement panics, so UIKit never takes the layer from a handler
        // still holding its surface. The first panic resumes at the end.
        let mut failure = flui_foundation::panic::FirstPanic::new();
        // The pointer is held only while the scene has the focus: the owner
        // lets it go as the focus goes (the controller stops preferring it,
        // so the system does not take it again when the focus comes back,
        // and the mouse's motion stops), before the revision below.
        if matches!(observation, Inactive | Background | Detached)
            && let Some(marker) = MainThreadMarker::new()
        {
            let view = &self.native.get(marker).view;
            view.stop_key_repeat();
            failure.contain(|| view.focus_lost());
            failure.contain(|| self.locks.withdraw(self.id, marker));
        }
        if matches!(observation, Background | Detached) {
            failure.contain(|| self.delivery.report_hover(false));
        }
        // Execution, visibility and focus are published in one revision.
        failure.contain(|| self.delivery.publish_state());
        if matches!(observation, Background | Detached) {
            self.native_views.window_left();
        }
        let current =
            || !self.admission.closed.get() && self.lifecycle.borrow().generation == generation;
        match observation {
            Inactive => {}
            Active => {
                if current() {
                    self.set_frame_tick_paused(false);
                    self.request_redraw();
                }
            }
            // The surface goes after the snapshot that stops the frames.
            Background | Detached => {
                if current()
                    && let Some(released) = failure
                        .contain(|| {
                            self.delivery
                                .dispatch_surface_immediate(SurfaceChange::Release)
                        })
                        .flatten()
                {
                    failure.record(released.into_payload());
                }
            }
            // The surface comes back before the snapshot that runs the frames
            // again. A panicking rebuild still lets the frames run again.
            Foreground => {
                if let Some(marker) = MainThreadMarker::new() {
                    failure.contain(|| self.native.get(marker).view.remove_covered_layers());
                }
                if let Some(rebuilt) = failure
                    .contain(|| {
                        self.delivery
                            .dispatch_surface_immediate(SurfaceChange::Rebuild)
                    })
                    .flatten()
                {
                    failure.record(rebuilt.into_payload());
                }
                if current() {
                    self.admission.execution.set(WindowExecutionState::Running);
                    failure.contain(|| self.delivery.publish_state());
                    if current() {
                        self.set_frame_tick_paused(false);
                        self.request_redraw();
                    }
                }
            }
        }
        failure.resume();
    }
}

impl std::fmt::Debug for IOSWindow {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("IOSWindow")
            .field("id", &self.id)
            .field("closed", &self.admission.closed.get())
            .finish_non_exhaustive()
    }
}

/// Makes the iOS windows: one per scene session, which a scene connection
/// attaches, each with what the table's window-level positions make for it.
/// The loop keeps the windows it made; they share what the application has one
/// of.
pub struct IOSWindows {
    positions: WindowPositions<ViewRef>,
    /// What the windows share, made on the main thread with the first of them.
    shared: std::sync::OnceLock<NativeOwner<SharedByWindows>>,
}

/// What the application has one of, whichever of its windows asks.
struct SharedByWindows {
    locks: Rc<PointerLocks>,
    idle_timer: Rc<screen::IdleTimer>,
}

impl IOSWindows {
    /// The windows of a platform whose table's window-level positions are
    /// `positions`.
    pub(crate) fn new(positions: WindowPositions<ViewRef>) -> Self {
        Self {
            positions,
            shared: std::sync::OnceLock::new(),
        }
    }

    /// What the windows share, on the main thread `marker` proves; made with
    /// the first window.
    fn shared(&self, marker: MainThreadMarker) -> &SharedByWindows {
        self.shared
            .get_or_init(|| {
                let shared = SharedByWindows {
                    locks: PointerLocks::new(),
                    idle_timer: Rc::default(),
                };
                NativeOwner::new(shared, marker)
            })
            .get(marker)
    }
}

impl std::fmt::Debug for IOSWindows {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("IOSWindows")
            .field("positions", &self.positions)
            .finish_non_exhaustive()
    }
}

impl SceneWindows for IOSWindows {
    fn create(
        &self,
        marker: MainThreadMarker,
        id: WindowId,
        signal: std::sync::Weak<OwnerSignal>,
        turn: &Rc<crate::owner::signal::OwnerTurnSlot>,
        displays: Arc<dyn HostDisplays>,
        touches: Box<dyn ViewTouches>,
        drops: &Rc<UIKitDrops>,
        handler: SceneDelivery,
    ) -> Rc<dyn SceneWindow> {
        let window = Rc::new(IOSWindow::new(
            marker,
            id,
            signal,
            turn,
            displays,
            touches,
            drops,
            &self.positions,
            handler,
            self.shared(marker),
        ));
        window
            .delivery
            .publish_through_owner(&window, IOSWindow::read_state);
        // The loop holds no borrow while it makes the window.
        window.delivery.deliver_capability_snapshot();
        window
    }
}

impl host::Window<IOSLoop> for IOSWindow {
    type Shared = IOSWindows;
    type Ref = ViewRef;

    fn open(
        _: &IOSLoop,
        _: &Rc<IOSWindows>,
        _options: WindowOptions,
        _handler: Rc<dyn flui_platform::WindowHandler>,
    ) -> Result<Rc<dyn HostWindow>, OpenWindowError> {
        Err(OpenWindowError::Unavailable { message: "UIKit scene connection supplies the window through on_scene_event; arbitrary open_window is unsupported".into() })
    }

    /// What every scene's window honours; the lock where the windows' lock
    /// owner, read on the main thread the loop runs on, is told of locks.
    fn capabilities(owner: &IOSLoop, windows: &IOSWindows) -> WindowCapabilities {
        let tells_locks = MainThreadMarker::new()
            .is_some_and(|marker| windows.shared(marker).locks.tells_locks());
        scene_capabilities(SceneFacts::of(
            owner.displays.shows_a_pointer(),
            tells_locks,
            AppleVersion::read(),
        ))
    }

    fn frame_inset(
        _: &IOSLoop,
        _: &IOSWindows,
        _: flui_foundation::geometry::DevicePixelRatio,
    ) -> Size<f64> {
        // A UIKit window has no non-client area.
        Size::new(0.0, 0.0)
    }

    /// UIKit's display handle, which carries no pointer.
    fn display_connection(
        _: &IOSLoop,
        _: &IOSWindows,
    ) -> std::sync::Arc<dyn flui_platform::DisplayConnection> {
        std::sync::Arc::new(crate::display_connection::PointerlessDisplay::UiKit)
    }
}

impl crate::host_window::CoreHostWindow for IOSWindow {
    fn window_delivery(&self) -> &WindowDelivery {
        &self.delivery
    }
}

impl crate::host_window::HostWindow for IOSWindow {
    /// A scene in the background may not draw, and UIKit tells no covering.
    fn occluded_surface(&self) -> flui_platform::OccludedSurface {
        flui_platform::OccludedSurface::Discarded
    }

    /// The root shows while a rotation animates it from the old size and the frame's layer already has
    /// the new one; the `UIWindow` shows around the turning root.
    fn set_uncovered_color(&self, color: flui_painting::styling::OpaqueColor) {
        let Some(marker) = MainThreadMarker::new() else {
            return;
        };
        self.status_bar.stand_on(marker, color);
        let [red, green, blue, _] = color.color().to_rgba_f32_array().map(f64::from);
        let color = UIColor::colorWithRed_green_blue_alpha(red, green, blue, 1.0);
        let native = self.native.get(marker);
        native.root.setBackgroundColor(Some(&color));
        self.native_views.set_uncovered_color(&color);
        let window = native
            .attachment
            .borrow()
            .as_ref()
            .map(|attached| attached.window.clone());
        if let Some(window) = window {
            window.setBackgroundColor(Some(&color));
        }
    }

    fn accessibility(&self) -> Option<Rc<dyn flui_semantics::platform::PlatformAccessibility>> {
        Some(Rc::clone(&self.facets.accessibility) as _)
    }

    fn capture_text_sizing(
        &self,
        _owner: crate::host_window::OwnerThreadToken,
    ) -> Result<crate::TextSizingCaptureState, crate::TextSizingCaptureError> {
        let marker = MainThreadMarker::new().ok_or(crate::TextSizingCaptureError::WrongThread)?;
        if self.admission.closed.get() {
            return Err(crate::TextSizingCaptureError::Unavailable);
        }
        self.native.get(marker).view.capture_text_sizing()
    }

    /// What the table's text position answers: no store host on UIKit yet.
    fn text_store_host(
        &self,
        _owner: crate::host_window::OwnerThreadToken,
    ) -> Option<std::rc::Rc<dyn flui_platform::text::store::TextStoreHost>> {
        self.facets
            .text
            .window_text_input()
            .and_then(crate::text::WindowTextInput::store_host)
    }
}

impl PlatformWindow for IOSWindow {
    fn id(&self) -> WindowId {
        self.id
    }

    /// UIKit's gesture distances are not read yet; the consumer keeps its
    /// own.
    fn gesture_geometry(
        &self,
    ) -> Result<Option<flui_platform::GestureGeometry>, flui_platform::PreferenceQueryError> {
        Ok(None)
    }

    /// A scene's window shares no desktop with other windows of the process.
    fn window_at(&self, _: flui_foundation::geometry::Point<f64>) -> flui_platform::WindowAt {
        flui_platform::WindowAt::Unknown
    }

    /// The scene shows its window when it opens; there is no reveal to defer.
    fn reveal_after_first_frame(&self) {}

    /// Ask for a frame.
    ///
    /// A demand signal only — it neither dispatches a frame nor marks the
    /// view dirty. Both were wrong, and the animated demo proved it on a real
    /// simulator:
    ///
    /// - **No `dispatch_request_frame()`.** Dispatching here runs the frame
    ///   synchronously on the caller. A static tree runs one frame and
    ///   returns, which is why the Material and ColoredBox demos looked fine;
    ///   an *animated* tree re-arms from inside that frame (its ticker wakes
    ///   through `request_redraw` again), so the `WindowDelivery` drain
    ///   never empties and `didFinishLaunching` never returns to UIKit. iOS's
    ///   scene-create watchdog then kills the app at ~19.6 s
    ///   (`0x8BADF00D`) with a blank window. The `CADisplayLink` this view
    ///   installs is the frame source (the iOS counterpart of Android's poll
    ///   loop and macOS's display pass) and delivers the frame on the next
    ///   refresh, off the caller's stack.
    /// - **No `setNeedsDisplay()`.** That asks UIKit to repaint the `UIView`'s
    ///   *own* layer, which is opaque and empty, so UIKit draws white over the
    ///   `CAMetalLayer` sublayer the renderer presents into — the frames
    ///   arrived and the screen stayed white. Metal presents a drawable to the
    ///   layer directly; the view's display machinery is not part of this
    ///   path.
    ///
    /// The request marks the window's frame demand and resumes the link if it
    /// paused on a still screen; the frame comes on the link's next tick, at
    /// the display's cadence, or at once when input asked for it on an idle link
    /// (ADR-0426). The window's `IOSRedraw` is the same request
    /// from any thread.
    fn request_redraw(&self) {
        self.redraw.request_redraw();
    }

    /// Never asked: UIKit tells no covering and keeps no covered window's
    /// surface (`occluded_surface`), so no frame is owed to one (ADR-0389).
    fn request_frame_at(&self, _: Option<flui_platform::EventTime>) {}

    fn redraw_requester(&self) -> Arc<dyn RedrawRequester> {
        Arc::clone(&self.redraw) as _
    }

    fn surface_target(&self) -> Arc<dyn SurfaceTarget> {
        let marker = MainThreadMarker::new()
            .expect("BUG: a UIKit window lives on the main thread, where it is used");
        Arc::new(IOSSurface {
            // SAFETY: the pointer is the window's live `FluiView`, which it
            // holds as a `Retained`.
            view: unsafe {
                super::MainRetainedView::retain(
                    Retained::as_ptr(&self.native.get(marker).view)
                        .cast_mut()
                        .cast(),
                )
            },
            admission: NativeOwner::new(Rc::clone(&self.admission), marker),
            retirement: self.delivery.retirement(),
            places: self.native_views.places(),
            native_views: NativeOwner::new(Rc::downgrade(&self.native_views), marker),
        })
    }

    fn haptics(&self) -> Option<Rc<dyn flui_platform::haptics::PlatformHaptics>> {
        Some(Rc::clone(&self.facets.haptics))
    }

    fn text_input(&self) -> Option<Rc<dyn flui_platform::PlatformTextInput>> {
        self.facets
            .text
            .window_text_input()
            .and_then(crate::text::WindowTextInput::ime)
    }

    /// UIKit defers system gestures per screen edge, not per rectangle: the window
    /// defers each edge an exclusion region reaches in its size
    /// (`preferredScreenEdgesDeferringSystemGestures`). A region
    /// clear of every edge has no UIKit equivalent and defers nothing.
    ///
    /// Taken on the owner thread, as the window is neither `Send` nor `Sync`:
    /// the edges reach the root controller through `StatusBar::defer_edges`. A
    /// window not yet in a scene keeps them for the controller it attaches.
    /// Only a closed window refuses, with `NoWindow`.
    fn set_input_regions(
        &self,
        regions: &[flui_platform::input::regions::InputRegion],
    ) -> Result<(), flui_platform::Unsupported> {
        if self.admission.closed.get() {
            return Err(flui_platform::Unsupported::new(
                flui_platform::UnsupportedReason::NoWindow,
            ));
        }
        let parts = (regions.iter())
            .filter(|region| matches!(region.kind(), InputRegionKind::NativeView(_)))
            .map(flui_platform::input::regions::InputRegion::rect)
            .collect();
        (self.native.get(self.main).view.ivars())
            .native_parts
            .replace(parts);
        let (size, scale) = {
            let metrics = self.metrics.borrow();
            (metrics.size, metrics.scale)
        };
        let changed = crate::window::apple::geometry::screen_edges::EdgeDeferral::update_in(
            &self.input_regions,
            regions,
            scale,
            size,
        );
        if let Some(edges) = changed {
            self.status_bar.defer_edges(self.main, rect_edge(edges));
        }
        Ok(())
    }

    /// Each window's `CADisplayLink` asks for the rate the hint names
    /// (`preferredFrameRateRange`). A closed window answers `NoWindow`. The owner lane is the main
    /// thread: a call from another thread is a caller's mistake, answered
    /// `Unavailable` while the capability stays `Native`, which the owner's
    /// next hint makes good.
    fn set_frame_rate_hint(
        &self,
        hint: flui_platform::FrameRateHint,
    ) -> Result<(), flui_platform::Unsupported> {
        if self.admission.closed.get() {
            return Err(flui_platform::Unsupported::new(
                flui_platform::UnsupportedReason::NoWindow,
            ));
        }
        let Some(marker) = MainThreadMarker::new() else {
            return Err(flui_platform::Unsupported::new(
                flui_platform::UnsupportedReason::Unavailable,
            ));
        };
        self.native.get(marker).view.take_frame_rate_hint(hint);
        Ok(())
    }

    fn system_chrome(&self) -> Option<Rc<dyn flui_platform::PlatformSystemChrome>> {
        Some(Rc::clone(&self.facets.chrome))
    }

    fn system_navigation(&self) -> Option<Rc<dyn flui_platform::PlatformSystemNavigation>> {
        None
    }

    /// UIKit lifts the drags of this window itself (`WindowHandler::lift`): the source says so, and starts
    /// none.
    fn drag_source(&self) -> Option<Rc<dyn flui_platform::transfer::drag::PlatformDragSource>> {
        Some(Rc::new(LiftedDragSource))
    }

    /// Apply a `UIPointerStyle` on an iPad through the view's
    /// `UIPointerInteraction`; refuses on iPhone, or for custom RGBA cursor
    /// images.
    fn set_cursor(&self, cursor: &Cursor) -> Result<(), CursorError> {
        if self.admission.closed.get() {
            return Err(flui_platform::Unsupported::new(
                flui_platform::UnsupportedReason::NoWindow,
            )
            .into());
        }
        let style = crate::window::mobile_cursor::ios::decide(self.pointer, cursor)?;
        if let Some(pointer_cursor) = &self.pointer_cursor {
            pointer_cursor.set(style);
        }
        Ok(())
    }

    fn apply(&self, command: AdmittedCommand) -> Result<(), ApplyError> {
        if self.admission.closed.get() {
            return Err(ApplyError::Closed);
        }
        // The system owns the surface: admission refuses every command but a
        // close, a screen that stays on, has no bars or is held one way up, a
        // pointer lock where the device takes one, and what the scene always
        // is: the normal level. A scene cannot bring itself to the foreground:
        // the user and the system decide which app is shown.
        match command.against(&self.snapshot.published_capabilities())? {
            WindowCommand::Close => {
                crate::owner::apple::ios::request_close(self.id);
                Ok(())
            }
            // The snapshot says what the system holds on every exit: a lock
            // it grants later is published when it does.
            WindowCommand::SetCursorGrab(flui_platform::CursorGrab::Locked) => {
                let asked = self.lock_pointer();
                self.delivery.publish_state();
                asked
            }
            WindowCommand::SetCursorGrab(flui_platform::CursorGrab::None) => {
                if let Some(marker) = MainThreadMarker::new() {
                    self.locks.withdraw(self.id, marker);
                }
                self.delivery.publish_state();
                Ok(())
            }
            WindowCommand::KeepScreenOn(on) => self
                .screen_on
                .keep(on, || Ok(self.idle_timer.hold(self.main))),
            WindowCommand::SetMode(mode @ (WindowMode::Fullscreen | WindowMode::Normal)) => {
                let screen = self.status_bar.screen(self.main);
                if screen.ask_fullscreen(mode == WindowMode::Fullscreen) {
                    self.status_bar.refresh_bars(self.main);
                }
                self.delivery.publish_state();
                Ok(())
            }
            WindowCommand::HoldOrientation(orientation) => {
                let screen = self.status_bar.screen(self.main);
                if screen.hold(orientation, self.interface_orientation()) {
                    self.status_bar.refresh_orientation(self.main, self.version);
                }
                Ok(())
            }
            WindowCommand::SetLevel(flui_platform::WindowLevel::Normal)
            | WindowCommand::RequestAttention(None)
            | WindowCommand::ExcludeFromCapture(false) => Ok(()),
            // Answered at the owner's next turn, through the window's handler.
            WindowCommand::NativeView(command) => {
                self.native_views.ask(command);
                Ok(())
            }
            other => Err(crate::window::state::not_carried_out(&other)),
        }
    }

    /// The scene's size, visibility and focus. The metrics and lifecycle live
    /// apart from this cell, so each call reads them again. `WindowHandler::state_changed`
    /// is raised where they change: when the view's size or scale does, and on
    /// each lifecycle step. `UIWindow` has no title, frame, position or
    /// commands, so a scene's window honours none and observes nothing.
    ///
    /// A revision this read publishes is announced at the owner's turn, never
    /// from the read: the delivery asks the loop for a turn through the owner
    /// signal it resumes through.
    fn state(&self) -> WindowState {
        self.snapshot.invalidate();
        self.snapshot.read(&self.delivery, || self.sample_state())
    }
}

impl Drop for IOSWindow {
    /// The surface targets outlive the window: they hand out nothing from
    /// here on, before the view the window holds is released. A window
    /// dropped without its close lets go of its handler here, and its fate
    /// settles once the handler let go.
    fn drop(&mut self) {
        if !self.admission.closed.replace(true) {
            // As below, for what the source of a view does as it goes.
            crate::owner::panic_boundary::contain_owner_callback(|| {
                let mut failure = flui_foundation::panic::FirstPanic::new();
                self.native_views.close(&mut failure);
                failure.resume();
            });
            // A handler method queued ahead of the release may panic: the
            // drop still finishes.
            crate::owner::panic_boundary::contain_owner_callback(|| self.clear_then_keep_if_kept());
        }
        // The lock owner reaches the window no more, and a lock it held is
        // let go of.
        if let Some(marker) = MainThreadMarker::new() {
            self.locks.unregister(self.id, marker);
        }
    }
}

/// A UIKit window's redraw requester (ADR-0254 §5).
///
/// A demand signal, like `IOSWindow`'s `request_redraw`: it marks the window's
/// frame demand, and the first request since the link paused resumes the link
/// on the main thread, inline there or through the main queue from any other.
/// The frame itself comes on the link's next tick, or at once after the input
/// that asked for it on an idle link (ADR-0426). It holds the view weakly,
/// so a request after the window is gone reaches nothing.
struct IOSRedraw {
    demand: Arc<crate::owner::frame_demand::FrameDemand>,
    view: Arc<NativeOwner<objc2::rc::Weak<FluiView>>>,
}

impl RedrawRequester for IOSRedraw {
    fn request_redraw(&self) {
        if !self.demand.request() {
            return;
        }
        let view = Arc::clone(&self.view);
        let resume = move |marker: MainThreadMarker| {
            if let Some(view) = view.get(marker).load() {
                view.run_link_if_wanted();
            }
            // A link that does not tick (a scene the system covered) serves no
            // request, so the loop asks when the owner's turn does.
            crate::owner::apple::ios::after_delivery();
        };
        match MainThreadMarker::new() {
            Some(marker) => resume(marker),
            None => dispatch2::DispatchQueue::main().exec_async(move || {
                os_entry(
                    "a frame request's link resume",
                    (),
                    AfterPanic::Answer(|()| ()),
                    move || {
                        resume(
                            MainThreadMarker::new()
                                .expect("BUG: the main queue runs on the main thread"),
                        );
                    },
                );
            }),
        }
    }
}

/// A UIKit window's surface target (ADR-0254 §5): the window's content
/// `UIView`, as a `UiKitWindowHandle`, on the main thread, while the window is
/// attached to a scene and has not closed.
///
/// It keeps the view alive for as long as it lives
/// ([`MainRetainedView`](super::MainRetainedView)), so a Metal surface made
/// from the handle never outlives the view.
struct IOSSurface {
    /// The window's `FluiView`.
    view: super::MainRetainedView,
    /// Whether the window closed and what its scene lets it run, read on the
    /// main thread, where the window writes them.
    admission: NativeOwner<Rc<SurfaceAdmission>>,
    /// Whether the window's native retirement has started.
    retirement: Retirement,
    /// Where its frames show the window's native views.
    places: Arc<NativeViewPlaces>,
    /// Those views, which move with the frames.
    native_views: NativeOwner<std::rc::Weak<WindowViews>>,
}

impl IOSSurface {
    fn native_views(&self) -> Option<Rc<WindowViews>> {
        let main = MainThreadMarker::new()?;
        self.native_views.get(main).upgrade()
    }

    /// Whether the window has no surface to hand out: closed, retired, or
    /// detached from its scene.
    fn is_unavailable(&self, main: MainThreadMarker) -> bool {
        !self.admission.get(main).admits() || self.retirement.is_retired()
    }
}

impl raw_window_handle::HasWindowHandle for IOSSurface {
    fn window_handle(
        &self,
    ) -> Result<raw_window_handle::WindowHandle<'_>, raw_window_handle::HandleError> {
        let main = MainThreadMarker::new().ok_or(raw_window_handle::HandleError::Unavailable)?;
        if self.is_unavailable(main) {
            return Err(raw_window_handle::HandleError::Unavailable);
        }
        let view = self
            .view
            .view(main)
            .ok_or(raw_window_handle::HandleError::Unavailable)?;
        let handle = raw_window_handle::UiKitWindowHandle::new(view);
        // SAFETY: the target holds a +1 reference to the view
        // (`MainRetainedView`), released no sooner than the target drops, so
        // the view outlives every handle borrowed from the target and every
        // surface made while the target lives.
        Ok(unsafe {
            raw_window_handle::WindowHandle::borrow_raw(raw_window_handle::RawWindowHandle::UiKit(
                handle,
            ))
        })
    }
}

impl raw_window_handle::HasDisplayHandle for IOSSurface {
    fn display_handle(
        &self,
    ) -> Result<raw_window_handle::DisplayHandle<'_>, raw_window_handle::HandleError> {
        let main = MainThreadMarker::new().ok_or(raw_window_handle::HandleError::Unavailable)?;
        if self.is_unavailable(main) {
            return Err(raw_window_handle::HandleError::Unavailable);
        }
        let handle = raw_window_handle::UiKitDisplayHandle::new();
        // SAFETY: the UIKit display handle carries no pointer.
        Ok(unsafe {
            raw_window_handle::DisplayHandle::borrow_raw(
                raw_window_handle::RawDisplayHandle::UiKit(handle),
            )
        })
    }
}

impl SurfaceTarget for IOSSurface {
    /// UIKit has no frame callback to arm before a present: the view's
    /// `CADisplayLink` paces the frames. It returns at once.
    fn pre_present_notify(
        &self,
        _: Option<flui_foundation::FrameStamp>,
        _: flui_platform::SwapChainStatistics,
    ) {
    }

    fn native_view_layer(&self) -> Option<NativeViewLayer> {
        self.places.layer()
    }

    /// Every frame of the window is drawn on the main thread (the raster lane is inline).
    fn native_views_of_frame(&self, frame: NativeViewsOfFrame<'_>) {
        if let Some(views) = self.native_views() {
            views.of_frame(frame);
        }
    }

    fn native_views_settled(&self, presented: bool) {
        if let Some(views) = self.native_views() {
            views.settled(presented);
        }
    }

    /// Records the keep and changes nothing else: a window still open keeps
    /// showing and taking input. Its close (`IOSWindow::close_for_good`, or
    /// the window's drop without one), once the handler let go, then hides
    /// its view and keeps it, and so the view's Metal layer, for the life of
    /// the process. A keep after the handler let go does nothing.
    fn keep_past_close(&self) {
        let _first = self.retirement.keep_past_close();
    }
}

/// Owner-thread session notification. A connection carries explicit completion
/// authority for renderer and tree installation; returning from the handler does
/// not publish the attachment. Reconnect keeps the previously installed logical UI.
#[expect(
    clippy::exhaustive_enums,
    reason = "the runner handles each scene event, and a `_` arm would leave a session uninstalled or unreleased"
)]
pub enum IOSSceneEvent {
    /// A native attachment is ready for installation, with display ticks paused.
    Connected {
        /// Persistent session identity.
        session: IOSSceneSessionId,
        /// Origin of this native connection.
        attachment: IOSSceneAttachmentId,
        /// Stable logical window, also retained across reconnects.
        window: Rc<dyn HostWindow>,
        /// Whether this session already installed its application tree.
        reconnect: bool,
        /// Complete only after logical state and native drivers are installed.
        /// Until then the attachment remains unpublished; dropping this aborts it.
        installation: WindowInstallation,
    },
    /// Reversible loss of a native attachment; retain logical application state.
    Disconnected {
        /// Persistent session identity.
        session: IOSSceneSessionId,
        /// The attachment being retired.
        attachment: IOSSceneAttachmentId,
    },
    /// Failed provisional installation was disposed; the same session may retry.
    InstallationAborted {
        /// Persistent session identity, still eligible for a later connection.
        session: IOSSceneSessionId,
        /// Failed attachment, whose native resources have been retired.
        attachment: IOSSceneAttachmentId,
    },
    /// Terminal session disposal. The system may still connect a scene to the identity it discarded,
    /// as a new session; one the application closed cannot reconnect.
    Discarded {
        /// Persistent session identity.
        session: IOSSceneSessionId,
    },
}
impl std::fmt::Debug for IOSSceneEvent {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Connected {
                session,
                attachment,
                reconnect,
                ..
            } => f
                .debug_struct("Connected")
                .field("session", session)
                .field("attachment", attachment)
                .field("reconnect", reconnect)
                .finish_non_exhaustive(),
            Self::Disconnected {
                session,
                attachment,
            } => f
                .debug_struct("Disconnected")
                .field("session", session)
                .field("attachment", attachment)
                .finish(),
            Self::InstallationAborted {
                session,
                attachment,
            } => f
                .debug_struct("InstallationAborted")
                .field("session", session)
                .field("attachment", attachment)
                .finish(),
            Self::Discarded { session } => f
                .debug_struct("Discarded")
                .field("session", session)
                .finish(),
        }
    }
}

/// The application's handler of scene sessions.
pub(crate) type SceneHandler = Box<dyn FnMut(IOSSceneEvent) -> Result<(), BootstrapError>>;

/// What makes the handler of a session's window, before the window exists
/// (ADR-0254 §4).
pub(crate) type SceneWindowHandlers =
    Box<dyn FnMut(&IOSSceneSessionId) -> Rc<dyn flui_platform::WindowHandler>>;

/// The application's handlers as the loop calls them: each call becomes the
/// [`IOSSceneEvent`] it describes, and a connection returns the loop the
/// pending side of the installation it hands the application.
struct EventConsumer {
    events: SceneHandler,
    windows: SceneWindowHandlers,
}

impl SceneConsumer for EventConsumer {
    fn window_handler(
        &mut self,
        session: &IOSSceneSessionId,
    ) -> Rc<dyn flui_platform::WindowHandler> {
        (self.windows)(session)
    }

    fn connected(
        &mut self,
        session: IOSSceneSessionId,
        attachment: IOSSceneAttachmentId,
        window: Rc<dyn HostWindow>,
        reconnect: bool,
        wake: PlatformProxy,
    ) -> Result<Box<dyn SceneInstallation>, BootstrapError> {
        let (installation, watched) = WindowInstallation::channel(wake);
        (self.events)(IOSSceneEvent::Connected {
            session,
            attachment,
            window,
            reconnect,
            installation,
        })?;
        Ok(Box::new(watched))
    }

    fn disconnected(
        &mut self,
        session: IOSSceneSessionId,
        attachment: IOSSceneAttachmentId,
    ) -> Result<(), BootstrapError> {
        (self.events)(IOSSceneEvent::Disconnected {
            session,
            attachment,
        })
    }

    fn installation_aborted(
        &mut self,
        session: IOSSceneSessionId,
        attachment: IOSSceneAttachmentId,
    ) -> Result<(), BootstrapError> {
        (self.events)(IOSSceneEvent::InstallationAborted {
            session,
            attachment,
        })
    }

    fn discarded(&mut self, session: IOSSceneSessionId) -> Result<(), BootstrapError> {
        (self.events)(IOSSceneEvent::Discarded { session })
    }
}

impl SceneInstallation for PendingWindowInstallation {
    fn installed(&self) -> Option<bool> {
        self.outcome().map(|outcome| outcome.is_ok())
    }
}

/// What the iOS platform offers beyond [`Platform`](crate::Platform).
impl<H: Host<Loop = IOSLoop>> HostPlatform<H> {
    /// Register the session consumer before entering UIKit. Native connection
    /// invokes it on the owner thread, outside storage borrows. An initial
    /// installation failure retires that session rather than publishing it.
    /// The accepted consumer is invoked and retired on main and may capture
    /// owner-local state such as `Rc`; no `Send` bound is required.
    ///
    /// `window_handler` makes the handler of a session's window, once per
    /// window, before UIKit's scene gets it: the window delivers to it from
    /// its first event on and keeps it across reconnections (ADR-0254 §4).
    ///
    /// # Errors
    /// [`PlatformError::Init`] off the main thread, or once the owner stopped.
    pub fn on_scene_event(
        &self,
        callback: SceneHandler,
        window_handler: SceneWindowHandlers,
    ) -> Result<(), PlatformError> {
        self.owner().install_scene_consumer(Box::new(EventConsumer {
            events: callback,
            windows: window_handler,
        }))
    }
}

pub(crate) mod status_bar;
