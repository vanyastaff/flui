//! The native views of a page (ADR-0577): `iframe`s under the canvas, where the browser puts them
//! and whose the browser says a press is. The frames are the test's own: it tells the window's
//! surface where the views stand, as the thread that presents does.

use std::cell::RefCell;

use flui_foundation::NativeViewId;
use flui_foundation::geometry::{Matrix4, Rect, Size};
use flui_platform::input::pointer::PointerEvent;
use flui_platform::input::regions::{InputRegion, InputRegionKind};
use flui_platform::native_view::{
    FocusSide, MountedNativeView, NativeViewCommand, NativeViewError, NativeViewEvent,
    NativeViewMount, NativeViewPlacement, NativeViewSource, NativeViewsOfFrame,
};
use flui_platform::{Cursor, CursorIcon, PlatformInput, WindowCommand};
use flui_testing::window_commands::AdmitAndApply as _;
use flui_testing::window_handler::HandlerCall;
use wasm_bindgen::prelude::*;
use wasm_bindgen_test::wasm_bindgen_test;

use super::{HostedCanvas, canvas_attributes, fresh_canvas, page_canvas, until, wait};

#[wasm_bindgen(inline_js = r#"
const canvas = () => document.getElementById('flui-canvas');
export function pageInAFrame(name) {
    const frame = document.createElement('iframe');
    frame.name = name;
    frame.srcdoc = '<body style="margin:0;background:teal"><input id="field"></body>';
    frame.style.cssText = 'border:0;width:100%;height:100%';
    frame.dataset.loads = '0';
    frame.addEventListener('load', () => { frame.dataset.loads = String(Number(frame.dataset.loads) + 1); });
    return frame;
}
const frame = name => document.querySelector(`[name="${name}"]`);
export function isLoaded(name) { return frame(name)?.dataset.loads === '1'; }
export function loads(name) { return Number(frame(name)?.dataset.loads ?? -1); }
export function isSeen(name) { return !!frame(name) && getComputedStyle(frame(name)).visibility === 'visible'; }
// The view's box, from the canvas's own corner.
export function standsAt(name) {
    const [view, over] = [frame(name).getBoundingClientRect(), canvas().getBoundingClientRect()];
    return [view.left - over.left, view.top - over.top, view.width, view.height];
}
// Whose a press at a point of the canvas is, as the browser finds it.
export function pressed(x, y) {
    const over = canvas().getBoundingClientRect();
    const found = document.elementFromPoint(over.left + x, over.top + y);
    return found?.name || found?.tagName.toLowerCase() || '';
}
// A mouse press and release where the browser finds an element, from the canvas's corner.
export function pressAndLift(x, y) {
    pressOn(x, y);
    lift(x, y);
}

export function pressOn(x, y) { pointer('pointerdown', 1, x, y); }
export function lift(x, y) { pointer('pointerup', 0, x, y); }
export function hover(x, y) { pointer('pointermove', 0, x, y); }
export function tapAt(x, y) {
    pointer('pointerdown', 1, x, y, 'touch');
    pointer('pointerup', 0, x, y, 'touch');
}
function pointer(type, buttons, x, y, pointerType = 'mouse') {
    const over = canvas().getBoundingClientRect();
    const [clientX, clientY] = [over.left + x, over.top + y];
    document.elementFromPoint(clientX, clientY).dispatchEvent(new PointerEvent(type, {
        bubbles: true, cancelable: true, pointerId: 1, pointerType, isPrimary: true,
        button: 0, buttons, clientX, clientY,
    }));
}
export function focusPane() {
    document.querySelector('flui-pointer').focus();
    return document.activeElement === canvas();
}
export function focusInTheFrame(name) {
    frame(name).contentDocument.getElementById('field').focus();
    return document.activeElement === frame(name);
}
const guards = name => [frame(name).parentElement.previousSibling, frame(name).parentElement.nextSibling];
// What the browser does as Tab leaves the page in a frame: the element after it has the focus, and
// with `back` the one before it.
export function tabOutOf(name, back) {
    const next = guards(name)[back ? 0 : 1];
    if (next.tabIndex !== 0) throw new Error('Tab goes by the guard');
    next.focus();
}
export function isGuarded(name) { return guards(name).some(guard => guard.hasAttribute('tabindex')); }
export function hasTheCanvasFocus() { return document.activeElement === canvas(); }
export function paneCursor() { return getComputedStyle(document.querySelector('flui-pointer')).cursor; }
export function stageElements() { return document.querySelectorAll('flui-native-views, flui-pointer').length; }
// A page that scales what holds the canvas and scrolls it away from where it began.
export function moveThePageAround() {
    const held = document.createElement('div');
    held.id = 'held';
    held.style.cssText = 'position:absolute;left:40px;top:30px;width:600px;transform:scale(0.5);transform-origin:0 0';
    canvas().before(held);
    held.append(canvas());
    canvas().style.marginLeft = '24px';
}
export function pushTheCanvasDown() {
    const above = document.createElement('div');
    above.style.height = '33px';
    canvas().parentElement.prepend(above);
}
export function letThePageGo() { document.getElementById('held')?.remove(); }
let whole = null;
export function fillTheScreen(on) {
    if (on) Object.defineProperty(document, 'fullscreenElement', { get: () => canvas(), configurable: true });
    else delete document.fullscreenElement;
    document.dispatchEvent(new Event('fullscreenchange'));
}
// As the browser's own rule lays out what fills the screen.
const filling = document.createElement('style');
filling.textContent = '#flui-canvas { position: fixed !important; }';
export function layTheCanvasOverTheScreen(on) {
    if (on) document.head.append(filling); else filling.remove();
}
export function positions() {
    return ['flui-native-views', '#flui-canvas', 'flui-pointer']
        .map(element => getComputedStyle(document.querySelector(element)).position).join(' ');
}
export function growTheCanvas() { canvas().style.height = '260px'; }
export function canvasTakes() { return getComputedStyle(canvas()).pointerEvents; }
// A view of the page's own elements, with a field at its end.
export function fieldsInABox(name) {
    const box = document.createElement('div');
    box.setAttribute('name', name);
    box.style.cssText = 'position:relative;width:100%;height:100%';
    box.innerHTML = '<input style="position:absolute;left:0;bottom:0;width:60px;height:16px">';
    return box;
}
export function isRead(name) {
    return document.querySelector(`[name="${name}"]`).closest('[aria-hidden="true"]') === null;
}
const field = name => document.querySelector(`div[name="${name}"] input`);
export function focusField(name) {
    field(name).focus();
    return document.activeElement === field(name);
}
"#)]
extern "C" {
    #[wasm_bindgen(js_name = pageInAFrame)]
    fn page_in_a_frame(name: &str) -> web_sys::HtmlElement;
    #[wasm_bindgen(js_name = isLoaded)]
    fn is_loaded(name: &str) -> bool;
    fn loads(name: &str) -> i32;
    #[wasm_bindgen(js_name = isRead)]
    fn is_read(name: &str) -> bool;
    #[wasm_bindgen(js_name = isSeen)]
    fn is_seen(name: &str) -> bool;
    #[wasm_bindgen(js_name = standsAt)]
    fn stands_at(name: &str) -> Vec<f64>;
    fn pressed(x: f64, y: f64) -> String;
    #[wasm_bindgen(js_name = pressAndLift)]
    fn press_and_lift(x: f64, y: f64);
    #[wasm_bindgen(js_name = focusPane)]
    fn focus_pane() -> bool;
    #[wasm_bindgen(js_name = focusInTheFrame)]
    fn focus_in_the_frame(name: &str) -> bool;
    #[wasm_bindgen(js_name = tabOutOf)]
    fn tab_out_of(name: &str, back: bool);
    #[wasm_bindgen(js_name = isGuarded)]
    fn is_guarded(name: &str) -> bool;
    #[wasm_bindgen(js_name = hasTheCanvasFocus)]
    fn has_the_canvas_focus() -> bool;
    #[wasm_bindgen(js_name = paneCursor)]
    fn pane_cursor() -> String;
    #[wasm_bindgen(js_name = stageElements)]
    fn stage_elements() -> u32;
    #[wasm_bindgen(js_name = moveThePageAround)]
    fn move_the_page_around();
    #[wasm_bindgen(js_name = pushTheCanvasDown)]
    fn push_the_canvas_down();
    #[wasm_bindgen(js_name = letThePageGo)]
    fn let_the_page_go();
    #[wasm_bindgen(js_name = fillTheScreen)]
    fn fill_the_screen(on: bool);
    #[wasm_bindgen(js_name = layTheCanvasOverTheScreen)]
    fn lay_the_canvas_over_the_screen(on: bool);
    fn positions() -> String;
    #[wasm_bindgen(js_name = growTheCanvas)]
    fn grow_the_canvas();
    #[wasm_bindgen(js_name = pressOn)]
    fn press_on(x: f64, y: f64);
    fn lift(x: f64, y: f64);
    fn hover(x: f64, y: f64);
    #[wasm_bindgen(js_name = tapAt)]
    fn tap_at(x: f64, y: f64);
    #[wasm_bindgen(js_name = canvasTakes)]
    fn canvas_takes() -> String;
    #[wasm_bindgen(js_name = fieldsInABox)]
    fn fields_in_a_box(name: &str) -> web_sys::HtmlElement;
    #[wasm_bindgen(js_name = focusField)]
    fn focus_field(name: &str) -> bool;
}

struct Frame;

impl MountedNativeView for Frame {}

/// A source of an `iframe` by this name, ready once its page has loaded.
fn page(name: &'static str) -> NativeViewSource {
    NativeViewSource::new(move |mounting| {
        let container = mounting
            .container
            .get::<web_sys::HtmlElement>()
            .expect("the page's own container");
        let frame = page_in_a_frame(name);
        let events = mounting.events.clone();
        let loaded = Closure::<dyn Fn()>::new(move || events.ready()).into_js_value();
        frame
            .add_event_listener_with_callback("load", loaded.unchecked_ref())
            .and_then(|()| container.append_child(&frame))
            .map_err(|error| NativeViewError::Platform(format!("{error:?}")))?;
        Ok(Box::new(Frame))
    })
}

/// A source of a box of the page's own elements by this name, with a field at its end.
fn fields(name: &'static str) -> NativeViewSource {
    NativeViewSource::new(move |mounting| {
        let container = mounting
            .container
            .get::<web_sys::HtmlElement>()
            .expect("the page's own container");
        container
            .append_child(&fields_in_a_box(name))
            .map_err(|error| NativeViewError::Platform(format!("{error:?}")))?;
        mounting.events.ready();
        Ok(Box::new(Frame))
    })
}

/// A window and the frames it is told of.
struct ViewWindow {
    canvas: HostedCanvas,
    ids: RefCell<flui_foundation::IdMint<NativeViewId>>,
}

impl ViewWindow {
    fn on(place: fn()) -> Self {
        Self {
            canvas: HostedCanvas::open_on(place),
            ids: RefCell::default(),
        }
    }

    /// Mounts an `iframe` of `size` and waits for its page.
    async fn mount(&self, name: &'static str, size: Size<f64>) -> NativeViewId {
        let view = self.mount_of(name, page(name), size).await;
        assert!(is_loaded(name), "{name} is in the page");
        view
    }

    /// Mounts what `source` makes at `size` and waits until it is ready.
    async fn mount_of(
        &self,
        name: &str,
        source: NativeViewSource,
        size: Size<f64>,
    ) -> NativeViewId {
        let view = self.ids.borrow_mut().next().expect("an id");
        self.ask(NativeViewCommand::Mount(NativeViewMount::new(
            view, source, size,
        )));
        assert!(
            until(|| self.heard(view) == [NativeViewEvent::Ready]).await,
            "{name} has something to show"
        );
        view
    }

    fn ask(&self, command: NativeViewCommand) {
        self.canvas
            .window
            .admit_and_apply(WindowCommand::NativeView(command))
            .expect("a page holds native views");
    }

    /// What the window said of `view` so far.
    fn heard(&self, view: NativeViewId) -> Vec<NativeViewEvent> {
        let calls = self.canvas.handler.calls();
        calls
            .into_iter()
            .filter_map(|call| match call {
                HandlerCall::NativeView(of, event) if of == view => Some(event),
                _ => None,
            })
            .collect()
    }

    /// A frame with `placed`, each at a place in CSS pixels, is on the screen.
    fn frame(&self, placed: &[(NativeViewId, Size<f64>, Matrix4, Rect<f64>)]) {
        let scale = web_sys::window().expect("a page").device_pixel_ratio();
        let placed: Vec<_> = placed
            .iter()
            .map(|&(view, size, at, visible)| {
                let on_surface = Matrix4::scaling(scale, scale, 1.0) * at;
                let cut = Rect::from_ltrb(
                    visible.left() * scale,
                    visible.top() * scale,
                    visible.right() * scale,
                    visible.bottom() * scale,
                );
                NativeViewPlacement::new(view, size, on_surface, cut)
            })
            .collect();
        let target = self.canvas.window.surface_target();
        assert!(target.native_view_layer().is_some(), "a view is held");
        target.native_views_of_frame(NativeViewsOfFrame::placed(&placed));
        target.native_views_settled(true);
    }

    /// The window gives the presses in `parts` to `view`.
    fn presses(&self, view: NativeViewId, parts: &[Rect<f64>]) {
        let regions: Vec<_> = (parts.iter())
            .map(|part| InputRegion::new(InputRegionKind::NativeView(view), *part))
            .collect();
        self.canvas
            .window
            .set_input_regions(&regions)
            .expect("the page gives presses to its views");
    }
}

fn at(x: f64, y: f64) -> Matrix4 {
    Matrix4::translation(x, y, 0.0)
}

#[track_caller]
fn assert_stands(name: &str, wanted: [f64; 4]) {
    let stands = stands_at(name);
    let is_there = stands
        .iter()
        .zip(wanted)
        .all(|(is, wanted)| (is - wanted).abs() < 0.05);
    assert!(is_there, "{name} stands at {stands:?}, not {wanted:?}");
}

const PAGE: Size<f64> = Size::new(100.0, 80.0);

/// A view is in the page unseen until a frame has a hole for it, stands where each frame says, and
/// goes from the page once a frame without it is on the screen.
#[wasm_bindgen_test]
async fn a_view_stands_where_the_frame_on_the_screen_has_it() {
    let view_window = ViewWindow::on(fresh_canvas);
    assert_eq!(
        stage_elements(),
        0,
        "a window with no view has a page as it was"
    );
    let map = view_window.mount("map", PAGE).await;
    assert!(!is_seen("map"));

    view_window.frame(&[(
        map,
        PAGE,
        at(20.0, 10.0),
        Rect::from_ltrb(20.0, 10.0, 120.0, 90.0),
    )]);
    assert!(is_seen("map"));
    assert_stands("map", [20.0, 10.0, 100.0, 80.0]);

    // Scrolled half out under a bar, twice as large.
    let scrolled = at(20.0, -40.0) * Matrix4::scaling(2.0, 2.0, 1.0);
    view_window.frame(&[(
        map,
        PAGE,
        scrolled,
        Rect::from_ltrb(20.0, 30.0, 220.0, 120.0),
    )]);
    assert_stands("map", [20.0, -40.0, 200.0, 160.0]);
    view_window.presses(map, &[Rect::from_ltrb(0.0, 0.0, 300.0, 200.0)]);
    assert_eq!(pressed(25.0, 35.0), "map");
    assert_ne!(pressed(25.0, 25.0), "map", "the bar is over it");

    let layer = view_window.canvas.window.surface_target();
    layer.native_views_of_frame(NativeViewsOfFrame::placed(&[]));
    layer.native_views_settled(false);
    assert!(
        is_seen("map"),
        "a frame that was not presented changes nothing"
    );

    view_window.ask(NativeViewCommand::Unmount(map));
    wait(20).await;
    assert_eq!(loads("map"), 1, "the frame on the screen still shows it");
    view_window.frame(&[]);
    assert!(until(|| loads("map") == -1).await, "it is out of the page");
}

/// The browser gives a press in a part of a view to the view, and every other to the window, which
/// hears it as it hears one on the canvas.
#[wasm_bindgen_test]
async fn a_press_goes_to_the_view_in_its_parts_and_to_the_window_elsewhere() {
    let view_window = ViewWindow::on(page_canvas);
    let map = view_window.mount("map", PAGE).await;
    view_window.frame(&[(
        map,
        PAGE,
        at(20.0, 10.0),
        Rect::from_ltrb(20.0, 10.0, 120.0, 90.0),
    )]);
    assert_eq!(
        pressed(60.0, 50.0),
        "flui-pointer",
        "no part is its own yet"
    );
    // A button of the application's lies over the middle.
    view_window.presses(
        map,
        &[
            Rect::from_ltrb(20.0, 10.0, 120.0, 40.0),
            Rect::from_ltrb(20.0, 60.0, 120.0, 90.0),
        ],
    );
    for (y, whose) in [
        (5.0, "flui-pointer"),
        (25.0, "map"),
        (50.0, "flui-pointer"),
        (75.0, "map"),
        (150.0, "flui-pointer"),
    ] {
        assert_eq!(pressed(60.0, y), whose, "at {y}");
    }
    for does in [false, true] {
        view_window.ask(NativeViewCommand::ShowToReaders(map, does));
        assert!(until(|| is_read("map") == does).await, "read: {does}");
    }

    view_window.canvas.handler.take_calls();
    press_and_lift(60.0, 50.0);
    let positions: Vec<_> = (view_window.canvas.handler.take_calls().into_iter())
        .filter_map(|call| match call {
            HandlerCall::Input(PlatformInput::Pointer(PointerEvent::Down(press))) => Some((
                "down",
                press.sample.position.get().x,
                press.sample.position.get().y,
            )),
            HandlerCall::Input(PlatformInput::Pointer(PointerEvent::Up(lift))) => Some((
                "up",
                lift.sample.position.get().x,
                lift.sample.position.get().y,
            )),
            _ => None,
        })
        .collect();
    assert_eq!(positions, [("down", 60.0, 50.0), ("up", 60.0, 50.0)]);

    view_window
        .canvas
        .window
        .set_cursor(&Cursor::Icon(CursorIcon::Pointer))
        .expect("a page has a cursor");
    assert_eq!(pane_cursor(), "pointer");
}

/// Two views change places with no page loaded anew, as a move in the document would have it.
#[wasm_bindgen_test]
async fn views_stand_over_each_other_as_the_frame_paints_them() {
    let view_window = ViewWindow::on(fresh_canvas);
    let (map, film) = (
        view_window.mount("map", PAGE).await,
        view_window.mount("film", PAGE).await,
    );
    let place = |view| {
        (
            view,
            PAGE,
            at(0.0, 0.0),
            Rect::from_ltrb(0.0, 0.0, 100.0, 80.0),
        )
    };
    view_window.presses(map, &[Rect::from_ltrb(0.0, 0.0, 100.0, 80.0)]);
    for (order, over) in [([map, film], "film"), ([film, map], "map")] {
        view_window.frame(&order.map(place));
        assert_eq!(pressed(50.0, 40.0), over);
    }
    assert_eq!((loads("map"), loads("film")), (1, 1));
}

/// The views follow a canvas the page scales and moves, and the page gets its canvas back as it
/// was.
#[wasm_bindgen_test]
async fn a_page_that_lays_its_canvas_out_anew_has_the_views_with_it() {
    fn held_canvas() {
        page_canvas();
        move_the_page_around();
    }
    let view_window = ViewWindow::on(held_canvas);
    let before = canvas_attributes();
    let map = view_window.mount("map", PAGE).await;
    let place = (
        map,
        PAGE,
        at(20.0, 10.0),
        Rect::from_ltrb(20.0, 10.0, 120.0, 90.0),
    );
    view_window.frame(&[place]);
    // By the page's half.
    assert_stands("map", [10.0, 5.0, 50.0, 40.0]);
    push_the_canvas_down();
    view_window.frame(&[place]);
    assert_stands("map", [10.0, 5.0, 50.0, 40.0]);
    view_window.presses(map, &[Rect::from_ltrb(20.0, 10.0, 120.0, 90.0)]);
    assert_eq!(pressed(30.0, 20.0), "map");

    assert_ne!(
        canvas_attributes(),
        before,
        "the canvas lies over the views"
    );
    view_window.ask(NativeViewCommand::Unmount(map));
    view_window.frame(&[]);
    assert!(until(|| stage_elements() == 0).await, "with the last view");
    assert_eq!(canvas_attributes(), before);
    view_window.mount("map", PAGE).await;
    assert_eq!(stage_elements(), 2, "and back with the next");
    drop(view_window);
    assert_eq!(stage_elements(), 0);
    let_the_page_go();
}

/// The first view comes while the page's canvas fills the screen: the canvas has the pointer until
/// the page is back, and then lies over the views as in any page.
#[wasm_bindgen_test]
async fn a_view_that_comes_while_the_canvas_fills_the_screen_lies_under_it_after() {
    let view_window = ViewWindow::on(page_canvas);
    lay_the_canvas_over_the_screen(true);
    fill_the_screen(true);
    view_window.mount("map", PAGE).await;
    let filled = canvas_takes();
    lay_the_canvas_over_the_screen(false);
    fill_the_screen(false);
    assert_eq!(filled, "auto");
    assert_eq!(canvas_takes(), "none");
    assert_eq!(positions(), "absolute relative absolute");
}

/// The last view goes while the user holds a press on the interface: the pane that has captured the
/// pointer stays for the release, and goes with it.
#[wasm_bindgen_test]
async fn a_press_under_way_outlives_the_last_view() {
    let view_window = ViewWindow::on(fresh_canvas);
    let map = view_window.mount("map", PAGE).await;
    view_window.frame(&[]);
    view_window.canvas.handler.take_calls();
    press_on(60.0, 50.0);
    view_window.ask(NativeViewCommand::Unmount(map));
    view_window.frame(&[]);
    assert!(until(|| loads("map") == -1).await, "the view is gone");
    assert_eq!(stage_elements(), 2);
    lift(60.0, 50.0);
    assert!(until(|| stage_elements() == 0).await);
    let is_lifted = view_window.canvas.handler.take_calls().iter().any(|call| {
        matches!(
            call,
            HandlerCall::Input(PlatformInput::Pointer(PointerEvent::Up(_)))
        )
    });
    assert!(is_lifted);
}

/// A press that ended over a menu of the browser's, where the pane heard no release, does not keep
/// the pane in the page.
#[wasm_bindgen_test]
async fn a_press_that_ended_unheard_keeps_no_pane() {
    let view_window = ViewWindow::on(fresh_canvas);
    let map = view_window.mount("map", PAGE).await;
    view_window.frame(&[]);
    press_on(60.0, 50.0);
    view_window.ask(NativeViewCommand::Unmount(map));
    view_window.frame(&[]);
    assert!(until(|| loads("map") == -1).await, "the view is gone");
    assert_eq!(stage_elements(), 2);
    hover(60.0, 50.0);
    assert!(until(|| stage_elements() == 0).await);
}

/// A tap that falls on the pane focuses the hidden editor in its own handler, as one on the canvas
/// does: a phone's browser opens its keyboard at no other moment.
#[wasm_bindgen_test]
async fn a_tap_on_the_pane_focuses_the_editor_in_its_handler() {
    let _hidden = super::EditContextHidden::hide();
    let view_window = ViewWindow::on(fresh_canvas);
    let _map = view_window.mount("map", PAGE).await;
    view_window.frame(&[]);
    super::blur_all();
    tap_at(60.0, 50.0);
    assert_eq!(super::page_focus(), "editor");
}

/// A canvas that grows has the pane over all of it before the next frame.
#[wasm_bindgen_test]
async fn the_pane_grows_with_the_canvas() {
    let view_window = ViewWindow::on(page_canvas);
    let _map = view_window.mount("map", PAGE).await;
    view_window.frame(&[]);
    assert_ne!(pressed(60.0, 230.0), "flui-pointer");
    grow_the_canvas();
    assert!(until(|| pressed(60.0, 230.0) == "flui-pointer").await);
}

/// A field the user goes to below what the frame shows of a view moves nothing: the page scrolls
/// it into sight, not the browser, which would take the view off its hole.
#[wasm_bindgen_test]
async fn a_field_below_the_cut_keeps_the_view_on_its_hole() {
    let view_window = ViewWindow::on(fresh_canvas);
    let form = view_window.mount_of("form", fields("form"), PAGE).await;
    view_window.frame(&[(
        form,
        PAGE,
        at(20.0, 10.0),
        Rect::from_ltrb(20.0, 10.0, 120.0, 40.0),
    )]);
    assert!(focus_field("form"));
    wait(20).await;
    assert_stands("form", [20.0, 10.0, 100.0, 80.0]);
}

/// The focus goes from a field in one view to one in another by a press the canvas hears nothing
/// of, and the window is told of each.
#[wasm_bindgen_test]
async fn the_focus_goes_from_one_view_to_another() {
    let view_window = ViewWindow::on(fresh_canvas);
    let (form, search) = (
        view_window.mount_of("form", fields("form"), PAGE).await,
        view_window.mount_of("search", fields("search"), PAGE).await,
    );
    let place = Rect::from_ltrb(0.0, 0.0, 100.0, 80.0);
    view_window.frame(&[form, search].map(|view| (view, PAGE, at(0.0, 0.0), place)));
    assert!(focus_pane());
    let has_it = |view| {
        let heard = view_window.heard(view).into_iter();
        let word = |event| match event {
            NativeViewEvent::Focused => Some(true),
            NativeViewEvent::Unfocused => Some(false),
            _ => None,
        };
        heard.filter_map(word).next_back()
    };
    for (field, wanted) in [
        ("form", (Some(true), None)),
        ("search", (Some(false), Some(true))),
        ("form", (Some(true), Some(false))),
    ] {
        assert!(focus_field(field));
        let told = || (has_it(form), has_it(search));
        assert!(until(|| told() == wanted).await, "{field}: {:?}", told());
    }
}

/// A canvas of the page's own that fills the screen is all the browser shows: no view is placed.
#[wasm_bindgen_test]
async fn a_page_canvas_alone_on_the_screen_covers_the_views() {
    let view_window = ViewWindow::on(page_canvas);
    view_window.mount("map", PAGE).await;
    let is_covered = || {
        let target = view_window.canvas.window.surface_target();
        target.native_view_layer().map(|layer| layer.is_covered)
    };
    assert_eq!((is_covered(), canvas_takes()), (Some(false), "none".into()));
    fill_the_screen(true);
    let filled = (is_covered(), canvas_takes());
    fill_the_screen(false);
    assert_eq!(
        filled,
        (Some(true), "auto".into()),
        "a press is the canvas's"
    );
    assert_eq!((is_covered(), canvas_takes()), (Some(false), "none".into()));
}

/// A view the user goes into has the window's focus, is told of once, and gives it back to the
/// canvas by a press on the window.
#[wasm_bindgen_test]
async fn the_focus_goes_into_a_view_and_comes_back() {
    let view_window = ViewWindow::on(fresh_canvas);
    let map = view_window.mount("map", PAGE).await;
    view_window.frame(&[(
        map,
        PAGE,
        at(0.0, 0.0),
        Rect::from_ltrb(0.0, 0.0, 100.0, 80.0),
    )]);
    assert!(focus_pane(), "a press on the window focuses the canvas");
    wait(20).await;
    view_window.canvas.active.borrow_mut().clear();

    assert!(focus_in_the_frame("map"));
    let focused = || {
        let heard = view_window.heard(map);
        heard
            .iter()
            .filter(|event| **event == NativeViewEvent::Focused)
            .count()
    };
    assert!(until(|| focused() == 1).await);
    assert!(focus_pane());
    wait(20).await;
    assert_eq!(focused(), 1);
    assert_eq!(
        *view_window.canvas.active.borrow(),
        [false; 0],
        "the window kept the focus"
    );
}

/// Tab goes from the page in a view to the window, which hears past which side, and the window
/// takes the focus back by its own word. Around a view without the focus Tab finds nothing.
#[wasm_bindgen_test]
async fn the_focus_leaves_a_view_for_the_window() {
    let view_window = ViewWindow::on(fresh_canvas);
    let views = [
        view_window.mount("map", PAGE).await,
        view_window.mount("film", PAGE).await,
    ];
    let place = Rect::from_ltrb(0.0, 0.0, 100.0, 80.0);
    view_window.frame(&views.map(|view| (view, PAGE, at(0.0, 0.0), place)));
    assert!(focus_pane());
    let left = |view| {
        let heard = view_window.heard(view).into_iter();
        heard
            .filter(|event| matches!(event, NativeViewEvent::Leaves(_)))
            .collect::<Vec<_>>()
    };

    for (count, side) in [(1, FocusSide::End), (2, FocusSide::Start)] {
        assert!(!is_guarded("map"));
        assert!(focus_in_the_frame("map"));
        assert!(until(|| is_guarded("map")).await);
        assert!(!is_guarded("film"));
        tab_out_of("map", side == FocusSide::Start);
        assert!(until(has_the_canvas_focus).await);
        assert_eq!(left(views[0]).len(), count);
        assert_eq!(left(views[0]).last(), Some(&NativeViewEvent::Leaves(side)));
        assert!(until(|| !is_guarded("map")).await);
    }
    assert_eq!(left(views[1]), []);

    assert!(focus_in_the_frame("film"));
    view_window.ask(NativeViewCommand::Unfocus(views[0]));
    wait(20).await;
    assert!(!has_the_canvas_focus(), "the other view has it");
    view_window.ask(NativeViewCommand::Unfocus(views[1]));
    assert!(until(has_the_canvas_focus).await);
}
