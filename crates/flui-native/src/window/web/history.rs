//! The DOM half of the page's browser history (`window::web_history`):
//! reading `popstate` and writing `window.history` (preferring
//! `window.navigation.traverseTo` for delta traversals when available) without
//! altering `history.scrollRestoration` (ADR-0330 §5, ADR-0546).

use std::cell::RefCell;
use std::rc::{Rc, Weak};

use flui_platform::{PlatformSystemNavigation, SystemNavigationState};
use wasm_bindgen::{JsCast, JsValue};

use crate::owner::window_delivery::WindowDelivery;
use crate::window::web_history::{
    HistoryCommand, HistoryEntryKind, MultiEntryHistory, PopStateOutcome, WebUrlStrategy,
};

const ENTRY_KEY: &str = "__flui_entry";
const ENTRY_BASE: &str = "base";
const ENTRY_SENTINEL: &str = "sentinel";
const ENTRY_MULTI: &str = "multi";
const SESSION_KEY: &str = "__flui_session";
const INDEX_KEY: &str = "__flui_index";
const PATH_KEY: &str = "__flui_path";

/// Resolve the cold-start browser location into an `origin + route_path + fragment` URL
/// using the active [`WebUrlStrategy`] (`<base href>` or hash mode) so
/// `OpenedUrl::parse` hands the router the exact route path on initial load.
pub(crate) fn initial_route_url() -> Option<String> {
    let location = web_sys::window()?.location();
    let origin = location.origin().ok()?;
    let pathname = location.pathname().ok().unwrap_or_default();
    let search = location.search().ok().unwrap_or_default();
    let hash = location.hash().ok().unwrap_or_default();
    let strategy = detect_url_strategy();
    let route_path = strategy.parse_location(&pathname, &search, &hash);
    // A hash URL carries its route there; any other fragment is the application's to read.
    let fragment = match strategy {
        WebUrlStrategy::Path { .. } => hash.as_str(),
        WebUrlStrategy::Hash => "",
    };
    if origin == "null" || origin.is_empty() {
        location.href().ok()
    } else {
        Some(format!("{origin}{route_path}{fragment}"))
    }
}

/// Owner-local system-navigation facet for `WebWindow`.
pub(super) struct WebSystemNavigation {
    history: RefCell<MultiEntryHistory>,
    /// The window's delivery: a user's browser Back or Forward is asked of its
    /// handler in the window's FIFO (ADR-0254 §4, ADR-0546).
    delivery: Weak<WindowDelivery>,
}

impl WebSystemNavigation {
    pub(super) fn new(delivery: &Rc<WindowDelivery>) -> Rc<Self> {
        Rc::new(Self {
            history: RefCell::new(MultiEntryHistory::with_session_id(
                detect_url_strategy(),
                generate_web_session_id(),
            )),
            delivery: Rc::downgrade(delivery),
        })
    }

    /// Handle a `window` `popstate` event.
    pub(super) fn handle_popstate(&self, event: &web_sys::Event) {
        let kind = entry_kind_of(event);
        let outcome = self.history.borrow_mut().on_popstate(kind);
        match outcome {
            PopStateOutcome::Commands(commands) => apply_commands(&commands),
            PopStateOutcome::RequestBack => {
                if let Some(delivery) = self.delivery.upgrade() {
                    delivery.dispatch_back_requested();
                }
            }
            PopStateOutcome::NavigateTo { path } => {
                if let Some(delivery) = self.delivery.upgrade() {
                    delivery.dispatch_location_requested(path);
                }
            }
        }
    }

    /// Stop writing browser history on close.
    pub(super) fn retire(&self) {
        self.history.borrow_mut().retire();
    }
}

impl PlatformSystemNavigation for WebSystemNavigation {
    fn set_state(&self, state: &SystemNavigationState) {
        let commands = self.history.borrow_mut().set_state(
            state.handles_back,
            state.location.as_deref(),
            &state.stack,
        );
        apply_commands(&commands);
    }
}

/// Detect `<meta name="flui-url-strategy" content="hash">` or `<base href="...">`
/// from the host document without touching `history.scrollRestoration`.
fn detect_url_strategy() -> WebUrlStrategy {
    let Some(document) = web_sys::window().and_then(|w| w.document()) else {
        return WebUrlStrategy::default();
    };
    if let Ok(Some(meta)) = document.query_selector(r#"meta[name="flui-url-strategy"]"#)
        && meta
            .get_attribute("content")
            .is_some_and(|v| v.eq_ignore_ascii_case("hash"))
    {
        return WebUrlStrategy::Hash;
    }
    let base_href = document
        .query_selector("base[href]")
        .ok()
        .flatten()
        .and_then(|el| el.get_attribute("href"));
    WebUrlStrategy::from_base_href(base_href.as_deref())
}

fn entry_kind_of(event: &web_sys::Event) -> HistoryEntryKind {
    let state = event
        .dyn_ref::<web_sys::PopStateEvent>()
        .map(web_sys::PopStateEvent::state)
        .or_else(|| js_sys::Reflect::get(event, &JsValue::from_str("state")).ok());
    let Some(state) = state.filter(JsValue::is_object) else {
        return HistoryEntryKind::External;
    };
    let tag = js_sys::Reflect::get(&state, &JsValue::from_str(ENTRY_KEY))
        .ok()
        .and_then(|val| val.as_string());
    match tag.as_deref() {
        Some(ENTRY_BASE) => HistoryEntryKind::Base,
        Some(ENTRY_SENTINEL) => HistoryEntryKind::Sentinel,
        Some(ENTRY_MULTI) => {
            let session = js_sys::Reflect::get(&state, &JsValue::from_str(SESSION_KEY))
                .ok()
                .and_then(|v| v.as_f64())
                .filter(|v| v.is_finite() && *v >= 0.0 && v.fract() == 0.0)
                .map_or(0, |v| v as u64);
            let index = js_sys::Reflect::get(&state, &JsValue::from_str(INDEX_KEY))
                .ok()
                .and_then(|v| v.as_f64())
                .filter(|v| {
                    v.is_finite() && *v >= 0.0 && v.fract() == 0.0 && *v <= f64::from(u32::MAX)
                })
                .map(|v| v as usize);
            let path = js_sys::Reflect::get(&state, &JsValue::from_str(PATH_KEY))
                .ok()
                .and_then(|v| v.as_string());
            match (index, path) {
                (Some(index), Some(path)) => HistoryEntryKind::Multi {
                    session,
                    index,
                    path,
                },
                _ => HistoryEntryKind::External,
            }
        }
        _ => HistoryEntryKind::External,
    }
}

fn state_object(tag: &str) -> JsValue {
    let obj = js_sys::Object::new();
    let _ = js_sys::Reflect::set(&obj, &JsValue::from_str(ENTRY_KEY), &JsValue::from_str(tag));
    JsValue::from(obj)
}

fn multi_state_object(session: u64, index: usize, path: &str) -> JsValue {
    let obj = js_sys::Object::new();
    let _ = js_sys::Reflect::set(
        &obj,
        &JsValue::from_str(ENTRY_KEY),
        &JsValue::from_str(ENTRY_MULTI),
    );
    let _ = js_sys::Reflect::set(
        &obj,
        &JsValue::from_str(SESSION_KEY),
        &JsValue::from_f64(session as f64),
    );
    let _ = js_sys::Reflect::set(
        &obj,
        &JsValue::from_str(INDEX_KEY),
        &JsValue::from_f64(index as f64),
    );
    let _ = js_sys::Reflect::set(&obj, &JsValue::from_str(PATH_KEY), &JsValue::from_str(path));
    JsValue::from(obj)
}

fn browser_history() -> Option<web_sys::History> {
    let window = web_sys::window()?;
    let prop = js_sys::Reflect::get(&window, &JsValue::from_str("history")).ok()?;
    if prop.is_null() || prop.is_undefined() {
        return None;
    }
    window.history().ok()
}

/// Generate a random 53-bit session ID so entries from before a hard reload
/// never share a `session_id` with this Wasm instance, while remaining exact
/// when stored as a JS `Number` (`f64`).
fn generate_web_session_id() -> u64 {
    const MASK_53: u64 = (1u64 << 53) - 1;
    let mut bytes = [0u8; 8];
    let seeded = web_sys::window().is_some_and(|window| {
        let Ok(crypto) = js_sys::Reflect::get(&window, &JsValue::from_str("crypto")) else {
            return false;
        };
        if !crypto.is_object() {
            return false;
        }
        let Ok(get_random) = js_sys::Reflect::get(&crypto, &JsValue::from_str("getRandomValues"))
        else {
            return false;
        };
        let Ok(func) = get_random.dyn_into::<js_sys::Function>() else {
            return false;
        };
        let buf = js_sys::Uint8Array::new_with_length(8);
        if func.call1(&crypto, &buf).is_err() {
            return false;
        }
        buf.copy_to(&mut bytes);
        true
    });
    let raw = if seeded {
        u64::from_le_bytes(bytes) & MASK_53
    } else {
        let now = js_sys::Date::now().to_bits();
        let rand = (js_sys::Math::random() * (MASK_53 as f64)) as u64;
        (now ^ rand) & MASK_53
    };
    if raw == 0 { 1 } else { raw }
}

thread_local! {
    /// Cached no-op rejection handler for `window.navigation.traverseTo`
    /// promises without invoking `new Function(...)` (which fails under CSP
    /// policies that disallow `'unsafe-eval'`).
    static NOOP_REJECTION: wasm_bindgen::closure::Closure<dyn FnMut(JsValue)> =
        wasm_bindgen::closure::Closure::new(|_: JsValue| {});
}

/// Prefer `window.navigation` (Baseline 2026) for programmatic `go(delta)`
/// traversal when available, falling back to `window.history.go(delta)`.
fn traverse_delta(history: &web_sys::History, delta: i32) {
    if delta == 0 {
        return;
    }
    if let Some(window) = web_sys::window()
        && let Ok(nav) = js_sys::Reflect::get(&window, &JsValue::from_str("navigation"))
        && nav.is_object()
        && let Ok(entries_fn) = js_sys::Reflect::get(&nav, &JsValue::from_str("entries"))
        && let Ok(entries_fn) = entries_fn.dyn_into::<js_sys::Function>()
        && let Ok(entries_val) = entries_fn.call0(&nav)
        && let Ok(current) = js_sys::Reflect::get(&nav, &JsValue::from_str("currentEntry"))
        && current.is_object()
        && let Ok(cur_idx_val) = js_sys::Reflect::get(&current, &JsValue::from_str("index"))
        && let Some(cur_idx) = cur_idx_val.as_f64()
        && cur_idx.is_finite()
        && cur_idx >= 0.0
        && cur_idx.fract() == 0.0
        && let Ok(traverse_fn) = js_sys::Reflect::get(&nav, &JsValue::from_str("traverseTo"))
        && let Ok(traverse_fn) = traverse_fn.dyn_into::<js_sys::Function>()
    {
        let target_idx = cur_idx as i64 + i64::from(delta);
        if target_idx >= 0 {
            let entries = js_sys::Array::from(&entries_val);
            if let Ok(idx_u32) = u32::try_from(target_idx)
                && idx_u32 < entries.length()
            {
                let target = entries.get(idx_u32);
                if let Ok(key) = js_sys::Reflect::get(&target, &JsValue::from_str("key"))
                    && !key.is_undefined()
                    && !key.is_null()
                    && let Ok(result) = traverse_fn.call1(&nav, &key)
                {
                    // Attach no-op rejection handlers to `committed` and `finished`
                    // promises so an aborted traversal never fires `unhandledrejection`.
                    NOOP_REJECTION.with(|noop| {
                        for field in ["committed", "finished"] {
                            if let Ok(promise_val) =
                                js_sys::Reflect::get(&result, &JsValue::from_str(field))
                                && let Ok(promise) = promise_val.dyn_into::<js_sys::Promise>()
                            {
                                let _ = promise.catch(noop);
                            }
                        }
                    });
                    return;
                }
            }
        }
    }
    let _ = history.go_with_delta(delta);
}

fn write_state(history: &web_sys::History, state: &JsValue, url: Option<&str>, push: bool) {
    let written = if push {
        history.push_state_with_url(state, "", url)
    } else {
        history.replace_state_with_url(state, "", url)
    };
    if written.is_err() {
        let _ = if push {
            history.push_state(state, "")
        } else {
            history.replace_state(state, "")
        };
    }
}

fn apply_commands(commands: &[HistoryCommand]) {
    if commands.is_empty() {
        return;
    }
    let Some(history) = browser_history() else {
        return;
    };
    for command in commands {
        match command {
            HistoryCommand::ReplaceBase { url } => {
                write_state(&history, &state_object(ENTRY_BASE), url.as_deref(), false);
            }
            HistoryCommand::PushSentinel { url } => {
                write_state(
                    &history,
                    &state_object(ENTRY_SENTINEL),
                    url.as_deref(),
                    true,
                );
            }
            HistoryCommand::ReplaceSentinel { url } => {
                write_state(
                    &history,
                    &state_object(ENTRY_SENTINEL),
                    url.as_deref(),
                    false,
                );
            }
            HistoryCommand::PushMulti {
                session,
                index,
                path,
                url,
            } => {
                write_state(
                    &history,
                    &multi_state_object(*session, *index, path),
                    Some(url.as_str()),
                    true,
                );
            }
            HistoryCommand::ReplaceMulti {
                session,
                index,
                path,
                url,
            } => {
                write_state(
                    &history,
                    &multi_state_object(*session, *index, path),
                    Some(url.as_str()),
                    false,
                );
            }
            HistoryCommand::Back => {
                let _ = history.back();
            }
            HistoryCommand::Go(delta) => {
                traverse_delta(&history, *delta);
            }
        }
    }
}
