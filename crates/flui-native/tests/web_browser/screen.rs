//! What the page asks of the screen (ADR-0567): fullscreen, answered later than
//! it was asked, and the way up of the screen, which a page in a tab is refused.
//! A browser grants neither without the user's own click, so the page's two
//! requests are stand-ins the test answers, over the browser's own document,
//! events and promises.

use std::rc::Rc;

use flui_native::HostWindow;
use flui_platform::{ScreenOrientation, WindowCapability, WindowCommand, WindowMode};
use flui_testing::window_commands::AdmitAndApply as _;
use wasm_bindgen::prelude::*;
use wasm_bindgen_test::wasm_bindgen_test;

use super::{HostedCanvas, until, wait};

#[wasm_bindgen(inline_js = r#"
let requests = [];
let shown = null;
let left = 0;
let locks = [];
let refusal = null;
const elementRequest = Element.prototype.requestFullscreen;
const kinds = {
    fullscreenElement: { get: () => shown, configurable: true },
    exitFullscreen: { value: () => { left += 1; return Promise.resolve(); }, configurable: true },
};
export function standInForTheScreen() {
    [requests, shown, left, locks, refusal] = [[], null, 0, [], null];
    Element.prototype.requestFullscreen = function () {
        return new Promise((grant, refuse) => requests.push({ element: this, grant, refuse }));
    };
    for (const [name, kind] of Object.entries(kinds)) Object.defineProperty(document, name, kind);
    Object.defineProperty(screen.orientation, 'lock', { configurable: true, value: async way => {
        locks.push(way);
        if (refusal) throw new DOMException('as the test says', refusal);
    } });
    Object.defineProperty(screen.orientation, 'unlock', { configurable: true, value: () => { locks.push('unlock'); } });
}
export function giveTheScreenBack() {
    Element.prototype.requestFullscreen = elementRequest;
    for (const name of Object.keys(kinds)) delete document[name];
    delete screen.orientation.lock;
    delete screen.orientation.unlock;
}
export function refuseLocks(name) { refusal = name; }
// The browser answers the oldest request: its element is fullscreen, or it is not.
export function answerFullscreen(granted) {
    const { element, grant, refuse } = requests.shift();
    if (granted) shown = element;
    document.dispatchEvent(new Event(granted ? 'fullscreenchange' : 'fullscreenerror'));
    if (granted) grant(); else refuse(new TypeError('as the test says'));
}
// The browser is out of fullscreen: the exit asked for, or the user's own.
export function outOfFullscreen() {
    shown = null;
    document.dispatchEvent(new Event('fullscreenchange'));
}
export function timesLeft() { return left; }
export function takeLocks() { return locks.splice(0).join(' '); }
export function standsAs() { return screen.orientation.type; }
"#)]
extern "C" {
    #[wasm_bindgen(js_name = standInForTheScreen)]
    fn stand_in_for_the_screen();
    #[wasm_bindgen(js_name = giveTheScreenBack)]
    fn give_the_screen_back();
    #[wasm_bindgen(js_name = refuseLocks)]
    fn refuse_locks(name: &str);
    #[wasm_bindgen(js_name = answerFullscreen)]
    fn answer_fullscreen(granted: bool);
    #[wasm_bindgen(js_name = outOfFullscreen)]
    fn out_of_fullscreen();
    #[wasm_bindgen(js_name = timesLeft)]
    fn times_left() -> u32;
    #[wasm_bindgen(js_name = takeLocks)]
    fn take_locks() -> String;
    #[wasm_bindgen(js_name = standsAs)]
    fn stands_as() -> String;
}

/// The page's screen while a test stands in for it.
struct Screen;

impl Screen {
    fn stood_in() -> Self {
        stand_in_for_the_screen();
        Self
    }
}

impl Drop for Screen {
    fn drop(&mut self) {
        give_the_screen_back();
    }
}

fn set_mode(window: &Rc<dyn HostWindow>, mode: WindowMode) {
    window
        .admit_and_apply(WindowCommand::SetMode(mode))
        .expect("a page takes the mode");
}

fn hold(window: &Rc<dyn HostWindow>, orientation: Option<ScreenOrientation>) {
    window
        .admit_and_apply(WindowCommand::HoldOrientation(orientation))
        .expect("a page holds the screen");
}

fn turns(window: &Rc<dyn HostWindow>) -> bool {
    window.state().capabilities.turns_screen() == WindowCapability::Native
}

/// A page that asked for fullscreen and no longer wants it as the browser
/// answers leaves it; one that still does stays, and a refusal leaves nothing
/// owed.
#[wasm_bindgen_test]
async fn a_page_that_arrives_in_fullscreen_unwanted_leaves_it() {
    let _screen = Screen::stood_in();
    let canvas = HostedCanvas::open();
    let mode = || canvas.window.state().mode;

    set_mode(&canvas.window, WindowMode::Fullscreen);
    assert_eq!(mode(), WindowMode::Normal, "the browser has not answered");
    set_mode(&canvas.window, WindowMode::Normal);
    answer_fullscreen(true);
    assert!(
        until(|| times_left() == 1).await,
        "the page leaves as it arrives"
    );
    out_of_fullscreen();

    set_mode(&canvas.window, WindowMode::Fullscreen);
    set_mode(&canvas.window, WindowMode::Normal);
    answer_fullscreen(false);
    set_mode(&canvas.window, WindowMode::Fullscreen);
    answer_fullscreen(true);
    wait(0).await;
    assert_eq!(mode(), WindowMode::Fullscreen);
    assert_eq!(times_left(), 1, "wanted, so it stays");

    // The answer to an exit comes between a request and its own answer.
    set_mode(&canvas.window, WindowMode::Normal);
    assert_eq!(times_left(), 2);
    set_mode(&canvas.window, WindowMode::Fullscreen);
    out_of_fullscreen();
    set_mode(&canvas.window, WindowMode::Normal);
    answer_fullscreen(true);
    assert!(until(|| times_left() == 3).await, "nobody wants it");
}

/// A window that closes takes its canvas off the whole screen, and a request it
/// had on its way with it.
#[wasm_bindgen_test]
async fn a_closed_window_leaves_no_page_fullscreen() {
    let _screen = Screen::stood_in();
    for granted_first in [true, false] {
        let before = times_left();
        let canvas = HostedCanvas::open();
        set_mode(&canvas.window, WindowMode::Fullscreen);
        if granted_first {
            answer_fullscreen(true);
            wait(0).await;
        }
        drop(canvas);
        if !granted_first {
            answer_fullscreen(true);
        }
        assert!(
            until(|| times_left() == before + 1).await,
            "granted first: {granted_first}"
        );
        out_of_fullscreen();
    }
}

/// A page in a tab is refused the orientation it asks for, and is asked for
/// again as it enters fullscreen; let go, the screen turns freely, and nothing
/// is asked on the way in.
#[wasm_bindgen_test]
async fn the_orientation_held_is_asked_for_again_in_fullscreen() {
    let _screen = Screen::stood_in();
    let canvas = HostedCanvas::open();
    assert!(turns(&canvas.window));
    refuse_locks("SecurityError");
    hold(&canvas.window, Some(ScreenOrientation::Landscape));
    assert_eq!(take_locks(), "landscape");
    wait(0).await;
    assert!(
        turns(&canvas.window),
        "a tab's refusal says nothing of the device"
    );

    set_mode(&canvas.window, WindowMode::Fullscreen);
    answer_fullscreen(true);
    assert_eq!(take_locks(), "landscape");

    hold(&canvas.window, Some(ScreenOrientation::Current));
    assert_eq!(take_locks(), stands_as(), "as the screen stands");
    hold(&canvas.window, None);
    assert_eq!(take_locks(), "unlock");
    out_of_fullscreen();
    set_mode(&canvas.window, WindowMode::Fullscreen);
    answer_fullscreen(true);
    assert_eq!(take_locks(), "", "nothing is held");
}

/// A browser that turns no screen says so once it is asked, and the window
/// publishes that it can neither turn nor hold it.
#[wasm_bindgen_test]
async fn a_device_that_turns_no_screen_is_told_by_the_browser_s_answer() {
    let _screen = Screen::stood_in();
    let canvas = HostedCanvas::open();
    refuse_locks("NotSupportedError");
    hold(&canvas.window, Some(ScreenOrientation::Portrait));
    let native = || {
        let capabilities = canvas.window.state().capabilities;
        (
            capabilities.turns_screen() == WindowCapability::Native,
            capabilities.locks_orientation() == WindowCapability::Native,
        )
    };
    assert!(until(|| native() == (false, false)).await, "{:?}", native());
}

/// A window that closes lets go of the screen it held.
#[wasm_bindgen_test]
fn a_closed_window_lets_the_screen_turn() {
    let _screen = Screen::stood_in();
    let canvas = HostedCanvas::open();
    hold(&canvas.window, Some(ScreenOrientation::Portrait));
    assert_eq!(take_locks(), "portrait");
    drop(canvas);
    assert_eq!(take_locks(), "unlock");
}
