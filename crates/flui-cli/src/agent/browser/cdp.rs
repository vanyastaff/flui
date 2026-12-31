//! The link in the Chrome DevTools protocol: a flat session attached to the browser's first
//! tab, and a binding the page reports through. A binding is a global function of the page,
//! the one name the link adds to it.

use std::time::{Duration, Instant};

use serde_json::{Map, Value, json};

use super::launch::AttachError;
use super::socket::Socket;
use super::{
    BrowserLink, COMMAND_TIMEOUT, LinkError, LinkEvent, PageOrigin, Remote, held_in, release_late,
};

/// The page's function that reports to the link.
const BINDING: &str = "__flui_agent_report";

/// Where an answer's value names the page object it holds.
pub(super) const HELD: &str = "objectId";

/// A tab of a browser that speaks the DevTools protocol.
pub(super) struct Cdp {
    socket: Socket,
    tab: Tab,
}

/// The tab the link drives, as the browser's events tell of it.
struct Tab {
    /// The flat session attached to the tab.
    session: String,
    /// The tab's top frame.
    frame: String,
    /// The origin the app is served at; `None` until the link opens it.
    origin: Option<PageOrigin>,
    /// The execution context of the app's document in the top frame, where its own scripts run;
    /// `None` between two documents and while the tab shows another site. The binding is a global
    /// of every frame of the tab, and only what is reported here comes from a connection of the
    /// link's.
    document: Option<u64>,
}

impl Tab {
    /// Takes in what `event` tells of the tab, and answers whether the link has a use for it: a
    /// navigation of the top frame, the tab going away, a report from the app's document. Each
    /// event is asked about as it arrives, so what a page that is not the app's reports is dropped
    /// there and holds no memory however much of it there is.
    fn heeds(&mut self, event: &Value) -> bool {
        let params = event.get("params").unwrap_or(&Value::Null);
        let method = event.get("method").and_then(Value::as_str);
        if event.get("sessionId").and_then(Value::as_str) != Some(&self.session) {
            // The browser's own events: only the tab's detaching concerns the link.
            return method == Some("Target.detachedFromTarget")
                && params.get("sessionId").and_then(Value::as_str) == Some(&self.session);
        }
        match method {
            Some("Runtime.bindingCalled") => {
                params.get("name").and_then(Value::as_str) == Some(BINDING)
                    && self.document.is_some()
                    && params.get("executionContextId").and_then(Value::as_u64) == self.document
            }
            Some("Page.frameNavigated") => {
                params.pointer("/frame/parentId").is_none_or(Value::is_null)
            }
            Some("Inspector.detached") => true,
            Some("Runtime.executionContextCreated") => {
                let context = params.get("context").unwrap_or(&Value::Null);
                let made_for = |key: &str| context.pointer(&format!("/auxData/{key}"));
                // A frame's other contexts are worlds of the browser's extensions and tools.
                if made_for("isDefault").and_then(Value::as_bool) == Some(true)
                    && made_for("frameId").and_then(Value::as_str) == Some(&self.frame)
                {
                    // The browser says whose document it is. It may say so before it reports the
                    // navigation, as it does for a document it brings back from its cache.
                    let apps = self
                        .origin
                        .as_ref()
                        .zip(context.get("origin").and_then(Value::as_str))
                        .is_some_and(|(app, origin)| app.as_str() == origin);
                    self.document = context.get("id").and_then(Value::as_u64).filter(|_| apps);
                }
                false
            }
            Some("Runtime.executionContextDestroyed") => {
                let gone = params.get("executionContextId").and_then(Value::as_u64);
                if gone == self.document {
                    self.document = None;
                }
                false
            }
            Some("Runtime.executionContextsCleared") => {
                self.document = None;
                false
            }
            _ => false,
        }
    }
}

impl Cdp {
    /// Attaches to the first tab the browser on `socket` opens. A browser still starting
    /// answers late, so every step may take until `ready_by`.
    pub(super) fn attach(mut socket: Socket, ready_by: Instant) -> Result<Self, AttachError> {
        // Before the link opens the app, no event of the browser's concerns it.
        let mut unopened = |_: &Value| false;
        let target = loop {
            let targets = command(
                &mut socket,
                None,
                "Target.getTargets",
                json!({}),
                ready_by,
                &mut unopened,
            )
            .map_err(AttachError::at("Target.getTargets"))?;
            let page = targets
                .get("targetInfos")
                .and_then(Value::as_array)
                .and_then(|targets| {
                    targets
                        .iter()
                        .find(|target| target.get("type").and_then(Value::as_str) == Some("page"))
                })
                .and_then(|target| target.get("targetId"))
                .and_then(Value::as_str)
                .map(str::to_owned);
            if let Some(page) = page {
                break page;
            }
            if Instant::now() >= ready_by {
                return Err(AttachError::at("Target.getTargets")(LinkError::Refused(
                    "the browser opened no tab".into(),
                )));
            }
            #[expect(
                clippy::disallowed_methods,
                reason = "ADR-0634: a browser tells of its tabs only a link that follows every one, which this does not"
            )]
            std::thread::sleep(Duration::from_millis(100));
        };
        let attached = command(
            &mut socket,
            None,
            "Target.attachToTarget",
            json!({ "targetId": target, "flatten": true }),
            ready_by,
            &mut unopened,
        )
        .map_err(AttachError::at("Target.attachToTarget"))?;
        let session = attached
            .get("sessionId")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .ok_or_else(|| {
                AttachError::at("Target.attachToTarget")(LinkError::Refused(
                    "Target.attachToTarget named no session".into(),
                ))
            })?;
        let mut frame = None;
        for (method, params) in [
            ("Page.enable", json!({})),
            ("Page.getFrameTree", json!({})),
            ("Runtime.enable", json!({})),
            ("Runtime.addBinding", json!({ "name": BINDING })),
        ] {
            let result = command(
                &mut socket,
                Some(&session),
                method,
                params,
                ready_by,
                &mut unopened,
            )
            .map_err(AttachError::at(method))?;
            if let Some(top) = result.pointer("/frameTree/frame/id") {
                frame = top.as_str().map(str::to_owned);
            }
        }
        let frame = frame.ok_or_else(|| {
            AttachError::at("Page.getFrameTree")(LinkError::Refused(
                "Page.getFrameTree named no frame".into(),
            ))
        })?;
        socket.hold_late_at(HELD);
        Ok(Self {
            socket,
            tab: Tab {
                session,
                frame,
                origin: None,
                document: None,
            },
        })
    }

    fn command(&mut self, method: &str, params: Value) -> Result<Value, LinkError> {
        self.command_by(method, params, Instant::now() + COMMAND_TIMEOUT)
    }

    fn command_by(
        &mut self,
        method: &str,
        params: Value,
        deadline: Instant,
    ) -> Result<Value, LinkError> {
        let session = self.tab.session.clone();
        let tab = &mut self.tab;
        command(
            &mut self.socket,
            Some(&session),
            method,
            params,
            deadline,
            &mut |event| tab.heeds(event),
        )
    }

    /// What a `Runtime` evaluation gave, or what it threw. What it threw, which the protocol gives
    /// as both its value and its exception, is released in the page, waiting no later than
    /// `deadline`: nothing else holds it.
    fn evaluated(&mut self, mut result: Value, deadline: Instant) -> Result<Value, LinkError> {
        if let Some(details) = result.get("exceptionDetails") {
            let text = details
                .pointer("/exception/description")
                .or_else(|| details.get("text"))
                .and_then(Value::as_str)
                .unwrap_or("an exception")
                .to_owned();
            for thrown in held_in(&result, HELD) {
                let _ = self.release(thrown, deadline);
            }
            return Err(LinkError::Threw(text));
        }
        Ok(result.get_mut("result").map_or_default(Value::take))
    }
}

/// Sends `method` on `session` (the browser's own when `None`) and returns its result, waiting
/// for it no later than `deadline`; an event that arrives before it is kept where `heeds` has a use
/// for it.
fn command(
    socket: &mut Socket,
    session: Option<&str>,
    method: &str,
    params: Value,
    deadline: Instant,
    heeds: &mut dyn FnMut(&Value) -> bool,
) -> Result<Value, LinkError> {
    let mut message = Map::new();
    message.insert("method".into(), Value::from(method));
    message.insert("params".into(), params);
    if let Some(session) = session {
        message.insert("sessionId".into(), Value::from(session));
    }
    let mut answer = socket.request(message, deadline, heeds)?;
    if let Some(error) = answer.get("error") {
        let text = error
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("error");
        return Err(LinkError::Refused(format!("{method}: {text}")));
    }
    Ok(answer.get_mut("result").map_or_default(Value::take))
}

impl BrowserLink for Cdp {
    fn open(&mut self, preload: &str, url: &str) -> Result<(), LinkError> {
        self.tab.origin = PageOrigin::of(url);
        self.command(
            "Page.addScriptToEvaluateOnNewDocument",
            json!({ "source": format!("({preload})();") }),
        )?;
        self.command("Page.navigate", json!({ "url": url }))?;
        Ok(())
    }

    fn call(
        &mut self,
        function: &str,
        args: &[&str],
        deadline: Instant,
    ) -> Result<Option<Remote>, LinkError> {
        // An argument can only be a value here, so the report function is made in the call.
        let arguments = args
            .iter()
            .map(|arg| Value::from(*arg).to_string())
            .chain([format!(
                "(report) => globalThis[{binding}](report)",
                binding = Value::from(BINDING)
            )])
            .collect::<Vec<String>>()
            .join(", ");
        let expression = format!("({function})({arguments})");
        let result = self.command_by(
            "Runtime.evaluate",
            json!({ "expression": expression, "awaitPromise": true }),
            deadline,
        )?;
        let result = self.evaluated(result, deadline)?;
        Ok(result
            .get(HELD)
            .and_then(Value::as_str)
            .map(|object| Remote(object.to_owned())))
    }

    fn call_on(
        &mut self,
        remote: &Remote,
        function: &str,
        args: &[&str],
        deadline: Instant,
    ) -> Result<(), LinkError> {
        let arguments = args
            .iter()
            .map(|arg| json!({ "value": arg }))
            .collect::<Vec<Value>>();
        let result = self.command_by(
            "Runtime.callFunctionOn",
            json!({
                "objectId": remote.0,
                "functionDeclaration": function,
                "arguments": arguments,
                "awaitPromise": true,
            }),
            deadline,
        )?;
        self.evaluated(result, deadline).map(drop)
    }

    fn release(&mut self, remote: Remote, deadline: Instant) -> Result<(), LinkError> {
        self.command_by(
            "Runtime.releaseObject",
            json!({ "objectId": remote.0 }),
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
                .next_event(deadline, &mut |event| self.tab.heeds(event))?
            else {
                return Ok(None);
            };
            match event.get("method").and_then(Value::as_str) {
                Some("Runtime.bindingCalled") => {
                    if let Some(payload) = event.pointer("/params/payload").and_then(Value::as_str)
                    {
                        return Ok(Some(LinkEvent::Report(payload.to_owned())));
                    }
                }
                Some("Page.frameNavigated") => return Ok(Some(LinkEvent::Navigated)),
                Some("Target.detachedFromTarget") => {
                    return Err(LinkError::Gone("its tab was closed".into()));
                }
                Some("Inspector.detached") => {
                    return Err(LinkError::Gone("its tab was detached".into()));
                }
                _ => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::net::{TcpListener, TcpStream};
    use std::sync::mpsc;
    use std::thread::JoinHandle;
    use std::time::{Duration, Instant};

    use serde_json::{Value, json};
    use tungstenite::{Message, WebSocket};

    use super::super::socket::Socket;
    use super::super::{BrowserLink, LinkError, LinkEvent, PageOrigin, Remote};
    use super::{BINDING, Cdp, HELD, Tab};

    /// How long either side waits for what the other sends at once.
    const WAIT: Duration = Duration::from_secs(10);

    /// How long a test waits for what must not come.
    const TICK: Duration = Duration::from_millis(20);

    /// Where the app is served.
    const APP: &str = "http://127.0.0.1:8080";

    /// The next request the browser's side reads, by its `id`, method and params.
    fn read(ws: &mut WebSocket<TcpStream>) -> (Value, String, Value) {
        let request = ws.read().expect("a request");
        let mut request =
            serde_json::from_str::<Value>(&request.into_text().expect("text")).expect("JSON");
        let method = request["method"].as_str().expect("a method").to_owned();
        (request["id"].take(), method, request["params"].take())
    }

    fn answer(ws: &mut WebSocket<TcpStream>, id: &Value, result: Value) {
        ws.send(Message::text(
            json!({ "id": id, "result": result, "sessionId": "S" }).to_string(),
        ))
        .expect("the answer goes");
    }

    /// Over a real link: what a call threw, its value and its exception, is released at once,
    /// within the call's deadline, and what an answer that came after its call gave up holds is
    /// released on a later wait for the tab's events. Fails if any of them is left held in the
    /// page for the life of the document.
    #[test]
    fn what_a_call_threw_or_left_late_is_released() {
        let (gave_up, given_up) = mpsc::channel::<()>();
        let (released, release_seen) = mpsc::channel::<String>();
        let (mut cdp, browser) = linked(move |ws| {
            let (id, method, _) = read(ws);
            assert_eq!(method, "Runtime.callFunctionOn");
            answer(
                ws,
                &id,
                json!({
                    "result": { "type": "object", "subtype": "error", "objectId": "thrown value" },
                    "exceptionDetails": {
                        "text": "Uncaught",
                        "exception": { "type": "object", "objectId": "thrown", "description": "Error: no" },
                    },
                }),
            );
            for _ in 0..3 {
                let (id, method, params) = read(ws);
                if method == "Runtime.releaseObject" {
                    released
                        .send(params["objectId"].as_str().unwrap_or_default().to_owned())
                        .expect("the test reads");
                    answer(ws, &id, json!({}));
                    continue;
                }
                assert_eq!(method, "Runtime.evaluate");
                given_up.recv().expect("the call gave up");
                answer(
                    ws,
                    &id,
                    json!({ "result": { "type": "object", "objectId": "late" } }),
                );
            }
            let (id, method, params) = read(ws);
            assert_eq!(method, "Runtime.releaseObject");
            released
                .send(params["objectId"].as_str().unwrap_or_default().to_owned())
                .expect("the test reads");
            answer(ws, &id, json!({}));
        });
        let thrown = cdp.call_on(
            &Remote("connection".to_owned()),
            "function () { throw new Error('no'); }",
            &[],
            Instant::now() + WAIT,
        );
        assert_eq!(thrown, Err(LinkError::Threw("Error: no".to_owned())));
        let released_at_once =
            [(); 2].map(|()| release_seen.recv_timeout(WAIT).expect("a release"));
        assert_eq!(
            released_at_once,
            ["thrown value", "thrown"],
            "what the call threw is released, as its value and as its exception"
        );
        let asked = cdp.call(
            "() => ({})",
            &[],
            Instant::now() + Duration::from_millis(50),
        );
        assert_eq!(asked, Err(LinkError::Timeout));
        gave_up.send(()).expect("the browser's side waits");
        let deadline = Instant::now() + WAIT;
        let late = loop {
            if let Ok(object) = release_seen.try_recv() {
                break object;
            }
            assert!(
                Instant::now() < deadline,
                "the late answer was never released"
            );
            let _ = cdp.next_event(Instant::now() + Duration::from_millis(20));
        };
        assert_eq!(late, "late", "what the late answer holds is released");
        drop(cdp);
        browser.join().expect("the browser's side");
    }

    /// The browser's event that it made `context` in `frame` of the tab for a document of `origin`,
    /// its own when `default`.
    fn created(context: u64, frame: &str, origin: &str, default: bool) -> Value {
        json!({ "method": "Runtime.executionContextCreated", "sessionId": "S", "params": {
            "context": { "id": context, "origin": origin, "auxData": {
                "frameId": frame, "isDefault": default,
            } },
        } })
    }

    fn reported(context: u64, payload: &str) -> Value {
        json!({ "method": "Runtime.bindingCalled", "sessionId": "S", "params": {
            "name": BINDING, "payload": payload, "executionContextId": context,
        } })
    }

    fn navigated() -> Value {
        json!({ "method": "Page.frameNavigated", "sessionId": "S", "params": {
            "frame": { "id": "top" },
        } })
    }

    /// A link to the tab `S`, which shows the app served at [`APP`], over a socket whose other end
    /// `browser` drives on its own thread.
    fn linked(
        browser: impl FnOnce(&mut WebSocket<TcpStream>) + Send + 'static,
    ) -> (Cdp, JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").expect("a loopback listener");
        let url = format!("ws://{}/", listener.local_addr().expect("an address"));
        let thread = std::thread::spawn(move || {
            let (stream, _) = listener.accept().expect("the link connects");
            let mut ws = tungstenite::accept(stream).expect("the handshake");
            browser(&mut ws);
            let _ = ws.read();
        });
        let mut socket = Socket::connect(&url, WAIT).expect("the socket");
        socket.hold_late_at(HELD);
        let tab = Tab {
            session: "S".to_owned(),
            frame: "top".to_owned(),
            origin: PageOrigin::of(APP),
            document: None,
        };
        (Cdp { socket, tab }, thread)
    }

    /// The binding is a global of every frame and of every site the tab shows, so what is reported
    /// counts from the app's own document in the top frame alone: not from a frame inside it,
    /// another world of its own, a document that went, or another site's, which the browser may
    /// bring back from its cache before it says that the tab went there.
    #[test]
    fn a_report_counts_from_the_apps_document_alone() {
        let destroyed = |context: u64| {
            json!({ "method": "Runtime.executionContextDestroyed", "sessionId": "S",
                    "params": { "executionContextId": context } })
        };
        let cleared = || json!({ "method": "Runtime.executionContextsCleared", "sessionId": "S" });
        let elsewhere = "https://elsewhere.test";
        let events = [
            reported(1, "no document yet"),
            created(1, "top", APP, true),
            created(2, "inside", APP, true),
            created(3, "top", APP, false),
            reported(2, "a frame"),
            reported(3, "another world"),
            reported(1, "first"),
            destroyed(2),
            reported(1, "second"),
            destroyed(1),
            reported(1, "a destroyed document"),
            created(4, "top", APP, true),
            reported(4, "third"),
            cleared(),
            reported(4, "a document that went"),
            created(5, "top", elsewhere, true),
            reported(5, "another site"),
            navigated(),
            reported(5, "another site still"),
            cleared(),
            created(6, "top", APP, true),
            reported(6, "fourth"),
        ];
        let (mut cdp, browser) = linked(move |ws| {
            for event in events {
                ws.send(Message::text(event.to_string()))
                    .expect("the event goes");
            }
        });
        let report = |payload: &str| LinkEvent::Report(payload.to_owned());
        for expected in [
            report("first"),
            report("second"),
            report("third"),
            LinkEvent::Navigated,
            report("fourth"),
        ] {
            assert_eq!(cdp.next_event(Instant::now() + WAIT), Ok(Some(expected)));
        }
        drop(cdp);
        browser.join().expect("the browser's side");
    }

    /// Another site that reports without a pause while a command waits for its answer costs the
    /// link nothing: no report of its is kept, and the command is answered.
    #[test]
    fn a_flood_of_another_sites_reports_does_not_end_the_link() {
        let (mut cdp, browser) = linked(|ws| {
            let (id, ..) = read(ws);
            for event in std::iter::once(created(7, "top", "https://elsewhere.test", true))
                .chain((0..5000).map(|_| reported(7, "noise")))
            {
                ws.send(Message::text(event.to_string()))
                    .expect("the event goes");
            }
            answer(ws, &id, json!({ "result": { "type": "undefined" } }));
        });
        assert_eq!(
            cdp.call("() => undefined", &[], Instant::now() + WAIT),
            Ok(None)
        );
        assert_eq!(cdp.next_event(Instant::now() + TICK), Ok(None));
        drop(cdp);
        browser.join().expect("the browser's side");
    }
}
