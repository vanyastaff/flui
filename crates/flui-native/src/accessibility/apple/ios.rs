//! UIAccessibility for iOS, via `accesskit_ios`'s low-level [`Adapter`]
//! (ADR-0255 decision 12).
//!
//! The window's `FluiView` is FLUI's own class, so it forwards UIKit's
//! container methods (`isAccessibilityElement`, `accessibilityElements`,
//! `accessibilityHitTest:` and `accessibilityHitTest:withEvent:`) to the
//! adapter itself; nothing is subclassed at run time. The view reaches the
//! adapter through the accessibility slot the window's reference carries,
//! which this bridge fills as the window opens.
//!
//! # A field being edited
//!
//! While the window's text input view is first responder, the bridge names it
//! to the adapter for the tree's focused node ([`TextInputLink`]), so
//! VoiceOver reads and moves through the live field rather than the adapter's
//! stand-in built from the published text.
//!
//! # Threads
//!
//! Every adapter method runs on the main thread, which is the owner thread
//! on iOS ("all adapter methods must be called on the main thread"), and
//! the adapter is held in a [`NativeOwner`], reachable there only. A
//! publish from any other thread keeps a self-contained update for the next
//! activation and drops the rest, as a publish with no assistive technology
//! attached does.
//!
//! # Two objc2 generations
//!
//! `accesskit_ios` is built on objc2 0.5 beside FLUI's 0.6. The two meet only
//! through raw pointers: the view goes in as a `*mut c_void`, the elements
//! and the hit element come back as autoreleased object pointers, and a
//! point crosses as its two coordinates.

#![expect(
    unsafe_code,
    reason = "calls the operating system directly, which has no safe wrapper"
)]

use std::cell::RefCell;
use std::ffi::c_void;
use std::rc::Rc;
use std::sync::Arc;

use accesskit::{NodeId, TreeId, TreeUpdate};
use accesskit_ios::Adapter;
use objc2::MainThreadMarker;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2_foundation::NSString;
use objc2_ui_kit::UIView;
use objc2_ui_kit::{UIAccessibilityPostNotification, UIAccessibilityScreenChangedNotification};

use super::adapter_cell::AdapterCell;
use super::text_input_link::{LinkChange, TextInputLink};
use crate::accessibility::bridge::{Action, Activation, BridgeShared, Deactivation};
use crate::owner::accessibility_slot::{ViewAccessibility, ViewPoint};
use crate::owner::apple::ios::{NativeOwner, ViewRef};
use flui_semantics::platform::{
    AccessibilityActionListener, AccessibilityActivationListener, PlatformAccessibility,
    RouteChange, RouteChangeSupport,
};

/// The adapter as the window's views reach it, through the slot its
/// [`ViewRef`] carries, and the text input view's link to the field it
/// edits. Once the window's teardown took the adapter, the views answer as
/// plain `UIView`s.
struct ViewBridge {
    adapter: Rc<AdapterCell<Adapter>>,
    link: Rc<RefCell<Link>>,
}

/// The editing view, held weakly as the adapter holds it, and the node it is
/// named for.
type Link = TextInputLink<objc2::rc::Weak<UIView>, NodeId>;

impl ViewAccessibility for ViewBridge {
    fn is_accessibility_element(&self) -> Option<bool> {
        self.adapter.with(Adapter::is_accessibility_element)
    }

    fn accessibility_elements(&self) -> Option<*mut c_void> {
        self.adapter
            .with(|adapter| adapter.accessibility_elements().cast::<c_void>())
    }

    fn hit_test(&self, point: ViewPoint) -> Option<*mut c_void> {
        let point = accesskit_ios::CGPoint {
            x: point.x,
            y: point.y,
        };
        self.adapter
            .with(|adapter| adapter.hit_test(point).cast::<c_void>())
    }

    /// An assistive technology already running gets the tree now.
    fn did_move_to_window(&self) {
        if let Some(events) = self.adapter.with(Adapter::view_did_appear).flatten() {
            events.raise();
        }
    }

    fn text_input_began(&self, view: *mut c_void) {
        // SAFETY: the text input view passes itself, a live `UIView`, for the
        // length of this call.
        let Some(view) = (unsafe { Retained::retain(view.cast::<UIView>()) }) else {
            return;
        };
        let change = self
            .link
            .borrow_mut()
            .began(objc2::rc::Weak::from_retained(&view));
        tell(&self.adapter, change);
    }

    fn text_input_ended(&self) {
        let change = self.link.borrow_mut().ended();
        tell(&self.adapter, change);
    }

    /// Events are raised outside the adapter borrow: VoiceOver's handlers
    /// can re-enter.
    fn text_input_focused(&self) {
        let events = self
            .adapter
            .with(Adapter::redirect_accessibility_focus)
            .flatten();
        if let Some(events) = events {
            events.raise();
        }
    }

    fn text_tokenizer(&self, view: *mut c_void) -> Option<*mut c_void> {
        // SAFETY: the text input view passes itself, a live `UIView` that
        // conforms to `UITextInput`, for the length of this call.
        let tokenizer = self
            .adapter
            .with(|adapter| unsafe { adapter.text_tokenizer(view) })?;
        Some(objc2_05::rc::Retained::into_raw(tokenizer).cast::<c_void>())
    }
}

/// `change` told to the adapter, while there is one.
fn tell(
    adapter: &AdapterCell<Adapter>,
    change: Option<LinkChange<objc2::rc::Weak<UIView>, NodeId>>,
) {
    match change {
        None => {}
        Some(LinkChange::Clear) => {
            adapter.with(Adapter::clear_text_input_view);
        }
        Some(LinkChange::Name(view, node)) => {
            // A view gone since it began edits nothing the adapter can reach.
            let Some(live) = view.load() else {
                return;
            };
            let view = Retained::as_ptr(&live).cast_mut().cast::<c_void>();
            // SAFETY: `view` is the live text input view, retained above for
            // this call; it is a `UIView` that conforms to `UITextInput` and
            // makes the adapter's positions (`text::apple::ios::positions`).
            // The adapter keeps only a weak reference to it.
            adapter.with(|adapter| unsafe {
                adapter.set_text_input_view(view, node, TreeId::ROOT);
            });
        }
    }
}

/// UIAccessibility for one window.
pub struct IosAccessibility {
    shared: Arc<BridgeShared>,
    /// The adapter, shared with the window's view, until `detach` takes it;
    /// after that a publish only retains.
    adapter: NativeOwner<Rc<AdapterCell<Adapter>>>,
    /// The text input view's link to the field it edits, shared with the
    /// window's views; renamed as each update moves the focus.
    link: NativeOwner<Rc<RefCell<Link>>>,
}

/// Each UIKit window's view answers VoiceOver through its own adapter, made
/// as the window opens, on the main thread.
impl crate::host::Accessibility<ViewRef> for IosAccessibility {
    fn for_window(window: &ViewRef) -> Rc<dyn crate::host::WindowAccessibility> {
        let shared = Arc::new(BridgeShared::new());
        let view = objc2::rc::Retained::as_ptr(&window.view)
            .cast_mut()
            .cast::<c_void>();
        // SAFETY: `view` is the window's live `FluiView`, which the window
        // holds for its whole life; the adapter keeps only a weak reference
        // to it, so a view gone first leaves the adapter answering nothing.
        // The window makes its part on the main thread.
        let adapter = unsafe {
            Adapter::new(
                view,
                Activation(Arc::clone(&shared)),
                Action(Arc::clone(&shared)),
                Deactivation(Arc::clone(&shared)),
            )
        };
        let adapter = AdapterCell::new(adapter);
        let link = Rc::new(RefCell::new(Link::default()));
        window.accessibility.fill(Rc::new(ViewBridge {
            adapter: Rc::clone(&adapter),
            link: Rc::clone(&link),
        }));
        Rc::new(Self {
            shared,
            adapter: NativeOwner::new(adapter, window.marker),
            link: NativeOwner::new(link, window.marker),
        })
    }
}

impl crate::host::WindowAccessibility for IosAccessibility {
    /// Drop the adapter on the main thread while the view is alive: now, or,
    /// when UIKit is inside it, as the outermost call returns
    /// (`AdapterCell::detach`). Idempotent.
    fn detach(&self) {
        if let Some(marker) = MainThreadMarker::new() {
            self.adapter.get(marker).detach();
        }
    }

    /// UIKit follows the key window itself.
    fn focus_changed(&self, _focused: bool) {}

    /// UIKit places the nodes from the view's own position.
    fn bounds_changed(&self, _: crate::host::ScreenBounds) {}
}

impl PlatformAccessibility for IosAccessibility {
    fn publish(&self, update: TreeUpdate) {
        // The field a text input view edits is the focus of the main tree.
        let focus = (update.tree_id == TreeId::ROOT).then_some(update.focus);
        // Retained when self-contained; one published from inside the
        // activation is its answer and goes no further (`BridgeShared::publish`).
        let Some(update) = self.shared.publish(update) else {
            return;
        };
        // The composition root publishes on the owner thread, which is the
        // main thread on iOS; anywhere else the update is only retained.
        let marker = MainThreadMarker::new();
        debug_assert!(
            marker.is_some(),
            "BUG: an iOS window's accessibility is published on its owner, the main thread"
        );
        let Some(marker) = marker else {
            return;
        };
        let adapter = self.adapter.get(marker);
        let events = adapter
            .with(|adapter| adapter.update_if_active(move || update))
            .flatten();
        if let Some(focus) = focus {
            let change = self.link.get(marker).borrow_mut().applied(focus);
            tell(adapter, change);
        }
        // Events are raised outside the adapter borrow: VoiceOver's
        // notification handlers can re-enter.
        if let Some(events) = events {
            events.raise();
        }
    }

    fn is_active(&self) -> bool {
        self.shared.is_active()
    }

    fn set_activation_listener(&self, listener: AccessibilityActivationListener) {
        self.shared.set_activation_listener(listener);
    }

    fn set_action_listener(&self, listener: AccessibilityActionListener) {
        self.shared.set_action_listener(listener);
    }

    fn assistive_focus_support(&self) -> flui_semantics::platform::AssistiveFocusSupport {
        Self::ASSISTIVE_FOCUS
    }

    fn route_change_support(&self) -> RouteChangeSupport {
        Self::ROUTE_CHANGE
    }

    /// UIKit's notice of a new screen, with the route's name as its argument:
    /// VoiceOver speaks the name and moves to the first element of what it now
    /// reads, as it does when a navigation controller pushes or pops. The
    /// route's own node is a container rather than an element, so its label is
    /// never read on its own; a route nothing names posts the notice with no
    /// argument.
    fn route_changed(&self, change: RouteChange) {
        let marker = MainThreadMarker::new();
        debug_assert!(
            marker.is_some(),
            "BUG: an iOS window's route change is told on its owner, the main thread"
        );
        if marker.is_none() || !self.shared.is_active() {
            return;
        }
        let name = change
            .name()
            .filter(|name| !name.is_empty())
            .map(NSString::from_str);
        // SAFETY: on the main thread; the screen-changed notice's argument is
        // documented as either an element to move to or a string to speak, and
        // `name` is a string that outlives the call.
        unsafe {
            UIAccessibilityPostNotification(
                UIAccessibilityScreenChangedNotification,
                name.as_deref().map(|name| name as &AnyObject),
            );
        }
    }
}

impl IosAccessibility {
    /// The published `accesskit_ios` tracks VoiceOver's cursor but tells the
    /// application nothing of it
    /// ([docs/gaps.md, "Accessibility bridge fidelity"](https://github.com/vanyastaff/flui/blob/main/docs/gaps.md#accessibility-bridge-fidelity-properties-and-announcements)).
    pub(crate) const ASSISTIVE_FOCUS: flui_semantics::platform::AssistiveFocusSupport =
        flui_semantics::platform::AssistiveFocusSupport::Unreported;

    /// A route change is UIKit's notice of a new screen; a run on a device
    /// has not checked how VoiceOver reads it yet.
    pub(crate) const ROUTE_CHANGE: RouteChangeSupport = RouteChangeSupport::Native;
}

impl std::fmt::Debug for IosAccessibility {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("IosAccessibility")
            .field("active", &self.shared.is_active())
            .finish_non_exhaustive()
    }
}
