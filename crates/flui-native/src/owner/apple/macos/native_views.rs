//! The views that stand around a window's native views (ADR-0577 §4): what cuts each, what holds
//! it, and what Tab meets on either side of it.
//!
//! ```text
//! the root ─┬─ FLUINativeViews ── FLUINativeViews (a view's cut) ─┬─ FLUINativeViewGuard
//!           │                                                     ├─ NSBox, the window's colour
//!           │                                                     ├─ FLUINativeViewContainer
//!           │                                                     └─ FLUINativeViewGuard
//!           └─ FLUIContentView
//! ```
//!
//! Every one of them counts from its top left corner, as FLUI does.

// AppKit's classes are reached through Objective-C messages, which have no safe wrapper; every
// `unsafe` block states the invariant it relies on.
#![expect(
    unsafe_code,
    reason = "AppKit's classes are reached through Objective-C messages, which have no safe wrapper"
)]

use std::cell::{Cell, RefCell};
use std::cmp::Ordering;
use std::ffi::c_void;
use std::ptr::NonNull;
use std::rc::Rc;

use flui_foundation::geometry::{Bounds, Point, Size};
use objc2::rc::{Retained, Weak};
use objc2::runtime::AnyObject;
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::{
    NSAutoresizingMaskOptions, NSBox, NSBoxType, NSColor, NSResponder, NSTitlePosition, NSView,
    NSWindowOrderingMode,
};
use objc2_foundation::{
    NSArray, NSComparisonResult, NSObject, NSObjectProtocol, NSPoint, NSRect, NSSize,
};

use crate::owner::panic_boundary::{AfterPanic, os_entry};
use crate::window::apple::geometry::native_view::UprightPlace;

/// How a cut stands among the others.
pub(crate) struct Standing {
    /// How many of its siblings it stands over.
    over: Cell<u32>,
    /// Assistive technologies find nothing in it.
    is_kept_from_readers: Cell<bool>,
}

define_class!(
    // SAFETY: `NSView` may be subclassed, the ivar is plain numbers and flags, and `MainThreadOnly`
    // is `NSView`'s own thread kind.
    #[unsafe(super(NSView, NSResponder, NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "FLUINativeViews"]
    #[ivars = Standing]
    /// Holds the native views of a window, or cuts one of them.
    pub(crate) struct FluiNativeViews;

    // SAFETY: `NSObjectProtocol` has no requirements of its own.
    unsafe impl NSObjectProtocol for FluiNativeViews {}

    impl FluiNativeViews {
        // A constant answer runs no code, so it needs no boundary.
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool {
            true
        }

        /// An assistive technology goes through what is in the view by this: a view that is no
        /// element itself, as this one, stands for its children, whatever it says of itself.
        #[unsafe(method_id(accessibilityChildren))]
        fn accessibility_children(&self) -> Option<Retained<NSArray>> {
            os_entry("accessibilityChildren", (), AfterPanic::Answer(|()| None), || {
                if self.ivars().is_kept_from_readers.get() {
                    return Some(NSArray::new());
                }
                // SAFETY: `NSView`'s own method, which takes nothing and answers an array or nil.
                unsafe { msg_send![super(self), accessibilityChildren] }
            })
        }

        /// What an assistive technology finds under the pointer.
        #[unsafe(method_id(accessibilityHitTest:))]
        fn accessibility_hit_test(&self, point: NSPoint) -> Option<Retained<AnyObject>> {
            os_entry("accessibilityHitTest:", (), AfterPanic::Answer(|()| None), || {
                if self.ivars().is_kept_from_readers.get() {
                    return None;
                }
                // SAFETY: `NSView`'s own method, with the point it was asked about.
                unsafe { msg_send![super(self), accessibilityHitTest: point] }
            })
        }
    }
);

define_class!(
    // SAFETY: `NSView` may be subclassed, the class adds no ivars, and `MainThreadOnly` is
    // `NSView`'s own thread kind.
    #[unsafe(super(NSView, NSResponder, NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "FLUINativeViewContainer"]
    #[ivars = ()]
    /// Holds what the source of a view puts into the window.
    pub(crate) struct FluiNativeViewContainer;

    // SAFETY: `NSObjectProtocol` has no requirements of its own.
    unsafe impl NSObjectProtocol for FluiNativeViewContainer {}

    // A constant answer runs no code, so it needs no boundary.
    impl FluiNativeViewContainer {
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool {
            true
        }
    }
);

define_class!(
    // SAFETY: `NSView` may be subclassed, the ivar is a plain flag, and `MainThreadOnly` is
    // `NSView`'s own thread kind.
    #[unsafe(super(NSView, NSResponder, NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "FLUINativeViewGuard"]
    #[ivars = Cell<bool>]
    /// Shows nothing and stands before a view or after it in AppKit's order of the keyboard, so
    /// that Tab out of the view comes here. It takes the keyboard while its flag says so.
    pub(crate) struct FluiNativeViewGuard;

    // SAFETY: `NSObjectProtocol` has no requirements of its own.
    unsafe impl NSObjectProtocol for FluiNativeViewGuard {}

    // Reading a flag cannot fail, so it needs no boundary.
    impl FluiNativeViewGuard {
        #[unsafe(method(acceptsFirstResponder))]
        fn accepts_first_responder(&self) -> bool {
            self.ivars().get()
        }

        #[unsafe(method(canBecomeKeyView))]
        fn can_become_key_view(&self) -> bool {
            self.ivars().get()
        }
    }
);

/// A subview that follows its superview's size.
pub(crate) const FILL: NSAutoresizingMaskOptions =
    NSAutoresizingMaskOptions::ViewWidthSizable.union(NSAutoresizingMaskOptions::ViewHeightSizable);

/// `area` in AppKit's type.
fn rect(area: Bounds<f64>) -> NSRect {
    NSRect::new(
        NSPoint::new(area.origin.x, area.origin.y),
        NSSize::new(area.size.width, area.size.height),
    )
}

/// The root of a window's content, which holds `content` alone: a native view comes to stand under
/// it without AppKit moving it, and with it the keyboard and an open composition.
pub(crate) fn create_root(content: &NSView, main: MainThreadMarker) -> Retained<NSView> {
    // SAFETY: `NSView`'s designated initializer, sent once to the instance just allocated.
    let root: Retained<NSView> =
        unsafe { msg_send![NSView::alloc(main), initWithFrame: content.frame()] };
    // In one tree of layers with what it holds, whose places then change with the content's frames.
    root.setWantsLayer(true);
    content.setFrame(root.bounds());
    content.setAutoresizingMask(FILL);
    root.addSubview(content);
    root
}

impl FluiNativeViews {
    /// A view of `frame` over everything a frame placed so far, as AppKit adds one.
    fn create(frame: NSRect, main: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(main).set_ivars(Standing {
            over: Cell::new(u32::MAX),
            is_kept_from_readers: Cell::new(false),
        });
        // SAFETY: `NSView`'s designated initializer, sent once to the instance just allocated with
        // its ivar set.
        let view: Retained<Self> = unsafe { msg_send![super(this), initWithFrame: frame] };
        view.setWantsLayer(true);
        view.setClipsToBounds(true);
        view
    }

    /// What holds the native views of a window, in `root` under its `content`.
    pub(crate) fn under(content: &NSView, root: &NSView) -> Retained<Self> {
        let holder = Self::create(root.bounds(), root.mtm());
        holder.setAutoresizingMask(FILL);
        root.addSubview_positioned_relativeTo(&holder, NSWindowOrderingMode::Below, Some(content));
        holder
    }

    /// Has it stand over `over` of its siblings, once they are put [in order](Self::put_in_order).
    /// `true` where that is news.
    pub(crate) fn stand_over(&self, over: u32) -> bool {
        self.ivars().over.replace(over) != over
    }

    /// Puts the cuts in it in the order they [stand in](Self::stand_over). None leaves the window
    /// for it, as a view added anew would, and loses the keyboard with it.
    pub(crate) fn put_in_order(&self) {
        // SAFETY: AppKit calls the function with two subviews of this view and the null context,
        // until this call returns.
        unsafe { self.sortSubviewsUsingFunction_context(stands_under, std::ptr::null_mut()) };
    }
}

/// How two cuts of one holder stand to each other.
unsafe extern "C-unwind" fn stands_under(
    a: NonNull<NSView>,
    b: NonNull<NSView>,
    _: *mut c_void,
) -> NSComparisonResult {
    let same = AfterPanic::Answer(|()| NSComparisonResult::Same);
    os_entry("sortSubviewsUsingFunction: stands_under", (), same, || {
        let over = |view: NonNull<NSView>| {
            // SAFETY: AppKit lends the function two live views.
            let view = unsafe { view.as_ref() };
            (view.downcast_ref::<FluiNativeViews>()).map_or(0, |cut| cut.ivars().over.get())
        };
        match over(a).cmp(&over(b)) {
            Ordering::Less => NSComparisonResult::Ascending,
            Ordering::Equal => NSComparisonResult::Same,
            Ordering::Greater => NSComparisonResult::Descending,
        }
    })
}

/// What a window holds of one native view. Public where it is defined, as the window names it as its
/// container, and nameable only inside the crate.
#[derive(Clone)]
pub struct ViewBox {
    /// Cuts the view to what the frame shows of it.
    cut: Retained<FluiNativeViews>,
    /// Seen where the view shows nothing yet.
    backing: Retained<NSBox>,
    /// Holds what the source puts into the window, in the view's own points.
    container: Retained<FluiNativeViewContainer>,
    /// Before the container and after it.
    guards: [Retained<FluiNativeViewGuard>; 2],
    /// The steps of Tab this box gave AppKit, each from a view to the one after it.
    steps: Rc<RefCell<Vec<[Weak<NSView>; 2]>>>,
}

impl std::fmt::Debug for ViewBox {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ViewBox").finish_non_exhaustive()
    }
}

impl ViewBox {
    /// A box in `holder`, hidden, for a view of `points`, whose backing is of `color`.
    pub(crate) fn hidden_in(holder: &FluiNativeViews, points: Size<f64>, color: &NSColor) -> Self {
        let main = holder.mtm();
        let origin = Point::ZERO;
        let area = rect(Bounds {
            origin,
            size: points,
        });
        let cut = FluiNativeViews::create(area, main);
        cut.setHidden(true);
        let container = FluiNativeViewContainer::alloc(main).set_ivars(());
        // SAFETY: `NSView`'s designated initializer, sent once to the instance just allocated.
        let container: Retained<FluiNativeViewContainer> =
            unsafe { msg_send![super(container), initWithFrame: area] };
        container.setWantsLayer(true);
        container.setClipsToBounds(true);
        let guard = || {
            let guard = FluiNativeViewGuard::alloc(main).set_ivars(Cell::new(false));
            // SAFETY: as above, with its ivar set.
            let guard: Retained<FluiNativeViewGuard> =
                unsafe { msg_send![super(guard), initWithFrame: NSRect::ZERO] };
            guard
        };
        let guards = [guard(), guard()];
        let backing = NSBox::initWithFrame(NSBox::alloc(main), area);
        backing.setBoxType(NSBoxType::Custom);
        backing.setTitlePosition(NSTitlePosition::NoTitle);
        backing.setBorderWidth(0.0);
        backing.setFillColor(color);
        cut.addSubview(&guards[0]);
        cut.addSubview(&backing);
        cut.addSubview(&container);
        cut.addSubview(&guards[1]);
        holder.addSubview(&cut);
        Self {
            cut,
            backing,
            container,
            guards,
            steps: Rc::default(),
        }
    }

    /// Has `color` show where the view shows nothing.
    pub(crate) fn back_with(&self, color: &NSColor) {
        self.backing.setFillColor(color);
    }

    /// The container, for the source of the view.
    pub(crate) fn container(&self) -> Retained<NSView> {
        Retained::into_super(self.container.clone())
    }

    /// Has the box stand as `place` says, for a view of `points`, over `over` of the other boxes;
    /// `true` where the order of the boxes changes with it.
    ///
    /// What is in the container keeps its size whatever the scale: the box around it is what is
    /// scaled, so a view that fills the container is laid out again for a new size alone.
    pub(crate) fn stand(&self, place: &UprightPlace, points: Size<f64>, over: u32) -> bool {
        let area = rect(Bounds {
            origin: Point::ZERO,
            size: points,
        });
        if self.container.frame().size != area.size {
            self.backing.setFrame(area);
            self.container.setFrame(area);
        }
        // The bounds after the frame, which changes them with it.
        self.cut.setFrame(rect(place.cut));
        self.cut.setBounds(rect(place.shown));
        self.cut.setHidden(false);
        self.cut.stand_over(over)
    }

    /// Takes the view out of sight, which keeps its size and its state. One that has the keyboard is
    /// moved past the corner of the window first: AppKit gives the keyboard of a hidden view to
    /// whatever comes next, by the view's own code.
    pub(crate) fn hide(&self, has_keyboard: bool) {
        if has_keyboard {
            let NSSize { width, height } = self.cut.frame().size;
            self.cut.setFrameOrigin(NSPoint::new(-width, -height));
        } else if !self.cut.isHidden() {
            self.cut.setHidden(true);
        }
    }

    /// Whether assistive technologies find what is in the box.
    pub(crate) fn show_to_readers(&self, does: bool) {
        self.cut.ivars().is_kept_from_readers.set(!does);
    }

    pub(crate) fn take_out(&self) {
        self.cut.removeFromSuperview();
    }

    /// Whether the keyboard of the window is in the box: `first` is its first responder.
    pub(crate) fn holds(&self, first: Option<&NSResponder>) -> bool {
        first
            .and_then(|first| first.downcast_ref::<NSView>())
            .is_some_and(|first| first.isDescendantOf(&self.cut))
    }

    /// Whether `first` is what Tab meets past the start of the view, or past its end.
    pub(crate) fn is_guard(&self, end: usize, first: &NSResponder) -> bool {
        let guard: &NSResponder = &self.guards[end];
        std::ptr::eq(guard, first)
    }

    /// Has Tab stop beside the view, or go by: the window's own Tab never comes this way.
    ///
    /// It goes from one stop of the view to the next, and past the last one to the guard. A stop
    /// that says itself what is before it or after it has an order of its own, whose ends its
    /// source tells of.
    pub(crate) fn guard(&self, has_keyboard: bool) {
        for guard in &self.guards {
            guard.ivars().set(has_keyboard);
        }
        // The source may have put another view between since.
        for [from, to] in self.steps.take() {
            if let (Some(from), Some(to)) = (from.load(), to.load()) {
                // SAFETY: plain messages to live views, and a view may have none after it.
                unsafe {
                    if from.nextKeyView().is_some_and(|next| next == to) {
                        from.setNextKeyView(None);
                    }
                }
            }
        }
        if !has_keyboard {
            return;
        }
        let [before, after] = &self.guards;
        let mut stops = vec![Retained::into_super(before.clone())];
        stops_in(&self.container, &mut stops);
        if stops.len() == 1 {
            return;
        }
        stops.push(Retained::into_super(after.clone()));
        let mut steps = Vec::new();
        for (from, to) in stops.iter().zip(&stops[1..]) {
            // SAFETY: plain messages to live views of one window. AppKit keeps the neighbours in
            // this order weakly, and takes a view out of it as it goes.
            unsafe {
                if from.nextKeyView().is_none() && to.previousKeyView().is_none() {
                    from.setNextKeyView(Some(to));
                    steps.push([Weak::from_retained(from), Weak::from_retained(to)]);
                }
            }
        }
        self.steps.replace(steps);
    }
}

/// Adds what takes the keyboard in `around` to `stops`, as its subviews lie, but what is hidden.
/// What is in such a view is its own: a field's editor, a page's parts.
fn stops_in(around: &NSView, stops: &mut Vec<Retained<NSView>>) {
    for view in around.subviews() {
        if view.isHidden() {
            continue;
        }
        if view.acceptsFirstResponder() {
            stops.push(view);
        } else {
            stops_in(&view, stops);
        }
    }
}
