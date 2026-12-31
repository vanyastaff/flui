//! An [`HttpClient`] over a blocking network stack: each request runs on one
//! of the client's threads and answers through shared state, so its future
//! and its body need no runtime of the caller's.
//!
//! What a request means is decided here, over what the stack answers, so it
//! is one thing on every host that has a blocking stack: the redirects it
//! follows ([`HttpRequest::follow`]), the codings it offers and takes back
//! (`coding`), its time limits (`watchdog`), and how many requests one server
//! is sent at once (`workers`), and which answers come from the disk
//! (`serving`, `kept`).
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
mod kept;
mod serving;
mod watchdog;
mod workers;

use std::sync::Arc;
use std::time::Instant;

use flui_platform::http::{
    Headers, HttpAuthority, HttpClient, HttpError, HttpFuture, HttpRequest, HttpResponse,
    StatusCode,
};

use self::coding::Decodes;
use self::exchange::{Exchange, HeadFuture};
use self::kept::Era;
pub use self::kept::KeptAnswers;
use self::serving::{DISK, Service, Serving};
use self::workers::Workers;

/// Body chunks a response holds unread before the worker waits for the
/// reader.
pub(crate) const CHUNKS_IN_FLIGHT: usize = 4;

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
    service: Arc<Service<S>>,
    workers: Arc<Workers>,
    /// What [`HttpClient::authority`] names.
    authority: Arc<()>,
}

impl<S: Stack> BlockingClient<S> {
    /// A client that keeps the answers a request asks to keep in `kept`, and
    /// none without it.
    pub(crate) fn new(stack: S, kept: Option<Arc<KeptAnswers>>) -> Self {
        Self::with_workers(stack, kept, Workers::new(workers::IDLE))
    }

    fn with_workers(stack: S, kept: Option<Arc<KeptAnswers>>, workers: Workers) -> Self {
        let unwanted = kept.clone().filter(|kept| !kept.keeps_any());
        let client = Self {
            service: Arc::new(Service {
                stack,
                kept,
                watchdog: Arc::default(),
            }),
            workers: Arc::new(workers),
            authority: Arc::default(),
        };
        if let Some(kept) = unwanted {
            // Refused, an earlier run's answers stay until the next one.
            let _ = client.forget(kept);
        }
        client
    }

    /// Has a thread remove all that is in `kept`; what it says of it comes on the channel.
    fn forget(
        &self,
        kept: Arc<KeptAnswers>,
    ) -> Result<tokio::sync::oneshot::Receiver<Result<(), HttpError>>, HttpError> {
        let (gone, is_gone) = tokio::sync::oneshot::channel();
        let job = Box::new(move |_: &workers::Place<'_>| {
            // Nobody may wait for it, and it is done all the same.
            let _ = gone.send(kept.forget().map_err(|error| HttpError::Host {
                detail: format!("removing the kept answers: {error}"),
            }));
            None
        });
        self.workers.run(DISK, job).map(|()| is_gone)
    }
}

impl<S> Drop for BlockingClient<S> {
    fn drop(&mut self) {
        self.workers.close();
        self.service.watchdog.close();
    }
}

impl<S: Stack> HttpClient for BlockingClient<S> {
    fn authority(&self) -> HttpAuthority {
        HttpAuthority::of(&self.authority)
    }

    fn send(&self, request: HttpRequest) -> HttpFuture<HttpResponse> {
        let first = self.service.first_of(&request).to_owned();
        let body_limit = request.body_limit;
        let era = (self.service.kept.as_ref()).map_or_else(Era::default, |kept| kept.era());
        let exchange = Arc::new(Exchange::new(request, Instant::now(), era));
        if let Err(error) = self.service.watchdog.watch(&exchange) {
            return failed(error);
        }
        let head = HeadFuture::new(Arc::clone(&exchange), body_limit);
        let job = self.service.job_at(&first, Serving(exchange));
        if let Err(error) = self.workers.run(&first, job) {
            return failed(error);
        }
        Box::pin(head)
    }

    fn forget_kept(&self) -> HttpFuture<()> {
        let Some(kept) = self.service.kept.clone() else {
            return Box::pin(std::future::ready(Ok(())));
        };
        match self.forget(kept) {
            Ok(is_gone) => {
                Box::pin(async move { is_gone.await.unwrap_or(Err(HttpError::Cancelled)) })
            }
            Err(error) => Box::pin(std::future::ready(Err(error))),
        }
    }
}

fn failed(error: HttpError) -> HttpFuture<HttpResponse> {
    Box::pin(std::future::ready(Err(error)))
}

#[cfg(test)]
mod tests;
