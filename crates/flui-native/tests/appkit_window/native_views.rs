//! The native views of an AppKit window (ADR-0577): text fields under FLUI's view, where AppKit has
//! them, whose it says a press is, and who has the keyboard. The frames are the test's own: it tells
//! the window's surface where the views stand, as the renderer does.
//!
//! These are cases of `appkit_window`, whose harness gives them the main thread.

use std::cell::RefCell;
use std::rc::Rc;

use flui_foundation::geometry::{Matrix4, Point, Rect, Size};
use flui_foundation::{IdMint, NativeViewId};
use flui_native::testing::appkit;
use flui_painting::styling::{Color, OpaqueColor};
use flui_platform::input::regions::{InputRegion, InputRegionKind};
use flui_platform::native_view::{
    FocusSide, MountedNativeView, NativeViewCommand, NativeViewEvent, NativeViewMount,
    NativeViewPlacement, NativeViewSource, NativeViewsOfFrame,
};
use flui_platform::{WindowCommand, WindowMaterial};
use flui_testing::window_handler::HandlerCall;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{MainThreadOnly as _, msg_send};
use objc2_app_kit::{NSAutoresizingMaskOptions, NSBox, NSTextField, NSView};
use objc2_foundation::{NSArray, NSPoint, NSRect, NSSize};

use super::cases::{AppKitFixture, command, ns_view_of, run_until};
use super::popups;

/// The size of each view, in its own points.
const FIELD: Size<f64> = Size::new(120.0, 40.0);

/// The view goes with the field.
struct Field(Retained<NSTextField>);

impl MountedNativeView for Field {
    fn focus(&mut self, _from: FocusSide) {
        let window = self.0.window().expect("the field is in the window");
        let _ = window.makeFirstResponder(Some(&self.0));
    }
}

/// A window and the frames it is told of.
struct ViewWindow {
    fixture: AppKitFixture,
    ids: IdMint<NativeViewId>,
}

impl ViewWindow {
    fn open() -> Self {
        let fixture = popups::PopupWindow::open().0;
        // A window follows its views in turns of its owner.
        appkit::serve_turns(&fixture.platform);
        Self {
            fixture,
            ids: IdMint::new(),
        }
    }

    /// Mounts a text field that fills its view, whatever size that takes.
    fn mount(&self) -> (NativeViewId, Retained<NSTextField>) {
        let view = self.ids.next().expect("one is made");
        let made = Rc::new(RefCell::new(None));
        let given = Rc::clone(&made);
        let source = NativeViewSource::new(move |mounting| {
            let container =
                (mounting.container.get::<Retained<NSView>>()).expect("a view of AppKit's");
            let frame = NSRect::new(NSPoint::ZERO, NSSize::new(FIELD.width, FIELD.height));
            let field = NSTextField::initWithFrame(NSTextField::alloc(container.mtm()), frame);
            field.setAutoresizingMask(
                NSAutoresizingMaskOptions::ViewWidthSizable
                    | NSAutoresizingMaskOptions::ViewHeightSizable,
            );
            container.addSubview(&field);
            given.replace(Some(field.clone()));
            mounting.events.ready();
            Ok(Box::new(Field(field)))
        });
        self.ask(NativeViewCommand::Mount(NativeViewMount::new(
            view, source, FIELD,
        )));
        let is_ready = run_until(|| self.heard(view) == [NativeViewEvent::Ready]);
        assert!(is_ready, "the window heard {:?}", self.heard(view));
        let field = made.take().expect("the source ran");
        (view, field)
    }

    fn ask(&self, native: NativeViewCommand) {
        command(&self.fixture, WindowCommand::NativeView(native));
    }

    /// What the window said of `view` so far.
    fn heard(&self, view: NativeViewId) -> Vec<NativeViewEvent> {
        (self.fixture.handler.calls().into_iter())
            .filter_map(|call| match call {
                HandlerCall::NativeView(of, event) if of == view => Some(event),
                _ => None,
            })
            .collect()
    }

    /// A frame with `placed`, each brought to its place in points by a matrix and cut there, is on
    /// the screen.
    fn frame(&self, placed: &[(NativeViewId, Matrix4, Rect<f64>)]) {
        let scale = self.fixture.ns_window.backingScaleFactor();
        let to_device = Matrix4::scaling(scale, scale, 1.0);
        let placed: Vec<_> = (placed.iter())
            .map(|&(view, onto, visible)| {
                let [left, top, right, bottom] = [
                    visible.left(),
                    visible.top(),
                    visible.right(),
                    visible.bottom(),
                ]
                .map(|edge| edge * scale);
                let visible = Rect::from_ltrb(left, top, right, bottom);
                NativeViewPlacement::new(view, FIELD, to_device * onto, visible)
            })
            .collect();
        let target = self.fixture.window.surface_target();
        assert!(target.native_view_layer().is_some(), "a view is held");
        target.native_views_of_frame(NativeViewsOfFrame::placed(&placed));
        target.native_views_settled(true);
    }

    /// The window gives the presses in `part`, in points, to `view`.
    fn presses(&self, view: NativeViewId, part: Rect<f64>) {
        let region = InputRegion::new(InputRegionKind::NativeView(view), part);
        (self.fixture.window.set_input_regions(&[region])).expect("AppKit tells whose a press is");
    }

    /// Whose a press at `(x, y)` is, from the top left of FLUI's view, by AppKit's own search.
    fn pressed(&self, x: f64, y: f64) -> Retained<NSView> {
        let page = ns_view_of(&*self.fixture.window);
        let at = NSPoint::new(x, page.bounds().size.height - y);
        let content = self
            .fixture
            .ns_window
            .contentView()
            .expect("a content view");
        // SAFETY: a plain query of a live view.
        #[expect(unsafe_code, reason = "a query of AppKit's with no safe wrapper")]
        let around = unsafe { content.superview() }.expect("the window's own frame");
        let at = page.convertPoint_toView(at, Some(&around));
        around.hitTest(at).expect("the point is in the window")
    }

    fn is_the_pages(&self, x: f64, y: f64) -> bool {
        *self.pressed(x, y) == *ns_view_of(&*self.fixture.window)
    }
}

/// Where `field` is, from the top left of FLUI's view: its corner and its size.
#[track_caller]
fn assert_stands(
    view_window: &ViewWindow,
    field: &NSTextField,
    corner: Point<f64>,
    size: Size<f64>,
) {
    let page = ns_view_of(&*view_window.fixture.window);
    let on_page = field.convertRect_toView(field.bounds(), Some(&page));
    let height = page.bounds().size.height;
    // FLUI's view counts from its bottom left corner.
    let top = height - on_page.origin.y - on_page.size.height;
    let stands = [
        on_page.origin.x,
        top,
        on_page.size.width,
        on_page.size.height,
    ];
    let wanted = [corner.x, corner.y, size.width, size.height];
    let is_there = (stands.iter().zip(wanted)).all(|(is, wanted)| (is - wanted).abs() < 0.05);
    assert!(is_there, "stands at {stands:?}, wanted {wanted:?}");
}

/// The red of what lies behind `field`, which shows until that has painted.
fn red_behind(field: &NSTextField) -> f64 {
    // SAFETY: plain queries of live views.
    #[expect(unsafe_code, reason = "queries of AppKit's with no safe wrapper")]
    let around = unsafe {
        let container = field.superview().expect("the source's view");
        container.superview().expect("FLUI's own around it")
    };
    let behind = (around.subviews().iter()).find_map(|view| view.downcast::<NSBox>().ok());
    behind
        .expect("a box of a colour")
        .fillColor()
        .redComponent()
}

pub(super) fn a_view_stands_where_the_frame_has_it_and_takes_its_presses() {
    let view_window = ViewWindow::open();
    assert!(
        view_window
            .fixture
            .window
            .surface_target()
            .native_view_layer()
            .is_none()
    );
    let told = |red| {
        let color = OpaqueColor::try_new(Color::rgb(red, 0, 0)).expect("opaque");
        view_window.fixture.window.set_uncovered_color(color);
    };
    told(51);
    let (view, field) = view_window.mount();
    assert!(field.isHiddenOrHasHiddenAncestor(), "no frame shows it yet");
    assert!((red_behind(&field) - 0.2).abs() < 0.01, "in the window's");
    told(255);
    assert!((red_behind(&field) - 1.0).abs() < 0.01, "and follows it");

    // All of it but its left quarter, at half its height.
    let onto = Matrix4::translation(40.0, 30.0, 0.0) * Matrix4::scaling(1.0, 0.5, 1.0);
    let seen = Rect::from_ltrb(70.0, 30.0, 160.0, 50.0);
    view_window.frame(&[(view, onto, seen)]);
    assert!(!field.isHiddenOrHasHiddenAncestor());
    assert_stands(
        &view_window,
        &field,
        Point::new(40.0, 30.0),
        Size::new(120.0, 20.0),
    );
    assert_eq!(field.visibleRect().size.width.round(), 90.0, "it is cut");
    let own = field.frame().size;
    assert_eq!(
        (own.width, own.height),
        (FIELD.width, FIELD.height),
        "a scale is no new size"
    );

    assert!(view_window.is_the_pages(100.0, 40.0), "no part is its own");
    view_window.presses(view, Rect::from_ltrb(70.0, 30.0, 120.0, 50.0));
    assert!(view_window.pressed(100.0, 40.0).isDescendantOf(&field));
    for (x, y) in [(60.0, 40.0), (140.0, 40.0), (100.0, 60.0)] {
        assert!(view_window.is_the_pages(x, y), "({x}, {y})");
    }

    // A backdrop holds the view as it was.
    command(
        &view_window.fixture,
        WindowCommand::SetMaterial(WindowMaterial::System),
    );
    assert_stands(
        &view_window,
        &field,
        Point::new(40.0, 30.0),
        Size::new(120.0, 20.0),
    );
    assert!(view_window.pressed(100.0, 40.0).isDescendantOf(&field));
    command(
        &view_window.fixture,
        WindowCommand::SetMaterial(WindowMaterial::Opaque),
    );

    // The one placed last is over the other.
    let (above, over) = view_window.mount();
    let at = |x: f64| Matrix4::translation(x, 30.0, 0.0);
    let whole = |x: f64| Rect::from_ltrb(x, 30.0, x + 120.0, 70.0);
    view_window.presses(view, whole(40.0));
    let both = [
        (view, at(40.0), whole(40.0)),
        (above, at(60.0), whole(60.0)),
    ];
    view_window.frame(&both);
    assert!(view_window.pressed(100.0, 40.0).isDescendantOf(&over));
    view_window.frame(&[both[1], both[0]]);
    assert!(view_window.pressed(100.0, 40.0).isDescendantOf(&field));

    // One the frame had out of sight, and one it has for the first time, under what stayed.
    let (third, under) = view_window.mount();
    view_window.frame(&[both[0]]);
    for (below, field_below) in [(third, &under), (above, &over)] {
        view_window.presses(below, whole(60.0));
        view_window.frame(&[(below, at(60.0), whole(60.0)), both[0]]);
        assert!(view_window.pressed(100.0, 40.0).isDescendantOf(&field));
        assert!(view_window.pressed(170.0, 40.0).isDescendantOf(field_below));
    }
    view_window.ask(NativeViewCommand::Unmount(third));

    view_window.frame(&[]);
    assert!(field.isHiddenOrHasHiddenAncestor());
    view_window.ask(NativeViewCommand::Unmount(view));
    assert!(run_until(|| field.window().is_none()), "it went");
    assert!(over.window().is_some());
}

pub(super) fn the_keyboard_goes_to_a_view_and_comes_back() {
    use NativeViewEvent::{Focused, Leaves, Unfocused};

    let view_window = ViewWindow::open();
    let page = ns_view_of(&*view_window.fixture.window);
    let window = &view_window.fixture.ns_window;
    let has_the_page = || {
        let first = window.firstResponder();
        first.is_some_and(|first| std::ptr::addr_eq(&raw const *first, &raw const *page))
    };
    let (view, field) = view_window.mount();
    let whole = Rect::from_ltrb(40.0, 30.0, 160.0, 70.0);
    view_window.frame(&[(view, Matrix4::translation(40.0, 30.0, 0.0), whole)]);
    let heard = |events: &[NativeViewEvent]| {
        let of_the_keyboard = || {
            let mut heard = view_window.heard(view);
            heard.retain(|event| matches!(event, Focused | Unfocused | Leaves(_)));
            heard
        };
        run_until(|| of_the_keyboard().len() >= events.len());
        assert_eq!(of_the_keyboard(), events);
        view_window.fixture.handler.take_calls();
    };
    assert!(has_the_page(), "the page has it from the start");

    view_window.ask(NativeViewCommand::Focus(view, FocusSide::Start));
    heard(&[Focused]);
    assert!(!has_the_page());

    // What a field does for Tab, and for Shift+Tab.
    for (goes, side) in [(true, FocusSide::End), (false, FocusSide::Start)] {
        if goes {
            window.selectKeyViewFollowingView(&field);
        } else {
            window.selectKeyViewPrecedingView(&field);
        }
        heard(&[Leaves(side)]);
        assert!(has_the_page(), "the page goes on from the view");
        view_window.ask(NativeViewCommand::Focus(view, FocusSide::Start));
        heard(&[Focused]);
    }

    view_window.ask(NativeViewCommand::Unfocus(view));
    assert!(run_until(has_the_page));
    heard(&[]);

    // A press on the field, and one on the page.
    assert!(window.makeFirstResponder(Some(&field)));
    heard(&[Focused]);
    assert!(window.makeFirstResponder(Some(&page)));
    heard(&[Unfocused]);

    // The field is made to end its edit, by no word to the window about its first responder.
    assert!(window.makeFirstResponder(Some(&field)));
    heard(&[Focused]);
    // SAFETY: a plain message, whose object may be nil.
    #[expect(unsafe_code, reason = "a message of AppKit's with no safe wrapper")]
    unsafe {
        window.endEditingFor(None);
    }
    heard(&[Unfocused]);
    assert!(run_until(has_the_page), "the page has what nobody took");

    // A view that is hidden with the keyboard gives it back to the page, not to what comes next,
    // and not in the middle of the frame.
    assert!(window.makeFirstResponder(Some(&field)));
    heard(&[Focused]);
    view_window.frame(&[]);
    assert!(!has_the_page());
    assert!(run_until(has_the_page));
    assert!(field.isHiddenOrHasHiddenAncestor());
    heard(&[]);
}

/// Tab goes from one field of a view to the next, past what is hidden, and leaves the view after the
/// last. The fields name no order of their own.
pub(super) fn tab_goes_through_the_fields_of_a_view() {
    use NativeViewEvent::{Focused, Leaves};
    let view_window = ViewWindow::open();
    let window = &view_window.fixture.ns_window;
    let (view, first) = view_window.mount();
    // SAFETY: a plain query of a live view.
    #[expect(unsafe_code, reason = "a query of AppKit's with no safe wrapper")]
    let container = unsafe { first.superview() }.expect("the field is in its view");
    let field = || {
        let field = NSTextField::initWithFrame(NSTextField::alloc(first.mtm()), first.frame());
        let group = NSView::initWithFrame(NSView::alloc(first.mtm()), first.frame());
        group.addSubview(&field);
        container.addSubview(&group);
        (field, group)
    };
    let (hidden, its_group) = field();
    its_group.setHidden(true);
    let (last, _) = field();
    let whole = Rect::from_ltrb(40.0, 30.0, 160.0, 70.0);
    view_window.frame(&[(view, Matrix4::translation(40.0, 30.0, 0.0), whole)]);
    let heard = |event: NativeViewEvent| {
        run_until(|| view_window.heard(view).contains(&event));
        let mut heard = view_window.heard(view);
        heard.retain(|event| matches!(event, Focused | Leaves(_)));
        assert_eq!(heard, [event]);
        view_window.fixture.handler.take_calls();
    };
    let edits = |field: &NSTextField| field.currentEditor().is_some();

    view_window.ask(NativeViewCommand::Focus(view, FocusSide::Start));
    heard(Focused);
    assert!(edits(&first));
    window.selectKeyViewFollowingView(&first);
    assert!(edits(&last) && !edits(&hidden));
    window.selectKeyViewPrecedingView(&last);
    assert!(edits(&first), "and back");
    window.selectKeyViewFollowingView(&first);
    window.selectKeyViewFollowingView(&last);
    heard(Leaves(FocusSide::End));
}

/// An assistive technology goes through a view and finds what is under the pointer in it, unless
/// the window was told to keep the view from it.
#[expect(
    unsafe_code,
    reason = "messages of AppKit's accessibility with no safe wrapper"
)]
pub(super) fn a_view_is_shown_to_assistive_technologies_or_not() {
    let view_window = ViewWindow::open();
    let (view, field) = view_window.mount();
    let whole = Rect::from_ltrb(40.0, 30.0, 160.0, 70.0);
    view_window.frame(&[(view, Matrix4::translation(40.0, 30.0, 0.0), whole)]);
    // SAFETY: plain queries of live views.
    let cut = unsafe {
        field
            .superview()
            .and_then(|container| container.superview())
    };
    let cut = cut.expect("the field is in its view, which the window cuts");
    // SAFETY: as above.
    let holder = unsafe { cut.superview() }.expect("the window holds its views");
    let is_found = || {
        // SAFETY: a method of every view's, which answers an array or nil.
        let children: Option<Retained<NSArray>> =
            unsafe { msg_send![&*holder, accessibilityChildren] };
        children.is_some_and(|children| !children.is_empty())
    };
    let is_hit = || {
        let at = field.convertPoint_toView(NSPoint::new(10.0, 10.0), None);
        let at = view_window.fixture.ns_window.convertPointToScreen(at);
        // SAFETY: a method of every view's, which takes a point of the screen.
        let hit: Option<Retained<AnyObject>> =
            unsafe { msg_send![&*cut, accessibilityHitTest: at] };
        hit.is_some()
    };
    assert!(is_found() && is_hit());
    for does in [false, true] {
        view_window.ask(NativeViewCommand::ShowToReaders(view, does));
        assert!(run_until(|| is_found() == does), "found: {does}");
        assert_eq!(is_hit(), does, "under the pointer: {does}");
    }
}

/// The cursor over a view is the view's. The page's is back as something of the page comes over the
/// view under a mouse that rests, and once the mouse has left the window.
pub(super) fn a_view_shows_its_own_cursor() {
    use flui_platform::CursorIcon;
    use objc2_app_kit::{NSCursor, NSEventType};

    let view_window = ViewWindow::open();
    let (view, _field) = view_window.mount();
    let page = ns_view_of(&*view_window.fixture.window);
    let window = &view_window.fixture.ns_window;
    let whole = Rect::from_ltrb(40.0, 30.0, 160.0, 70.0);
    view_window.frame(&[(view, Matrix4::translation(40.0, 30.0, 0.0), whole)]);
    let goes_in = || {
        view_window.presses(view, whole);
        let at = NSPoint::new(100.0, page.bounds().size.height - 50.0);
        page.mouseMoved(&popups::mouse(NSEventType::MouseMoved, window, at));
        // What the view does as the mouse comes to it.
        NSCursor::crosshairCursor().set();
    };
    let asks = |icon: CursorIcon| {
        (view_window.fixture.window.set_cursor(&icon.into())).expect("AppKit has it");
        NSCursor::currentCursor()
    };

    assert_eq!(asks(CursorIcon::Default), NSCursor::arrowCursor());
    goes_in();
    assert_eq!(asks(CursorIcon::Text), NSCursor::crosshairCursor());
    (view_window.fixture.window.set_input_regions(&[])).expect("AppKit tells whose a press is");
    assert_eq!(NSCursor::currentCursor(), NSCursor::IBeamCursor());

    goes_in();
    assert_eq!(asks(CursorIcon::Default), NSCursor::crosshairCursor());
    page.mouseExited(&popups::crossing(NSEventType::MouseExited, window));
    assert_eq!(asks(CursorIcon::Text), NSCursor::IBeamCursor());

    // The mouse goes from a menu to the view, which hears of it before the menu does.
    goes_in();
    let popup_window = popups::PopupWindow(view_window.fixture);
    let menu = popups::view_of(&popup_window.show(7));
    let panel = popups::panel_of(&menu);
    NSCursor::crosshairCursor().set();
    menu.mouseExited(&popups::crossing(NSEventType::MouseExited, &panel));
    assert_eq!(NSCursor::currentCursor(), NSCursor::crosshairCursor());
    let at = NSPoint::new(20.0, 20.0);
    menu.mouseMoved(&popups::mouse(NSEventType::MouseMoved, &panel, at));
    assert_eq!(NSCursor::currentCursor(), NSCursor::IBeamCursor());
}
