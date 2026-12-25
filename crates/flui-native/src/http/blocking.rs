//! An [`HttpClient`] over a blocking network stack: each request runs on one
//! of the client's threads and answers through shared state, so its future
//! and its body need no runtime of the caller's.
//!
//! What a request means is decided here, over what the stack answers, so it
//! is one thing on every host that has a blocking stack: the redirects it
//! follows ([`HttpRequest::follow`]), the codings it offers and takes back
//! (`coding`), its time limits (`watchdog`), and how many requests one server
//! is sent at once (`workers`).
//!
//! The body travels through a queue of [`CHUNKS_IN_FLIGHT`] chunks: the
//! worker reads the next chunk only when the reader made room, so a reader
//! that stops reading stops the download. Dropping the request's future
//! before its head, or its body before the end, aborts the connection from
//! the dropping thread. The client's watchdog thread aborts it with
//! [`HttpError::Timeout`] at the request's deadline, which counts from the
//! send and so while it waits for a place too, and once the server is silent
//! past the idle limit. Either way the worker leaves the request at its next
//! step, a wait for room included.
//!
//! The stack is a [`Stack`]: `ureq`, WinHTTP, `NSURLSession`, Android's
//! `HttpURLConnection`, a scripted one in the tests beside this file.

mod body;
pub(crate) mod coding;
mod exchange;
mod watchdog;
mod workers;

use std::sync::Arc;
use std::time::Instant;

use flui_platform::http::{
    HeaderName, HeaderValue, Headers, HttpAuthority, HttpClient, HttpError, HttpFuture,
    HttpRequest, HttpResponse, StatusCode,
};

use self::body::{Body, Wire};
use self::coding::{Decodes, Offered};
use self::exchange::{Exchange, HeadFuture};
use self::watchdog::Watchdog;
use self::workers::{Job, Moved, Place, Workers};
use crate::http::decoded::sent_length;

/// Body chunks a response holds unread before the worker waits for the
/// reader.
pub(crate) const CHUNKS_IN_FLIGHT: usize = 4;

/// The longest body of a redirect that is read, so that its connection can be
/// used again; with a longer one, or one of no known length, another
/// connection costs less than waiting for it.
const REDIRECT_BODY: u64 = 16 * 1024;

/// A response's status and headers.
pub(crate) struct Head {
    pub(crate) status: StatusCode,
    pub(crate) headers: Headers,
}

/// A blocking network stack, which sends one request and follows nothing: it
/// answers a redirect as it answers any status, and keeps no cookie.
///
/// It has no time limit of its own on what the server owes: the client counts
/// the server's silence on every host alike.
pub(crate) trait Stack: Send + Sync + 'static {
    /// Who decodes its bodies.
    const DECODES: Decodes;

    /// The connection for `request`, not yet sent. Runs on a worker, and waits
    /// for no server.
    ///
    /// # Errors
    ///
    /// The stack's own failure.
    fn open(&self, request: &HttpRequest) -> Result<Box<dyn Connection>, HttpError>;
}

/// One request's connection, used from its worker.
///
/// Its errors name what failed, whenever that was: the client knows whether
/// the head had arrived, and what a failure means then.
pub(crate) trait Connection: Send {
    /// What aborts this connection from another thread.
    fn aborter(&self) -> Arc<dyn Abort>;

    /// Send the request and read the response's head. Blocks.
    ///
    /// `upload` is told how far the request's own body is, which the server
    /// is not waited for; of a request without one it may be told nothing.
    ///
    /// # Errors
    ///
    /// What the stack reports; an aborted connection fails here.
    fn send(&mut self, upload: &dyn Fn(Upload)) -> Result<Head, HttpError>;

    /// The body's next chunk, `None` at its end. Blocks.
    ///
    /// # Errors
    ///
    /// What the stack reports; an aborted connection fails here.
    fn read(&mut self) -> Result<Option<Vec<u8>>, HttpError>;

    /// Whether the connection carries other requests beside this one, as
    /// HTTP/2's does; `false` while the stack cannot tell. Asked once the head
    /// arrived, and again once the body ended.
    fn multiplexes(&self) -> bool;
}

/// How far a request's own body is on its way.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Upload {
    /// The server was reached, and the body starts to go out.
    Started,
    /// The last of it went out.
    Finished,
}

/// Aborts a connection from any thread: its blocked call fails at once.
pub(crate) trait Abort: Send + Sync {
    /// Abort the connection; harmless once it ended.
    fn abort(&self);
}

/// An [`HttpClient`] over `S`.
pub(crate) struct BlockingClient<S> {
    stack: Arc<S>,
    workers: Arc<Workers>,
    watchdog: Arc<Watchdog>,
    /// What [`HttpClient::authority`] names.
    authority: Arc<()>,
}

impl<S: Stack> BlockingClient<S> {
    pub(crate) fn new(stack: S) -> Self {
        Self::with_workers(stack, Workers::new(workers::IDLE))
    }

    fn with_workers(stack: S, workers: Workers) -> Self {
        Self {
            stack: Arc::new(stack),
            workers: Arc::new(workers),
            watchdog: Arc::default(),
            authority: Arc::default(),
        }
    }
}

impl<S> Drop for BlockingClient<S> {
    fn drop(&mut self) {
        self.workers.close();
        self.watchdog.close();
    }
}

impl<S: Stack> HttpClient for BlockingClient<S> {
    fn authority(&self) -> HttpAuthority {
        HttpAuthority::of(&self.authority)
    }

    fn send(&self, request: HttpRequest) -> HttpFuture<HttpResponse> {
        let origin = request.url.origin().to_owned();
        let body_limit = request.body_limit;
        let exchange = Arc::new(Exchange::new(request, Instant::now()));
        if let Err(error) = self.watchdog.watch(&exchange) {
            return failed(error);
        }
        let head = HeadFuture::new(Arc::clone(&exchange), body_limit);
        let job = job(Arc::clone(&self.stack), Serving(exchange));
        if let Err(error) = self.workers.run(&origin, job) {
            return failed(error);
        }
        Box::pin(head)
    }
}

fn failed(error: HttpError) -> HttpFuture<HttpResponse> {
    Box::pin(std::future::ready(Err(error)))
}

/// A worker's hold of an exchange: one it leaves by a panic, or never took,
/// ends as cancelled rather than keep its caller waiting.
struct Serving(Arc<Exchange>);

impl Drop for Serving {
    fn drop(&mut self) {
        self.0.finish(Some(HttpError::Cancelled));
    }
}

/// What a thread does with an exchange. The request waits in the exchange, so
/// one that is stopped gives it up at once, whenever its job's turn comes.
fn job<S: Stack>(stack: Arc<S>, serving: Serving) -> Job {
    Box::new(move |place| serve(stack, serving, place))
}

/// Runs the exchange's request to its end: answers its head, then queues its
/// body for the reader. A redirect to another origin is that origin's to
/// serve.
fn serve<S: Stack>(stack: Arc<S>, serving: Serving, place: &Place<'_>) -> Option<Moved> {
    let exchange = &*serving.0;
    // Nobody waits for a request that is gone since it was queued.
    let mut request = exchange.take_request()?;
    let (wire, head, offered) = loop {
        let from = request.url.clone();
        match hop(stack.as_ref(), &mut request, exchange, place) {
            Ok(Hop::Answered(wire, head, offered)) => break (wire, head, offered),
            Ok(Hop::Redirected) if request.url.origin() == from.origin() => {}
            Ok(Hop::Redirected) => {
                let origin = Arc::from(request.url.origin());
                exchange.put_back(request);
                return Some(Moved {
                    origin,
                    job: job(stack, serving),
                });
            }
            Err(error) => {
                exchange.answer(Err(error));
                return None;
            }
        }
        if exchange.is_over() {
            return None;
        }
    };
    let Head {
        status,
        mut headers,
    } = head;
    let mut body = if request.has_body(status) {
        Body::of(wire, &mut headers, offered)
    } else {
        // The head describes the body a `GET` would answer.
        Body::AsRead(wire)
    };
    // By the length the reader is told: a coded body's says nothing of the
    // document's.
    if let Err(error) = request.admit_head(status, &headers) {
        exchange.answer(Err(error));
        return None;
    }
    drop(request);
    if !exchange.answer(Ok(Head { status, headers })) {
        return None;
    }
    loop {
        match body.read() {
            Ok(Some(chunk)) => {
                if !exchange.push(chunk) {
                    return None;
                }
            }
            Ok(None) => {
                body.tell(place);
                exchange.finish(None);
                return None;
            }
            Err(error) => {
                exchange.finish(Some(error));
                return None;
            }
        }
    }
}

/// What sending a request once came to.
enum Hop<'a> {
    /// The answer for the caller, the body to read, and what the request
    /// offered.
    Answered(Wire<'a>, Head, Offered),
    /// A redirect: the request is now the next to send.
    Redirected,
}

/// Has a body whose type the application did not give go out as bytes of no
/// known type (RFC 9110 §8.3): two systems would call it a form's fields.
fn name_the_body(request: &mut HttpRequest) {
    const CONTENT_TYPE: &str = "content-type";

    if !request.body.is_empty() && request.headers.get(CONTENT_TYPE).is_none() {
        request.headers.append(
            HeaderName::try_new(CONTENT_TYPE).expect("BUG: a header's name is a token"),
            HeaderValue::try_new("application/octet-stream")
                .expect("BUG: a media type is a header value"),
        );
    }
}

/// Sends `request` once.
fn hop<'a, S: Stack>(
    stack: &S,
    request: &mut HttpRequest,
    exchange: &'a Exchange,
    place: &Place<'_>,
) -> Result<Hop<'a>, HttpError> {
    let offered = coding::offer(request, S::DECODES);
    name_the_body(request);
    let mut connection = stack.open(request)?;
    if !exchange.arm(connection.aborter()) {
        return Err(HttpError::Cancelled);
    }
    // A server that is not reached is silent too.
    exchange.listen();
    let head = connection.send(&|upload| match upload {
        Upload::Started => exchange.heard(),
        Upload::Finished => exchange.listen(),
    });
    exchange.heard();
    let head = head?;
    if connection.multiplexes() {
        place.multiplexes(true);
    }
    let mut wire = Wire::new(connection, exchange);
    let has_body = request.has_body(head.status);
    if !request.follow(head.status, &head.headers)? {
        return Ok(Hop::Answered(wire, head, offered));
    }
    let length = if has_body {
        sent_length(&head.headers)
    } else {
        Some(0)
    };
    if length.is_some_and(|length| length <= REDIRECT_BODY) {
        // A connection lost inside it was not needed any more: the redirect
        // was answered. A server silent inside it is a silent server.
        while let Ok(Some(_)) = wire.read() {}
    }
    Ok(Hop::Redirected)
}

#[cfg(test)]
mod tests;
