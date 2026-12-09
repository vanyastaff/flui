//! `WebWindow::system_navigation` keeps a single sentinel entry in
//! `window.history` while `handles_back` holds, intercepts browser `popstate`
//! through its Back handler, and retreats off the sentinel when the app returns
//! to the root route (`handles_back == false`).

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use flui_native::WindowOpen;
use flui_platform::{PlatformSystemNavigation, SystemNavigationState, WindowOptions};
use flui_testing::window_handler::RecordingWindowHandler;
use wasm_bindgen::prelude::*;
use wasm_bindgen_test::wasm_bindgen_test;

use super::display::{Probe, Running, install_probe, settle};

#[wasm_bindgen(inline_js = r#"
let restoreHistory;
let stack = [];
let index = 0;
let popListeners = [];

function emitPopState() {
    const entry = stack[index];
    const event = new Event('popstate');
    Object.defineProperty(event, 'state', { value: entry ? entry.state : null });
    for (const listener of [...popListeners]) {
        listener(event);
    }
}

export function installHistoryProbe() {
    stack = [{ state: null, url: '/external' }, { state: null, url: '/' }];
    index = 1;
    popListeners = [];
    const prevAdd = globalThis.addEventListener;
    const prevRemove = globalThis.removeEventListener;
    const prevHistory = Object.getOwnPropertyDescriptor(globalThis, 'history');

    globalThis.addEventListener = (name, callback) => {
        if (name === 'popstate') popListeners.push(callback);
        if (prevAdd) prevAdd(name, callback);
    };
    globalThis.removeEventListener = (name, callback) => {
        if (name === 'popstate') {
            popListeners = popListeners.filter(fn => fn !== callback);
        }
        if (prevRemove) prevRemove(name, callback);
    };
    class ProbeHistory {
        get length() { return stack.length; }
        get state() { return stack[index]?.state ?? null; }
        pushState(state, _title, url) {
            stack = stack.slice(0, index + 1);
            stack.push({ state, url: url ?? stack[index]?.url ?? '/' });
            index = stack.length - 1;
        }
        replaceState(state, _title, url) {
            stack[index] = { state, url: url ?? stack[index]?.url ?? '/' };
        }
        back() {
            if (index > 0) {
                index -= 1;
                emitPopState();
            }
        }
    }
    globalThis.History = ProbeHistory;
    Object.defineProperty(globalThis, 'history', {
        value: new ProbeHistory(),
        configurable: true,
    });
    restoreHistory = () => {
        globalThis.addEventListener = prevAdd;
        globalThis.removeEventListener = prevRemove;
        if (prevHistory) Object.defineProperty(globalThis, 'history', prevHistory);
        else delete globalThis.history;
    };
}

export function clearHistoryProbe() {
    if (restoreHistory) {
        restoreHistory();
        restoreHistory = null;
    }
}

export function currentHistoryUrl() {
    return stack[index]?.url ?? '';
}

export function historyLength() {
    return stack.length;
}

export function historyIndex() {
    return index;
}

export function clickBrowserBack() {
    globalThis.history.back();
}
"#)]
extern "C" {
    #[wasm_bindgen(js_name = installHistoryProbe)]
    fn install_history_probe();
    #[wasm_bindgen(js_name = clearHistoryProbe)]
    fn clear_history_probe();
    #[wasm_bindgen(js_name = currentHistoryUrl)]
    fn current_history_url() -> String;
    #[wasm_bindgen(js_name = historyLength)]
    fn history_length() -> u32;
    #[wasm_bindgen(js_name = historyIndex)]
    fn history_index() -> u32;
    #[wasm_bindgen(js_name = clickBrowserBack)]
    fn click_browser_back();
}

struct HistoryProbe;

impl Drop for HistoryProbe {
    fn drop(&mut self) {
        clear_history_probe();
    }
}

#[wasm_bindgen_test]
async fn web_window_single_entry_history_intercepts_back_and_releases_at_root() {
    install_probe("none");
    let _probe = Probe;
    install_history_probe();
    let _history = HistoryProbe;

    let running = Running::start();
    settle().await;

    // The handler answers each system Back as the runtime does: with the state
    // the pop left, sent again even when unchanged.
    let handler = RecordingWindowHandler::new();
    let nav_slot: Rc<RefCell<Option<Rc<dyn PlatformSystemNavigation>>>> = Rc::default();
    let backs = Rc::new(Cell::new(0usize));
    {
        let nav_slot = Rc::clone(&nav_slot);
        let counted = Rc::clone(&backs);
        handler.react_to_back_request(move || {
            let count = counted.get() + 1;
            counted.set(count);
            let nav = nav_slot.borrow().clone().expect("navigation facet");
            if count == 1 {
                // Popped from `/note/2` to `/note/1`: still handles Back.
                nav.set_state(&SystemNavigationState::new(
                    true,
                    Some("/note/1".to_owned()),
                ));
            } else {
                // Popped from `/note/1` to `/`: back at root.
                nav.set_state(&SystemNavigationState::new(false, Some("/".to_owned())));
            }
        });
    }
    let window = {
        let owner = running.owner.borrow();
        match owner
            .as_ref()
            .expect("owner")
            .open_window(WindowOptions::default(), handler)
            .expect("window")
        {
            WindowOpen::Ready(window) => window,
            WindowOpen::Pending(_) => panic!("a Web window opens at once"),
        }
    };

    let system_nav = window
        .system_navigation()
        .expect("WebWindow exposes system_navigation");
    *nav_slot.borrow_mut() = Some(Rc::clone(&system_nav));

    // Initial root `/`: no sentinel pushed (`length` stays 2: `/external` + `/`).
    system_nav.set_state(&SystemNavigationState::new(false, Some("/".to_owned())));
    assert_eq!(history_length(), 2);
    assert_eq!(history_index(), 1);
    assert_eq!(current_history_url(), "/");

    // Push `/note/1`, then `/note/2`: only one sentinel entry is added (`length == 3`).
    system_nav.set_state(&SystemNavigationState::new(
        true,
        Some("/note/1".to_owned()),
    ));
    system_nav.set_state(&SystemNavigationState::new(
        true,
        Some("/note/2".to_owned()),
    ));
    assert_eq!(history_length(), 3);
    assert_eq!(history_index(), 2);
    assert_eq!(current_history_url(), "/note/2");

    // First browser Back pops to `/note/1` and re-arms the single sentinel.
    click_browser_back();
    assert_eq!(backs.get(), 1);
    assert_eq!(history_length(), 3);
    assert_eq!(history_index(), 2);
    assert_eq!(current_history_url(), "/note/1");

    // Second browser Back pops to `/` (`handles_back == false`) and stays on Base.
    click_browser_back();
    assert_eq!(backs.get(), 2);
    assert_eq!(history_index(), 1);
    assert_eq!(current_history_url(), "/");

    // Third browser Back leaves the app to `/external` without invoking FLUI's Back handler.
    click_browser_back();
    assert_eq!(backs.get(), 2);
    assert_eq!(history_index(), 0);
    assert_eq!(current_history_url(), "/external");

    drop(system_nav);
    drop(window);
    running.quit();
    settle().await;
}
