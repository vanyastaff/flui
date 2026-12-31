//! A stand-in for Chrome, behind a pair of pipes.
//!
//! [`ScriptedBrowser::attach`] is a launch of a web app without a browser: the driver's session, its lane and
//! the page's connection over two pipes whose other ends the stand-in serves. It plays one tab, whose page
//! defines an agent export: each line sent on the page's connection is answered by a [`Script`], as a
//! [`super::ScriptedAgent`] answers one, and every line the agent writes reaches the driver through the
//! page's binding. The canvas sits at the viewport's top-left at 800 by 600 at a device pixel ratio of one,
//! input commands are acknowledged, and a [`BrowserScript`] may answer any command otherwise. Every command
//! is recorded in a [`BrowserLog`].

use std::io::{self, PipeReader, PipeWriter, Read as _, Write as _};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use flui_foundation::sync::CrossThreadMutex;
use flui_protocol::envelope::{ClientLine, Greeting, ServerLine};
use flui_protocol::session::Capabilities;
use serde_json::{Value, json};

use super::{Held, Reply, Script, announced, not_meant_for, only_run, queued, scripted_hello};
use crate::Driver;
use crate::error::{Error, Result};
use crate::lane::chrome::devtools::{MAX_MESSAGE, Session};

/// The session attached to the tab.
const TAB: &str = "tab-session-1";

/// The tab's top frame.
const FRAME: &str = "frame-1";

/// Where the page of the app is.
const ORIGIN: &str = "http://127.0.0.1:1";

/// The browser's handle of the page's connection object.
const CONNECTION: &str = "page-connection";

/// How long the driver may take to attach.
const ATTACH_TIMEOUT: Duration = Duration::from_secs(10);

/// How a [`BrowserScript`] answers one command.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum BrowserReply {
    /// As the stand-in plays it.
    Played,
    /// With this result.
    Result(Value),
    /// With an error of this message.
    Error(String),
    /// Never.
    Silent,
    /// As the stand-in plays it, and then it stops reading.
    Deaf,
    /// By going away.
    Gone,
    /// With an answer to an earlier command's id first, then as the stand-in plays it.
    StaleFirst,
    /// With a message one byte past what the driver reads, then as the stand-in plays it.
    OversizedFirst,
    /// With these events of the tab first, each its method and parameters, then as the stand-in plays it.
    EventsFirst(Vec<(&'static str, Value)>),
    /// As the stand-in plays it, and then these events of the tab.
    EventsAfter(Vec<(&'static str, Value)>),
    /// With these events of the tab, and no answer.
    Events(Vec<(&'static str, Value)>),
}

/// The answer to each command, by its method and parameters.
pub type BrowserScript = Box<dyn FnMut(&str, &Value) -> BrowserReply + Send>;

/// The commands a [`ScriptedBrowser`] received, read from the test's side.
#[derive(Debug, Clone, Default)]
pub struct BrowserLog {
    commands: Arc<CrossThreadMutex<Vec<(String, Value)>>>,
}

impl BrowserLog {
    /// Every command, method and parameters, in the order received.
    #[must_use]
    pub fn commands(&self) -> Vec<(String, Value)> {
        self.commands.lock().clone()
    }

    /// The parameters of each command named `method`, in order.
    #[must_use]
    pub fn of(&self, method: &str) -> Vec<Value> {
        self.commands()
            .into_iter()
            .filter(|(name, _)| name == method)
            .map(|(_, params)| params)
            .collect()
    }

    /// Every command of the input domain, in the order received.
    #[must_use]
    pub fn input(&self) -> Vec<(String, Value)> {
        let mut commands = self.commands();
        commands.retain(|(method, _)| method.starts_with("Input."));
        commands
    }

    fn push(&self, method: &str, params: &Value) {
        self.commands
            .lock()
            .push((method.to_owned(), params.clone()));
    }
}

/// A stand-in for Chrome.
pub struct ScriptedBrowser {
    token: String,
    log: BrowserLog,
    /// The driver's ends of the pipes, until it attaches.
    ends: Option<(PipeWriter, PipeReader)>,
    /// Set once the driver's session ends what it owns, as it ends a browser.
    is_ended: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl ScriptedBrowser {
    /// Serve one session, its page's agent serving `methods` and
    /// answering by `agent`, every other command answered by `browser`.
    ///
    /// # Errors
    ///
    /// When no pipe can be made.
    pub fn start(methods: &[&str], agent: Script, browser: BrowserScript) -> Result<Self> {
        let mut capabilities = Capabilities::default();
        capabilities.methods = methods.iter().map(|method| (*method).to_owned()).collect();
        Self::start_with(capabilities, agent, browser)
    }

    /// [`Self::start`], its page's agent's hello listing `capabilities` (the layers it records
    /// among them).
    ///
    /// # Errors
    ///
    /// When no pipe can be made.
    pub fn start_with(
        capabilities: Capabilities,
        agent: Script,
        browser: BrowserScript,
    ) -> Result<Self> {
        let (reads, commands) = io::pipe()?;
        let (messages, writes) = io::pipe()?;
        let token = crate::launch::launch_token()?;
        let log = BrowserLog::default();
        let is_ended = Arc::new(AtomicBool::new(false));
        let mut page = Page {
            token: token.clone(),
            capabilities,
            agent,
            browser,
            greeted: false,
            payloads: 0,
            held: Held::default(),
            log: log.clone(),
            is_ended: Arc::clone(&is_ended),
            messages: Some(writes),
        };
        let thread = thread::Builder::new()
            .name("flui-driver-scripted-browser".into())
            .spawn(move || page.serve(reads))?;
        Ok(Self {
            token,
            log,
            ends: Some((commands, messages)),
            is_ended,
            thread: Some(thread),
        })
    }

    /// Drive the page's app, as a launch of it does once its browser started; its export may take until
    /// `wait` to appear. Once for each stand-in.
    ///
    /// # Errors
    ///
    /// As [`Driver::launch`] from there on; [`Error::InvalidArgument`] the second time.
    pub fn attach(&mut self, wait: Duration) -> Result<Driver> {
        let (commands, messages) = self
            .ends
            .take()
            .ok_or_else(|| Error::invalid_argument("the stand-in serves one session"))?;
        let (session, lines) = Session::attach(
            commands,
            messages,
            Some(Box::new(Ends(Arc::clone(&self.is_ended)))),
            Instant::now() + ATTACH_TIMEOUT,
        )?;
        let url = format!("{ORIGIN}/index.html");
        crate::lane::chrome::open(&session, &url, (800, 600), &self.token)?;
        Driver::page(session, lines, &self.token, wait)
    }

    /// What it received.
    #[must_use]
    pub fn log(&self) -> BrowserLog {
        self.log.clone()
    }

    /// The result of the lane's lookup of a canvas at
    /// (`left`, `top`) of `width` by `height` CSS pixels, at device pixel `ratio`.
    #[must_use]
    pub fn canvas(left: f64, top: f64, width: f64, height: f64, ratio: f64) -> Value {
        Self::value(&json!([left, top, width, height, ratio, 0, 0]))
    }

    /// The result of an evaluation that came to `value`.
    #[must_use]
    pub fn value(value: &Value) -> Value {
        json!({ "result": { "type": "object", "value": value } })
    }

    /// The events of the page's document being replaced by another of the app.
    #[must_use]
    pub fn reloaded() -> Vec<(&'static str, Value)> {
        vec![
            ("Runtime.executionContextsCleared", json!({})),
            ("Runtime.executionContextCreated", context(2, ORIGIN)),
        ]
    }
}

impl Drop for ScriptedBrowser {
    fn drop(&mut self) {
        if let Some(thread) = self.thread.take()
            && thread.is_finished()
        {
            let _ = thread.join();
        }
    }
}

impl std::fmt::Debug for ScriptedBrowser {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ScriptedBrowser").finish_non_exhaustive()
    }
}

/// Ends the stand-in as it drops.
struct Ends(Arc<AtomicBool>);

impl Drop for Ends {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Release);
    }
}

/// The main world of a document of `origin` in the tab's top frame, as the browser names it.
fn context(id: u64, origin: &str) -> Value {
    json!({
        "context": {
            "id": id,
            "origin": origin,
            "name": "",
            "auxData": { "isDefault": true, "type": "default", "frameId": FRAME },
        },
    })
}

/// The tab and its page, as the stand-in plays them.
struct Page {
    token: String,
    capabilities: Capabilities,
    agent: Script,
    browser: BrowserScript,
    greeted: bool,
    /// The captures sent on the page's connection.
    payloads: u64,
    held: Held,
    log: BrowserLog,
    is_ended: Arc<AtomicBool>,
    /// `None` once the browser is gone.
    messages: Option<PipeWriter>,
}

impl Page {
    /// Answers the commands that come from `reads` until it closes, or the browser goes.
    fn serve(&mut self, mut reads: PipeReader) {
        let mut read = Vec::new();
        let mut chunk = [0; 4096];
        while let Ok(count @ 1..) = reads.read(&mut chunk) {
            read.extend_from_slice(&chunk[..count]);
            while let Some(end) = read.iter().position(|&byte| byte == 0) {
                let message: Vec<u8> = read.drain(..=end).collect();
                let Ok(command) = serde_json::from_slice::<Value>(&message[..end]) else {
                    return;
                };
                if self.heard(&command).is_err() || self.messages.is_none() {
                    return;
                }
            }
        }
    }

    fn send(&mut self, message: &str) -> io::Result<()> {
        let Some(messages) = &mut self.messages else {
            return Err(io::ErrorKind::BrokenPipe.into());
        };
        messages.write_all(message.as_bytes())?;
        messages.write_all(b"\0")
    }

    fn answer(&mut self, id: u64, result: &Value) -> io::Result<()> {
        self.send(&json!({ "id": id, "result": result }).to_string())
    }

    /// Sends an event of the tab's, or of the browser's own where it is of its targets.
    fn event(&mut self, method: &str, params: &Value) -> io::Result<()> {
        let mut event = json!({ "method": method, "params": params });
        if !method.starts_with("Target.") {
            event["sessionId"] = TAB.into();
        }
        self.send(&event.to_string())
    }

    fn heard(&mut self, command: &Value) -> io::Result<()> {
        let id = command["id"].as_u64().unwrap_or(0);
        let method = command["method"].as_str().unwrap_or("").to_owned();
        let params = command.get("params").cloned().unwrap_or(Value::Null);
        self.log.push(&method, &params);
        match (self.browser)(&method, &params) {
            BrowserReply::Played => {}
            BrowserReply::Result(result) => return self.answer(id, &result),
            BrowserReply::Error(message) => {
                let error = json!({ "id": id, "error": { "code": -32000, "message": message } });
                return self.send(&error.to_string());
            }
            BrowserReply::Silent => return Ok(()),
            BrowserReply::Deaf => {
                self.play(id, &method, &params)?;
                while !self.is_ended.load(Ordering::Acquire) {
                    #[expect(
                        clippy::disallowed_methods,
                        reason = "ADR-0634: the end is a flag of the pipe, which this scripted browser only looks at"
                    )]
                    thread::sleep(Duration::from_millis(5));
                }
                return Err(io::ErrorKind::BrokenPipe.into());
            }
            BrowserReply::Gone => {
                self.messages = None;
                return Ok(());
            }
            BrowserReply::StaleFirst => {
                self.answer(id.saturating_sub(1), &json!({ "stale": true }))?;
            }
            BrowserReply::EventsFirst(events) => {
                for (method, params) in events {
                    self.event(method, &params)?;
                }
            }
            BrowserReply::Events(events) => {
                for (method, params) in events {
                    self.event(method, &params)?;
                }
                return Ok(());
            }
            BrowserReply::EventsAfter(events) => {
                self.play(id, &method, &params)?;
                for (method, params) in events {
                    self.event(method, &params)?;
                }
                return Ok(());
            }
            BrowserReply::OversizedFirst => {
                // Read, it would fail the command.
                let answer = json!({ "id": id, "result": { "exceptionDetails": { "text": "" } } })
                    .to_string();
                let padding = "x".repeat(MAX_MESSAGE + 1 - answer.len());
                let answer =
                    json!({ "id": id, "result": { "exceptionDetails": { "text": padding } } });
                self.send(&answer.to_string())?;
            }
        }
        self.play(id, &method, &params)
    }

    fn play(&mut self, id: u64, method: &str, params: &Value) -> io::Result<()> {
        let mut lines: Vec<Option<String>> = Vec::new();
        let result = match method {
            "Target.getTargets" => {
                json!({ "targetInfos": [{ "targetId": "tab-1", "type": "page", "url": "about:blank" }] })
            }
            "Target.attachToTarget" => json!({ "sessionId": TAB }),
            "Page.getFrameTree" => json!({ "frameTree": { "frame": { "id": FRAME } } }),
            "Page.navigate" => {
                self.event("Runtime.executionContextsCleared", &json!({}))?;
                self.event("Runtime.executionContextCreated", &context(1, ORIGIN))?;
                json!({ "frameId": FRAME })
            }
            "Runtime.evaluate" => {
                let expression = params["expression"].as_str().unwrap_or("");
                if expression.contains("page.connect") {
                    json!({ "result": { "type": "object", "objectId": CONNECTION } })
                } else if expression.contains("getBoundingClientRect") {
                    ScriptedBrowser::canvas(0.0, 0.0, 800.0, 600.0, 1.0)
                } else {
                    json!({ "result": { "type": "undefined" } })
                }
            }
            "Runtime.callFunctionOn" => {
                let function = params["functionDeclaration"].as_str().unwrap_or("");
                if function.contains("this.send(line)") {
                    lines = self.lines_for(params["arguments"][0]["value"].as_str().unwrap_or(""));
                }
                json!({ "result": { "type": "undefined" } })
            }
            _ => json!({}),
        };
        self.answer(id, &result)?;
        for line in lines {
            self.event(
                "Runtime.bindingCalled",
                &json!({
                    "name": "__flui_driver_report",
                    "payload": line.unwrap_or_default(),
                    "executionContextId": 1,
                }),
            )?;
        }
        Ok(())
    }

    /// The lines the page's agent writes for `line`: `None` ends the connection.
    fn lines_for(&mut self, line: &str) -> Vec<Option<String>> {
        let text = |value: &ServerLine<Value>| serde_json::to_string(value).ok();
        if !self.greeted {
            let presented = serde_json::from_str::<Greeting>(line)
                .is_ok_and(|greeting| greeting.hello.token == self.token);
            if !presented {
                return vec![None];
            }
            self.greeted = true;
            return vec![text(&scripted_hello(only_run(), self.capabilities.clone()))];
        }
        let request = match serde_json::from_str::<ClientLine<Value>>(line) {
            Ok(ClientLine::Request(request)) => request,
            Ok(ClientLine::Cancel(withdrawn)) => {
                let answer = self.held.withdrawn(&withdrawn.cancel);
                return answer.iter().map(text).collect();
            }
            Ok(_) | Err(_) => return vec![None],
        };
        if let Some(unmeant) = not_meant_for(only_run(), &request) {
            return vec![text(&ServerLine::answer(request.id, Err(unmeant)))];
        }
        let mut lines = Vec::new();
        if request.tells_queued {
            lines.push(text(&queued(&request.id)));
        }
        lines.extend(match (self.agent)(&request.method, &request.params) {
            Reply::Result(result) => vec![text(&ServerLine::answer(request.id, Ok(result)))],
            Reply::Error(error) => vec![text(&ServerLine::answer(request.id, Err(error)))],
            Reply::ResultThenClose(result) => {
                vec![text(&ServerLine::answer(request.id, Ok(result))), None]
            }
            Reply::ResultThenLines { result, lines, .. } => {
                std::iter::once(text(&ServerLine::answer(request.id, Ok(result))))
                    .chain(lines.iter().map(|line| serde_json::to_string(line).ok()))
                    .collect()
            }
            Reply::ResultThenBytes { result, .. } => {
                vec![text(&ServerLine::answer(request.id, Ok(result)))]
            }
            Reply::Screenshot(shot) => {
                let Ok((result, payload)) = announced(shot, &mut self.payloads) else {
                    return vec![None];
                };
                vec![
                    text(&ServerLine::answer(request.id, Ok(result))),
                    Some(payload.into_page_message()),
                ]
            }
            Reply::LinesThenResult { lines, result } => lines
                .iter()
                .map(|line| serde_json::to_string(line).ok())
                .chain(std::iter::once(text(&ServerLine::answer(
                    request.id,
                    Ok(result),
                ))))
                .collect(),
            Reply::ErrorOnceWithdrawn(error) => {
                self.held.hold(request.id, error);
                Vec::new()
            }
            Reply::Close => vec![None],
        });
        lines
    }
}
