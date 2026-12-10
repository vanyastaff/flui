//! The link in the Chrome DevTools protocol: a flat session attached to the browser's first
//! tab, and a binding the page reports through. A binding is a global function of the page,
//! the one name the link adds to it.

use std::time::{Duration, Instant};

use serde_json::{Map, Value, json};

use super::launch::AttachError;
use super::socket::Socket;
use super::{BrowserLink, COMMAND_TIMEOUT, LinkError, LinkEvent, Remote, held_in, release_late};

/// The page's function that reports to the link.
const BINDING: &str = "__flui_agent_report";

/// Where an answer's value names the page object it holds.
pub(super) const HELD: &str = "objectId";

/// A tab of a browser that speaks the DevTools protocol.
pub(super) struct Cdp {
    socket: Socket,
    /// The flat session attached to the tab.
    session: String,
}

impl Cdp {
    /// Attaches to the first tab the browser on `socket` opens. A browser still starting
    /// answers late, so every step may take until `ready_by`.
    pub(super) fn attach(mut socket: Socket, ready_by: Instant) -> Result<Self, AttachError> {
        let target = loop {
            let targets = command(&mut socket, None, "Target.getTargets", json!({}), ready_by)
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
            std::thread::sleep(Duration::from_millis(100));
        };
        let attached = command(
            &mut socket,
            None,
            "Target.attachToTarget",
            json!({ "targetId": target, "flatten": true }),
            ready_by,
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
        for (method, params) in [
            ("Page.enable", json!({})),
            ("Runtime.enable", json!({})),
            ("Runtime.addBinding", json!({ "name": BINDING })),
        ] {
            command(&mut socket, Some(&session), method, params, ready_by)
                .map_err(AttachError::at(method))?;
        }
        socket.hold_late_at(HELD);
        Ok(Self { socket, session })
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
        command(
            &mut self.socket,
            Some(&self.session),
            method,
            params,
            deadline,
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
/// for it no later than `deadline`.
fn command(
    socket: &mut Socket,
    session: Option<&str>,
    method: &str,
    params: Value,
    deadline: Instant,
) -> Result<Value, LinkError> {
    let mut message = Map::new();
    message.insert("method".into(), Value::from(method));
    message.insert("params".into(), params);
    if let Some(session) = session {
        message.insert("sessionId".into(), Value::from(session));
    }
    let mut answer = socket.request(message, deadline)?;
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
            let Some(event) = self.socket.next_event(deadline)? else {
                return Ok(None);
            };
            let params = event.get("params").unwrap_or(&Value::Null);
            let method = event.get("method").and_then(Value::as_str);
            if event.get("sessionId").and_then(Value::as_str) != Some(&self.session) {
                // The browser's own events: only the tab's detaching concerns the link.
                if method == Some("Target.detachedFromTarget")
                    && params.get("sessionId").and_then(Value::as_str) == Some(&self.session)
                {
                    return Err(LinkError::Gone("its tab was closed".into()));
                }
                continue;
            }
            match method {
                Some("Runtime.bindingCalled")
                    if params.get("name").and_then(Value::as_str) == Some(BINDING) =>
                {
                    if let Some(payload) = params.get("payload").and_then(Value::as_str) {
                        return Ok(Some(LinkEvent::Report(payload.to_owned())));
                    }
                }
                Some("Page.frameNavigated")
                    if params.pointer("/frame/parentId").is_none_or(Value::is_null) =>
                {
                    return Ok(Some(LinkEvent::Navigated));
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
    use std::time::{Duration, Instant};

    use serde_json::{Value, json};
    use tungstenite::{Message, WebSocket};

    use super::super::socket::Socket;
    use super::super::{BrowserLink, LinkError, Remote};
    use super::{Cdp, HELD};

    /// How long either side waits for what the other sends at once.
    const WAIT: Duration = Duration::from_secs(10);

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
        let listener = TcpListener::bind("127.0.0.1:0").expect("a loopback listener");
        let url = format!("ws://{}/", listener.local_addr().expect("an address"));
        let (gave_up, given_up) = mpsc::channel::<()>();
        let (released, release_seen) = mpsc::channel::<String>();
        let browser = std::thread::spawn(move || {
            let (stream, _) = listener.accept().expect("the link connects");
            let mut ws = tungstenite::accept(stream).expect("the handshake");
            let (id, method, _) = read(&mut ws);
            assert_eq!(method, "Runtime.callFunctionOn");
            answer(
                &mut ws,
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
                let (id, method, params) = read(&mut ws);
                if method == "Runtime.releaseObject" {
                    released
                        .send(params["objectId"].as_str().unwrap_or_default().to_owned())
                        .expect("the test reads");
                    answer(&mut ws, &id, json!({}));
                    continue;
                }
                assert_eq!(method, "Runtime.evaluate");
                given_up.recv().expect("the call gave up");
                answer(
                    &mut ws,
                    &id,
                    json!({ "result": { "type": "object", "objectId": "late" } }),
                );
            }
            let (id, method, params) = read(&mut ws);
            assert_eq!(method, "Runtime.releaseObject");
            released
                .send(params["objectId"].as_str().unwrap_or_default().to_owned())
                .expect("the test reads");
            answer(&mut ws, &id, json!({}));
            let _ = ws.read();
        });
        let mut socket = Socket::connect(&url, WAIT).expect("the socket");
        socket.hold_late_at(HELD);
        let mut cdp = Cdp {
            socket,
            session: "S".to_owned(),
        };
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
}
