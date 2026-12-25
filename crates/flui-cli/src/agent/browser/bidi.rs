//! The link in WebDriver BiDi: a session on the browser's WebSocket, a tab it opens for
//! the link, and a channel the page reports through. A channel is handed to a function as an
//! argument, so the page gets no global of the link's.

use std::time::Instant;

use serde_json::{Map, Value, json};

use super::launch::AttachError;
use super::socket::Socket;
use super::{BrowserLink, COMMAND_TIMEOUT, LinkError, LinkEvent, Remote, held_in, release_late};

/// The channel every report comes back on.
const CHANNEL: &str = "flui-agent";

/// Where an answer's value names the page object it holds.
pub(super) const HELD: &str = "handle";

/// The first Firefox that reports `browsingContext.navigationCommitted`.
pub(super) const MIN_FIREFOX: u32 = 140;

/// The events the link reads. A navigation is reported once it commits, as the DevTools
/// protocol's `Page.frameNavigated` is: until then the tab still shows the document it
/// leaves, and a connection made there would go with it.
const EVENTS: [&str; 3] = [
    "script.message",
    "browsingContext.navigationCommitted",
    "browsingContext.contextDestroyed",
];

/// A tab of a browser that speaks WebDriver BiDi.
pub(super) struct Bidi {
    socket: Socket,
    /// The tab's top-level browsing context.
    context: String,
}

impl Bidi {
    /// Starts a session on `socket` and opens a tab of the link's own. A browser still starting
    /// answers late (Firefox answers `session.new` once its first window is up), so every step
    /// may take until `ready_by`.
    ///
    /// The tab the browser started with is not used: when `session.new` answers, that tab may
    /// still be loading the page of its command line, and a navigation of the link's would be
    /// replaced by it, leaving the tab on `about:blank`. `browsingContext.create` answers only
    /// once the new tab's first document has loaded, and nothing else navigates that tab.
    /// The tabs the browser started with are closed, so a visible browser shows the app's
    /// tab alone.
    pub(super) fn attach(socket: Socket, ready_by: Instant) -> Result<Self, AttachError> {
        let mut link = Self {
            socket,
            context: String::new(),
        };
        let session = link
            .command_by("session.new", json!({ "capabilities": {} }), ready_by)
            .map_err(AttachError::at("session.new"))?;
        // `session.new`'s result names the version in every WebDriver BiDi browser; one that
        // names none, or none Firefox writes, is left to refuse the subscription itself.
        if let Some(version) = session
            .pointer("/capabilities/browserVersion")
            .and_then(Value::as_str)
            && firefox_major(version).is_some_and(|major| major < MIN_FIREFOX)
        {
            return Err(AttachError::at("session.new")(LinkError::Unsupported(
                format!(
                    "Firefox {version} reports no navigation's commit; the link needs Firefox \
                     {MIN_FIREFOX} or later"
                ),
            )));
        }
        let tree = link
            .command_by(
                "browsingContext.getTree",
                json!({ "maxDepth": 0 }),
                ready_by,
            )
            .map_err(AttachError::at("browsingContext.getTree"))?;
        let started_with = tree
            .get("contexts")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|context| context.get("context").and_then(Value::as_str))
            .map(str::to_owned)
            .collect::<Vec<String>>();
        link.context = link
            .command_by("browsingContext.create", json!({ "type": "tab" }), ready_by)
            .and_then(|created| {
                created
                    .get("context")
                    .and_then(Value::as_str)
                    .map(str::to_owned)
                    .ok_or_else(|| LinkError::Refused("the browser opened no tab".into()))
            })
            .map_err(AttachError::at("browsingContext.create"))?;
        for context in started_with {
            match link.command_by(
                "browsingContext.close",
                json!({ "context": context }),
                ready_by,
            ) {
                // A tab the browser keeps only shows a blank page beside the app's.
                Ok(_) | Err(LinkError::Refused(_)) => {}
                Err(error) => return Err(AttachError::at("browsingContext.close")(error)),
            }
        }
        link.command_by("session.subscribe", json!({ "events": EVENTS }), ready_by)
            .map_err(AttachError::at("session.subscribe"))?;
        link.socket.hold_late_at(HELD);
        Ok(link)
    }

    /// Sends `method` and returns its result.
    fn command(&mut self, method: &str, params: Value) -> Result<Value, LinkError> {
        self.command_by(method, params, Instant::now() + COMMAND_TIMEOUT)
    }

    /// Sends `method` and returns its result, waiting for it no later than `deadline`.
    fn command_by(
        &mut self,
        method: &str,
        params: Value,
        deadline: Instant,
    ) -> Result<Value, LinkError> {
        let mut message = Map::new();
        message.insert("method".into(), Value::from(method));
        message.insert("params".into(), params);
        let mut answer = self
            .socket
            .request(message, deadline, &mut |event| heeds(&self.context, event))?;
        if answer.get("type").and_then(Value::as_str) == Some("success") {
            return Ok(answer.get_mut("result").map_or_default(Value::take));
        }
        let error = answer
            .get("error")
            .and_then(Value::as_str)
            .unwrap_or("error");
        let message = answer.get("message").and_then(Value::as_str).unwrap_or("");
        Err(LinkError::Refused(format!("{method}: {error}: {message}")))
    }

    /// Calls a function in the page and returns what it gave, waiting no later than `deadline`.
    /// What it threw is released in the page within the same deadline: nothing else holds it.
    fn call_function_by(&mut self, params: Value, deadline: Instant) -> Result<Value, LinkError> {
        let mut evaluated = self.command_by("script.callFunction", params, deadline)?;
        if evaluated.get("type").and_then(Value::as_str) == Some("success") {
            return Ok(evaluated.get_mut("result").map_or_default(Value::take));
        }
        let text = evaluated
            .pointer("/exceptionDetails/text")
            .and_then(Value::as_str)
            .unwrap_or("an exception")
            .to_owned();
        for thrown in held_in(&evaluated, HELD) {
            let _ = self.release(thrown, deadline);
        }
        Err(LinkError::Threw(text))
    }
}

/// The major version of a Firefox `browserVersion`: `128` of `128.12.0esr`, `147` of
/// `147.0a1`.
fn firefox_major(version: &str) -> Option<u32> {
    version.split('.').next()?.parse::<u32>().ok()
}

/// `args` as BiDi's local values.
fn arguments(args: &[&str]) -> Vec<Value> {
    args.iter()
        .map(|arg| json!({ "type": "string", "value": arg }))
        .collect()
}

/// Whether the link has a use for `event`: a report on its channel, or its tab, `context`, showing
/// another document or going away.
fn heeds(context: &str, event: &Value) -> bool {
    let params = event.get("params").unwrap_or(&Value::Null);
    let ours = params.get("context").and_then(Value::as_str) == Some(context);
    match event.get("method").and_then(Value::as_str) {
        Some("script.message") => params.get("channel").and_then(Value::as_str) == Some(CHANNEL),
        Some("browsingContext.navigationCommitted" | "browsingContext.contextDestroyed") => ours,
        _ => false,
    }
}

impl BrowserLink for Bidi {
    fn open(&mut self, preload: &str, url: &str) -> Result<(), LinkError> {
        self.command(
            "script.addPreloadScript",
            json!({ "functionDeclaration": preload, "contexts": [self.context] }),
        )?;
        self.command(
            "browsingContext.navigate",
            json!({ "context": self.context, "url": url, "wait": "none" }),
        )?;
        Ok(())
    }

    fn call(
        &mut self,
        function: &str,
        args: &[&str],
        deadline: Instant,
    ) -> Result<Option<Remote>, LinkError> {
        let mut arguments = arguments(args);
        arguments.push(json!({ "type": "channel", "value": { "channel": CHANNEL } }));
        let result = self.call_function_by(
            json!({
                "functionDeclaration": function,
                "awaitPromise": true,
                "target": { "context": self.context },
                "arguments": arguments,
                "resultOwnership": "root",
            }),
            deadline,
        )?;
        Ok(result
            .get(HELD)
            .and_then(Value::as_str)
            .map(|handle| Remote(handle.to_owned())))
    }

    fn call_on(
        &mut self,
        remote: &Remote,
        function: &str,
        args: &[&str],
        deadline: Instant,
    ) -> Result<(), LinkError> {
        self.call_function_by(
            json!({
                "functionDeclaration": function,
                "awaitPromise": true,
                "target": { "context": self.context },
                "this": { "handle": remote.0 },
                "arguments": arguments(args),
                "resultOwnership": "none",
            }),
            deadline,
        )
        .map(drop)
    }

    fn release(&mut self, remote: Remote, deadline: Instant) -> Result<(), LinkError> {
        self.command_by(
            "script.disown",
            json!({ "handles": [remote.0], "target": { "context": self.context } }),
            deadline,
        )
        .map(drop)
    }

    fn next_event(&mut self, deadline: Instant) -> Result<Option<LinkEvent>, LinkError> {
        let mut late = self.socket.take_late();
        release_late(&mut late, deadline, |remote, by| self.release(remote, by));
        self.socket.keep_unreleased(late);
        loop {
            let Some(event) = self
                .socket
                .next_event(deadline, &mut |event| heeds(&self.context, event))?
            else {
                return Ok(None);
            };
            match event.get("method").and_then(Value::as_str) {
                Some("script.message") => {
                    if let Some(text) = event.pointer("/params/data/value").and_then(Value::as_str)
                    {
                        return Ok(Some(LinkEvent::Report(text.to_owned())));
                    }
                }
                Some("browsingContext.navigationCommitted") => {
                    return Ok(Some(LinkEvent::Navigated));
                }
                Some("browsingContext.contextDestroyed") => {
                    return Err(LinkError::Gone("its tab was closed".into()));
                }
                _ => {}
            }
        }
    }
}
