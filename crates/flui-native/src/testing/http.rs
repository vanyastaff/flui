//! A scripted network stack for the blocking HTTP client (`http::blocking`):
//! it answers each request what a test wrote for it, and its connections block
//! until aborted where the test asks.

use flui_foundation::sync::{CrossThreadCondvar, CrossThreadMutex};
use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering as AtomicOrdering};
use std::time::Duration;

use flui_platform::http::{HeaderName, HeaderValue, Headers, HttpError, HttpRequest, StatusCode};

use crate::http::blocking::coding::Decodes;
use crate::http::blocking::{Abort, Connection, Head, Stack, Upload};

/// The body a scripted connection answers.
#[derive(Clone)]
pub(crate) enum Body {
    /// This many 8-byte chunks, then the end.
    Chunks(usize),
    /// Chunks without end.
    Endless,
    /// These chunks, then the end.
    Sent(VecDeque<Vec<u8>>),
    /// These chunks, then a connection that is lost.
    Lost(VecDeque<Vec<u8>>),
    /// These chunks, then nothing until the connection is aborted.
    Stalled(VecDeque<Vec<u8>>),
}

/// What a scripted connection answers.
#[derive(Clone)]
pub(crate) struct Reply {
    status: u16,
    headers: Headers,
    body: Body,
    /// The connection is made.
    reached: bool,
    silent: bool,
    /// How long the request's own body takes to go out.
    upload: Duration,
    multiplexes: bool,
}

impl Reply {
    pub(crate) fn new(status: u16, body: Body) -> Self {
        Self {
            status,
            headers: Headers::new(),
            body,
            reached: true,
            silent: false,
            upload: Duration::ZERO,
            multiplexes: false,
        }
    }

    /// No head until the connection is aborted.
    pub(crate) fn silent() -> Self {
        Self {
            silent: true,
            ..Self::new(200, Body::Endless)
        }
    }

    /// No connection, and so no byte of the request's body on its way, until
    /// it is aborted.
    pub(crate) fn unreached() -> Self {
        Self {
            reached: false,
            ..Self::new(200, Body::Endless)
        }
    }

    /// The request's body takes `upload` to go out.
    pub(crate) fn after_upload(mut self, upload: Duration) -> Self {
        self.upload = upload;
        self
    }

    /// It comes over a connection that carries many requests.
    pub(crate) fn multiplexed(mut self) -> Self {
        self.multiplexes = true;
        self
    }

    pub(crate) fn header(mut self, name: &str, value: &str) -> Self {
        self.headers.append(
            HeaderName::try_new(name).expect("a token"),
            HeaderValue::try_new(value).expect("a value"),
        );
        self
    }
}

/// What happened to a scripted stack.
#[derive(Default)]
pub(crate) struct Counters {
    /// The requests it was given, in order.
    pub(crate) sent: CrossThreadMutex<Vec<HttpRequest>>,
    /// Chunks the stack read.
    pub(crate) read: AtomicUsize,
    /// Aborts the stack received.
    pub(crate) aborted: AtomicUsize,
    /// Connections dropped: requests whose thread left.
    pub(crate) closed: AtomicUsize,
}

impl Counters {
    /// How many requests the stack was given.
    pub(crate) fn opened(&self) -> usize {
        self.sent.lock().len()
    }
}

/// What a scripted stack answers to one hop of a request.
type Script = dyn Fn(&HttpRequest) -> Result<Reply, HttpError> + Send + Sync;

/// A stack that answers each request what the test's script says.
pub(crate) struct Scripted {
    script: Box<Script>,
    /// An abort takes this long to reach the stack, as a real stack's
    /// shutdown can: what the request's thread does meanwhile shows.
    pub(crate) abort_delay: Duration,
    counters: Arc<Counters>,
}

impl Scripted {
    /// A stack that answers every request `200` with `body`.
    pub(crate) fn new(body: Body) -> (Self, Arc<Counters>) {
        let reply = Reply::new(200, body);
        Self::answering(move |_| Ok(reply.clone()))
    }

    pub(crate) fn answering(
        script: impl Fn(&HttpRequest) -> Result<Reply, HttpError> + Send + Sync + 'static,
    ) -> (Self, Arc<Counters>) {
        let counters = Arc::new(Counters::default());
        let stack = Self {
            script: Box::new(script),
            abort_delay: Duration::ZERO,
            counters: Arc::clone(&counters),
        };
        (stack, counters)
    }
}

/// A scripted stack that says it decodes what its connections answer.
pub(crate) struct Decoding(pub(crate) Scripted);

impl Stack for Decoding {
    const DECODES: Decodes = Decodes::System;

    fn open(&self, request: &HttpRequest) -> Result<Box<dyn Connection>, HttpError> {
        self.0.open(request)
    }
}

/// An abort the connection's blocked calls wait on.
#[derive(Default)]
struct Line {
    aborted: CrossThreadMutex<bool>,
    changed: CrossThreadCondvar,
}

impl Line {
    /// Blocks until the connection is aborted.
    fn await_abort(&self) {
        let mut aborted = self.aborted.lock();
        while !*aborted {
            self.changed.wait(&mut aborted);
        }
    }
}

struct LineAbort {
    line: Arc<Line>,
    delay: Duration,
    counters: Arc<Counters>,
}

impl Abort for LineAbort {
    fn abort(&self) {
        #[expect(
            clippy::disallowed_methods,
            reason = "ADR-0634: the scripted line takes as long as the test says"
        )]
        std::thread::sleep(self.delay);
        self.counters.aborted.fetch_add(1, AtomicOrdering::SeqCst);
        *self.line.aborted.lock() = true;
        self.line.changed.notify_all();
    }
}

struct ScriptedConnection {
    reply: Reply,
    has_body: bool,
    abort_delay: Duration,
    line: Arc<Line>,
    counters: Arc<Counters>,
}

impl ScriptedConnection {
    fn aborted(&self) -> bool {
        *self.line.aborted.lock()
    }
}

impl Drop for ScriptedConnection {
    fn drop(&mut self) {
        self.counters.closed.fetch_add(1, AtomicOrdering::SeqCst);
    }
}

impl Stack for Scripted {
    const DECODES: Decodes = Decodes::Client;

    fn open(&self, request: &HttpRequest) -> Result<Box<dyn Connection>, HttpError> {
        self.counters.sent.lock().push(request.clone());
        Ok(Box::new(ScriptedConnection {
            reply: (self.script)(request)?,
            has_body: !request.body.is_empty(),
            abort_delay: self.abort_delay,
            line: Arc::default(),
            counters: Arc::clone(&self.counters),
        }))
    }
}

impl Connection for ScriptedConnection {
    fn aborter(&self) -> Arc<dyn Abort> {
        Arc::new(LineAbort {
            line: Arc::clone(&self.line),
            delay: self.abort_delay,
            counters: Arc::clone(&self.counters),
        })
    }

    fn send(&mut self, upload: &dyn Fn(Upload)) -> Result<Head, HttpError> {
        if self.reply.reached {
            if self.has_body {
                upload(Upload::Started);
            }
            #[expect(
                clippy::disallowed_methods,
                reason = "ADR-0634: the scripted upload takes as long as the test says"
            )]
            std::thread::sleep(self.reply.upload);
            if self.has_body {
                upload(Upload::Finished);
            }
        }
        if self.reply.silent || !self.reply.reached {
            self.line.await_abort();
        }
        if self.aborted() {
            return Err(HttpError::Connect {
                detail: "aborted".to_owned(),
            });
        }
        Ok(Head {
            status: StatusCode::try_new(self.reply.status)?,
            headers: self.reply.headers.clone(),
        })
    }

    fn read(&mut self) -> Result<Option<Vec<u8>>, HttpError> {
        if self.aborted() {
            return Err(HttpError::Protocol {
                detail: "aborted".to_owned(),
            });
        }
        let chunk = match &mut self.reply.body {
            Body::Endless => Some(vec![7; 8]),
            Body::Chunks(0) => None,
            Body::Chunks(left) => {
                *left -= 1;
                Some(vec![7; 8])
            }
            Body::Sent(chunks) => chunks.pop_front(),
            Body::Lost(chunks) => match chunks.pop_front() {
                None => {
                    return Err(HttpError::Protocol {
                        detail: "lost".to_owned(),
                    });
                }
                chunk => chunk,
            },
            Body::Stalled(chunks) => match chunks.pop_front() {
                None => {
                    self.line.await_abort();
                    return Err(HttpError::Protocol {
                        detail: "aborted".to_owned(),
                    });
                }
                chunk => chunk,
            },
        };
        if chunk.is_some() {
            self.counters.read.fetch_add(1, AtomicOrdering::SeqCst);
        }
        Ok(chunk)
    }

    fn multiplexes(&self) -> bool {
        self.reply.multiplexes
    }
}
