//! `flui run --agent` in a browser (ADR-0288 §6).
//!
//! A page has no socket a client could reach, so this command reaches the page for it: it
//! starts the browser with the browser's own remote protocol on ([`launch`]), installs the
//! page's launch object before the app's module runs, and relays each connection `flui mcp`
//! makes to the session's usual local endpoint into a connection of the export the app defines
//! in the page ([`relay`]). `flui mcp` does not know it talks to a page.
//!
//! The browser is reached through a [`BrowserLink`]: the few things the relay asks of a tab,
//! spoken in the protocol the browser has without a separate driver ([`Dialect`]): WebDriver
//! BiDi in Firefox ([`bidi`]), the DevTools protocol in Chrome, Chromium, Edge, Brave and Opera
//! ([`cdp`]). Safari has neither without `safaridriver`
//! (`docs/gaps.md#the-driver-agent-cannot-reach-a-page-in-safari`).

mod bidi;
mod cdp;
pub(crate) mod launch;
pub(crate) mod relay;
mod socket;

use std::collections::VecDeque;
use std::fmt;
use std::time::{Duration, Instant};

use flui_protocol::launch::{PAGE_EXPORT_VERSION, PAGE_LAUNCH_GLOBAL};

/// How long the browser has to answer a command a client waits on: a connect call, a line.
const COMMAND_TIMEOUT: Duration = Duration::from_secs(10);

/// How long the browser has to answer the commands the relay makes for its own upkeep while no
/// client waits on them: one try of the abandons owed, made as an ID is owed and again at the end
/// of a turn when one is due, and, sharing the end-of-turn wait, the closes and releases of the
/// page connections the relay let go of. The relay's one thread serves no client while it
/// waits. What late answers hold is released within the shorter wait for the tab's events
/// ([`BrowserLink::next_event`]).
const HOUSEKEEPING_TIMEOUT: Duration = Duration::from_millis(300);

/// How many times a link tries to release what one late answer holds before it leaves it to the
/// document's end.
const LATE_RELEASE_TRIES: u32 = 3;

/// The global a page's app defines its agent's export as: the endpoint its launch names.
pub(crate) const PAGE_EXPORT: &str = "__flui_agent";

/// The remote protocol a browser speaks with no driver of its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Dialect {
    /// WebDriver BiDi, over the WebSocket `--remote-debugging-port` opens (Firefox).
    Bidi,
    /// The Chrome DevTools protocol, over the same (Chromium and the browsers built on it).
    Cdp,
}

impl Dialect {
    /// The dialect of the browser `flui devices` lists as `id` (`browser:firefox`); `None` for
    /// one that has neither protocol without a driver of its own (Safari).
    pub(crate) fn of(id: &str) -> Option<Self> {
        match id.strip_prefix("browser:")? {
            "firefox" => Some(Self::Bidi),
            "chrome" | "chromium" | "edge" | "brave" | "opera" => Some(Self::Cdp),
            _ => None,
        }
    }
}

/// Why the link failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum LinkError {
    /// The browser went, or its socket broke: the link is unusable afterwards.
    Gone(String),
    /// The browser refused a command.
    Refused(String),
    /// A function the link called threw in the page.
    Threw(String),
    /// The browser answers, but lacks what the link needs of it: an older version than the
    /// one the link names.
    Unsupported(String),
    /// The browser did not answer a command in time.
    Timeout,
}

impl fmt::Display for LinkError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Gone(why) => write!(f, "the browser went: {why}"),
            Self::Refused(why) => write!(f, "the browser refused a command: {why}"),
            Self::Threw(why) => write!(f, "the page threw: {why}"),
            Self::Unsupported(why) => write!(f, "the link cannot drive this browser: {why}"),
            Self::Timeout => write!(f, "the browser did not answer in time"),
        }
    }
}

impl std::error::Error for LinkError {}

/// What a call left in the page, by the browser's reference to it. It lives as long as the
/// document, or until [`BrowserLink::release`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Remote(String);

/// What the tab tells the link of its own accord.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum LinkEvent {
    /// A string the page passed to the report function of a [`BrowserLink::call`].
    Report(String),
    /// Another document replaced the tab's: it committed, so everything the calls left in the
    /// page went with the one it replaced, and the next call reaches the new one. Not the
    /// start of a navigation, while the document it leaves still answers.
    Navigated,
}

/// One tab of a browser, driven over the browser's remote protocol: what the relay asks of it.
pub(crate) trait BrowserLink: Send {
    /// Runs `preload`, a function declaration taking no argument, in every document the tab
    /// loads from now on before the document's own scripts, then loads `url`.
    ///
    /// # Errors
    ///
    /// Any [`LinkError`]; the tab may have started loading.
    fn open(&mut self, preload: &str, url: &str) -> Result<(), LinkError>;

    /// Calls `function`, a function declaration, in the tab's document with `args` and, last, a
    /// function that reports the string it is given as a [`LinkEvent::Report`]. Awaits the
    /// promise it returns, if it returns one, and keeps what it gives in the page: `None` when
    /// that is `null` or `undefined`. Waits for the answer no later than `deadline`.
    ///
    /// # Errors
    ///
    /// [`LinkError::Threw`] when it throws or its promise rejects, [`LinkError::Timeout`] once
    /// `deadline` passes unanswered.
    fn call(
        &mut self,
        function: &str,
        args: &[&str],
        deadline: Instant,
    ) -> Result<Option<Remote>, LinkError>;

    /// Calls `function` with `remote` as `this` and `args`, awaiting the promise it returns.
    /// Waits for the answer no later than `deadline`.
    ///
    /// # Errors
    ///
    /// [`LinkError::Threw`] when it throws or its promise rejects, [`LinkError::Timeout`] once
    /// `deadline` passes unanswered.
    fn call_on(
        &mut self,
        remote: &Remote,
        function: &str,
        args: &[&str],
        deadline: Instant,
    ) -> Result<(), LinkError>;

    /// Lets the page drop `remote`, waiting for the answer no later than `deadline`.
    ///
    /// # Errors
    ///
    /// Any [`LinkError`]: what `remote` names is then left to the document's end.
    fn release(&mut self, remote: Remote, deadline: Instant) -> Result<(), LinkError>;

    /// The tab's next event, waiting no later than `deadline`; `None` once it has passed. What
    /// late answers hold in the page is released first, as far as `deadline` allows
    /// ([`release_late`]).
    ///
    /// # Errors
    ///
    /// [`LinkError::Gone`] once the browser or the tab went.
    fn next_event(&mut self, deadline: Instant) -> Result<Option<LinkEvent>, LinkError>;
}

/// The preload that installs the page's launch object: `values` are the launch's keys
/// (`flui_protocol::launch::ENDPOINT_EXTRA`, …) and their values. Only a top-level document is
/// given it: a frame inside the page is no app this session started.
pub(crate) fn preload(values: &[(&str, &str)]) -> String {
    let object = values
        .iter()
        .map(|&(key, value)| (key.to_owned(), serde_json::Value::from(value)))
        .collect::<serde_json::Map<String, serde_json::Value>>();
    format!(
        "() => {{ if (globalThis.parent !== globalThis) {{ return; }} globalThis[{global}] = \
         {object}; }}",
        global = serde_json::Value::from(PAGE_LAUNCH_GLOBAL),
        object = serde_json::Value::Object(object),
    )
}

/// The page's record of the relay's connections, made on first use: the connections open, by
/// the relay's ID, and the IDs the relay abandoned ([`ABANDON_FUNCTION`]). An expression every
/// function below reads it through; it lives as long as the document.
macro_rules! relay_record {
    () => {
        "(globalThis[Symbol.for('flui.agent.relay')] ??= { open: new Map(), abandoned: new Set() })"
    };
}

/// Connects to the page's export: called with the export's name, the connection's ID and the
/// report function. `null` while the page defines no export yet, and for an ID the relay
/// abandoned; it throws when the export refuses the connection or speaks another version. Every
/// line of the connection is reported as `[id, line]`, and its end as `[id, null]`.
pub(crate) fn connect_function() -> String {
    format!(
        "(name, id, report) => {{
            const relay = {relay};
            if (relay.abandoned.has(id)) {{
                return null;
            }}
            const page = globalThis[name];
            if (page === undefined || page === null || typeof page.connect !== 'function') {{
                return null;
            }}
            if (page.version !== {PAGE_EXPORT_VERSION}) {{
                throw new Error(`the page's agent speaks version ${{page.version}} of its export, \
                                 not {PAGE_EXPORT_VERSION}`);
            }}
            // A connection the page ends during `connect` reports its end, which deletes its
            // entry, before the entry is set: it is then never set.
            let ended = false;
            const connection = page.connect((line) => {{
                if (line === null) {{
                    ended = true;
                    relay.open.delete(id);
                }}
                report(JSON.stringify([id, line]));
            }});
            if (!ended) {{
                relay.open.set(id, connection);
            }}
            return connection;
        }}",
        relay = relay_record!(),
    )
}

/// Sends its argument on the connection it is called on.
pub(crate) const SEND_FUNCTION: &str = "function (line) { this.send(line); }";

/// Ends the connection it is called on, given the connection's ID. Closing a connection the page
/// already ended does nothing.
pub(crate) const CLOSE_FUNCTION: &str = concat!(
    "function (id) { ",
    relay_record!(),
    ".open.delete(id); this.close(); }"
);

/// Abandons the connections whose IDs it is given, as a JSON array of strings, for connect calls
/// the page did not answer in time: the page may still run them. Every ID is marked abandoned
/// first, so no call that has not run yet opens a connection, and then each connection a call
/// opened is closed, each close caught on its own so that one that throws skips none of the
/// rest. A close that throws has still ended its connection in the export, which marks it closed
/// before it tells the application, so every ID is settled when the function returns; it then
/// throws, naming the IDs whose close threw. Called as [`connect_function`] is, so a report
/// function follows the IDs; it takes none.
pub(crate) const ABANDON_FUNCTION: &str = concat!(
    "(ids) => { const relay = ",
    relay_record!(),
    "; const owed = JSON.parse(ids); for (const id of owed) { relay.abandoned.add(id); } \
     const threw = []; for (const id of owed) { const connection = relay.open.get(id); \
     relay.open.delete(id); if (connection !== undefined) { try { connection.close(); } \
     catch (error) { threw.push(id); } } } \
     if (threw.length > 0) { throw new Error(`closing ${threw.join(', ')} threw`); } }"
);

/// The page objects a command's answer holds ([`held_in`] of its result): what a link releases
/// of an answer that came after its command timed out, which nothing else holds.
fn held_by(answer: &serde_json::Value, field: &str) -> Vec<Remote> {
    answer
        .get("result")
        .map_or_else(Vec::new, |result| held_in(result, field))
}

/// The page objects an evaluation's `result` holds, at `field` (`objectId` in the DevTools
/// protocol, `handle` in WebDriver BiDi) of the value it gave and of the exception it threw. The
/// page keeps each until it is released, and an evaluation that throws in the DevTools protocol
/// gives the exception twice, as its value and as its exception, each its own object.
fn held_in(result: &serde_json::Value, field: &str) -> Vec<Remote> {
    let mut held = Vec::new();
    for at in ["/result", "/exceptionDetails/exception"] {
        if let Some(object) = result
            .pointer(&format!("{at}/{field}"))
            .and_then(serde_json::Value::as_str)
            && !held.iter().any(|Remote(kept)| kept == object)
        {
            held.push(Remote(object.to_owned()));
        }
    }
    held
}

/// A page object a late answer holds, with the releases of it that timed out.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Late {
    remote: Remote,
    tries: u32,
}

impl Late {
    /// What `answer` holds at `field`, not tried yet.
    fn all(answer: &serde_json::Value, field: &str) -> impl Iterator<Item = Self> {
        held_by(answer, field)
            .into_iter()
            .map(|remote| Self { remote, tries: 0 })
    }
}
/// Releases through `release` what `late` answers hold, oldest first, as far as `deadline`
/// allows. One whose release does not fit before `deadline` stays at the front of `late` for the
/// next call, as does one whose release times out, until [`LATE_RELEASE_TRIES`] releases of it
/// have timed out: it is then left to the document's end.
fn release_late(
    late: &mut VecDeque<Late>,
    deadline: Instant,
    mut release: impl FnMut(Remote, Instant) -> Result<(), LinkError>,
) {
    while let Some(mut held) = late.pop_front() {
        if Instant::now() >= deadline {
            late.push_front(held);
            return;
        }
        if let Err(LinkError::Timeout) = release(held.remote.clone(), deadline) {
            held.tries = held.tries.saturating_add(1);
            if held.tries < LATE_RELEASE_TRIES {
                late.push_front(held);
                return;
            }
            crate::ui::debug("the browser answered no release of a late answer; given up");
        }
    }
}

/// What a report of [`connect_function`]'s says: the connection's ID and the page's message (a line or
/// a payload, [`Frame::of_page_message`](flui_protocol::framing::Frame::of_page_message)), or `None`
/// when the app ended the connection. `None` for a report it did not make.
pub(crate) fn read_report(report: &str) -> Option<(u64, Option<String>)> {
    let (id, line) = serde_json::from_str::<(String, Option<String>)>(report).ok()?;
    Some((id.parse::<u64>().ok()?, line))
}

#[cfg(test)]
mod tests;
