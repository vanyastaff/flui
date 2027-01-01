//! What the page tells the window and what the window shows on the page: the
//! title, the canvas's box, focus, the page's own life, its history and its
//! address, the keys, the cursor and the samples behind a move. Each goes
//! through the browser's own DOM where a script can drive it, and by a
//! constructed event where only the browser raises it (`freeze`, `pagehide`,
//! a lost WebGL context).

use std::rc::Rc;

use flui_native::testing::app::{AppCall, AppLog, run_keeping_owner};
use flui_native::{HostWindow, OwnerPlatform, Platform as _, WebPlatform};
use flui_platform::input::keyboard::{Code, Key, KeyPress, KeyState, Modifiers};
use flui_platform::input::pointer::{PointerButton, PointerEvent, PointerMove};
use flui_platform::{
    Cursor, CursorIcon, CursorImage, InputLatency, Launch, OpenTarget, OpenedItems, PlatformInput,
    SessionEndPhase, SurfaceChange, SystemNavigationState, WindowCommand, WindowExecutionState,
    WindowOptions,
};
use flui_testing::window_commands::AdmitAndApply as _;
use flui_testing::window_handler::{HandlerCall, RecordingWindowHandler};
use wasm_bindgen::prelude::*;
use wasm_bindgen_test::wasm_bindgen_test;

use super::{HostedCanvas, focus_canvas, fresh_canvas, page_canvas, two_frames_drawn, until, wait};

#[wasm_bindgen(inline_js = r#"
function canvas() { return document.getElementById('flui-canvas'); }
export function documentTitle() { return document.title; }
export function resizePageCanvas(width, height) {
    canvas().style.width = `${width}px`;
    canvas().style.height = `${height}px`;
}
// Focus a control of the page's own beside the canvas, then take it out.
export function focusElsewhere() {
    const button = document.createElement('button');
    document.body.append(button);
    button.focus();
    const moved = document.activeElement === button;
    button.remove();
    return moved;
}
export function fireOnDocument(name) { document.dispatchEvent(new Event(name)); }
export function firePageTransition(name, persisted) {
    window.dispatchEvent(new PageTransitionEvent(name, { persisted }));
}
// Whether a listener cancelled the event, as the browser reads it to decide
// on restoring a context.
export function fireOnCanvas(name) {
    const event = new Event(name, { cancelable: true });
    canvas().dispatchEvent(event);
    return event.defaultPrevented;
}
export function pageAddress() { return location.href; }
export function pagePath() { return location.pathname; }
export function goBack() { history.back(); }
// The entry the test page was loaded with, put back at its own address.
export function restoreAddress(address) { history.replaceState(null, '', address); }
export function cursorShown() { return getComputedStyle(canvas()).cursor; }
// The sides of the image a cursor's `url("…")` holds, once the browser has decoded it.
export async function cursorImageSides(cursor) {
    const image = new Image();
    image.src = cursor.match(/^url\("([^"]*)"\)/)[1];
    await image.decode();
    return `${image.naturalWidth}x${image.naturalHeight}`;
}
// Whether the browser would ask its user, as the page is told that it goes.
export function asksBeforeItGoes() {
    const leaving = new Event('beforeunload', { cancelable: true });
    window.dispatchEvent(leaving);
    return leaving.defaultPrevented;
}
export function keyWith(type, key, code, shift, repeat) {
    canvas().dispatchEvent(new KeyboardEvent(type, {
        bubbles: true, cancelable: true, key, code, shiftKey: shift, repeat,
    }));
}
// A key without Shift; `meta` says whether Command is held once it changed.
export function keyUnder(type, key, code, meta) {
    canvas().dispatchEvent(new KeyboardEvent(type, { bubbles: true, cancelable: true, key, code, metaKey: meta }));
}
// Say the page runs on the system of `platform`; an empty one takes that back.
export function pretendPlatform(platform) {
    delete navigator.userAgentData;
    if (platform) {
        Object.defineProperty(navigator, 'userAgentData', { value: { platform }, configurable: true });
    }
}
// Each event of the application's start, a refusal taken over.
let starts = [];
export function hearStarts() {
    starts = [];
    for (const name of ['flui-first-frame', 'flui-start-failed']) {
        addEventListener(name, (event) => {
            event.preventDefault();
            starts.push([name, event.detail?.reason, event.defaultPrevented && 'taken'].filter(Boolean).join(':'));
        });
    }
}
export function startsHeard() { return starts.join(' '); }
export function hasRawUpdates() { return 'onpointerrawupdate' in window; }
// One mouse move to (30, 10) by way of (10, 10) and (20, 10), which the
// browser held back for the frame.
export function moveThrough(type) {
    const sample = x => new PointerEvent(type, {
        bubbles: true, cancelable: true, pointerId: 1, pointerType: 'mouse', isPrimary: true,
        clientX: x, clientY: 10,
    });
    const move = new PointerEvent(type, {
        bubbles: true, cancelable: true, pointerId: 1, pointerType: 'mouse', isPrimary: true,
        clientX: 30, clientY: 10,
    });
    // `coalescedEvents` of the constructor is not in every browser.
    Object.defineProperty(move, 'getCoalescedEvents', { value: () => [sample(10), sample(20), sample(30)] });
    canvas().dispatchEvent(move);
}
// A mouse event at (20, 10) of the button 0, with Control held or not.
export function primaryWith(type, buttons, ctrlKey) {
    const over = canvas().getBoundingClientRect();
    canvas().dispatchEvent(new PointerEvent(type, {
        bubbles: true, cancelable: true, pointerId: 1, pointerType: 'mouse', isPrimary: true,
        button: type === 'pointermove' ? -1 : 0, buttons, ctrlKey,
        clientX: over.left + 20, clientY: over.top + 10,
    }));
}
"#)]
extern "C" {
    #[wasm_bindgen(js_name = documentTitle)]
    fn document_title() -> String;
    #[wasm_bindgen(js_name = resizePageCanvas)]
    fn resize_page_canvas(width: u32, height: u32);
    #[wasm_bindgen(js_name = focusElsewhere)]
    fn focus_elsewhere() -> bool;
    #[wasm_bindgen(js_name = fireOnDocument)]
    fn fire_on_document(name: &str);
    #[wasm_bindgen(js_name = firePageTransition)]
    fn fire_page_transition(name: &str, persisted: bool);
    #[wasm_bindgen(js_name = fireOnCanvas)]
    fn fire_on_canvas(name: &str) -> bool;
    #[wasm_bindgen(js_name = pageAddress)]
    fn page_address() -> String;
    #[wasm_bindgen(js_name = pagePath)]
    fn page_path() -> String;
    #[wasm_bindgen(js_name = goBack)]
    fn go_back();
    #[wasm_bindgen(js_name = restoreAddress)]
    fn restore_address(address: &str);
    #[wasm_bindgen(js_name = cursorShown)]
    fn cursor_shown() -> String;
    #[wasm_bindgen(js_name = cursorImageSides, catch)]
    async fn cursor_image_sides(cursor: &str) -> Result<JsValue, JsValue>;
    #[wasm_bindgen(js_name = keyWith)]
    fn key_with(kind: &str, key: &str, code: &str, shift: bool, repeat: bool);
    #[wasm_bindgen(js_name = keyUnder)]
    fn key_under(kind: &str, key: &str, code: &str, meta: bool);
    #[wasm_bindgen(js_name = primaryWith)]
    fn primary_with(kind: &str, buttons: u16, control: bool);
    #[wasm_bindgen(js_name = pretendPlatform)]
    fn pretend_platform(platform: &str);
    #[wasm_bindgen(js_name = hearStarts)]
    fn hear_starts();
    #[wasm_bindgen(js_name = startsHeard)]
    fn starts_heard() -> String;
    #[wasm_bindgen(js_name = hasRawUpdates)]
    fn has_raw_updates() -> bool;
    #[wasm_bindgen(js_name = asksBeforeItGoes)]
    fn asks_before_it_goes() -> bool;
    #[wasm_bindgen(js_name = moveThrough)]
    fn move_through(kind: &str);
}

/// The platform running with a log of what it tells the application, quit
/// when dropped.
struct RunningPage {
    log: Rc<AppLog>,
    owner: OwnerPlatform,
}

impl RunningPage {
    fn start() -> Self {
        let log = AppLog::new();
        let platform = WebPlatform::try_new().expect("a browser platform");
        let owner = run_keeping_owner(Box::new(platform), &log);
        Self { log, owner }
    }
}

impl Drop for RunningPage {
    fn drop(&mut self) {
        self.owner.quit();
    }
}

/// The browser asks before the page goes while the window holds unsaved work, and only then: a page that
/// listens all the time may be kept out of the back/forward cache.
#[wasm_bindgen_test]
fn the_page_asks_before_it_goes_while_it_holds_work() {
    let canvas = HostedCanvas::open();
    assert!(!asks_before_it_goes());
    canvas.window.mark_unsaved_work(true);
    canvas.window.mark_unsaved_work(true);
    assert!(asks_before_it_goes());
    canvas.window.mark_unsaved_work(false);
    assert!(!asks_before_it_goes());

    canvas.window.mark_unsaved_work(true);
    canvas
        .window
        .admit_and_apply(WindowCommand::Close)
        .expect("a page retires its canvas");
    assert!(
        !asks_before_it_goes(),
        "a window that is gone holds nothing"
    );
    canvas.window.mark_unsaved_work(true);
    assert!(!asks_before_it_goes());
}

/// The page's title is the window's, and the snapshot holds it.
#[wasm_bindgen_test]
fn the_page_takes_the_window_s_title() {
    let canvas = HostedCanvas::open();
    canvas
        .window
        .admit_and_apply(WindowCommand::SetTitle("Unsent notes".to_owned()))
        .expect("a page has a title");
    assert_eq!(document_title(), "Unsent notes");
    assert_eq!(canvas.window.state().title.as_deref(), Some("Unsent notes"));
}

/// The page lays its canvas out at another size, with no resize of the
/// browser's window: the window's extent follows it and its handler hears of
/// the change.
#[wasm_bindgen_test]
async fn a_canvas_the_page_lays_out_again_is_the_window_s_new_size() {
    let canvas = HostedCanvas::open_on(page_canvas);
    two_frames_drawn().await;
    let size = |window: &Rc<dyn HostWindow>| {
        let extent = window.state().content_size;
        (extent.width(), extent.height())
    };
    assert_eq!(
        size(&canvas.window),
        (300.0, 200.0),
        "as the page styled it"
    );
    canvas.handler.take_calls();
    resize_page_canvas(240, 120);
    two_frames_drawn().await;
    assert_eq!(size(&canvas.window), (240.0, 120.0));
    assert!(
        canvas.handler.count(&HandlerCall::StateChanged) >= 1,
        "{:?}",
        canvas.handler.calls()
    );
}

/// The window has the focus while its canvas has the page's, and loses it to
/// another control of the page.
#[wasm_bindgen_test]
fn the_window_has_the_focus_its_canvas_has_on_the_page() {
    let canvas = HostedCanvas::open();
    assert!(focus_canvas(), "the page focuses its canvas");
    assert!(canvas.window.state().focus.is_focused());
    assert!(focus_elsewhere(), "the page focuses its button");
    assert!(!canvas.window.state().focus.is_focused());
    assert_eq!(*canvas.active.borrow(), [true, false]);
}

/// A page the browser freezes is suspended until it resumes, and a WebGL
/// context the browser takes away releases the surface, is asked for again
/// (the loss is cancelled) and rebuilds the surface when it comes back.
#[wasm_bindgen_test]
fn a_frozen_page_is_suspended_and_a_lost_context_is_built_again() {
    let canvas = HostedCanvas::open();
    let execution = || canvas.window.state().execution;
    fire_on_document("freeze");
    assert_eq!(execution(), WindowExecutionState::Suspended);
    fire_on_document("resume");
    assert_eq!(execution(), WindowExecutionState::Running);

    canvas.handler.take_calls();
    assert!(
        fire_on_canvas("webglcontextlost"),
        "an uncancelled loss is never restored"
    );
    fire_on_canvas("webglcontextrestored");
    let changes: Vec<HandlerCall> = canvas
        .handler
        .take_calls()
        .into_iter()
        .filter(|call| matches!(call, HandlerCall::SurfaceChanged(_)))
        .collect();
    assert_eq!(
        changes,
        [
            HandlerCall::SurfaceChanged(SurfaceChange::Release),
            HandlerCall::SurfaceChanged(SurfaceChange::Rebuild)
        ]
    );
}

/// A page going away ends the session, and one the browser kept and shows
/// again takes the end back; a page shown for the first time takes back
/// nothing.
#[wasm_bindgen_test]
fn a_page_that_goes_ends_the_session_until_it_is_shown_again() {
    let page = RunningPage::start();
    let phases = || -> Vec<SessionEndPhase> {
        page.log
            .calls()
            .into_iter()
            .filter_map(|call| match call {
                AppCall::SessionEnd(phase) => Some(phase),
                _ => None,
            })
            .collect()
    };
    fire_page_transition("pageshow", false);
    assert!(phases().is_empty(), "a first load: {:?}", phases());
    fire_page_transition("pagehide", true);
    assert_eq!(phases(), [SessionEndPhase::Ending]);
    fire_page_transition("pageshow", true);
    assert_eq!(
        phases(),
        [SessionEndPhase::Ending, SessionEndPhase::Cancelled]
    );
}

/// The address the page was loaded from is the link the application launched
/// with.
#[wasm_bindgen_test]
fn the_page_s_address_is_the_link_the_application_opens() {
    let page = RunningPage::start();
    assert_eq!(
        page.log.opens(),
        [OpenedItems::bounded([page_address()], [], OpenTarget::Application, Launch::Cold).0]
    );
}

/// The browser's Back, through its own history, is asked of the window while
/// a route handles it, with the route's path in the address bar; once none
/// does, the entry the window added is gone.
#[wasm_bindgen_test]
async fn the_browser_s_back_is_asked_of_the_window_that_handles_it() {
    let loaded = page_address();
    let canvas = HostedCanvas::open();
    let navigation = canvas
        .window
        .system_navigation()
        .expect("the page has a history");
    let state = |handles_back: bool, location: &str| {
        SystemNavigationState::new(handles_back, Some(location.to_owned()))
    };
    navigation.set_state(&state(true, "/letters/3"));
    assert_eq!(page_path(), "/letters/3");
    let asked = || canvas.handler.count(&HandlerCall::BackRequested);
    go_back();
    assert!(until(|| asked() == 1).await, "the browser's Back is asked");

    // The route popped, and nothing handles Back any more.
    navigation.set_state(&state(false, "/letters"));
    until(|| page_path() == "/letters").await;
    // Time for a Back the entry's leaving would wrongly ask.
    wait(100).await;
    let path = page_path();
    restore_address(&loaded);
    assert_eq!(path, "/letters");
    assert_eq!(
        asked(),
        1,
        "leaving the window's own entry asks for no Back"
    );
}

/// A key carries what it means, which key it is, the modifiers held and
/// whether it repeats.
#[wasm_bindgen_test]
fn a_key_reaches_the_window_with_its_modifiers_and_its_repeat() {
    let canvas = HostedCanvas::open();
    assert!(focus_canvas());
    key_with("keydown", "K", "KeyK", true, false);
    key_with("keydown", "K", "KeyK", true, true);
    key_with("keyup", "K", "KeyK", true, false);
    let keys = canvas.keys.borrow();
    let states: Vec<KeyState> = keys.iter().map(|key| key.state).collect();
    assert_eq!(
        states,
        [
            KeyState::Down(KeyPress::First),
            KeyState::Down(KeyPress::AutoRepeat),
            KeyState::Up
        ]
    );
    for key in keys.iter() {
        assert_eq!(key.key, Key::character("K"));
        assert_eq!(key.code, Code::KeyK);
        assert!(key.modifiers.contains(Modifiers::SHIFT), "{key:?}");
    }
}

/// A browser on macOS tells the page nothing of a key let go while Command is
/// held (`NSApplication` keeps that `keyUp:`), so the key goes up with
/// Command: once, before it, and not where the keyboard left the canvas in
/// between. Elsewhere the browser tells every release, and the window says
/// what the browser did.
#[wasm_bindgen_test]
fn a_key_let_go_under_command_goes_up_with_it() {
    let released = |platform: &str, script: fn()| {
        pretend_platform(platform);
        let canvas = HostedCanvas::open();
        pretend_platform("");
        assert!(focus_canvas());
        script();
        let keys = canvas.keys.borrow();
        keys.iter()
            .filter(|key| key.state == KeyState::Up)
            .map(|key| (key.code, key.modifiers.contains(Modifiers::META)))
            .collect::<Vec<_>>()
    };
    let command_k = || {
        key_under("keydown", "Meta", "MetaLeft", true);
        key_under("keydown", "k", "KeyK", true);
        key_under("keyup", "Meta", "MetaLeft", false);
    };
    let both = [(Code::KeyK, false), (Code::MetaLeft, false)];
    assert_eq!(released("macOS", command_k), both);
    assert_eq!(released("Windows", command_k), [(Code::MetaLeft, false)]);
    assert_eq!(
        released("macOS", || {
            key_under("keydown", "k", "KeyK", false);
            key_under("keydown", "Meta", "MetaLeft", true);
            key_under("keyup", "Meta", "MetaLeft", false);
            key_under("keyup", "k", "KeyK", false);
        }),
        [(Code::KeyK, false), (Code::MetaLeft, false)],
        "a key held past Command is let go once"
    );
    assert_eq!(
        released("macOS", || {
            key_under("keydown", "k", "KeyK", false);
            key_under("keyup", "k", "KeyK", false);
            key_under("keydown", "Meta", "MetaLeft", true);
            key_under("keyup", "Meta", "MetaLeft", false);
        }),
        both,
        "a release the browser told is not told again"
    );
    assert_eq!(
        released("macOS", || {
            key_under("keydown", "Meta", "MetaLeft", true);
            key_under("keydown", "k", "KeyK", true);
            assert!(focus_elsewhere());
            assert!(focus_canvas());
            key_under("keyup", "Meta", "MetaLeft", false);
        }),
        [(Code::MetaLeft, false)],
        "the window lost the keyboard, and K with it"
    );
}

/// The canvas shows the cursor the window asks for: a system one by its
/// name, none, and an image the browser decodes, with its hotspot.
#[wasm_bindgen_test]
async fn the_canvas_shows_the_cursor_the_window_asks_for() {
    let canvas = HostedCanvas::open();
    let shown = |cursor: Cursor| {
        canvas.window.set_cursor(&cursor).expect("a page's cursor");
        cursor_shown()
    };
    assert_eq!(shown(CursorIcon::Text.into()), "text");
    assert_eq!(shown(Cursor::Hidden), "none");
    let image = CursorImage::try_new(3, 2, (1, 0), [255_u8; 24]).expect("six pixels");
    let value = shown(Cursor::Image(image));
    assert!(
        value.starts_with("url(\"data:image/png;base64,") && value.contains("1 0"),
        "{value}"
    );
    let sides = cursor_image_sides(&value)
        .await
        .expect("the browser decodes the cursor's image");
    assert_eq!(sides.as_string().as_deref(), Some("3x2"));
    assert_eq!(shown(CursorIcon::Default.into()), "default");
}

/// A move holds the samples the browser held back for the frame, oldest
/// first, and a window of low latency hears the browser's raw updates in
/// place of its frame-paced moves, where it has them.
#[wasm_bindgen_test]
fn a_move_holds_its_samples_and_low_latency_hears_raw_updates() {
    for (latency, heard, unheard) in [
        (InputLatency::Balanced, "pointermove", "pointerrawupdate"),
        (InputLatency::Low, "pointerrawupdate", "pointermove"),
    ] {
        // Only Chromium has raw updates; the others keep to `pointermove`.
        let (heard, unheard) = if has_raw_updates() {
            (heard, unheard)
        } else {
            ("pointermove", "pointerrawupdate")
        };
        fresh_canvas();
        let platform = WebPlatform::try_new().expect("a browser platform");
        let handler = RecordingWindowHandler::new();
        let window = platform
            .open_window(
                WindowOptions::default().input_latency(latency),
                handler.clone(),
            )
            .expect("the page's canvas opens");
        move_through(unheard);
        move_through(heard);
        let moves: Vec<PointerMove> = handler
            .inputs()
            .into_iter()
            .filter_map(|input| match input {
                PlatformInput::Pointer(PointerEvent::Move(event)) => Some(event),
                _ => None,
            })
            .collect();
        window.close_for_cleanup();
        let [event] = moves.as_slice() else {
            panic!("{latency:?}: {heard} alone moves the pointer: {moves:?}");
        };
        let x = |sample: &flui_platform::input::pointer::PointerSample| sample.position.get().x;
        let past: Vec<f64> = event.coalesced().iter().map(x).collect();
        let step = |from: usize| past[from + 1] - past[from];
        assert_eq!(
            past.len(),
            2,
            "{latency:?}: the two samples before the last"
        );
        assert_eq!(step(0), 10.0, "{latency:?}: {past:?}");
        assert_eq!(x(event.current()) - past[1], 10.0, "{latency:?}: {past:?}");
    }
}

/// A browser on macOS reports a click with Control held as the button 0, and
/// raises the context menu for it: the page hears the secondary button from
/// its press to its release, whenever Control is let go. Elsewhere it is a
/// primary press with Control held.
#[wasm_bindgen_test]
fn a_control_click_on_a_mac_is_a_secondary_click() {
    let heard = |platform: &str| {
        pretend_platform(platform);
        fresh_canvas();
        let page = WebPlatform::try_new().expect("a browser platform");
        let handler = RecordingWindowHandler::new();
        let window = page
            .open_window(WindowOptions::default(), handler.clone())
            .expect("the page's canvas opens");
        pretend_platform("");
        primary_with("pointerdown", 1, true);
        primary_with("pointermove", 1, false);
        primary_with("pointerup", 0, false);
        window.close_for_cleanup();
        let mut held = Vec::new();
        for input in handler.inputs() {
            match input {
                PlatformInput::Pointer(PointerEvent::Down(press)) => held.push(press.button()),
                PlatformInput::Pointer(PointerEvent::Move(moved)) => {
                    let buttons = moved.buttons;
                    held.extend(
                        [PointerButton::PRIMARY, PointerButton::SECONDARY]
                            .into_iter()
                            .filter(|button| buttons.contains(*button)),
                    );
                }
                PlatformInput::Pointer(PointerEvent::Up(release)) => held.push(release.button()),
                _ => {}
            }
        }
        held
    };
    assert_eq!(heard("macOS"), [PointerButton::SECONDARY; 3]);
    assert_eq!(heard("Windows"), [PointerButton::PRIMARY; 3]);
}

/// A page's script hears that the application has drawn or cannot draw, once
/// the caller is done, and may take the refusal over.
#[wasm_bindgen_test]
async fn a_page_hears_how_the_start_went() {
    use flui_native::page_start::{PageStart, announce};

    hear_starts();
    announce(PageStart::FirstFrame);
    announce(PageStart::NoGraphics);
    announce(PageStart::Ended);
    assert_eq!(starts_heard(), "", "nothing runs inside the caller");
    wait(0).await;
    assert_eq!(
        starts_heard(),
        "flui-first-frame flui-start-failed:browser:taken flui-start-failed:crash:taken"
    );
}
