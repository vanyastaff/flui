//! The conversation with a web app's agent through its page export (ADR-0239 §3, ADR-0288 §6),
//! carried by the Chrome lane's session with the browser.
//!
//! The page defines its agent's export as a global (`__flui_agent`, the launch's endpoint):
//! `connect(onLine)` opens a connection and answers `{ version, send(line), close() }`. The driver
//! calls it with a function that reports each line the app writes to the session, `null` as the app
//! ending the connection, and sends a line by calling `send` on the connection the page answered. The
//! lines are the same as over a socket: a hello, then one request at a time, each answered by the
//! line that carries its id, and a payload is handed over as base64 right behind the line that
//! announces it ([`Frame::of_page_message`]).
//!
//! The session's thread hands the page's lines over in order, bounded (`lane::chrome::devtools`), and
//! the first reason the conversation broke is recorded once: the browser gone, the page's document
//! ended, the app ending the connection, more lines than the driver reads. Every later call fails at
//! once with it, as the app gone.

use std::time::{Duration, Instant};

use flui_protocol::events::Event;
use flui_protocol::framing::{Frame, MAX_PAYLOAD};
use flui_protocol::launch::PAGE_EXPORT_VERSION;
use flui_protocol::session::{ClientRole, HelloReply};
use serde_json::{Value, json};

use super::waiting::{self, LOOK, Wire};
use super::{AppFrame, Call, Events, PendingReply, Reply, Requests, Transport};
use crate::error::{Error, Result};
use crate::lane::chrome::devtools::{
    COMMAND_TIMEOUT, ConnectReply, Failure, PageEvent, PageLines, PendingCommand, Session, returned,
};

/// The global a web app defines its agent's export as: the endpoint a launch names.
pub(crate) const PAGE_EXPORT: &str = "__flui_agent";

/// How long the hello's answer may take.
const HELLO_TIMEOUT: Duration = Duration::from_secs(10);

/// How long closing the page's connection may take, its handle let go of included.
const CLOSE_BUDGET: Duration = Duration::from_secs(2);

/// How often the page is asked again for its export while it is still loading.
const CONNECT_RETRY: Duration = Duration::from_millis(100);

/// Opens a connection to the export named by its first argument, its second the function each line
/// is reported on; `null` while the page defines no export yet.
const CONNECT: &str = "(name, onLine) => {
    const page = globalThis[name];
    if (page === undefined || page === null || typeof page.connect !== 'function') {
        return null;
    }
    if (page.version !== VERSION) {
        throw new Error(`the page's agent speaks version ${page.version} of its export, not VERSION`);
    }
    return page.connect((line) => onLine(line));
}";

/// Sends its argument on the connection it is called on.
const SEND: &str = "function (line) { this.send(line); }";

/// Ends the connection it is called on.
const CLOSE: &str = "function () { this.close(); }";

/// A conversation over a page export.
pub(crate) struct PageConnection {
    session: Session,
    lines: PageLines,
    /// The page's connection object, by the browser's handle.
    remote: String,
    requests: Requests,
    events: Events,
    /// Why the conversation broke, once it did.
    broken: Option<String>,
    opened: Instant,
}

impl PageConnection {
    /// Connect to the page's export through `session`, asking again while the page still loads
    /// until `wait` has passed, and present `token`.
    pub(crate) fn connect(
        session: Session,
        lines: PageLines,
        token: &str,
        wait: Duration,
    ) -> Result<(Self, HelloReply)> {
        let now = Instant::now();
        let deadline = now.checked_add(wait).unwrap_or(now + COMMAND_TIMEOUT);
        let connect = CONNECT.replace("VERSION", &PAGE_EXPORT_VERSION.to_string());
        let remote = loop {
            let why = match session.connect(&connect, PAGE_EXPORT, COMMAND_TIMEOUT)? {
                ConnectReply::To(connection) => break connection,
                ConnectReply::NoExport => None,
                // The page may load itself again as it starts.
                ConnectReply::NoDocument(why) => Some(why),
            };
            if Instant::now() >= deadline {
                return Err(why.unwrap_or_else(|| {
                    Error::Io(std::io::Error::new(
                        std::io::ErrorKind::TimedOut,
                        format!(
                            "the page defined no agent export `{PAGE_EXPORT}` within {} ms",
                            wait.as_millis()
                        ),
                    ))
                }));
            }
            #[expect(
                clippy::disallowed_methods,
                reason = "ADR-0634: the page defines its export as it loads, and tells nobody"
            )]
            std::thread::sleep(CONNECT_RETRY);
        };
        let mut connection = Self {
            session,
            lines,
            remote,
            requests: Requests::default(),
            events: Events::default(),
            broken: None,
            opened: Instant::now(),
        };
        let hello = connection.greet(token)?;
        connection.requests.greeted(&hello);
        Ok((connection, hello))
    }

    /// Present `token`: what the agent introduces itself with.
    fn greet(&mut self, token: &str) -> Result<HelloReply> {
        let pending_command = self.post(&super::hello_line(token, ClientRole::Driver)?)?;
        self.taken(pending_command.answer())?;
        let deadline = Instant::now() + HELLO_TIMEOUT;
        loop {
            let Some(line) = self.next_frame(deadline).map_err(|why| Error::Protocol {
                message: format!(
                    "the page closed the connection at the hello ({why}): the token is wrong, or \
                     the export is not a FLUI agent"
                ),
            })?
            else {
                return Err(Error::Protocol {
                    message: "the page did not answer the hello".into(),
                });
            };
            match PendingReply::default().hear(line)? {
                AppFrame::Hello(hello) => return Ok(*hello),
                AppFrame::Answer(Err(refused)) => return Err(refused),
                AppFrame::Event(event) => self.events.push(event),
                AppFrame::Queued | AppFrame::Answer(Ok(_)) | AppFrame::Other => {}
            }
        }
    }

    /// Hand `line` over to the page, its newline dropped: the page takes a line without one.
    fn post(&mut self, line: &[u8]) -> Result<PendingCommand> {
        if let Some(why) = &self.broken {
            return Err(Error::process_gone(why.clone(), None));
        }
        let text = std::str::from_utf8(line)
            .map_err(|_| Error::Protocol {
                message: "a request is not UTF-8".into(),
            })?
            .trim_end_matches('\n');
        self.session
            .post_call(SEND, &self.remote, Some(text), COMMAND_TIMEOUT)
            .map_err(|failure| self.lost(&failure.into_error("Runtime.callFunctionOn")))
    }

    /// Whether the page took the line `answer` is about; [`Error::Timeout`] when the browser did not
    /// say, and the line may be in the app.
    fn taken(&mut self, answer: std::result::Result<Value, Failure>) -> Result<()> {
        match returned(answer, "Runtime.callFunctionOn") {
            Ok(_) => Ok(()),
            Err(error @ Error::Timeout { .. }) => Err(error),
            Err(error) => Err(self.lost(&error)),
        }
    }

    /// The conversation is over for `error`: the page's connection is closed, or the session broke.
    fn lost(&mut self, error: &Error) -> Error {
        let why = format!("the request could not be handed to the page: {error}");
        self.broken.get_or_insert(why.clone());
        Error::process_gone(why, None)
    }

    /// The next frame, waiting until `deadline`: `Ok(None)` when none came by then, `Err` with why
    /// once the conversation broke.
    fn next_frame(&mut self, deadline: Instant) -> std::result::Result<Option<Frame>, String> {
        if let Some(why) = &self.broken {
            return Err(why.clone());
        }
        let why = match self.lines.next(deadline) {
            Ok(Some(PageEvent::Line(message))) => {
                match Frame::of_page_message(&message, MAX_PAYLOAD) {
                    Ok(frame) => return Ok(Some(frame)),
                    Err(error) => format!("the page sent what the driver cannot read: {error}"),
                }
            }
            Ok(Some(PageEvent::Ended)) => "the app closed the connection".to_owned(),
            Ok(None) => return Ok(None),
            Err(why) => why,
        };
        self.broken = Some(why.clone());
        Err(why)
    }
}

impl Wire for PageConnection {
    fn withdraw(&mut self, line: &[u8]) {
        // The page takes it behind the request, once it runs again; its answer says so.
        let _ = self.post(line);
    }

    fn receive(&mut self, until: Instant) -> std::result::Result<Option<Frame>, String> {
        self.next_frame(until)
    }

    fn keep(&mut self, event: Event) {
        self.events.push(event);
    }
}

impl Transport for PageConnection {
    fn call(&mut self, mut call: Call) -> Result<Reply> {
        let (id, line) = self.requests.line(&call)?;
        let pending_command = self.post(&line)?;
        // A page that is busy takes the line when it runs again, and its caller may stop waiting
        // meanwhile.
        while !call.is_interrupted() {
            let Some(answer) = pending_command.answer_by(Instant::now() + LOOK) else {
                continue;
            };
            match self.taken(answer) {
                Ok(()) => break,
                Err(Error::Timeout { .. }) => {
                    self.withdraw(&super::cancel_line(id)?);
                    return Err(super::unanswered(&call));
                }
                Err(error) => return Err(error),
            }
        }
        let until = Instant::now() + call.longest();
        waiting::answer(self, id, &mut call, until)
    }

    fn ended(&mut self) -> Option<String> {
        self.broken.clone()
    }

    fn take_events(&mut self) -> (Vec<Event>, u64) {
        // Lines already handed over go to the queue first, so nothing the app sent before is left
        // out.
        while let Ok(Some(line)) = self.next_frame(Instant::now()) {
            if let Ok(AppFrame::Event(event)) = PendingReply::default().hear(line) {
                self.events.push(event);
            }
        }
        self.events.take()
    }

    fn keep_events_at_most(&mut self, room: usize) {
        self.events.keep_at_most(room);
    }

    fn clock(&self) -> Duration {
        self.opened.elapsed()
    }
}

impl Drop for PageConnection {
    fn drop(&mut self) {
        // The driver leaves: the page's connection is closed and its handle let go. A session
        // that already broke has nothing to close.
        if self.broken.is_some() {
            return;
        }
        // Both commands share one deadline: a browser that stops answering costs the drop
        // `CLOSE_BUDGET`, not a command timeout each.
        let deadline = Instant::now() + CLOSE_BUDGET;
        let left = || deadline.saturating_duration_since(Instant::now());
        if let Ok(closed) = self.session.post_call(CLOSE, &self.remote, None, left()) {
            let _ = closed.answer();
        }
        let left = left();
        if !left.is_zero() {
            let _ = self.session.command(
                "Runtime.releaseObject",
                json!({ "objectId": self.remote }),
                left,
            );
        }
    }
}
