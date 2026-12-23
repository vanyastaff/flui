//! Which process of the app a model's handles are of. A process numbers its windows and elements
//! from the start, so a handle read from one names something else in the next: a call that names
//! one goes to the process it was read from, or nowhere.
//!
//! Two sides keep this. [`Process`] is what answers, known where the calls are made. [`Given`] is
//! what the client was sent, known where the results are written: an answer it was not sent, or was
//! sent after it asked for a call, tells nothing of the handles that call names.

use std::collections::BTreeSet;
use std::sync::LazyLock;

use flui_protocol::error::{ErrorCode, ErrorObject};
use flui_protocol::method::MethodEffect;
use flui_protocol::tree::handle_of_line;
use serde_json::Value;

use super::App;
use crate::rows::Row;
use crate::trace::WireSchema;

/// The most handles kept as read. Past it they are let go together, and one of them is refused
/// until it is read again.
const HANDLES: usize = 1 << 16;

/// Where each method's parameters and answer hold a handle.
static SCHEMA: LazyLock<WireSchema> = LazyLock::new(WireSchema::of_the_protocol);

/// The process the server's connections reach.
#[derive(Debug, Default)]
pub(super) struct Process {
    /// The one the last connection reached; `None` before the first.
    reached: Option<Reached>,
    /// How many it came after.
    turn: Turn,
    /// The handles its answers named since they were last taken.
    named: Vec<String>,
}

/// How many processes of the app were replaced before this one.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct Turn(u64);

impl Turn {
    /// Whether it is the first. Every handle a model has then is of it, whoever read it.
    fn is_first(self) -> bool {
        self.0 == 0
    }
}

/// What tells the process a connection reached from the next one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Reached {
    /// The id its hello names; a page has none.
    pub(super) pid: Option<u32>,
    pub(super) app: App,
}

/// The handles an answer named, and the process that gave it.
#[derive(Debug)]
pub(super) struct Read {
    turn: Turn,
    handles: Vec<String>,
}

impl Process {
    /// Takes note of the process a new connection reached, and says whether it is another than
    /// the one before. One that names no id is the same only while a connection made before it
    /// to the same endpoint still stands (`beside`): an app that goes ends them all.
    pub(super) fn meet(&mut self, reached: Reached, beside: bool) -> bool {
        let is_another =
            self.reached
                .as_ref()
                .is_some_and(|before| match (before.pid, reached.pid) {
                    (Some(before), Some(now)) => before != now,
                    _ => !(beside && *before == reached),
                });
        self.reached = Some(reached);
        if is_another {
            self.turn = Turn(self.turn.0 + 1);
            self.named.clear();
        }
        is_another
    }

    /// Whether a call that names `handles` may go to this process.
    ///
    /// # Errors
    ///
    /// The first handle that was not read from it.
    pub(super) fn check(&self, handles: &Handles) -> Result<(), Box<ErrorObject>> {
        let refused = if handles.turn == self.turn {
            &handles.unread
        } else {
            &handles.first
        };
        let Some(handle) = refused else {
            return Ok(());
        };
        let mut error = Box::new(ErrorObject::new(
            ErrorCode::Stale,
            "the app was replaced after this was read, and may give the name to something else \
             now: nothing was sent; read the window again",
        ));
        error.handle = Some(handle.clone());
        Err(error)
    }

    /// Keeps the handles `answer` names, which this process gave to the call of `row` with
    /// `params`, and the window it was about: one a model names to read it again is this
    /// process's once it answered.
    pub(super) fn keep(&mut self, row: &Row, params: &Value, answer: &Value) {
        let window = window_of(row, params);
        let named = handles(row, Side::Answer, answer, window.as_deref());
        self.name(named.into_iter().chain(window));
    }

    /// Keeps the elements a refusal of the call of `row` with `params` names, for the model to
    /// choose from or to see what is in its way.
    pub(super) fn keep_refused(&mut self, row: &Row, params: &Value, refusal: &ErrorObject) {
        let window = window_of(row, params);
        let lines = refusal.candidates.iter().chain(&refusal.covered_by);
        let named = lines.filter_map(|line| handle_of_line(line));
        self.name(named.map(|element| in_window(&element.to_string(), window.as_deref())));
    }

    fn name(&mut self, handles: impl IntoIterator<Item = String>) {
        if !self.turn.is_first() {
            self.named.extend(handles);
        }
    }

    /// Takes what was named since the last time.
    pub(super) fn take_read(&mut self) -> Read {
        Read {
            turn: self.turn,
            handles: std::mem::take(&mut self.named),
        }
    }
}

impl Read {
    /// Lets the elements go that `result`, the text a model is sent, does not hold: what was cut
    /// from it was not read.
    pub(super) fn keep_shown(&mut self, result: &str) {
        if self.handles.is_empty() {
            return;
        }
        let words: BTreeSet<&str> = result.split(|c: char| !c.is_ascii_alphanumeric()).collect();
        self.handles.retain(|handle| {
            is_window(handle) || element_of(handle).is_none_or(|element| words.contains(element))
        });
    }
}

/// What the client was sent of the process that gave the last result it was sent.
#[derive(Debug, Default)]
pub(super) struct Given {
    turn: Turn,
    /// The handles of its results, each as its element and its window: an element answered
    /// without one was read in one the call left open. Empty for the first process, whose every
    /// handle passes.
    handles: BTreeSet<(String, Option<String>)>,
}

/// The handles a call names, by what its client had been given when it asked.
#[derive(Debug)]
pub(super) struct Handles {
    /// The process those it read were read from.
    turn: Turn,
    /// The first of all, which only that process may be sent.
    first: Option<String>,
    /// The first that was not read from it, which no process may be sent.
    unread: Option<String>,
}

impl Given {
    /// Adds what a result named that the client is sent.
    pub(super) fn add(&mut self, read: Read) {
        if self.turn != read.turn {
            self.turn = read.turn;
            self.handles.clear();
        }
        for handle in read.handles {
            if self.handles.len() == HANDLES {
                self.handles.clear();
            }
            self.handles.insert(parted(&handle));
        }
    }

    /// The handles `params` of a call of `row` name.
    pub(super) fn handles(&self, row: &Row, params: &Value) -> Handles {
        let only_reads = row.method().effect == MethodEffect::ReadOnly;
        let window = window_of(row, params);
        let mut named = handles(row, Side::Params, params, window.as_deref());
        // A model reads again by the window alone, whatever process answers.
        named.retain(|handle| !(only_reads && is_window(handle)));
        let unread = named.iter().find(|handle| !self.holds(handle)).cloned();
        Handles {
            turn: self.turn,
            first: named.into_iter().next(),
            unread,
        }
    }

    fn holds(&self, handle: &str) -> bool {
        if self.turn.is_first() {
            return true;
        }
        let (element, window) = parted(handle);
        let mut windows = self
            .handles
            .range((element.clone(), None)..)
            .take_while(|(read, _)| *read == element)
            .map(|(_, window)| window);
        // Written alone, an element is in the app's only window.
        windows.any(|read| window.is_none() || read.is_none() || *read == window)
    }
}

/// `handle` as its element and the window it names beside it, or as itself.
fn parted(handle: &str) -> (String, Option<String>) {
    match handle.split_once('/') {
        Some((window, element)) => (element.to_owned(), Some(window.to_owned())),
        None => (handle.to_owned(), None),
    }
}

/// The element `handle` names, if it names one.
fn element_of(handle: &str) -> Option<&str> {
    let element = handle.rsplit('/').next()?;
    element.starts_with('e').then_some(element)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Side {
    Params,
    Answer,
}

/// The handles on one side of a call of `row`, an element's always with its window: one written
/// alone (`e12`) is in `window`.
fn handles(row: &Row, side: Side, value: &Value, window: Option<&str>) -> Vec<String> {
    SCHEMA
        .handles(row.name, side == Side::Answer, value)
        .into_iter()
        .filter_map(|pointer| value.pointer(&pointer)?.as_str())
        .map(|handle| in_window(handle, window))
        .collect()
}

/// `handle` with its `window`, when it is an element's written alone.
fn in_window(handle: &str, window: Option<&str>) -> String {
    match window {
        Some(window) if handle.starts_with('e') => format!("{window}/{handle}"),
        _ => handle.to_owned(),
    }
}

/// The window a call of `row` is about: the one its parameters name, alone or in an element.
fn window_of(row: &Row, params: &Value) -> Option<String> {
    handles(row, Side::Params, params, None)
        .into_iter()
        .map(|handle| match handle.split_once('/') {
            Some((window, _)) => window.to_owned(),
            None => handle,
        })
        .find(|handle| is_window(handle))
}

/// Whether `handle` is a window's (`w1`), not an element's (`w1/e12`, `e12`).
fn is_window(handle: &str) -> bool {
    handle.starts_with('w') && !handle.contains('/')
}
