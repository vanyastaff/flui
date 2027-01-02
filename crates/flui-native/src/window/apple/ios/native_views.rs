//! The native views of a UIKit window (ADR-0577 §4): views of UIKit's that stand under the one FLUI
//! draws on, in the window's root, and show through the holes its frames leave.
//!
//! ```text
//! the root ─┬─ a plain view ── a view's cut ── its container
//!           └─ FluiView
//! ```
//!
//! A frame that moves one is presented inside the Core Animation transaction that moves the view,
//! so the hole and the view reach the screen together.

use std::cell::{Cell, OnceCell, RefCell};
use std::rc::{Rc, Weak};
use std::sync::Arc;

use flui_foundation::NativeViewId;
use flui_foundation::geometry::{Bounds, DevicePixelRatio, Point, Size};
use flui_foundation::panic::FirstPanic;
use flui_platform::WindowExecutionState;
use flui_platform::native_view::{
    NativeContainer, NativeViewCommand, NativeViewError, NativeViewEvent, NativeViewHost,
    NativeViewLayer, NativeViewPlacement, NativeViewPlaces, NativeViewTransforms, NativeViews,
    NativeViewsOfFrame,
};
use objc2::rc::Retained;
use objc2::{MainThreadMarker, MainThreadOnly, Message as _};
use objc2_core_foundation::{CGAffineTransform, CGPoint, CGRect, CGSize};
use objc2_foundation::ns_string;
use objc2_ui_kit::{NSObjectUIAccessibility as _, UIColor, UIView, UIViewAutoresizing, UIWindow};

use super::{FluiView, SurfaceAdmission, WindowMetrics};
use crate::owner::signal::{OwnerSignal, OwnerTurnSlot, WindowWake};
use crate::owner::window_delivery::WindowDelivery;
use crate::window::apple::geometry::native_view::AffinePlace;

/// A subview that follows its superview's size.
const FILL: UIViewAutoresizing =
    UIViewAutoresizing::FlexibleWidth.union(UIViewAutoresizing::FlexibleHeight);

/// `area` in UIKit's type.
fn rect(area: Bounds<f64>) -> CGRect {
    CGRect::new(
        CGPoint::new(area.origin.x, area.origin.y),
        CGSize::new(area.size.width, area.size.height),
    )
}

/// The root of a window's content, which holds `content` alone. It shows the window's colour behind
/// it: the frames let it through where a native view stands, so `content` has none of its own.
pub(super) fn create_root(content: &FluiView, main: MainThreadMarker) -> Retained<UIView> {
    let root = UIView::initWithFrame(UIView::alloc(main), content.frame());
    // Until the first frame the window shows this colour, which is that of the launch screen the
    // bundle declares, light or dark: the launch screen seems to stay. `flui build` puts
    // `[app] launch_color` into the bundle under this name (`apple_assets`).
    let launch = UIColor::colorNamed(ns_string!("FluiLaunchColor"));
    root.setBackgroundColor(Some(&launch.unwrap_or_else(UIColor::systemBackgroundColor)));
    content.setFrame(root.bounds());
    content.setAutoresizingMask(FILL);
    root.addSubview(content);
    root
}

/// What a window holds of one native view.
#[derive(Clone, Debug)]
pub(super) struct ViewBox {
    /// Cuts the view to what the frame shows of it.
    cut: Retained<UIView>,
    /// Holds what the source puts into the window, in the view's own points.
    container: Retained<UIView>,
}

impl ViewBox {
    /// A box in `holder`, hidden, for a view of `points`, with `color` behind it.
    fn hidden_in(holder: &UIView, points: Size<f64>, color: Option<&UIColor>) -> Self {
        let main = holder.mtm();
        let area = rect(Bounds {
            origin: Point::ZERO,
            size: points,
        });
        let view = || {
            let view = UIView::initWithFrame(UIView::alloc(main), area);
            view.setClipsToBounds(true);
            view
        };
        let (cut, container) = (view(), view());
        cut.setHidden(true);
        container.setBackgroundColor(color);
        cut.addSubview(&container);
        holder.addSubview(&cut);
        Self { cut, container }
    }

    /// Has the box show the view, of `size`, as `place` says, over the first `over` of the others
    /// in `holder`.
    fn stand(&self, holder: &UIView, place: &AffinePlace, size: Size<f64>, over: usize) {
        let [a, b, c, d] = place.axes;
        self.cut.setFrame(rect(place.cut));
        self.container.setBounds(rect(Bounds {
            origin: Point::ZERO,
            size,
        }));
        self.container
            .setCenter(CGPoint::new(place.centre.x, place.centre.y));
        self.container.setTransform(CGAffineTransform {
            a,
            b,
            c,
            d,
            tx: 0.0,
            ty: 0.0,
        });
        self.cut.setHidden(false);
        // One that is taken out of the window and put back would lose what it does there.
        let stood = holder.subviews().iter().position(|cut| *cut == *self.cut);
        if let Some(stood) = stood.filter(|&stood| stood != over) {
            holder
                .exchangeSubviewAtIndex_withSubviewAtIndex(stood.cast_signed(), over.cast_signed());
        }
    }

    /// Whether the keyboard is in the box.
    fn has_keyboard(&self) -> bool {
        first_responder_in(&self.container).is_some()
    }
}

/// The first responder, if it is `view` or in it: UIKit tells no window's.
pub(super) fn first_responder_in(view: &UIView) -> Option<Retained<UIView>> {
    if view.isFirstResponder() {
        return Some(view.retain());
    }
    (view.subviews().iter()).find_map(|view| first_responder_in(&view))
}

/// Has the views moved at once until it is dropped, inside a rotation's animation too: the hole is
/// where the frame has it from the start.
struct AnimationSuppressor {
    were_enabled: bool,
    main: MainThreadMarker,
}

impl AnimationSuppressor {
    fn new(main: MainThreadMarker) -> Self {
        let were_enabled = UIView::areAnimationsEnabled(main);
        UIView::setAnimationsEnabled(false, main);
        Self { were_enabled, main }
    }
}

impl Drop for AnimationSuppressor {
    fn drop(&mut self) {
        UIView::setAnimationsEnabled(self.were_enabled, self.main);
    }
}

/// The window the views are in.
pub(super) struct Window {
    pub(super) view: Retained<FluiView>,
    /// Holds `view`.
    pub(super) root: Retained<UIView>,
    pub(super) delivery: Weak<WindowDelivery>,
    pub(super) admission: Rc<SurfaceAdmission>,
    pub(super) metrics: Rc<RefCell<WindowMetrics>>,
}

/// What a window holds of its native views, shared with its surface, which moves them with the
/// frames.
pub(super) struct WindowViews {
    window: Window,
    places: Arc<NativeViewPlaces>,
    views: NativeViews<ViewBox>,
    /// Under FLUI's view in the root, from the first view on.
    holder: OnceCell<Retained<UIView>>,
    /// Asks for [`follow`](Self::follow) at the owner's next turn.
    wake: OnceCell<WindowWake>,
    /// How many views the frame placed so far.
    placed: Cell<usize>,
    /// The keyboard went somewhere since the last turn. UIKit tells of it before the new first
    /// responder is one.
    keyboard_went: Cell<bool>,
}

impl std::fmt::Debug for WindowViews {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WindowViews")
            .field("views", &self.views)
            .finish_non_exhaustive()
    }
}

impl WindowViews {
    /// None yet, followed in the turns of `signal`'s owner.
    pub(super) fn new(
        window: Window,
        signal: Option<&Arc<OwnerSignal>>,
        turn: &OwnerTurnSlot,
    ) -> Rc<Self> {
        let layer = NativeViewLayer::new(NativeViewTransforms::Affine);
        let places = Arc::new(NativeViewPlaces::new(layer));
        let held = Rc::new(Self {
            views: NativeViews::new(Arc::clone(&places)),
            places,
            window,
            holder: OnceCell::new(),
            wake: OnceCell::new(),
            placed: Cell::new(0),
            keyboard_went: Cell::new(false),
        });
        if let Some(signal) = signal {
            let views = Rc::downgrade(&held);
            let wake = OwnerSignal::owner_wake(signal, turn, move || {
                if let Some(views) = views.upgrade() {
                    views.follow();
                }
            });
            let is_first = held.wake.set(wake).is_ok();
            debug_assert!(is_first, "BUG: a new cell is empty");
        }
        held
    }

    pub(super) fn ask(&self, command: NativeViewCommand) {
        self.views.ask(self, command);
    }

    /// The owner's turn a view asked for. The first panic of a source's code resumes at its end.
    fn follow(&self) {
        if self.keyboard_went.replace(false) {
            // The keyboard went to nobody, so the page has it. What the system shows over the page
            // may have it in a process of its own, where no search finds it.
            let went_to_nobody = |window: Retained<UIWindow>| {
                let root = window.rootViewController();
                window.isKeyWindow()
                    && root.is_none_or(|root| root.presentedViewController().is_none())
                    && first_responder_in(&window).is_none()
            };
            if self.window.view.window().is_some_and(went_to_nobody) {
                let _ = self.window.view.becomeFirstResponder();
            }
            self.views.keyboard_moved(self, ViewBox::has_keyboard);
        }
        let mut failure = FirstPanic::new();
        self.views.follow(self, &mut failure);
        failure.resume();
    }

    /// The window left the screen: a view that goes waits for no frame of it.
    pub(super) fn window_left(&self) {
        if self.places.layer().is_some() {
            self.waker()();
        }
    }

    /// The window closes, and its views before its surface.
    pub(super) fn close(&self, failure: &mut FirstPanic) {
        self.views.close(self, failure);
    }

    /// The first responder may be another at the owner's next turn.
    pub(super) fn keyboard_moves(&self) {
        if !self.keyboard_went.replace(true) {
            self.waker()();
        }
    }

    /// Where its surface answers the renderer from.
    pub(super) fn places(&self) -> Arc<NativeViewPlaces> {
        Arc::clone(&self.places)
    }

    fn ratio(&self) -> DevicePixelRatio {
        self.window.metrics.borrow().scale
    }

    /// Answers [`SurfaceTarget::native_views_of_frame`](flui_platform::SurfaceTarget), before the
    /// frame takes its drawable.
    pub(super) fn of_frame(&self, frame: NativeViewsOfFrame<'_>) {
        self.places.announce(frame);
        // The layer of a surface that went is taken out in the transaction of the picture that
        // covers it too.
        if self.places.is_moving() || self.window.view.has_covered_layers() {
            self.window.view.present_with_transaction(true);
        }
    }

    /// Answers [`SurfaceTarget::native_views_settled`](flui_platform::SurfaceTarget), in the
    /// transaction the frame was presented in.
    pub(super) fn settled(&self, presented: bool) {
        let _at_once = AnimationSuppressor::new(self.window.root.mtm());
        self.window.view.native_views_settled();
        if presented {
            // They keep the last picture on the screen, and with it what a view is to show through.
            self.window.view.remove_covered_layers();
        }
        self.placed.set(0);
        self.views.frame_settled(self, presented);
    }

    /// The window's colour is `color` now, and it shows where a view has nothing yet.
    pub(super) fn set_uncovered_color(&self, color: &UIColor) {
        (self.views).each_container(|held| held.container.setBackgroundColor(Some(color)));
    }
}

impl NativeViewHost for WindowViews {
    type Container = ViewBox;

    fn open_container(
        &self,
        _view: NativeViewId,
        size: Size<f64>,
    ) -> Result<ViewBox, NativeViewError> {
        let holder = self.holder.get_or_init(|| {
            let holder = UIView::initWithFrame(
                UIView::alloc(self.window.root.mtm()),
                self.window.root.bounds(),
            );
            holder.setAutoresizingMask(FILL);
            self.window
                .root
                .insertSubview_belowSubview(&holder, &self.window.view);
            holder
        });
        let color = self.window.root.backgroundColor();
        Ok(ViewBox::hidden_in(holder, size, color.as_deref()))
    }

    fn native(&self, held: &ViewBox) -> NativeContainer {
        NativeContainer::new(held.container.clone())
    }

    fn place(&self, held: &ViewBox, place: Option<&NativeViewPlacement>) {
        let Some(place) = place else {
            // A hidden view keeps the keyboard.
            if !held.cut.isHidden() {
                held.cut.setHidden(true);
            }
            return;
        };
        let Some(holder) = self.holder.get() else {
            return;
        };
        let over = self.placed.get();
        self.placed.set(over.saturating_add(1));
        let stands = AffinePlace::of(place, self.ratio());
        held.stand(holder, &stands, place.size, over);
    }

    fn close_container(&self, held: ViewBox) {
        self.take_keyboard(&held);
        held.cut.removeFromSuperview();
    }

    fn show_to_readers(&self, held: &ViewBox, does: bool) {
        held.cut
            .setAccessibilityElementsHidden(!does, held.cut.mtm());
    }

    fn take_keyboard(&self, held: &ViewBox) -> bool {
        // FLUI's view hears the keys of a keyboard then, and brings up none on the screen; a focused
        // field of FLUI's takes the keyboard from here by itself.
        let Some(first) = first_responder_in(&held.container) else {
            return false;
        };
        if !self.window.view.becomeFirstResponder() {
            // A field that would rather finish its edit is asked no more.
            let _ = first.resignFirstResponder() || held.container.endEditing(true);
            let _ = self.window.view.becomeFirstResponder();
        }
        self.keyboard_moves();
        true
    }

    fn look_for_keyboard(&self) {
        self.keyboard_moves();
    }

    fn scale(&self) -> f64 {
        self.ratio().get()
    }

    fn is_on_screen(&self) -> bool {
        self.window.admission.execution.get() == WindowExecutionState::Running
    }

    fn report(&self, view: NativeViewId, event: NativeViewEvent) {
        if let Some(delivery) = self.window.delivery.upgrade() {
            delivery.dispatch_native_view(view, event);
        }
    }

    fn waker(&self) -> WindowWake {
        (self.wake.get()).map_or_else(|| Arc::new(|| {}) as _, Arc::clone)
    }
}
