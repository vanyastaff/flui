//! The DOM half of the page's single-entry history (`window::web_history`):
//! reading `popstate` and writing `window.history` (ADR-0330 §5).

use std::cell::RefCell;
use std::rc::{Rc, Weak};

use flui_platform::{PlatformSystemNavigation, SystemNavigationState};
use wasm_bindgen::{JsCast, JsValue};

use crate::owner::window_delivery::WindowDelivery;
use crate::window::web_history::{
    HistoryCommand, HistoryEntryKind, PopStateOutcome, SingleEntryHistory,
};

const ENTRY_KEY: &str = "__flui_entry";
const ENTRY_BASE: &str = "base";
const ENTRY_SENTINEL: &str = "sentinel";

/// Owner-local system-navigation facet for `WebWindow`.
pub(super) struct WebSystemNavigation {
    history: RefCell<SingleEntryHistory>,
    /// The window's delivery: a user's browser Back is asked of its handler
    /// in the window's FIFO (ADR-0254 §4).
    delivery: Weak<WindowDelivery>,
}

impl WebSystemNavigation {
    pub(super) fn new(delivery: &Rc<WindowDelivery>) -> Rc<Self> {
        Rc::new(Self {
            history: RefCell::new(SingleEntryHistory::new()),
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
                // The runtime answers with `set_state`, which re-arms the
                // sentinel while Back is still handled.
                if let Some(delivery) = self.delivery.upgrade() {
                    delivery.dispatch_back_requested();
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
        let commands = self
            .history
            .borrow_mut()
            .set_state(state.handles_back, state.location.as_deref());
        apply_commands(&commands);
    }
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
        _ => HistoryEntryKind::External,
    }
}

fn state_object(tag: &str) -> JsValue {
    let obj = js_sys::Object::new();
    let _ = js_sys::Reflect::set(&obj, &JsValue::from_str(ENTRY_KEY), &JsValue::from_str(tag));
    JsValue::from(obj)
}

/// A route path as a history URL: a `.` or `..` segment, which URL parsing
/// would collapse, is percent-encoded so the page keeps the path it showed.
fn history_url(path: &str) -> String {
    path.split('/')
        .map(|segment| match segment {
            "." => "%2E",
            ".." => "%2E%2E",
            other => other,
        })
        .collect::<Vec<&str>>()
        .join("/")
}

fn browser_history() -> Option<web_sys::History> {
    let window = web_sys::window()?;
    let prop = js_sys::Reflect::get(&window, &JsValue::from_str("history")).ok()?;
    if prop.is_null() || prop.is_undefined() {
        return None;
    }
    window.history().ok()
}

fn write(history: &web_sys::History, tag: &str, url: Option<&String>, push: bool) {
    let state = state_object(tag);
    let url = url.map(|url| history_url(url));
    let written = if push {
        history.push_state_with_url(&state, "", url.as_deref())
    } else {
        history.replace_state_with_url(&state, "", url.as_deref())
    };
    if written.is_err() {
        let _ = if push {
            history.push_state(&state, "")
        } else {
            history.replace_state(&state, "")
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
            HistoryCommand::ReplaceBase { url } => write(&history, ENTRY_BASE, url.as_ref(), false),
            HistoryCommand::PushSentinel { url } => {
                write(&history, ENTRY_SENTINEL, url.as_ref(), true);
            }
            HistoryCommand::ReplaceSentinel { url } => {
                write(&history, ENTRY_SENTINEL, url.as_ref(), false);
            }
            HistoryCommand::Back => {
                let _ = history.back();
            }
        }
    }
}
