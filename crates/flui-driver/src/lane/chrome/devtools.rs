//! One DevTools session with one tab of a browser, over the two pipes the driver alone holds
//! (ADR-0531 §2, §5, §6), which the lane and the page's connection both ask through a [`Session`].
//!
//! - **Two threads that block.** One writes what the callers hand over, one reads. What they share
//!   is one `State`: the commands awaited by number, which are never reused, the page's document,
//!   and the first reason the session broke. No lock is held over a read or a write.
//! - **Bounded.** A message read is at most [`MAX_MESSAGE`] bytes, a longer one is skipped as it
//!   comes; at most [`MAX_PENDING`] commands and [`MAX_MESSAGE`] bytes wait to be written; the page's lines
//!   wait for its connection at most [`PAGE_ROOM`] at a time and [`PAGE_BYTES`] in all, past which
//!   its connection is broken with why, rather than the pipe left unread, which would starve the
//!   lane's answers. Every command has a deadline.
//! - **One record of the break,** the first, which answers every caller, waiting and later.
//! - **The app's document alone.** What the driver calls in the page, it calls in the execution
//!   context of the top document of the app's origin, and what a page reports counts from there. As
//!   that document ends (replaced, its renderer crashed, its tab closed), every command that awaits
//!   an answer from it hears so, and the lane learns that nothing it pressed is held any more.
//! - **It ends in bounded time.** The writer is told to end, the browser is ended, and each thread
//!   is taken out of the call it is blocked in ([`stop`]).

use std::any::Any;
use std::collections::BTreeMap;
use std::io::{self, Read, Write};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, SyncSender, TrySendError};
use std::sync::{Arc, OnceLock};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use flui_foundation::panic::{FirstPanic, discard_payload};
use flui_foundation::sync::CrossThreadMutex;
use flui_protocol::framing::MAX_PAYLOAD;
use serde_json::{Map, Value, json};

use crate::error::{Error, Result};
use crate::page_launch::PageOrigin;

/// How long a command may wait for its answer unless its caller names another bound.
pub(crate) const COMMAND_TIMEOUT: Duration = Duration::from_secs(10);

/// The longest message read from the browser, and the most bytes that wait to be written to it: the
/// base64 of a screenshot, or of a payload of the protocol's longest, and its envelope. Chrome takes
/// messages of 100 MiB, and stops reading at a longer one.
pub const MAX_MESSAGE: usize = 96 << 20;
const _: () = assert!(MAX_MESSAGE as u64 > MAX_PAYLOAD / 3 * 4 + (1 << 20));

/// How many commands may wait for their answers at once.
pub const MAX_PENDING: usize = 64;

/// How many of the page's lines wait for its connection before the connection is broken.
pub const PAGE_ROOM: usize = 1024;

/// How many bytes of the page's lines wait for its connection before the connection is broken.
pub const PAGE_BYTES: usize = MAX_MESSAGE;

/// How long a write may take before the browser is said to have stopped reading.
const WRITE_TIMEOUT: Duration = Duration::from_secs(5);

/// How long a thread may take to end once its browser has.
#[cfg(not(windows))]
const STOP_TIMEOUT: Duration = Duration::from_secs(1);

/// How much is read from the browser at once.
const CHUNK: usize = 64 << 10;

/// How much room a buffer keeps after a message that needed more.
const KEPT_ROOM: usize = 1 << 20;

/// How often the browser is asked again while it opens its tab, or the tab its document.
const RETRY: Duration = Duration::from_millis(20);

/// The page's function that reports to the driver.
const BINDING: &str = "__flui_driver_report";

/// Why a command got no result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Failure {
    /// The browser refused it: its message.
    Refused(String),
    /// No answer came by the deadline: the command may have run.
    Timeout,
    /// Too much waits already ([`MAX_PENDING`], [`MAX_MESSAGE`]).
    Busy,
    /// The document it was for ended, or none is there: why.
    NoDocument(String),
    /// The pipes broke, or the session ended: why.
    Gone(String),
}

impl Failure {
    /// The failure as the driver's error, for the command `method`.
    pub(crate) fn into_error(self, method: &str) -> Error {
        let lane = |message: String| Error::Lane {
            lane: super::NAME.to_owned(),
            unavailable: false,
            message,
        };
        match self {
            Self::Refused(why) => lane(format!("the browser refused `{method}`: {why}")),
            Self::Timeout => Error::Timeout {
                awaited: crate::error::AwaitedCondition::Host,
                effect: None,
                message: format!("the browser did not answer `{method}` in time"),
                retry: flui_protocol::error::Retry::Soon,
            },
            Self::Busy => Error::busy(format!(
                "{MAX_PENDING} commands or {MAX_MESSAGE} bytes already wait for the browser"
            )),
            Self::NoDocument(why) => lane(format!("`{method}` found no app in the page: {why}")),
            Self::Gone(why) => lane(format!("the browser session ended: {why}")),
        }
    }
}

type Answer = std::result::Result<Value, Failure>;

/// What the page's connection hears, in the order the browser sent it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum PageEvent {
    /// A line the app wrote.
    Line(String),
    /// The app ended the connection.
    Ended,
}

/// The page's lines, as the reading thread hands them over.
pub(crate) struct PageLines {
    receiver: Receiver<PageEvent>,
    /// The bytes of the lines handed over and not yet taken.
    bytes: Arc<AtomicUsize>,
    /// Why no more come, once none do.
    failure: Arc<OnceLock<String>>,
}

impl PageLines {
    /// The next event, waiting until `deadline`; `Ok(None)` when none came by then, and `Err` with
    /// why once the lines that came were taken and no more will.
    pub(crate) fn next(&self, deadline: Instant) -> std::result::Result<Option<PageEvent>, String> {
        let left = deadline.saturating_duration_since(Instant::now());
        match self.receiver.recv_timeout(left) {
            Ok(event) => {
                if let PageEvent::Line(line) = &event {
                    self.bytes.fetch_sub(line.len(), Ordering::AcqRel);
                }
                Ok(Some(event))
            }
            Err(RecvTimeoutError::Timeout) => Ok(None),
            Err(RecvTimeoutError::Disconnected) => Err(self
                .failure
                .get()
                .cloned()
                .unwrap_or_else(|| "the browser session ended".to_owned())),
        }
    }
}

/// The page's lines on their way to its connection, within [`PAGE_ROOM`] and [`PAGE_BYTES`].
struct Forward {
    /// Whether the page has a connection of the driver's, which its document takes along as it ends.
    is_connected: bool,
    /// `None` once the connection broke: nothing more is handed over.
    sender: Option<SyncSender<PageEvent>>,
    bytes: Arc<AtomicUsize>,
    failure: Arc<OnceLock<String>>,
}

impl Forward {
    fn push(&mut self, event: PageEvent) {
        let Some(sender) = &self.sender else {
            return;
        };
        let size = match &event {
            PageEvent::Line(line) => line.len(),
            PageEvent::Ended => 0,
        };
        if self.bytes.load(Ordering::Acquire).saturating_add(size) > PAGE_BYTES {
            return self.fail(&format!(
                "the page sent more than {PAGE_BYTES} bytes of lines the driver did not read"
            ));
        }
        self.bytes.fetch_add(size, Ordering::AcqRel);
        if let Err(error) = sender.try_send(event) {
            self.bytes.fetch_sub(size, Ordering::AcqRel);
            // The other failure is a connection that went, which reads no lines.
            if matches!(error, TrySendError::Full(_)) {
                self.fail(&format!(
                    "the page sent more than {PAGE_ROOM} lines the driver did not read"
                ));
            }
        }
    }

    /// Breaks the page's connection with `why`, the first reason kept: it hears of it once it took
    /// the lines before.
    fn fail(&mut self, why: &str) {
        if self.sender.take().is_some() {
            let _ = self.failure.set(why.to_owned());
        }
    }
}

/// A command waiting for its answer.
struct Pending {
    deadline: Instant,
    /// Whether the app's document is to answer it, or input to it.
    is_of_document: bool,
    reply: SyncSender<Answer>,
}

/// Whom a command is for.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Addressee {
    /// The browser, whatever the tab shows.
    Browser,
    /// The app's document, whichever it is.
    App,
    /// The app's document that is there once this many have ended, and no later one.
    Document { ended: u64 },
}

/// The app's document in the tab.
struct Document {
    /// The tab's top frame.
    frame: String,
    /// The origin the app is served at, once it was sent there.
    origin: Option<PageOrigin>,
    /// The execution context the app's scripts run in; `None` while the tab shows no document of it.
    context: Option<u64>,
    /// How many documents of the app have ended.
    ended: u64,
    /// Why the last one did.
    why: String,
}

/// What the two threads and the callers share: see the [module docs](self).
struct State {
    next_id: u64,
    pending: BTreeMap<u64, Pending>,
    /// The bytes handed over and not yet written.
    unwritten: usize,
    /// Since when a message is being written.
    writing: Option<Instant>,
    /// Why the session broke, once it did.
    broken: Option<String>,
    /// The flat session attached to the tab, once it is.
    tab: String,
    document: Document,
    page: Forward,
}

impl State {
    /// Breaks the session with `why`, the first reason kept: every caller hears it.
    fn break_with(&mut self, why: &str) {
        if self.broken.is_some() {
            return;
        }
        self.broken = Some(why.to_owned());
        for (_, waiting) in std::mem::take(&mut self.pending) {
            let _ = waiting.reply.try_send(Err(Failure::Gone(why.to_owned())));
        }
        self.end_document(why);
        self.page.fail(why);
    }

    /// Ends the app's document with `why`: what it was to answer hears so, its connection too.
    fn end_document(&mut self, why: &str) {
        if self.document.context.take().is_none() {
            return;
        }
        self.document.ended += 1;
        why.clone_into(&mut self.document.why);
        self.pending.retain(|_, waiting| {
            if waiting.is_of_document {
                let _ = waiting
                    .reply
                    .try_send(Err(Failure::NoDocument(why.to_owned())));
            }
            !waiting.is_of_document
        });
        if self.page.is_connected {
            self.page.fail(why);
        }
    }

    /// Takes in what `message` of the browser's says, and answers what a dialog it opened says, which blocks
    /// its page until it is closed.
    fn heard(&mut self, mut message: Value) -> Option<String> {
        if let Some(id) = message.get("id").and_then(Value::as_u64) {
            // A late answer to a command nobody waits for has no place here any more.
            if let Some(waiting) = self.pending.remove(&id) {
                let _ = waiting.reply.try_send(outcome(message));
            }
            return None;
        }
        let of_tab = message.get("sessionId").and_then(Value::as_str) == Some(&self.tab);
        let mut params = message.get_mut("params").map_or(Value::Null, Value::take);
        let method = message.get("method").and_then(Value::as_str)?;
        if !of_tab {
            // The browser's own events: only the tab's detaching concerns the session.
            if method == "Target.detachedFromTarget"
                && params.get("sessionId").and_then(Value::as_str) == Some(&self.tab)
            {
                self.end_document("the page's tab closed");
            }
            return None;
        }
        let context = || params.get("executionContextId").and_then(Value::as_u64);
        match method {
            "Runtime.bindingCalled"
                if self.document.context.is_some()
                    && context() == self.document.context
                    && params.get("name").and_then(Value::as_str) == Some(BINDING) =>
            {
                if let Some(Value::String(line)) = params.get_mut("payload").map(Value::take) {
                    self.page.push(if line.is_empty() {
                        PageEvent::Ended
                    } else {
                        PageEvent::Line(line)
                    });
                }
            }
            "Runtime.executionContextCreated" => self.context_created(&params["context"]),
            "Runtime.executionContextDestroyed" if context() == self.document.context => {
                self.end_document(REPLACED);
            }
            "Runtime.executionContextsCleared" => self.end_document(REPLACED),
            "Inspector.targetCrashed" => self.end_document("the page's renderer crashed"),
            "Inspector.detached" => self.end_document("the page's tab was detached"),
            "Page.javascriptDialogOpening" => {
                let said = params.get("message").and_then(Value::as_str);
                return Some(said.unwrap_or_default().to_owned());
            }
            _ => {}
        }
        None
    }

    /// Takes the execution context as the app's where it is the one its scripts run in: the default
    /// one of the top frame, of the app's origin as the browser says it.
    fn context_created(&mut self, context: &Value) {
        let made_for = |key: &str| context.pointer(&format!("/auxData/{key}"));
        let is_tops = made_for("isDefault").and_then(Value::as_bool) == Some(true)
            && made_for("frameId").and_then(Value::as_str) == Some(&self.document.frame);
        if !is_tops {
            return;
        }
        self.end_document(REPLACED);
        let is_apps = self
            .document
            .origin
            .as_ref()
            .zip(context.get("origin").and_then(Value::as_str))
            .is_some_and(|(app, origin)| app.as_str() == origin);
        self.document.context = context
            .get("id")
            .and_then(Value::as_u64)
            .filter(|_| is_apps);
    }
}

/// Why a document ended that another took the place of.
const REPLACED: &str = "the page was loaded again or left the app";

/// Why there is no document before the first.
const NOT_LOADED: &str = "the app's page is not loaded";

/// An answer as its command's outcome.
fn outcome(mut message: Value) -> Answer {
    match message.get("error") {
        None => Ok(message.get_mut("result").map_or(Value::Null, Value::take)),
        Some(error) => Err(Failure::Refused(
            error
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("an error")
                .to_owned(),
        )),
    }
}

/// A message for the writing thread.
enum Outgoing {
    Message {
        id: u64,
        deadline: Instant,
        text: String,
    },
    /// The session ends: the browser's end of the pipe closes.
    End,
}

/// One session: see the [module docs](self). It ends when its last handle goes, and with it what it
/// was given to own (the browser and the page's server).
#[derive(Clone)]
pub(crate) struct Session {
    inner: Arc<Inner>,
}

struct Inner {
    link: Arc<CrossThreadMutex<State>>,
    outbox: Sender<Outgoing>,
    threads: Vec<JoinHandle<()>>,
    /// What ends before the threads are waited for.
    owned: Option<Box<dyn Any + Send + Sync>>,
}

impl Drop for Inner {
    fn drop(&mut self) {
        // A browser whose pipe closes ends by itself; it is not waited for.
        let _ = self.outbox.send(Outgoing::End);
        drop(self.owned.take());
        for thread in self.threads.drain(..) {
            stop(thread);
        }
    }
}

/// Waits for `thread`, whose browser ended.
///
/// Nothing else holds the other ends of the pipes as a rule, so the call it is blocked in has failed or is
/// about to. On macOS a program started by another thread between a pipe's making and its marking as
/// closed for other programs keeps an end for as long as it runs: the thread is then left to its call.
#[cfg(not(windows))]
fn stop(thread: JoinHandle<()>) {
    let until = Instant::now() + STOP_TIMEOUT;
    while !thread.is_finished() {
        if Instant::now() >= until {
            return;
        }
        #[expect(
            clippy::disallowed_methods,
            reason = "ADR-0634: std joins a thread without a limit or not at all"
        )]
        thread::sleep(Duration::from_millis(1));
    }
    let _ = thread.join();
}

/// Waits for `thread`, whose browser ended, taking it out of the call it is blocked in: a program
/// this process started at the same moment as the browser may hold the other end of its pipe, and
/// would keep the call waiting for as long as it runs.
#[cfg(windows)]
#[expect(
    unsafe_code,
    reason = "cancels a blocked call of a thread that is held"
)]
fn stop(thread: JoinHandle<()>) {
    use std::os::windows::io::AsRawHandle as _;

    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::System::IO::CancelSynchronousIo;

    // Again until it is gone: the thread may be on its way into the call as it is cancelled.
    while !thread.is_finished() {
        // SAFETY: the handle of a thread this owns, open until the join below.
        let _ = unsafe { CancelSynchronousIo(HANDLE(thread.as_raw_handle())) };
        #[expect(
            clippy::disallowed_methods,
            reason = "ADR-0634: Windows does not tell when a thread enters a call that can be cancelled"
        )]
        thread::sleep(Duration::from_millis(2));
    }
    let _ = thread.join();
}

impl Session {
    /// Attaches to the first tab of the browser that reads `commands` and writes `messages`, which may
    /// still be starting: it has until `ready_by`. `owned` ends with the session.
    ///
    /// # Errors
    ///
    /// The browser's failure, or its end.
    pub(crate) fn attach(
        commands: impl Write + Send + 'static,
        messages: impl Read + Send + 'static,
        owned: Option<Box<dyn Any + Send + Sync>>,
        ready_by: Instant,
    ) -> Result<(Self, PageLines)> {
        let (sender, receiver) = mpsc::sync_channel::<PageEvent>(PAGE_ROOM);
        let bytes = Arc::new(AtomicUsize::new(0));
        let failure = Arc::new(OnceLock::new());
        let link = Arc::new(CrossThreadMutex::new(State {
            next_id: 1,
            pending: BTreeMap::new(),
            unwritten: 0,
            writing: None,
            broken: None,
            tab: String::new(),
            document: Document {
                frame: String::new(),
                origin: None,
                context: None,
                ended: 0,
                why: NOT_LOADED.to_owned(),
            },
            page: Forward {
                is_connected: false,
                sender: Some(sender),
                bytes: Arc::clone(&bytes),
                failure: Arc::clone(&failure),
            },
        }));
        let (outbox, inbox) = mpsc::channel();
        let mut inner = Inner {
            link: Arc::clone(&link),
            outbox: outbox.clone(),
            threads: Vec::with_capacity(2),
            owned,
        };
        inner.threads.push(started("flui-driver-to-chrome", &link, {
            let link = Arc::clone(&link);
            move || write_all(commands, &inbox, &link)
        })?);
        inner
            .threads
            .push(started("flui-driver-from-chrome", &link, {
                let link = Arc::clone(&link);
                move || read_all(messages, &outbox, &link)
            })?);
        let session = Self {
            inner: Arc::new(inner),
        };
        session.attach_to_tab(ready_by)?;
        let lines = PageLines {
            receiver,
            bytes,
            failure,
        };
        Ok((session, lines))
    }

    fn attach_to_tab(&self, ready_by: Instant) -> Result<()> {
        let left = || ready_by.saturating_duration_since(Instant::now());
        let ask = |method: &'static str, params: Value| {
            self.command(method, params, left())
                .map_err(|failure| failure.into_error(method))
        };
        let malformed = |what: &str| Error::Lane {
            lane: super::NAME.to_owned(),
            unavailable: false,
            message: format!("the browser {what}"),
        };
        let target = loop {
            let targets = ask("Target.getTargets", json!({}))?;
            let page = targets["targetInfos"].as_array().and_then(|targets| {
                targets
                    .iter()
                    .find(|target| target["type"] == "page")?
                    .get("targetId")?
                    .as_str()
                    .map(str::to_owned)
            });
            match page {
                Some(page) => break page,
                None if Instant::now() >= ready_by => {
                    return Err(malformed("opened no tab to drive"));
                }
                None => {
                    #[expect(
                        clippy::disallowed_methods,
                        reason = "ADR-0634: a browser tells of its tabs only a link that follows every one, which this does not"
                    )]
                    thread::sleep(RETRY);
                }
            }
        };
        let attached = ask(
            "Target.attachToTarget",
            json!({ "targetId": target, "flatten": true }),
        )?;
        attached["sessionId"]
            .as_str()
            .ok_or_else(|| malformed("named no session for its tab"))?
            .clone_into(&mut self.inner.link.lock().tab);
        ask("Page.enable", json!({}))?;
        let tree = ask("Page.getFrameTree", json!({}))?;
        tree.pointer("/frameTree/frame/id")
            .and_then(Value::as_str)
            .ok_or_else(|| malformed("named no frame of its tab"))?
            .clone_into(&mut self.inner.link.lock().document.frame);
        ask("Runtime.enable", json!({}))?;
        ask("Runtime.addBinding", json!({ "name": BINDING }))?;
        Ok(())
    }

    /// Sends the tab to `url`, a page of the app, with `preload` (a function) run in each document
    /// before its own scripts, and waits at most `timeout` until the document loaded.
    ///
    /// # Errors
    ///
    /// The browser's, for one that does not load or is no page of the app in that time.
    pub(crate) fn open(
        &self,
        url: &str,
        origin: PageOrigin,
        preload: &str,
        timeout: Duration,
    ) -> Result<()> {
        const LOADED: &str = "() => new Promise((loaded) => {
            if (document.readyState === 'complete') { loaded(); }
            else { addEventListener('load', () => loaded(), { once: true }); }
        })";
        let until = Instant::now() + timeout;
        self.inner.link.lock().document.origin = Some(origin);
        self.asked(
            "Page.addScriptToEvaluateOnNewDocument",
            json!({ "source": format!("({preload})();") }),
            COMMAND_TIMEOUT,
        )?;
        let navigated = self.asked("Page.navigate", json!({ "url": url }), timeout)?;
        if let Some(why) = navigated.get("errorText").and_then(Value::as_str) {
            return Err(Failure::Refused(format!("{url}: {why}")).into_error("Page.navigate"));
        }
        loop {
            let left = until.saturating_duration_since(Instant::now());
            match self.evaluate(LOADED, &[], left) {
                // The page may load itself again as it starts, and take the call along.
                Err(Failure::NoDocument(why))
                    if !left.is_zero() && [REPLACED, NOT_LOADED].contains(&&*why) =>
                {
                    #[expect(
                        clippy::disallowed_methods,
                        reason = "ADR-0634: a page that replaces itself takes along the call that would tell of its load"
                    )]
                    thread::sleep(RETRY);
                }
                Err(Failure::Refused(_)) if !left.is_zero() => {
                    #[expect(
                        clippy::disallowed_methods,
                        reason = "ADR-0634: a page that replaces itself takes along the call that would tell of its load"
                    )]
                    thread::sleep(RETRY);
                }
                loaded => {
                    return returned(loaded, "Runtime.evaluate").map(drop);
                }
            }
        }
    }

    /// [`Self::command`], its failure as the driver's error.
    pub(crate) fn asked(
        &self,
        method: &'static str,
        params: Value,
        timeout: Duration,
    ) -> Result<Value> {
        self.command(method, params, timeout)
            .map_err(|failure| failure.into_error(method))
    }

    /// Sends `method` with `params` to the tab and waits at most `timeout` for its result.
    pub(crate) fn command(&self, method: &str, params: Value, timeout: Duration) -> Answer {
        self.post(method, params, timeout, Addressee::Browser)?
            .answer()
    }

    /// Hands over an input command for the document that is there once `ended` of the app's have ended
    /// ([`Self::documents_ended`]): what is held in one is not carried into the next.
    ///
    /// # Errors
    ///
    /// [`Failure::NoDocument`] when that document is gone.
    pub(crate) fn post_input(
        &self,
        method: &str,
        params: Value,
        timeout: Duration,
        ended: u64,
    ) -> std::result::Result<PendingCommand, Failure> {
        self.post(method, params, timeout, Addressee::Document { ended })
    }

    /// Calls `function` in the app's document with `arguments`, JavaScript expressions, and awaits what
    /// it returns: its value where `is_value`, else a handle to it.
    fn evaluate_as(
        &self,
        function: &str,
        arguments: &[String],
        is_value: bool,
        timeout: Duration,
    ) -> Answer {
        let expression = format!("({function})({})", arguments.join(", "));
        self.post(
            "Runtime.evaluate",
            json!({
                "expression": expression,
                "awaitPromise": true,
                "returnByValue": is_value,
            }),
            timeout,
            Addressee::App,
        )?
        .answer()
    }

    /// Calls `function` in the app's document with `arguments`, JavaScript expressions, and awaits the
    /// value it returns.
    pub(crate) fn evaluate(
        &self,
        function: &str,
        arguments: &[String],
        timeout: Duration,
    ) -> Answer {
        self.evaluate_as(function, arguments, true, timeout)
    }

    /// Calls `function` in the app's document with `name` and the function that reports a line to the
    /// driver: it answers the page's connection, or nothing while the page has none to give.
    pub(crate) fn connect(
        &self,
        function: &str,
        name: &str,
        timeout: Duration,
    ) -> Result<ConnectReply> {
        let report = format!("(line) => globalThis[{BINDING:?}](line === null ? '' : line)");
        let arguments = [Value::from(name).to_string(), report];
        let ended = self.documents_ended();
        let object = match self.evaluate_as(function, &arguments, false, timeout) {
            Err(Failure::NoDocument(why)) if why == REPLACED => {
                let why = Failure::NoDocument(why);
                return Ok(ConnectReply::NoDocument(why.into_error("Runtime.evaluate")));
            }
            answer => returned(answer, "Runtime.evaluate")?,
        };
        let Some(connection) = object.get("objectId").and_then(Value::as_str) else {
            return Ok(ConnectReply::NoExport);
        };
        let mut state = self.inner.link.lock();
        if state.document.ended != ended {
            // The connection went with the document that made it.
            let why = Failure::NoDocument(state.document.why.clone());
            return Ok(ConnectReply::NoDocument(why.into_error("Runtime.evaluate")));
        }
        state.page.is_connected = true;
        Ok(ConnectReply::To(connection.to_owned()))
    }

    /// Hands `function` over to be called on the page's object `this` with `argument`, its result
    /// kept by nobody. [`returned`] reads its answer.
    pub(crate) fn post_call(
        &self,
        function: &str,
        this: &str,
        argument: Option<&str>,
        timeout: Duration,
    ) -> std::result::Result<PendingCommand, Failure> {
        let arguments: Vec<Value> = argument
            .iter()
            .map(|argument| json!({ "value": argument }))
            .collect();
        let params = json!({
            "objectId": this,
            "functionDeclaration": function,
            "arguments": arguments,
            "awaitPromise": true,
            "returnByValue": true,
        });
        self.post("Runtime.callFunctionOn", params, timeout, Addressee::App)
    }

    /// How many documents of the app have ended.
    pub(crate) fn documents_ended(&self) -> u64 {
        self.inner.link.lock().document.ended
    }

    /// Hands `method` with `params` to the writing thread, its answer good for `timeout`.
    fn post(
        &self,
        method: &str,
        mut params: Value,
        timeout: Duration,
        to: Addressee,
    ) -> std::result::Result<PendingCommand, Failure> {
        let (reply, answer) = mpsc::sync_channel(1);
        let now = Instant::now();
        let deadline = now.checked_add(timeout).unwrap_or(now + COMMAND_TIMEOUT);
        let mut state = self.inner.link.lock();
        if let Some(why) = &state.broken {
            return Err(Failure::Gone(why.clone()));
        }
        if to != Addressee::Browser {
            let is_gone =
                matches!(to, Addressee::Document { ended } if ended != state.document.ended);
            let Some(context) = state.document.context.filter(|_| !is_gone) else {
                return Err(Failure::NoDocument(state.document.why.clone()));
            };
            if method == "Runtime.evaluate" {
                params["contextId"] = context.into();
            }
        }
        state.pending.retain(|_, waiting| waiting.deadline > now);
        let id = state.next_id;
        let mut message = Map::new();
        message.insert("id".into(), id.into());
        message.insert("method".into(), method.into());
        message.insert("params".into(), params);
        if !state.tab.is_empty() {
            message.insert("sessionId".into(), Value::from(&*state.tab));
        }
        let text = Value::Object(message).to_string();
        if state.pending.len() >= MAX_PENDING
            || state.unwritten.saturating_add(text.len()) > MAX_MESSAGE
        {
            return Err(Failure::Busy);
        }
        state.next_id += 1;
        state.unwritten += text.len();
        state.pending.insert(
            id,
            Pending {
                deadline,
                is_of_document: to != Addressee::Browser,
                reply,
            },
        );
        // Handed over under the lock, so messages go out in the order of their numbers.
        let sent = self
            .inner
            .outbox
            .send(Outgoing::Message { id, deadline, text });
        drop(state);
        sent.map_err(|_| Failure::Gone("the session's thread has ended".to_owned()))?;
        Ok(PendingCommand {
            deadline,
            answer,
            link: Arc::clone(&self.inner.link),
        })
    }
}

/// What the page answered to being connected to.
pub(crate) enum ConnectReply {
    /// Its connection object, by the browser's handle.
    To(String),
    /// It has no export yet.
    NoExport,
    /// The document was replaced, or left the app, as it answered; the error says so.
    NoDocument(Error),
}

/// Starts `run` on a thread named `name`. A panic there (a log subscriber's, say) breaks the session.
fn started(
    name: &str,
    link: &Arc<CrossThreadMutex<State>>,
    run: impl FnOnce() + Send + 'static,
) -> io::Result<JoinHandle<()>> {
    let link = Arc::clone(link);
    thread::Builder::new().name(name.to_owned()).spawn(move || {
        let mut first = FirstPanic::new();
        first.contain(run);
        if let Some(payload) = first.into_payload() {
            link.lock()
                .break_with("a thread of the browser session panicked");
            discard_payload(payload);
        }
    })
}

/// A command on its way to the browser. Dropped, its answer is passed over.
pub(crate) struct PendingCommand {
    deadline: Instant,
    answer: Receiver<Answer>,
    link: Arc<CrossThreadMutex<State>>,
}

impl PendingCommand {
    /// Its answer, or [`Failure::Timeout`] when none came in the time the command may take.
    pub(crate) fn answer(self) -> Answer {
        self.answer_by(self.deadline)
            .unwrap_or(Err(Failure::Timeout))
    }

    /// Its answer, waited for until `until` and no longer than the command may take: `None` when none
    /// came by then.
    pub(crate) fn answer_by(&self, until: Instant) -> Option<Answer> {
        let until = until.min(self.deadline);
        let wait = until.saturating_duration_since(Instant::now());
        match self.answer.recv_timeout(wait) {
            Ok(answer) => Some(answer),
            Err(RecvTimeoutError::Timeout) if until < self.deadline => None,
            Err(RecvTimeoutError::Timeout) => {
                // Whoever gives up looks whether the browser still reads: no other caller may come.
                let mut state = self.link.lock();
                if state
                    .writing
                    .is_some_and(|since| since.elapsed() >= WRITE_TIMEOUT)
                {
                    state.break_with("the browser stopped reading what the driver sends");
                }
                Some(Err(Failure::Timeout))
            }
            // Its deadline passed as another command was handed over.
            Err(RecvTimeoutError::Disconnected) => Some(Err(Failure::Timeout)),
        }
    }
}

/// What the browser's `answer` to a call by `method` says of the function's result.
pub(crate) fn returned(answer: Answer, method: &str) -> Result<Value> {
    let mut evaluated = answer.map_err(|failure| failure.into_error(method))?;
    if let Some(details) = evaluated.get("exceptionDetails") {
        let text = details
            .pointer("/exception/description")
            .or_else(|| details.get("text"))
            .and_then(Value::as_str)
            .unwrap_or("an exception");
        return Err(Error::Lane {
            lane: super::NAME.to_owned(),
            unavailable: false,
            message: format!("the page threw: {text}"),
        });
    }
    Ok(evaluated.get_mut("result").map_or(Value::Null, Value::take))
}

/// The writing thread: each message and the NUL that ends it, in the order handed over.
fn write_all(mut commands: impl Write, inbox: &Receiver<Outgoing>, link: &CrossThreadMutex<State>) {
    while let Ok(Outgoing::Message { id, deadline, text }) = inbox.recv() {
        let is_awaited = {
            let mut state = link.lock();
            let is_awaited = deadline > Instant::now() && state.pending.contains_key(&id);
            if is_awaited {
                state.writing = Some(Instant::now());
            } else {
                // Nobody would hear what it did.
                state.pending.remove(&id);
                state.unwritten -= text.len();
            }
            is_awaited
        };
        if !is_awaited {
            continue;
        }
        let len = text.len();
        let mut bytes = text.into_bytes();
        bytes.push(0);
        let written = commands.write_all(&bytes).and_then(|()| commands.flush());
        drop(bytes);
        let mut state = link.lock();
        state.writing = None;
        state.unwritten -= len;
        if let Err(error) = written {
            state.break_with(&format!("could not write to the browser: {error}"));
            return;
        }
    }
}

/// The reading thread: every message until the browser closes its end.
fn read_all(mut messages: impl Read, outbox: &Sender<Outgoing>, link: &CrossThreadMutex<State>) {
    let mut read: Vec<u8> = Vec::new();
    // How much of `read` holds no NUL.
    let mut searched = 0;
    let mut is_overlong = false;
    let mut chunk = vec![0; CHUNK];
    let why = loop {
        let count = match messages.read(&mut chunk) {
            Ok(0) => break "the browser ended".to_owned(),
            Ok(count) => count,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => break format!("could not read from the browser: {error}"),
        };
        read.extend_from_slice(&chunk[..count]);
        let mut handed = 0;
        while let Some(end) = read[searched..].iter().position(|&byte| byte == 0) {
            let end = searched + end;
            if !std::mem::take(&mut is_overlong)
                && end - handed <= MAX_MESSAGE
                && let Some(message) = crate::browser::parse(&read[handed..end])
            {
                answer_with(link, outbox, message);
            }
            handed = end + 1;
            searched = handed;
        }
        read.drain(..handed);
        if read.len() > MAX_MESSAGE {
            is_overlong = true;
        }
        if is_overlong {
            read.clear();
        }
        if read.is_empty() {
            read.shrink_to(KEPT_ROOM);
        }
        searched = read.len();
    };
    link.lock().break_with(&why);
}

/// Takes `message` in, and dismisses the dialog it tells of: nobody is there to close it.
fn answer_with(link: &CrossThreadMutex<State>, outbox: &Sender<Outgoing>, message: Value) {
    let mut state = link.lock();
    let Some(dialog) = state.heard(message) else {
        return;
    };
    let id = state.next_id;
    state.next_id += 1;
    let deadline = Instant::now() + COMMAND_TIMEOUT;
    let text = json!({
        "id": id,
        "method": "Page.handleJavaScriptDialog",
        "params": { "accept": false },
        "sessionId": state.tab,
    })
    .to_string();
    // Past the bounds the browser reads nothing, and would not read this.
    if state.broken.is_some()
        || state.pending.len() >= MAX_PENDING
        || state.unwritten.saturating_add(text.len()) > MAX_MESSAGE
    {
        return;
    }
    state.unwritten += text.len();
    let (reply, _) = mpsc::sync_channel(1);
    state.pending.insert(
        id,
        Pending {
            deadline,
            is_of_document: false,
            reply,
        },
    );
    let _ = outbox.send(Outgoing::Message { id, deadline, text });
    // A log subscriber is code of the caller's: the lock goes first.
    drop(state);
    tracing::warn!(dialog, "the page opened a dialog; it is dismissed");
}
