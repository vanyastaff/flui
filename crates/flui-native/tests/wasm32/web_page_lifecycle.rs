//! What the browser tells a page about its own life, against the same fake
//! page as the display tests: Page Lifecycle `freeze` and `resume`, `pagehide`,
//! `fullscreenchange`, a canvas losing and regaining its WebGL context, and
//! the soft keyboard over it.
//! Runs on Node in the wasm lane; nothing here touches a real browser.

use flui_testing::window_commands::AdmitAndApply as _;
use flui_testing::window_handler::RecordingWindowHandler;
use std::cell::Cell;
use std::cell::RefCell;
use std::rc::Rc;

use flui_native::{HostWindow, WindowOpen};
use flui_platform::{SessionEndPhase, WindowCapabilities, WindowExecutionState, WindowMode};
use flui_platform::{SurfaceChange, WindowOptions};
use wasm_bindgen::prelude::*;
use wasm_bindgen_test::wasm_bindgen_test;

use super::display::{Probe, Running, install_probe, settle};
use crate::app::AppCall;

#[wasm_bindgen(inline_js = r#"
let held = [];
let canvases = [];

// Record the window listeners the platform adds, and the canvases it creates,
// on top of the display probe's fake page. Installed after that probe and
// before the platform runs.
export function watchPage() {
    const add = globalThis.addEventListener;
    const remove = globalThis.removeEventListener;
    held = [];
    canvases = [];
    globalThis.addEventListener = (name, callback, options) => {
        held.push({ name, callback });
        add(name, callback, options);
    };
    globalThis.removeEventListener = (name, callback, options) => {
        held = held.filter(entry => entry.name !== name || entry.callback !== callback);
        remove(name, callback, options);
    };
    const document = globalThis.document;
    const create = document.createElement;
    made = [];
    document.createElement = (...args) => {
        const element = create.apply(document, args);
        if (args[0] === 'canvas') canvases.push(element);
        made.push(element);
        return element;
    };
}
// Every element the platform made, and the last it made with `tag`.
let made = [];
function lastMade(tag) { return made.filter(element => element.tagName === tag.toUpperCase()).at(-1); }
// The tags of the body's children, and of the last root's children with
// whether that root is in the page.
export function pageTree() {
    const tags = element => element.children.map(child => child.tagName.toLowerCase());
    const root = lastMade('flui-view');
    return JSON.stringify({
        body: tags(globalThis.document.body),
        root: root ? tags(root) : null,
        rootInPage: !!root?.parentNode,
    });
}
// The viewport's unsafe bands, as `env(safe-area-inset-*)` computes them on the
// window's text-input host.
export function setSafeArea(top, right, bottom, left) {
    lastMade('flui-text-input').safeArea = [top, right, bottom, left];
}
export function fireDocument(name) { globalThis.document.dispatchEvent(new Event(name)); }
export function fireWindow(name, persisted) {
    const event = Object.assign(new Event(name), { persisted });
    for (const entry of held.slice()) if (entry.name === name) entry.callback(event);
}
export function windowListeners(name) { return held.filter(entry => entry.name === name).length; }
export function documentListeners() { return globalThis.document.listenerCount(); }
// Dispatch a cancelable event on the page's canvas; whether a listener
// cancelled it, as the browser reads that to decide on restoring a context.
export function fireOnCanvas(name) {
    const event = new Event(name, { cancelable: true });
    canvases[canvases.length - 1].dispatchEvent(event);
    return event.defaultPrevented;
}
// Some other element of the page (a video, say) is fullscreen.
export function setForeignFullscreen() {
    globalThis.document.fullscreenElement = Object.assign(new EventTarget(), { contains: () => false });
}
// The page's own container of the canvas is fullscreen, as in an app that wraps the canvas.
export function setContainerFullscreen() {
    const canvas = canvases[canvases.length - 1];
    globalThis.document.fullscreenElement = Object.assign(new EventTarget(), { contains: node => node === canvas });
}
export function setFullscreen(on) {
    globalThis.document.fullscreenElement = on ? canvases[canvases.length - 1] : null;
}
// A soft keyboard, hidden: a visual viewport over a layout viewport the size
// of the page's canvas (300 by 150), and `navigator.virtualKeyboard` when
// `virtual` is set.
let keyboard = null;
let visual = null;
export function installKeyboard(virtual) {
    keyboard = Object.assign(new EventTarget(), {
        overlaysContent: false,
        boundingRect: { x: 0, y: 0, width: 0, height: 0 },
    });
    if (virtual) globalThis.navigator.virtualKeyboard = keyboard;
    visual = Object.assign(new EventTarget(), { offsetTop: 0, height: 150, scale: 1 });
    globalThis.visualViewport = visual;
    globalThis.document.documentElement = { clientWidth: 300, clientHeight: 150 };
    // The layout viewport the safe-area bands are edges of.
    globalThis.innerWidth = 300;
    globalThis.innerHeight = 150;
}
export function removeKeyboard() {
    delete globalThis.navigator.virtualKeyboard;
    delete globalThis.visualViewport;
    delete globalThis.document.documentElement;
    delete globalThis.innerWidth;
    delete globalThis.innerHeight;
}
// `navigator.wakeLock`, which gives each lock asked for once `giveWakeLocks`
// is called.
let wakeLocks = null;
export function installWakeLocks() {
    wakeLocks = { asked: [], held: 0 };
    globalThis.navigator.wakeLock = {
        request: (kind) => new Promise((give) => wakeLocks.asked.push(() => {
            if (kind !== 'screen') throw new Error(`a lock on ${kind}`);
            wakeLocks.held += 1;
            give({ release: async () => { wakeLocks.held -= 1; } });
        })),
    };
}
export function removeWakeLocks() { delete globalThis.navigator.wakeLock; }
export function giveWakeLocks() {
    const asked = wakeLocks.asked.splice(0);
    for (const give of asked) give();
    return asked.length;
}
export function wakeLocksHeld() { return wakeLocks.held; }
export function keyboardOverlaysContent() { return keyboard.overlaysContent; }
// An ancestor of the canvas scrolled, moving it to `top` in the viewport; the
// window's capture-phase `scroll` listener hears it.
export function scrollCanvasTo(top) {
    canvases[canvases.length - 1].top = top;
    fireWindow('scroll', false);
}
// A transform on an ancestor draws the canvas `scale` times its size; the
// window hears it as the canvas moving.
export function scaleCanvas(scale) {
    canvases[canvases.length - 1].scale = scale;
    fireWindow('scroll', false);
}
// The visual viewport shrunk to `height` at `scale`, as a keyboard or a pinch
// leaves it.
export function setVisualViewport(height, scale) {
    Object.assign(visual, { height, scale });
    visual.dispatchEvent(new Event('resize'));
}
// The virtual keyboard's rectangle from `top` to the layout bottom.
export function moveVirtualKeyboard(top) {
    keyboard.boundingRect = { x: 0, y: top, width: 300, height: 150 - top };
    keyboard.dispatchEvent(new Event('geometrychange'));
}
// The virtual keyboard's rectangle anywhere in the layout viewport.
export function placeVirtualKeyboard(x, y, width, height) {
    keyboard.boundingRect = { x, y, width, height };
    keyboard.dispatchEvent(new Event('geometrychange'));
}
"#)]
extern "C" {
    #[wasm_bindgen(js_name = watchPage)]
    fn watch_page();
    #[wasm_bindgen(js_name = fireDocument)]
    fn fire_document(name: &str);
    #[wasm_bindgen(js_name = fireWindow)]
    fn fire_window(name: &str, persisted: bool);
    #[wasm_bindgen(js_name = windowListeners)]
    fn window_listeners(name: &str) -> usize;
    #[wasm_bindgen(js_name = documentListeners)]
    fn document_listeners() -> usize;
    #[wasm_bindgen(js_name = fireOnCanvas)]
    fn fire_on_canvas(name: &str) -> bool;
    #[wasm_bindgen(js_name = setForeignFullscreen)]
    fn set_foreign_fullscreen();
    #[wasm_bindgen(js_name = setContainerFullscreen)]
    fn set_container_fullscreen();
    #[wasm_bindgen(js_name = setFullscreen)]
    fn set_fullscreen(on: bool);
    #[wasm_bindgen(js_name = installKeyboard)]
    fn install_keyboard(virtual_keyboard: bool);
    #[wasm_bindgen(js_name = removeKeyboard)]
    fn remove_keyboard();
    #[wasm_bindgen(js_name = installWakeLocks)]
    fn install_wake_locks();
    #[wasm_bindgen(js_name = removeWakeLocks)]
    fn remove_wake_locks();
    #[wasm_bindgen(js_name = giveWakeLocks)]
    fn give_wake_locks() -> u32;
    #[wasm_bindgen(js_name = wakeLocksHeld)]
    fn wake_locks_held() -> i32;
    #[wasm_bindgen(js_name = setVisualViewport)]
    fn set_visual_viewport(height: f64, scale: f64);
    #[wasm_bindgen(js_name = keyboardOverlaysContent)]
    fn keyboard_overlays_content() -> bool;
    #[wasm_bindgen(js_name = moveVirtualKeyboard)]
    fn move_virtual_keyboard(top: f64);
    #[wasm_bindgen(js_name = placeVirtualKeyboard)]
    fn place_virtual_keyboard(x: f64, y: f64, width: f64, height: f64);
    #[wasm_bindgen(js_name = scrollCanvasTo)]
    fn scroll_canvas_to(top: f64);
    #[wasm_bindgen(js_name = scaleCanvas)]
    fn scale_canvas(scale: f64);
    #[wasm_bindgen(js_name = pageTree)]
    fn page_tree() -> String;
    #[wasm_bindgen(js_name = setSafeArea)]
    fn set_safe_area(top: f64, right: f64, bottom: f64, left: f64);
}

/// The page's window and the handler it was opened with.
struct PageWindow {
    window: Rc<dyn HostWindow>,
    handler: Rc<RecordingWindowHandler>,
}

impl std::ops::Deref for PageWindow {
    type Target = Rc<dyn HostWindow>;

    fn deref(&self) -> &Self::Target {
        &self.window
    }
}

fn open(running: &Running) -> PageWindow {
    let owner = running.owner.borrow();
    let handler = RecordingWindowHandler::new();
    match owner
        .as_ref()
        .expect("owner")
        .open_window(WindowOptions::default(), handler.clone())
        .expect("window")
    {
        WindowOpen::Ready(window) => PageWindow { window, handler },
        WindowOpen::Pending(_) => panic!("a Web window opens at once"),
    }
}

/// Start the fake page and the platform on it, with the window opened.
async fn page() -> (Probe, Running, PageWindow) {
    install_probe("none");
    let probe = Probe;
    watch_page();
    let running = Running::start();
    settle().await;
    let window = open(&running);
    (probe, running, window)
}

/// A log a test reads and a callback writes.
type Log<T> = Rc<RefCell<Vec<T>>>;

fn recorder<T: Send + 'static>() -> (Log<T>, Log<T>) {
    let seen = Rc::new(RefCell::new(Vec::new()));
    (Rc::clone(&seen), seen)
}

/// Each execution state the window's snapshots carry after this call, once
/// per change.
fn record_executions(window: &PageWindow) -> Rc<RefCell<Vec<WindowExecutionState>>> {
    let (seen, log) = recorder();
    let observed = std::rc::Rc::downgrade(&window.window);
    let last = Cell::new(window.state().execution);
    window.handler.react_to_state_change(move || {
        let Some(window) = observed.upgrade() else {
            return;
        };
        let execution = window.state().execution;
        if execution != last.replace(execution) {
            log.borrow_mut().push(execution);
        }
    });
    seen
}

#[wasm_bindgen_test]
async fn web_freeze_and_resume_set_the_execution_state() {
    let (_probe, running, window) = page().await;
    let seen = record_executions(&window);
    assert_eq!(window.state().execution, WindowExecutionState::Running);

    fire_document("freeze");
    assert_eq!(window.state().execution, WindowExecutionState::Suspended);
    fire_document("freeze");
    fire_document("resume");
    assert_eq!(window.state().execution, WindowExecutionState::Running);
    fire_document("resume");

    assert_eq!(
        *seen.borrow_mut(),
        [
            WindowExecutionState::Suspended,
            WindowExecutionState::Running
        ],
        "each change is reported once"
    );
    running.quit();
    settle().await;
}

/// The session-end phases the page's handler heard, in order.
fn phases(running: &Running) -> Vec<SessionEndPhase> {
    running
        .log
        .calls()
        .into_iter()
        .filter_map(|call| match call {
            AppCall::SessionEnd(phase) => Some(phase),
            _ => None,
        })
        .collect()
}

#[wasm_bindgen_test]
async fn web_pagehide_reports_the_session_ending() {
    let (_probe, running, _window) = page().await;

    fire_window("pagehide", false);
    assert_eq!(phases(&running), [SessionEndPhase::Ending]);
    // A page the browser cached comes back: the ending is undone. A first
    // load raises `pageshow` too, and says nothing.
    fire_window("pageshow", false);
    assert_eq!(phases(&running).len(), 1, "a first load ends nothing");
    fire_window("pageshow", true);
    assert_eq!(
        phases(&running),
        [SessionEndPhase::Ending, SessionEndPhase::Cancelled]
    );
    // And it can be hidden again.
    fire_window("pagehide", false);
    assert_eq!(phases(&running).len(), 3);

    running.quit();
    settle().await;
    assert_eq!(
        window_listeners("pagehide"),
        0,
        "quit removes the listeners"
    );
    assert_eq!(window_listeners("pageshow"), 0);
}

/// The handler asks the page to quit from inside a session end: the quit
/// waits for the owner's turn, so the phase that follows is still heard, and
/// the handler hears the quit once.
#[wasm_bindgen_test]
async fn web_session_end_handler_reenters_the_platform() {
    let (_probe, running, _window) = page().await;
    let proxy = running.owner.borrow().as_ref().expect("owner").proxy();
    let asked = Cell::new(false);
    running.log.react(move |call, _| {
        if matches!(call, AppCall::SessionEnd(_)) && !asked.replace(true) {
            proxy.request_quit().expect("quit");
        }
    });

    fire_window("pagehide", false);
    fire_window("pageshow", true);
    assert_eq!(
        phases(&running),
        [SessionEndPhase::Ending, SessionEndPhase::Cancelled]
    );
    settle().await;
    assert_eq!(running.log.count(AppCall::Quit), 1, "the quit, once");
}

#[wasm_bindgen_test]
async fn web_fullscreenchange_republishes_the_window_state() {
    let (_probe, running, window) = page().await;
    let (seen, log) = recorder();
    window.handler.react_to_state_change(move || {
        log.borrow_mut().push(());
    });
    let before = window.state();
    assert_eq!(before.mode, WindowMode::Normal);
    // Another element going fullscreen is not this window going fullscreen.
    set_foreign_fullscreen();
    fire_document("fullscreenchange");
    assert_eq!(window.state().mode, WindowMode::Normal);
    assert!(seen.borrow_mut().is_empty());

    set_fullscreen(true);
    fire_document("fullscreenchange");
    let entered = window.state();
    assert_eq!(entered.mode, WindowMode::Fullscreen);
    assert!(entered.revision > before.revision);
    assert_eq!(seen.borrow_mut().len(), 1);

    fire_document("fullscreenchange");
    assert_eq!(
        window.state().revision,
        entered.revision,
        "no change, no revision"
    );
    assert_eq!(seen.borrow_mut().len(), 1);

    set_fullscreen(false);
    fire_document("fullscreenchange");
    assert_eq!(window.state().mode, WindowMode::Normal);
    assert_eq!(seen.borrow_mut().len(), 2);

    // A container of the canvas going fullscreen takes the canvas with it.
    set_container_fullscreen();
    fire_document("fullscreenchange");
    assert_eq!(window.state().mode, WindowMode::Fullscreen);
    assert_eq!(seen.borrow_mut().len(), 3);
    running.quit();
    settle().await;
}

#[wasm_bindgen_test]
async fn web_context_loss_is_prevented_and_reported_as_surface_status() {
    let (_probe, running, window) = page().await;
    let (seen, log) = recorder();
    window.handler.react_to_surface_change(move |change| {
        log.borrow_mut().push(change);
    });

    assert!(
        fire_on_canvas("webglcontextlost"),
        "without preventDefault the browser never restores the context"
    );
    assert_eq!(*seen.borrow_mut(), [SurfaceChange::Release]);
    fire_on_canvas("webglcontextrestored");
    assert_eq!(
        *seen.borrow_mut(),
        [SurfaceChange::Release, SurfaceChange::Rebuild]
    );
    running.quit();
    settle().await;
}

#[wasm_bindgen_test]
async fn web_page_events_leave_with_the_window() {
    install_probe("none");
    let _probe = Probe;
    watch_page();
    let running = Running::start();
    settle().await;
    let baseline = document_listeners();
    let window = open(&running);
    assert!(
        document_listeners() > baseline,
        "the window listens on the page"
    );

    let executions = record_executions(&window);
    let (surfaces, surface_log) = recorder();
    window.handler.react_to_surface_change(move |change| {
        surface_log.borrow_mut().push(change);
    });

    // The window hears both while it is open.
    fire_document("freeze");
    assert!(fire_on_canvas("webglcontextlost"));
    assert_eq!(executions.borrow_mut().len(), 1);
    assert_eq!(surfaces.borrow_mut().len(), 1);
    let target = window.surface_target();
    assert!(
        target.window_handle().is_ok() && target.display_handle().is_ok(),
        "an open window's target answers both handles"
    );

    window
        .admit_and_apply(flui_platform::WindowCommand::Close)
        .expect("a page retires its canvas");
    // A retired window has no surface to make: its target refuses the display
    // handle where it refuses the window handle.
    assert!(
        matches!(
            target.window_handle(),
            Err(raw_window_handle::HandleError::Unavailable)
        ),
        "a retired window's target still answers a window handle"
    );
    assert!(
        matches!(
            target.display_handle(),
            Err(raw_window_handle::HandleError::Unavailable)
        ),
        "a retired window's target still answers a display handle"
    );
    assert_eq!(
        document_listeners(),
        baseline,
        "the window's freeze, resume and fullscreenchange listeners are gone"
    );
    fire_document("freeze");
    assert!(
        !fire_on_canvas("webglcontextlost"),
        "a closed window no longer takes the context loss"
    );
    fire_document("resume");
    assert_eq!(executions.borrow_mut().len(), 1, "nothing after close");
    assert_eq!(surfaces.borrow_mut().len(), 1, "nothing after close");
    running.quit();
    settle().await;
}

#[wasm_bindgen_test]
async fn web_window_reports_what_a_page_can_do() {
    let (_probe, running, window) = page().await;
    let mut expected = WindowCapabilities::NONE.into_parts();
    // An estimate from the visual viewport: the page has no
    // `navigator.virtualKeyboard`.
    expected.reports_keyboard_inset = flui_platform::WindowCapability::Emulated;
    expected.sets_title = flui_platform::WindowCapability::Native;
    expected.enters_fullscreen = flui_platform::WindowCapability::Native;
    expected.closes = flui_platform::WindowCapability::Emulated;
    // A CSS `url(…)` cursor and the page's pointer lock; a page has no
    // confinement, level, resize steps or proportion (`NONE`'s absence).
    expected.cursor_image = flui_platform::Availability::Native;
    expected.locks_cursor = flui_platform::WindowCapability::Native;
    // The page has no `navigator.wakeLock` and no `screen.orientation`.
    let not_here = flui_platform::WindowCapability::Absent(
        flui_platform::CapabilityAbsence::NOT_ON_THIS_DEVICE,
    );
    expected.keeps_screen_on = not_here;
    expected.turns_screen = not_here;
    expected.locks_orientation = not_here;
    expected.native_views = flui_platform::WindowCapability::Native;
    let expected = expected.into_capabilities();
    assert_eq!(window.state().capabilities, expected);
    assert_eq!(
        running
            .owner
            .borrow()
            .as_ref()
            .expect("owner")
            .window_capabilities(),
        expected,
        "known before a window opens"
    );
    running.quit();
    settle().await;
}

/// The fake page with a soft keyboard, `navigator.virtualKeyboard` among it
/// when `virtual_keyboard` is set, and the window opened on it.
async fn keyboard_page(virtual_keyboard: bool) -> (Probe, Running, PageWindow) {
    install_probe("none");
    let probe = Probe;
    watch_page();
    install_keyboard(virtual_keyboard);
    let running = Running::start();
    settle().await;
    let window = open(&running);
    (probe, running, window)
}

#[wasm_bindgen_test]
async fn web_window_reads_the_keyboard_from_the_visual_viewport() {
    let (_probe, running, window) = keyboard_page(false).await;
    let keyboard = || window.state().insets.keyboard();
    assert_eq!(keyboard(), flui_platform::SoftKeyboard::HIDDEN);
    // A page zoomed in by a pinch has a smaller visual viewport and no
    // keyboard.
    set_visual_viewport(70.0, 2.0);
    assert_eq!(keyboard(), flui_platform::SoftKeyboard::HIDDEN);
    // A keyboard that shrinks the visual viewport takes the layout viewport
    // below it.
    set_visual_viewport(70.0, 1.0);
    assert_eq!(keyboard().target().bottom, 80.0);
    assert_eq!(keyboard().motion(), None, "a browser names no motion");
    // An ancestor scrolls the canvas further under the keyboard, and back.
    scroll_canvas_to(40.0);
    assert_eq!(keyboard().target().bottom, 120.0);
    scroll_canvas_to(0.0);
    assert_eq!(keyboard().target().bottom, 80.0);
    // Drawn at half its size, the canvas ends 5 of its on-screen pixels into
    // the keyboard, which are 10 of the window's.
    scale_canvas(0.5);
    assert_eq!(keyboard().target().bottom, 10.0);
    scale_canvas(1.0);
    set_visual_viewport(150.0, 1.0);
    assert_eq!(keyboard(), flui_platform::SoftKeyboard::HIDDEN);
    remove_keyboard();
    running.quit();
    settle().await;
}

#[wasm_bindgen_test]
async fn web_window_has_the_virtual_keyboard_overlay_its_page() {
    let (_probe, running, window) = keyboard_page(true).await;
    assert!(
        keyboard_overlays_content(),
        "the window asks for the keyboard's rectangle"
    );
    assert_eq!(
        window.state().capabilities.reports_keyboard_inset(),
        flui_platform::WindowCapability::Native
    );
    let keyboard = || window.state().insets.keyboard();
    move_virtual_keyboard(100.0);
    assert_eq!(keyboard().target().bottom, 50.0);
    // The rectangle wins over the visual viewport, which an overlaying
    // keyboard leaves whole.
    set_visual_viewport(70.0, 1.0);
    assert_eq!(keyboard().target().bottom, 50.0);
    // A rectangle that ends above the layout viewport's bottom floats: it
    // covers no edge, and its frame goes out in the window's logical pixels
    // however large the canvas is drawn.
    let floating =
        |x: f64, y: f64, width: f64, height: f64| flui_platform::KeyboardPlacement::Floating {
            frame: flui_foundation::geometry::Rect::from_xywh(x, y, width, height),
        };
    place_virtual_keyboard(40.0, 10.0, 100.0, 30.0);
    assert_eq!(keyboard().placement(), floating(40.0, 10.0, 100.0, 30.0));
    assert_eq!(
        keyboard().target(),
        flui_foundation::geometry::EdgeInsets::ZERO
    );
    scale_canvas(0.5);
    assert_eq!(keyboard().placement(), floating(80.0, 20.0, 200.0, 60.0));
    scale_canvas(1.0);
    move_virtual_keyboard(150.0);
    assert_eq!(keyboard(), flui_platform::SoftKeyboard::HIDDEN);
    // The page gets its own setting back once the window goes.
    window
        .admit_and_apply(flui_platform::WindowCommand::Close)
        .expect("a page retires its canvas");
    assert!(
        !keyboard_overlays_content(),
        "the page's setting is restored"
    );
    remove_keyboard();
    running.quit();
    settle().await;
}

/// A page keeps its screen on by one wake lock, asked for once however often
/// the window is told, and lets it go at the window's word or with the window;
/// a lock the browser gives after that is let go as it comes.
#[wasm_bindgen_test]
async fn web_window_keeps_its_screen_on_by_a_wake_lock() {
    install_probe("none");
    let _probe = Probe;
    watch_page();
    install_wake_locks();
    let running = Running::start();
    settle().await;
    let window = open(&running);
    assert_eq!(
        window.state().capabilities.keeps_screen_on(),
        flui_platform::WindowCapability::Native
    );
    let keep = |on| {
        window
            .admit_and_apply(flui_platform::WindowCommand::KeepScreenOn(on))
            .expect("the page has wake locks");
    };

    keep(true);
    keep(true);
    assert_eq!(give_wake_locks(), 1, "asked for once");
    settle().await;
    assert_eq!(wake_locks_held(), 1);
    keep(false);
    assert_eq!(wake_locks_held(), 0);

    keep(true);
    keep(false);
    assert_eq!(give_wake_locks(), 1);
    settle().await;
    assert_eq!(wake_locks_held(), 0, "nobody wants it any more");

    keep(true);
    assert_eq!(give_wake_locks(), 1);
    settle().await;
    window
        .admit_and_apply(flui_platform::WindowCommand::Close)
        .expect("a page retires its canvas");
    assert_eq!(wake_locks_held(), 0, "the window took its lock along");
    remove_wake_locks();
    running.quit();
    settle().await;
}

/// With no canvas of its own on the page, the window puts one root in the
/// body holding the canvas, the text-input host and the semantics host, in
/// that order, and takes the root out when it closes; on the page's own
/// canvas it puts the two hosts after the canvas and takes only them out.
#[wasm_bindgen_test]
async fn web_window_keeps_its_canvas_and_hosts_in_order_and_takes_them_out() {
    let (probe, running, window) = page().await;
    assert_eq!(
        page_tree(),
        r#"{"body":["flui-view"],"root":["canvas","flui-text-input","flui-semantics"],"rootInPage":true}"#
    );
    window
        .admit_and_apply(flui_platform::WindowCommand::Close)
        .expect("a page retires its canvas");
    assert_eq!(
        page_tree(),
        r#"{"body":[],"root":["canvas","flui-text-input","flui-semantics"],"rootInPage":false}"#
    );
    running.quit();
    settle().await;
    drop(probe);

    install_probe("none");
    let _probe = Probe;
    watch_page();
    super::display::put_canvas_in_page(None, None, 0);
    let running = Running::start();
    settle().await;
    let window = open(&running);
    assert_eq!(
        page_tree(),
        r#"{"body":["canvas","flui-text-input","flui-semantics"],"root":null,"rootInPage":false}"#
    );
    window
        .admit_and_apply(flui_platform::WindowCommand::Close)
        .expect("a page retires its canvas");
    assert_eq!(
        page_tree(),
        r#"{"body":["canvas"],"root":null,"rootInPage":false}"#
    );
    running.quit();
    settle().await;
}

/// The safe area is the part of each band `env(safe-area-inset-*)` names
/// unsafe that the canvas lies under, in the window's logical pixels.
#[wasm_bindgen_test]
async fn web_window_reads_the_safe_area_from_the_viewport() {
    use flui_foundation::geometry::EdgeInsets;

    // The keyboard page lays the viewport out the size of the canvas.
    let (_probe, running, window) = keyboard_page(false).await;
    let safe_area = || window.state().insets.safe_area();
    assert_eq!(safe_area(), EdgeInsets::ZERO, "a page that covers no notch");
    set_safe_area(47.0, 0.0, 34.0, 0.0);
    scroll_canvas_to(0.0);
    assert_eq!(safe_area(), EdgeInsets::new(47.0, 0.0, 34.0, 0.0));
    // Scrolled 40 down, the canvas is under 7 of the top band and its last
    // 40 pixels are below the viewport, which the bottom band adds to.
    scroll_canvas_to(40.0);
    assert_eq!(safe_area(), EdgeInsets::new(7.0, 0.0, 74.0, 0.0));
    // Drawn at half its size from the top, the canvas is under 47 of its
    // on-screen pixels of the top band, which are 94 of the window's, and
    // clear of the bottom one.
    scroll_canvas_to(0.0);
    scale_canvas(0.5);
    assert_eq!(safe_area(), EdgeInsets::new(94.0, 0.0, 0.0, 0.0));
    scale_canvas(1.0);
    // Turned half a circle, landscape left to landscape right: no size
    // changes and nothing scrolls, yet the side bands swap.
    set_safe_area(0.0, 47.0, 21.0, 0.0);
    scroll_canvas_to(0.0);
    assert_eq!(safe_area(), EdgeInsets::new(0.0, 47.0, 21.0, 0.0));
    set_safe_area(0.0, 0.0, 21.0, 47.0);
    fire_window("orientationchange", false);
    assert_eq!(
        safe_area(),
        EdgeInsets::new(0.0, 0.0, 21.0, 47.0),
        "the bands are read again on a turn of the screen"
    );
    set_safe_area(0.0, 0.0, 0.0, 0.0);
    scroll_canvas_to(0.0);
    assert_eq!(safe_area(), EdgeInsets::ZERO);
    remove_keyboard();
    running.quit();
    settle().await;
}
