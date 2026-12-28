//! The DOM half of the page's browser history (`window::web_history`):
//! reading `popstate` and writing `window.history` (preferring
//! `window.navigation.traverseTo` for delta traversals when available) without
//! altering `history.scrollRestoration` (ADR-0330 §5, ADR-0546).

use std::cell::RefCell;
use std::num::NonZeroU64;
use std::rc::{Rc, Weak};

use flui_platform::{MAX_OPENED_URL_LEN, PlatformSystemNavigation, SystemNavigationState};
use wasm_bindgen::{JsCast, JsValue, closure::Closure};

use crate::owner::web_url::{
    bounded_page_origin, detect_url_strategy, extract_bounded_href_before_hash,
    read_bounded_js_string,
};
use crate::owner::window_delivery::WindowDelivery;
use crate::window::web_history::{
    HistoryCommand, HistoryEntryKind, MultiEntryHistory, PopStateOutcome,
};

const ENTRY_KEY: &str = "__flui_entry";
const ENTRY_BASE: &str = "base";
const ENTRY_SENTINEL: &str = "sentinel";
const ENTRY_MULTI: &str = "multi";
const SESSION_KEY: &str = "__flui_session";
const INDEX_KEY: &str = "__flui_index";
const PATH_KEY: &str = "__flui_path";
const MAX_ENTRY_TAG_UNITS: usize = 16;

/// Owner-local system-navigation facet for `WebWindow`.
pub(super) struct WebSystemNavigation {
    weak_self: Weak<Self>,
    history: RefCell<MultiEntryHistory>,
    /// The window's delivery: a user's browser Back or Forward is asked of its
    /// handler in the window's FIFO (ADR-0254 §4, ADR-0546).
    delivery: Weak<WindowDelivery>,
}

impl WebSystemNavigation {
    pub(super) fn new(delivery: &Rc<WindowDelivery>) -> Rc<Self> {
        let initial_entry = current_history_entry_kind();
        Rc::new_cyclic(|weak_self| Self {
            weak_self: weak_self.clone(),
            history: RefCell::new(MultiEntryHistory::with_initial_entry(
                detect_url_strategy(),
                generate_web_session_id(),
                initial_entry,
            )),
            delivery: Rc::downgrade(delivery),
        })
    }

    /// Handle a `window` `popstate` event.
    pub(super) fn handle_popstate(&self, event: &web_sys::Event) {
        let kind = entry_kind_of(event);
        let (outcome, go_ticket) = {
            let mut history = self.history.borrow_mut();
            let outcome = history.on_popstate(kind);
            let ticket = history.pending_go_ticket();
            (outcome, ticket)
        };
        match outcome {
            PopStateOutcome::Commands(commands) => self.apply_commands(&commands, go_ticket),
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

    fn handle_traverse_rejected(&self, ticket: NonZeroU64) {
        let (commands, go_ticket) = {
            let mut history = self.history.borrow_mut();
            let commands = history.on_traverse_rejected(ticket);
            let next_ticket = history.pending_go_ticket();
            (commands, next_ticket)
        };
        self.apply_commands(&commands, go_ticket);
    }

    /// Stop writing browser history on close.
    pub(super) fn retire(&self) {
        self.history.borrow_mut().retire();
    }

    fn apply_commands(&self, commands: &[HistoryCommand], go_ticket: Option<NonZeroU64>) {
        if commands.is_empty() {
            return;
        }
        let Some(history) = browser_history() else {
            return;
        };
        let origin = bounded_page_origin();
        let href_base = bounded_href_before_hash();
        for command in commands {
            match command {
                HistoryCommand::ReplaceBase { url } => {
                    let resolved = url.as_deref().map(|u| {
                        resolve_same_origin_url(u, origin.as_deref(), href_base.as_deref())
                    });
                    write_state(
                        &history,
                        &state_object(ENTRY_BASE),
                        resolved.as_deref(),
                        false,
                    );
                }
                HistoryCommand::PushSentinel { url } => {
                    let resolved = url.as_deref().map(|u| {
                        resolve_same_origin_url(u, origin.as_deref(), href_base.as_deref())
                    });
                    write_state(
                        &history,
                        &state_object(ENTRY_SENTINEL),
                        resolved.as_deref(),
                        true,
                    );
                }
                HistoryCommand::ReplaceSentinel { url } => {
                    let resolved = url.as_deref().map(|u| {
                        resolve_same_origin_url(u, origin.as_deref(), href_base.as_deref())
                    });
                    write_state(
                        &history,
                        &state_object(ENTRY_SENTINEL),
                        resolved.as_deref(),
                        false,
                    );
                }
                HistoryCommand::PushMulti {
                    session,
                    index,
                    path,
                    url,
                } => {
                    let resolved =
                        resolve_same_origin_url(url, origin.as_deref(), href_base.as_deref());
                    write_state(
                        &history,
                        &multi_state_object(*session, *index, path),
                        Some(resolved.as_str()),
                        true,
                    );
                }
                HistoryCommand::ReplaceMulti {
                    session,
                    index,
                    path,
                    url,
                } => {
                    let resolved =
                        resolve_same_origin_url(url, origin.as_deref(), href_base.as_deref());
                    write_state(
                        &history,
                        &multi_state_object(*session, *index, path),
                        Some(resolved.as_str()),
                        false,
                    );
                }
                HistoryCommand::Back => {
                    let _ = history.back();
                }
                HistoryCommand::Go(delta) => {
                    self.traverse_delta(&history, *delta, go_ticket);
                }
            }
        }
    }

    /// Prefer `window.navigation` (Baseline 2026) for programmatic `go(delta)`
    /// traversal when available, falling back to `window.history.go(delta)`.
    fn traverse_delta(
        &self,
        history: &web_sys::History,
        delta: i32,
        go_ticket: Option<NonZeroU64>,
    ) {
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
            && cur_idx <= f64::from(u32::MAX)
            && let Ok(traverse_fn) = js_sys::Reflect::get(&nav, &JsValue::from_str("traverseTo"))
            && let Ok(traverse_fn) = traverse_fn.dyn_into::<js_sys::Function>()
        {
            let cur_idx_i64 = cur_idx as i64;
            if let Some(target_idx) = cur_idx_i64.checked_add(i64::from(delta))
                && target_idx >= 0
            {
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
                        if let Some(ticket) = go_ticket {
                            self.history
                                .borrow_mut()
                                .mark_pending_go_uses_navigation_api(ticket);
                        }
                        if let Ok(committed_val) =
                            js_sys::Reflect::get(&result, &JsValue::from_str("committed"))
                            && let Ok(committed) = committed_val.dyn_into::<js_sys::Promise>()
                        {
                            let weak = self.weak_self.clone();
                            observe_promise_rejection(&committed, move || {
                                if let Some(ticket) = go_ticket
                                    && let Some(nav) = weak.upgrade()
                                {
                                    nav.handle_traverse_rejected(ticket);
                                }
                            });
                        }
                        if let Ok(finished_val) =
                            js_sys::Reflect::get(&result, &JsValue::from_str("finished"))
                            && let Ok(finished) = finished_val.dyn_into::<js_sys::Promise>()
                        {
                            observe_promise_rejection(&finished, || {});
                        }
                        return;
                    }
                }
            }
        }
        let _ = history.go_with_delta(delta);
    }
}

impl PlatformSystemNavigation for WebSystemNavigation {
    fn set_state(&self, state: &SystemNavigationState) {
        let (commands, go_ticket) = {
            let mut history = self.history.borrow_mut();
            let commands =
                history.set_state(state.handles_back, state.location.as_deref(), &state.stack);
            let ticket = history.pending_go_ticket();
            (commands, ticket)
        };
        self.apply_commands(&commands, go_ticket);
    }
}

/// Attach self-dropping settlement handlers to `promise` so an aborted
/// `navigation.traverseTo` never fires `unhandledrejection`, without using
/// process-global/thread-local closures (ADR-0097) or `new Function(...)`
/// (CSP-safe), and without dropping a JS callback before the promise settles.
fn observe_promise_rejection(promise: &js_sys::Promise, on_rejected: impl FnOnce() + 'static) {
    type Pair = (Closure<dyn FnMut(JsValue)>, Closure<dyn FnMut(JsValue)>);
    let slot: Rc<RefCell<Option<Pair>>> = Rc::new(RefCell::new(None));
    let slot_ok = Rc::clone(&slot);
    let slot_err = Rc::clone(&slot);
    let mut on_rejected = Some(on_rejected);
    let fulfill = Closure::new(move |_: JsValue| {
        let taken = slot_ok.borrow_mut().take();
        drop(taken);
    });
    let reject = Closure::new(move |_: JsValue| {
        let taken = slot_err.borrow_mut().take();
        if let Some(run) = on_rejected.take() {
            run();
        }
        drop(taken);
    });
    let _ = promise.then2(&fulfill, &reject);
    *slot.borrow_mut() = Some((fulfill, reject));
}

/// Format `url` as an explicit same-origin URL when `origin` is known so a
/// cross-origin `<base href>` in `document.baseURI` (e.g. a CDN asset base)
/// never causes `history.pushState` / `replaceState` to throw `SecurityError`.
fn resolve_same_origin_url(url: &str, origin: Option<&str>, href_base: Option<&str>) -> String {
    if url.starts_with('#') {
        if let Some(base) = href_base {
            return format!("{base}{url}");
        }
    } else if url.starts_with('/')
        && let Some(origin) = origin
    {
        return format!("{origin}{url}");
    }
    url.to_owned()
}

fn bounded_href_before_hash() -> Option<String> {
    let window = web_sys::window()?;
    let location = js_sys::Reflect::get(&window, &JsValue::from_str("location")).ok()?;
    let href_val = js_sys::Reflect::get(&location, &JsValue::from_str("href")).ok()?;
    extract_bounded_href_before_hash(read_bounded_js_string(&href_val, MAX_OPENED_URL_LEN)?)
}

fn current_history_entry_kind() -> HistoryEntryKind {
    let Some(history) = browser_history() else {
        return HistoryEntryKind::External;
    };
    let Ok(state) = history.state() else {
        return HistoryEntryKind::External;
    };
    classify_state_value(state)
}

fn entry_kind_of(event: &web_sys::Event) -> HistoryEntryKind {
    let state = event
        .dyn_ref::<web_sys::PopStateEvent>()
        .map(web_sys::PopStateEvent::state)
        .or_else(|| js_sys::Reflect::get(event, &JsValue::from_str("state")).ok());
    let Some(state) = state else {
        return HistoryEntryKind::External;
    };
    classify_state_value(state)
}

fn classify_state_value(state: JsValue) -> HistoryEntryKind {
    if !state.is_object() {
        return HistoryEntryKind::External;
    }
    let tag = js_sys::Reflect::get(&state, &JsValue::from_str(ENTRY_KEY))
        .ok()
        .and_then(|val| read_bounded_js_string(&val, MAX_ENTRY_TAG_UNITS))
        .and_then(Result::ok);
    match tag.as_deref() {
        Some(ENTRY_BASE) => HistoryEntryKind::Base,
        Some(ENTRY_SENTINEL) => HistoryEntryKind::Sentinel,
        Some(ENTRY_MULTI) => {
            let session = js_sys::Reflect::get(&state, &JsValue::from_str(SESSION_KEY))
                .ok()
                .and_then(|v| v.as_f64())
                .filter(|v| v.is_finite() && *v >= 0.0 && v.fract() == 0.0)
                .map(|v| v as u64)
                .unwrap_or(0);
            let index = js_sys::Reflect::get(&state, &JsValue::from_str(INDEX_KEY))
                .ok()
                .and_then(|v| v.as_f64())
                .filter(|v| {
                    v.is_finite() && *v >= 0.0 && v.fract() == 0.0 && *v <= f64::from(u32::MAX)
                })
                .map(|v| v as usize);
            let path = js_sys::Reflect::get(&state, &JsValue::from_str(PATH_KEY))
                .ok()
                .and_then(|v| read_bounded_js_string(&v, MAX_OPENED_URL_LEN))
                .map(|res| match res {
                    Ok(ok) => ok,
                    Err(oversized_prefix) => oversized_prefix,
                });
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
