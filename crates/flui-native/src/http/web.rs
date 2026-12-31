//! [`FetchClient`]: HTTP through the page's `fetch`.

use std::future::{Future, poll_fn};
use std::pin::{Pin, pin};
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;

use flui_platform::http::{
    BodySource, Headers, HttpAuthority, HttpClient, HttpError, HttpFuture, HttpRequest,
    HttpResponse, ResponseBody, StatusCode,
};
use js_sys::{Array, Promise, Uint8Array};
use tokio::sync::{mpsc, oneshot};
use wasm_bindgen::{JsCast, prelude::*};
use wasm_bindgen_futures::JsFuture;

use super::{decoded::describe_by_system, header_text};

/// Body chunks a response holds unread before the page waits for the reader.
const BODY_CHUNKS_IN_FLIGHT: usize = 4;

/// The longest delay `setTimeout` keeps: a longer one overflows its 32-bit
/// count and fires at once.
const LONGEST_TIMER_MS: f64 = 2_147_483_647.0;

// One request through the page's `fetch`, looked up on `globalThis` when the
// request is sent, so a worker sends too. A failure rejects with a tag:
// 'timeout', 'aborted', or 'connect:' or 'protocol:' followed by the browser's
// message.
#[wasm_bindgen(inline_js = r"
export class FetchExchange {
    constructor(method, url, names, values, body, deadlineMs, idleMs) {
        this.controller = new AbortController();
        this.idleMs = idleMs;
        this.timedOut = false;
        this.reader = undefined;
        this.left = false;
        this.deadline = undefined;
        this.silence = undefined;
        this.passed = new Promise(resolve => { this.pass = resolve; });
        let headers;
        try {
            headers = new Headers();
            names.forEach((name, i) => headers.append(name, values[i]));
        } catch (error) {
            this.answer = Promise.reject('protocol:' + error);
            return;
        }
        if (deadlineMs !== undefined) {
            this.deadline = setTimeout(() => this.expire(), deadlineMs);
        }
        let sent;
        try {
            sent = globalThis.fetch(url, { method, headers, body, signal: this.controller.signal });
        } catch (error) {
            sent = Promise.reject(error);
        }
        const answered = Promise.resolve(sent).then(response => {
            this.heard();
            this.reader = response.body ? response.body.getReader() : undefined;
            // Stopped while the head was on its way: let go of the body.
            if (this.left) this.stop();
            return [response.status, Array.from(response.headers), response.type];
        }, error => { throw this.failure(error, 'connect:'); });
        // A limit ends the wait even where `fetch` ignores the abort.
        this.answer = Promise.race([answered, this.passed.then(() => Promise.reject('timeout'))]);
    }
    // The server owes the next bytes, or no longer does. From its head on: a
    // page is not told when a request leaves the browser's queue for a server
    // that has six already, nor when its body is out.
    listen() {
        if (this.idleMs !== undefined) {
            this.silence = setTimeout(() => this.expire(), this.idleMs);
        }
    }
    heard() { clearTimeout(this.silence); }
    expire() {
        this.timedOut = true;
        this.stop();
        this.pass();
    }
    failure(error, kind) {
        if (this.timedOut) return 'timeout';
        if (this.left) return 'aborted';
        return kind + (error && error.message !== undefined ? error.message : String(error));
    }
    head() { return this.answer; }
    next() {
        if (this.left) return Promise.reject(this.timedOut ? 'timeout' : 'aborted');
        if (!this.reader) return Promise.resolve(undefined);
        this.listen();
        // A stopped reader ends its pending read as if the body ended.
        return this.reader.read().then(({ done, value }) => {
            this.heard();
            if (this.left) throw this.timedOut ? 'timeout' : 'aborted';
            return done ? undefined : value;
        }, error => {
            this.heard();
            throw this.failure(error, 'protocol:');
        });
    }
    stop() {
        this.left = true;
        this.heard();
        this.controller.abort();
        if (this.reader) this.reader.cancel().catch(() => {});
        this.reader = undefined;
    }
    abort() {
        clearTimeout(this.deadline);
        this.stop();
    }
}
")]
extern "C" {
    /// One request in flight.
    type FetchExchange;

    /// Send a `method` request for `url` with the headers `names[i]:
    /// values[i]` and `body`, aborted after `deadline_ms`, and once the body is
    /// silent for `idle_ms`, where they are given.
    #[wasm_bindgen(constructor)]
    fn new(
        method: &str,
        url: &str,
        names: &Array,
        values: &Array,
        body: Option<Uint8Array>,
        deadline_ms: Option<f64>,
        idle_ms: Option<f64>,
    ) -> FetchExchange;

    /// Resolves to `[status, [[name, value], …], type]` when the head
    /// arrives, `type` as the Fetch standard names it.
    #[wasm_bindgen(method)]
    fn head(this: &FetchExchange) -> Promise;

    /// Resolves to the body's next `Uint8Array`, `undefined` at its end.
    #[wasm_bindgen(method)]
    fn next(this: &FetchExchange) -> Promise;

    /// Stop the request and its timer; harmless once it ended.
    #[wasm_bindgen(method)]
    fn abort(this: &FetchExchange);
}

/// An HTTP client over the page's `fetch` (ADR-0280).
///
/// Each request runs in a task of the page and answers through a channel, so
/// the future [`send`](HttpClient::send) returns, and the response's body,
/// are polled on any thread with no runtime of the caller's. Dropping either
/// aborts the request. The browser's own rules apply: a cross-origin request
/// needs the server's CORS consent, forbidden headers are dropped, and a
/// failed connection, TLS handshake or CORS check are one
/// [`HttpError::Connect`], which the page cannot tell apart. The browser does
/// not say when a request leaves its own queue or when its body is out, so the
/// idle limit starts at the response's head: a server that never answers ends
/// the request at its deadline.
///
/// Every clone answers with one [`HttpAuthority`].
#[derive(Clone, Debug, Default)]
pub struct FetchClient {
    /// What [`HttpClient::authority`] names: the page's network stack, as this
    /// client reaches it.
    page: Arc<()>,
}

impl FetchClient {
    /// A client over the page's `fetch`.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }
}

impl HttpClient for FetchClient {
    fn authority(&self) -> HttpAuthority {
        HttpAuthority::of(&self.page)
    }

    fn send(&self, request: HttpRequest) -> HttpFuture<HttpResponse> {
        let (head_tx, head_rx) = oneshot::channel();
        wasm_bindgen_futures::spawn_local(exchange(request, head_tx));
        // A task dropped unanswered is a page that tore it down.
        Box::pin(async move { head_rx.await.unwrap_or(Err(HttpError::Cancelled)) })
    }

    fn forget_kept(&self) -> HttpFuture<()> {
        Box::pin(std::future::ready(Err(HttpError::Host {
            detail: "a page cannot empty the browser's cache".to_owned(),
        })))
    }
}

/// Aborts its exchange when dropped: on every exit of [`exchange`], a reader
/// that left included.
struct Aborting(FetchExchange);

impl Drop for Aborting {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// Sends `request` and answers its head on `head_tx`, then streams its body
/// to the reader; stops as soon as nobody waits.
async fn exchange(
    request: HttpRequest,
    mut head_tx: oneshot::Sender<Result<HttpResponse, HttpError>>,
) {
    let limit = request.body_limit;
    let exchange = Aborting(start(&request));
    let head = JsFuture::from(exchange.0.head());
    let Some(head) = unless_closed(head, poll_fn(|ctx| head_tx.poll_closed(ctx))).await else {
        return;
    };
    let head = head.map_err(failure).and_then(|head| read_head(&head));
    let AnsweredHead {
        status,
        mut headers,
        shared,
    } = match head {
        Ok(head) => head,
        Err(error) => {
            let _ = head_tx.send(Err(error));
            return;
        }
    };
    if request.has_body(status) {
        if shared && request.headers.get("range").is_none() {
            // Another origin's answer shows its length and hides its coding,
            // so the length may be a coded body's.
            headers.remove("content-length");
        }
        describe_by_system(&mut headers);
    }
    if let Err(error) = request.admit_head(status, &headers) {
        let _ = head_tx.send(Err(error));
        return;
    }
    drop(request);
    let (body_tx, body_rx) = mpsc::channel(BODY_CHUNKS_IN_FLIGHT);
    let chunks = Chunks {
        receiver: body_rx,
        ended: false,
    };
    let answered = HttpResponse::new(status, headers, ResponseBody::new(chunks, limit));
    if head_tx.send(Ok(answered)).is_err() {
        return;
    }
    // The page's timer stops the exchange at the deadline, so a reader that
    // stops reading still finds the request's `Timeout` after the chunks it
    // left in the channel.
    loop {
        let next = JsFuture::from(exchange.0.next());
        let chunk = match unless_closed(next, body_tx.closed()).await {
            None => return,
            Some(Ok(value)) if value.is_undefined() => Chunk::End,
            Some(Ok(value)) => match value.dyn_into::<Uint8Array>() {
                Ok(bytes) => Chunk::Bytes(bytes.to_vec()),
                Err(_) => Chunk::Failed(protocol("a body chunk is not bytes")),
            },
            Some(Err(reason)) => Chunk::Failed(failure(reason)),
        };
        let last = !matches!(chunk, Chunk::Bytes(_));
        match body_tx.send(chunk).await {
            Ok(()) if !last => {}
            _ => return,
        }
    }
}

/// The page's exchange for `request`.
fn start(request: &HttpRequest) -> FetchExchange {
    let names = Array::new();
    let values = Array::new();
    for (name, value) in request.headers.iter() {
        names.push(&JsValue::from_str(name.as_str()));
        values.push(&JsValue::from_str(&header_text::of_value(value)));
    }
    let body = (!request.body.is_empty()).then(|| Uint8Array::from(request.body.as_bytes()));
    // A limit past what the timer can hold is no limit.
    let timer = |limit: Duration| {
        Some(limit.as_secs_f64() * 1000.0)
            .filter(|ms| *ms <= LONGEST_TIMER_MS)
            .map(f64::ceil)
    };
    FetchExchange::new(
        request.method.as_str(),
        request.url.as_str(),
        &names,
        &values,
        body,
        timer(request.deadline),
        timer(request.idle_limit),
    )
}

/// A head the page answered.
struct AnsweredHead {
    status: StatusCode,
    headers: Headers,
    /// Another origin's server shares the answer with the page: it shows the
    /// headers the server names and a few beside them.
    shared: bool,
}

/// Reads `[status, [[name, value], …], type]`.
fn read_head(head: &JsValue) -> Result<AnsweredHead, HttpError> {
    let head = head
        .dyn_ref::<Array>()
        .ok_or_else(|| protocol("the head is not an array"))?;
    let status = head
        .get(0)
        .as_f64()
        .filter(|status| status.fract() == 0.0 && (0.0..=f64::from(u16::MAX)).contains(status))
        .ok_or_else(|| protocol("the status is not a number"))?;
    let status = StatusCode::try_new(status as u16)?;
    let entries = head
        .get(1)
        .dyn_into::<Array>()
        .map_err(|_| protocol("the headers are not an array"))?;
    let mut headers = Headers::new();
    for entry in entries.iter() {
        let entry = entry
            .dyn_into::<Array>()
            .map_err(|_| protocol("a header is not a pair"))?;
        let (Some(name), Some(value)) = (entry.get(0).as_string(), entry.get(1).as_string()) else {
            return Err(protocol("a header is not a pair of strings"));
        };
        header_text::append(&mut headers, &name, &value)?;
    }
    Ok(AnsweredHead {
        status,
        headers,
        shared: head.get(2).as_string().as_deref() == Some("cors"),
    })
}

fn protocol(error: impl std::fmt::Display) -> HttpError {
    HttpError::Protocol {
        detail: error.to_string(),
    }
}

/// What a rejection of the page's exchange means to the caller.
fn failure(reason: JsValue) -> HttpError {
    let reason = reason.as_string().unwrap_or_default();
    match reason.as_str() {
        "timeout" => HttpError::Timeout,
        "aborted" => HttpError::Cancelled,
        _ => match reason.strip_prefix("connect:") {
            Some(detail) => HttpError::Connect {
                detail: detail.to_owned(),
            },
            None => protocol(reason.trim_prefix("protocol:")),
        },
    }
}

/// `work`'s output, or `None` once `closed` resolves first.
async fn unless_closed<T>(
    work: impl Future<Output = T>,
    closed: impl Future<Output = ()>,
) -> Option<T> {
    let mut work = pin!(work);
    let mut closed = pin!(closed);
    poll_fn(|ctx| {
        if closed.as_mut().poll(ctx).is_ready() {
            return Poll::Ready(None);
        }
        work.as_mut().poll(ctx).map(Some)
    })
    .await
}

/// What the page forwards of a response's body.
enum Chunk {
    Bytes(Vec<u8>),
    /// The body ended where its server ended it.
    End,
    Failed(HttpError),
}

/// The body chunks the page forwards.
struct Chunks {
    receiver: mpsc::Receiver<Chunk>,
    /// Whether the page reported the body's end or its failure.
    ended: bool,
}

impl BodySource for Chunks {
    fn poll_chunk(
        mut self: Pin<&mut Self>,
        ctx: &mut Context<'_>,
    ) -> Poll<Option<Result<Vec<u8>, HttpError>>> {
        if self.ended {
            return Poll::Ready(None);
        }
        Poll::Ready(match std::task::ready!(self.receiver.poll_recv(ctx)) {
            Some(Chunk::Bytes(bytes)) => Some(Ok(bytes)),
            Some(Chunk::End) => {
                self.ended = true;
                None
            }
            Some(Chunk::Failed(error)) => {
                self.ended = true;
                Some(Err(error))
            }
            // The page tore the task down mid-body.
            None => {
                self.ended = true;
                Some(Err(HttpError::Cancelled))
            }
        })
    }
}
