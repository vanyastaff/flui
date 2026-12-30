//! HTTP as a capability of the host (ADR-0280).
//!
//! A widget acquires [`HttpCapability`] in a lifecycle hook and gets an
//! [`Http`] handle. The handle is `Send`: a request runs on a background
//! lane, and its answer reaches the owner thread through whatever carried
//! the work there. Every [`HttpClient`] drives its own requests, so the
//! future [`Http::send`] returns is polled on any thread without an async
//! runtime of the caller's: the host's provider runs the request where its
//! network stack lives and wakes the waiter.
//!
//! What a request means is the contract's, not each network stack's, so one
//! application behaves alike on every host (ADR-0498):
//!
//! - its address is an [`HttpUrl`], checked and written one way;
//! - redirects follow [`HttpRequest::follow`];
//! - a response's body arrives decoded. The client offers the codings its
//!   host decodes, whatever `accept-encoding` the request names, and a head
//!   whose body was decoded has no `content-encoding` and no
//!   `content-length`, which would describe other bytes. A request with a
//!   `range` is asked for uncoded, since a range counts the bytes as sent;
//! - a request's body with no `content-type` goes out as
//!   `application/octet-stream`; in a browser it names none, which a server
//!   takes for the same;
//! - a request ends at its [`deadline`](HttpRequest::deadline), and before it
//!   once the server is silent past the [`idle_limit`](HttpRequest::idle_limit);
//! - no cookie is kept, and an answer is kept on the disk only for a request
//!   that asks for it ([`HttpRequest::keep`], ADR-0610).
//!
//! In a browser the page's own rules come first, as for any script: it
//! follows redirects by the Fetch standard, keeps the page's cookies and
//! cache, and asks a server of another origin for its consent.

use std::any::Any;
use std::fmt;
use std::future::Future;
use std::hash::{Hash, Hasher};
use std::pin::Pin;
use std::sync::{Arc, Weak};
use std::task::{Context, Poll};
use std::time::Duration;

use crate::capability::Capability;

mod date;
mod kept;
mod redirect;
mod url;

pub use kept::{AnswerTimes, Keep, KeptHead, Standing, seconds_since_epoch};
pub use url::{HttpUrl, InvalidUrl};

/// What an [`HttpClient`] request resolves to: a `Send` future of `T` or an
/// [`HttpError`].
pub type HttpFuture<T> = Pin<Box<dyn Future<Output = Result<T, HttpError>> + Send + 'static>>;

/// Sends HTTP requests: a host's network stack, or a test's script.
///
/// A provider implements it; widgets and services reach it through
/// [`Http`].
pub trait HttpClient: Send + Sync + 'static {
    /// Send `request`.
    ///
    /// The returned future needs no async runtime of the caller's: the
    /// client runs the request itself and wakes the future when its
    /// response head arrives. Dropping the future, or the response's body
    /// before its end, abandons the request.
    fn send(&self, request: HttpRequest) -> HttpFuture<HttpResponse>;

    /// Who answers this client's requests: two clients with the same
    /// authority may share each other's responses, as a cache of fetched
    /// images does (ADR-0280 §6). A client returns the authority of the
    /// state its responses come from, its connection pool or its script,
    /// so every handle over that state answers the same one.
    fn authority(&self) -> HttpAuthority;

    /// Remove every answer this client keeps between requests; see
    /// [`Http::forget_kept`]. One that keeps none has nothing to do, and one
    /// over another passes it on.
    fn forget_kept(&self) -> HttpFuture<()>;
}

/// The identity of what answers an [`HttpClient`]'s requests.
///
/// Built from the client's own shared state and compared by that state's
/// allocation, which the authority keeps reserved: one whose state is gone
/// never matches a later client's, even one allocated at the same address.
/// It keeps the state's allocation but not the state itself alive.
#[derive(Clone)]
pub struct HttpAuthority(Weak<dyn Any + Send + Sync>);

impl HttpAuthority {
    /// The authority of the client whose responses come from `state`.
    #[must_use]
    pub fn of<T: Send + Sync + 'static>(state: &Arc<T>) -> Self {
        let state: Weak<T> = Arc::downgrade(state);
        Self(state)
    }
}

impl PartialEq for HttpAuthority {
    fn eq(&self, other: &Self) -> bool {
        std::ptr::addr_eq(self.0.as_ptr(), other.0.as_ptr())
    }
}

impl Eq for HttpAuthority {}

impl Hash for HttpAuthority {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.0.as_ptr().cast::<()>().hash(state);
    }
}

impl fmt::Debug for HttpAuthority {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("HttpAuthority")
            .field(&self.0.as_ptr().cast::<()>())
            .finish()
    }
}

/// The marker of the HTTP capability (ADR-0152): its handle is [`Http`].
#[derive(Debug)]
#[non_exhaustive]
pub enum HttpCapability {}

impl Capability for HttpCapability {
    type Handle = Http;
    const NAME: &'static str = "http";
}

/// The headers a client writes itself: they say how a message is framed, what
/// becomes of its connection and which server it is for. A second opinion on
/// any of them breaks the message or splits it in two (RFC 9112 §11.2).
const OF_THE_CONNECTION: [&str; 9] = [
    "connection",
    "content-length",
    "expect",
    "host",
    "keep-alive",
    "te",
    "trailer",
    "transfer-encoding",
    "upgrade",
];

/// A widget's or a service's way to the host's HTTP client.
///
/// Cheap to clone; clones share the client and its connections.
#[derive(Clone)]
pub struct Http {
    client: Arc<dyn HttpClient>,
}

impl Http {
    /// A handle over `client`.
    #[must_use]
    pub fn new(client: Arc<dyn HttpClient>) -> Self {
        Self { client }
    }

    /// Who answers this handle's requests; see [`HttpClient::authority`].
    #[must_use]
    pub fn authority(&self) -> HttpAuthority {
        self.client.authority()
    }

    /// Send `request`; see [`HttpClient::send`].
    ///
    /// The headers that frame a message or name its server (`content-length`,
    /// `connection`, `host` and their like) are the client's to write, from
    /// the body and the address: those the application added are left out, as
    /// in a browser.
    ///
    /// The future answers [`HttpError::BodyNotAllowed`] for a `GET` or a
    /// `HEAD` with a body, and the client is not asked: some hosts would send
    /// another method in its place, and others would send no body.
    pub fn send(&self, mut request: HttpRequest) -> HttpFuture<HttpResponse> {
        if matches!(request.method, Method::Get | Method::Head) && !request.body.is_empty() {
            let method = request.method;
            return Box::pin(std::future::ready(Err(HttpError::BodyNotAllowed {
                method,
            })));
        }
        request
            .headers
            .retain(|name| !OF_THE_CONNECTION.contains(&name.as_str()));
        self.client.send(request)
    }

    /// Remove every answer the host keeps on its disk ([`HttpRequest::keep`]):
    /// at a sign-out, or for a setting that clears the cache. The future is
    /// ready once they are gone, and an answer that is on its way in this
    /// process meanwhile is not kept.
    ///
    /// Pictures that are decoded already stay in their image cache.
    ///
    /// The future fails with [`HttpError::Host`] for what could not be
    /// removed, and in a browser, whose cache a page cannot empty.
    pub fn forget_kept(&self) -> HttpFuture<()> {
        self.client.forget_kept()
    }
}

impl fmt::Debug for Http {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Http").finish_non_exhaustive()
    }
}

/// An HTTP request method.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Method {
    /// `GET`.
    Get,
    /// `HEAD`.
    Head,
    /// `POST`.
    Post,
    /// `PUT`.
    Put,
    /// `PATCH`.
    Patch,
    /// `DELETE`.
    Delete,
    /// `OPTIONS`.
    Options,
}

impl Method {
    /// The method as it is written on the wire.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Get => "GET",
            Self::Head => "HEAD",
            Self::Post => "POST",
            Self::Put => "PUT",
            Self::Patch => "PATCH",
            Self::Delete => "DELETE",
            Self::Options => "OPTIONS",
        }
    }
}

impl fmt::Display for Method {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// A header's name: an RFC 9110 token, kept in lowercase.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct HeaderName(Box<str>);

/// A header name or value that HTTP does not allow.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum InvalidHeader {
    /// The name is empty or has a character outside an RFC 9110 token.
    #[error("{0:?} is not a header name")]
    Name(String),
    /// The value has a control character other than a tab.
    #[error("a header value may not hold control characters")]
    Value,
}

impl HeaderName {
    /// `name` in lowercase.
    ///
    /// # Errors
    ///
    /// [`InvalidHeader::Name`] when `name` is empty or not a token.
    pub fn try_new(name: &str) -> Result<Self, InvalidHeader> {
        if name.is_empty() || !name.bytes().all(is_token_byte) {
            return Err(InvalidHeader::Name(name.to_owned()));
        }
        Ok(Self(name.to_ascii_lowercase().into_boxed_str()))
    }

    /// The name, in lowercase.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for HeaderName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// A header's value: visible ASCII, spaces and tabs, or opaque bytes above
/// ASCII; never a line break.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct HeaderValue(Box<[u8]>);

impl HeaderValue {
    /// `value` as it is written on the wire.
    ///
    /// # Errors
    ///
    /// [`InvalidHeader::Value`] when `value` holds a control character other
    /// than a tab.
    pub fn try_new(value: impl AsRef<[u8]>) -> Result<Self, InvalidHeader> {
        let value = value.as_ref();
        if value.iter().any(|&b| (b < 0x20 && b != b'\t') || b == 0x7f) {
            return Err(InvalidHeader::Value);
        }
        Ok(Self(value.into()))
    }

    /// The value's bytes.
    #[must_use]
    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }

    /// The value as text, when it is valid UTF-8.
    #[must_use]
    pub fn to_str(&self) -> Option<&str> {
        std::str::from_utf8(&self.0).ok()
    }
}

/// `tchar` of RFC 9110 §5.6.2.
const fn is_token_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric()
        || matches!(
            b,
            b'!' | b'#'
                | b'$'
                | b'%'
                | b'&'
                | b'\''
                | b'*'
                | b'+'
                | b'-'
                | b'.'
                | b'^'
                | b'_'
                | b'`'
                | b'|'
                | b'~'
        )
}

/// Headers in the order they were added; a name may repeat.
///
/// A host whose network stack joins a response's repeated headers answers one,
/// its values separated by commas (RFC 9110 §5.3).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Headers(Vec<(HeaderName, HeaderValue)>);

impl Headers {
    /// No headers.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Add `value` under `name`, after any value already there.
    pub fn append(&mut self, name: HeaderName, value: HeaderValue) {
        self.0.push((name, value));
    }

    /// The first value under `name`, compared without case.
    #[must_use]
    pub fn get(&self, name: &str) -> Option<&HeaderValue> {
        self.0
            .iter()
            .find(|(own, _)| own.as_str().eq_ignore_ascii_case(name))
            .map(|(_, value)| value)
    }

    /// Every header, in the order they were added.
    pub fn iter(&self) -> impl Iterator<Item = (&HeaderName, &HeaderValue)> {
        self.0.iter().map(|(name, value)| (name, value))
    }

    /// Keep the headers whose name `kept` answers `true` for.
    pub fn retain(&mut self, mut kept: impl FnMut(&HeaderName) -> bool) {
        self.0.retain(|(name, _)| kept(name));
    }

    /// Remove every header under `name`, compared without case.
    pub fn remove(&mut self, name: &str) {
        self.retain(|own| !own.as_str().eq_ignore_ascii_case(name));
    }

    /// How many headers there are.
    #[must_use]
    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// Whether there are none.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

/// A request's body, shared by its clones: sending it again after a redirect
/// copies nothing.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RequestBody(Arc<Vec<u8>>);

impl RequestBody {
    /// The bytes.
    #[must_use]
    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }

    /// Whether there are none: the request has no body.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl From<Vec<u8>> for RequestBody {
    fn from(bytes: Vec<u8>) -> Self {
        Self(Arc::new(bytes))
    }
}

/// An HTTP request: its method, URL, headers, body and limits.
///
/// A description the client reads: its fields are public, it is built with
/// [`new`](Self::new) or [`get`](Self::get) and its builder methods, and
/// `#[non_exhaustive]` keeps room for a field.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct HttpRequest {
    /// The method.
    pub method: Method,
    /// The address.
    pub url: HttpUrl,
    /// The headers, in the order they were added.
    pub headers: Headers,
    /// The body.
    pub body: RequestBody,
    /// The largest response body accepted; a longer one fails with
    /// [`HttpError::TooLarge`] without being read whole.
    pub body_limit: u64,
    /// How long the request may take, response body included, before it
    /// fails with [`HttpError::Timeout`].
    pub deadline: Duration,
    /// How long the server may stay silent before the request fails with
    /// [`HttpError::Timeout`]; see [`Self::idle_limit`].
    pub idle_limit: Duration,
    /// Whether the answer may come from what the host keeps, and be kept.
    pub keep: Keep,
    /// The redirects followed so far.
    redirects: u8,
    /// Whether a redirect took a header away: the application wrote one that
    /// is for one server alone.
    left_a_header_behind: bool,
}

impl HttpRequest {
    /// The largest response body a request accepts unless it says
    /// otherwise: 256 MiB.
    pub const DEFAULT_BODY_LIMIT: u64 = 256 * 1024 * 1024;

    /// How long a request may take, response body included, unless it says
    /// otherwise: two minutes.
    pub const DEFAULT_DEADLINE: Duration = Duration::from_secs(120);

    /// How long the server may stay silent unless the request says otherwise:
    /// thirty seconds.
    pub const DEFAULT_IDLE_LIMIT: Duration = Duration::from_secs(30);

    /// A `method` request for `url`, with no headers, no body and the
    /// default limits.
    #[must_use]
    pub fn new(method: Method, url: HttpUrl) -> Self {
        Self {
            method,
            url,
            headers: Headers::new(),
            body: RequestBody::default(),
            body_limit: Self::DEFAULT_BODY_LIMIT,
            deadline: Self::DEFAULT_DEADLINE,
            idle_limit: Self::DEFAULT_IDLE_LIMIT,
            keep: Keep::Never,
            redirects: 0,
            left_a_header_behind: false,
        }
    }

    /// A `GET` for `url`; see [`Self::new`].
    #[must_use]
    pub fn get(url: HttpUrl) -> Self {
        Self::new(Method::Get, url)
    }

    /// Add a header.
    #[must_use = "the builder returns the updated request"]
    pub fn header(mut self, name: HeaderName, value: HeaderValue) -> Self {
        self.headers.append(name, value);
        self
    }

    /// Send `body` with the request.
    #[must_use = "the builder returns the updated request"]
    pub fn body(mut self, body: impl Into<Vec<u8>>) -> Self {
        let body: Vec<u8> = body.into();
        self.body = body.into();
        self
    }

    /// Accept a response body of at most `limit` bytes; a longer one fails
    /// with [`HttpError::TooLarge`] without being read whole.
    #[must_use = "the builder returns the updated request"]
    pub fn body_limit(mut self, limit: u64) -> Self {
        self.body_limit = limit;
        self
    }

    /// Give up with [`HttpError::Timeout`] when the request, response body
    /// included, takes longer than `deadline`.
    #[must_use = "the builder returns the updated request"]
    pub fn deadline(mut self, deadline: Duration) -> Self {
        self.deadline = deadline;
        self
    }

    /// Give up with [`HttpError::Timeout`] when the server stays silent for
    /// `limit`: before it takes the connection, before the response's head, or
    /// between two pieces of its body.
    ///
    /// Only the server's silence counts. The time a request waits for a
    /// connection's place, sends its own body, or waits for its reader does
    /// not; the [`deadline`](Self::deadline) counts them all. In a browser the
    /// silence before the head does not either: a page cannot tell it from a
    /// wait in the browser's own queue.
    #[must_use = "the builder returns the updated request"]
    pub fn idle_limit(mut self, limit: Duration) -> Self {
        self.idle_limit = limit;
        self
    }

    /// Say whether the answer may come from what the host keeps on its disk,
    /// and be kept there; [`Keep::Never`] unless said.
    #[must_use = "the builder returns the updated request"]
    pub fn keep(mut self, keep: Keep) -> Self {
        self.keep = keep;
        self
    }

    /// Whether a body follows a head of `status` that answers this request.
    ///
    /// None follows the head that answers a `HEAD`, nor a 204 or a 304. Such a
    /// head may still describe one: a `HEAD`'s and a 304's `Content-Length` is
    /// that of the body a `GET` would answer (RFC 9110 §8.6, §15.3.5).
    #[must_use]
    pub fn has_body(&self, status: StatusCode) -> bool {
        self.method != Method::Head && !matches!(status.as_u16(), 204 | 304)
    }

    /// Refuse the response whose head is `status` and `headers` when that
    /// head already declares a body past [`body_limit`](Self::body_limit):
    /// a client asks as the head arrives, before it reads any of the body.
    ///
    /// Only a response that [has a body](Self::has_body) is held to its
    /// `Content-Length`.
    ///
    /// # Errors
    ///
    /// [`HttpError::TooLarge`] when the declared body is past the limit.
    pub fn admit_head(&self, status: StatusCode, headers: &Headers) -> Result<(), HttpError> {
        if !self.has_body(status) {
            return Ok(());
        }
        let declared = headers
            .get("content-length")
            .and_then(HeaderValue::to_str)
            .and_then(|length| length.trim().parse::<u64>().ok());
        if declared.is_some_and(|length| length > self.body_limit) {
            return Err(HttpError::TooLarge {
                limit: self.body_limit,
            });
        }
        Ok(())
    }
}

/// A response's status code, 100 to 999.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct StatusCode(u16);

impl StatusCode {
    /// `200 OK`.
    pub const OK: Self = Self(200);
    /// `404 Not Found`.
    pub const NOT_FOUND: Self = Self(404);

    /// The status `code`.
    ///
    /// # Errors
    ///
    /// [`HttpError::Protocol`] when `code` is outside 100 to 999.
    pub fn try_new(code: u16) -> Result<Self, HttpError> {
        if (100..=999).contains(&code) {
            Ok(Self(code))
        } else {
            Err(HttpError::Protocol {
                detail: format!("status code {code} is outside 100 to 999"),
            })
        }
    }

    /// The code as a number.
    #[must_use]
    pub const fn as_u16(self) -> u16 {
        self.0
    }

    /// Whether the code is 2xx.
    #[must_use]
    pub const fn is_success(self) -> bool {
        self.0 >= 200 && self.0 < 300
    }
}

impl fmt::Display for StatusCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

/// A response: its status and headers, and a body still to be read.
#[derive(Debug)]
#[non_exhaustive]
pub struct HttpResponse {
    status: StatusCode,
    headers: Headers,
    body: ResponseBody,
}

impl HttpResponse {
    /// A response with `status`, `headers` and `body`.
    #[must_use]
    pub fn new(status: StatusCode, headers: Headers, body: ResponseBody) -> Self {
        Self {
            status,
            headers,
            body,
        }
    }

    /// The status.
    #[must_use]
    pub fn status(&self) -> StatusCode {
        self.status
    }

    /// The headers.
    #[must_use]
    pub fn headers(&self) -> &Headers {
        &self.headers
    }

    /// The body, still to be read.
    #[must_use]
    pub fn into_body(self) -> ResponseBody {
        self.body
    }
}

/// Where a [`ResponseBody`]'s bytes come from: a client's connection, or a
/// test's script.
pub trait BodySource: Send + 'static {
    /// The next chunk of the body, `None` at its end. Like
    /// [`HttpClient::send`]'s future, it needs no async runtime of the
    /// caller's.
    fn poll_chunk(
        self: Pin<&mut Self>,
        ctx: &mut Context<'_>,
    ) -> Poll<Option<Result<Vec<u8>, HttpError>>>;
}

/// A body whose bytes are all here.
struct Whole(Option<Vec<u8>>);

impl BodySource for Whole {
    fn poll_chunk(
        mut self: Pin<&mut Self>,
        _ctx: &mut Context<'_>,
    ) -> Poll<Option<Result<Vec<u8>, HttpError>>> {
        Poll::Ready(self.0.take().filter(|bytes| !bytes.is_empty()).map(Ok))
    }
}

/// A response body, read in chunks within its request's limit.
pub struct ResponseBody {
    source: Pin<Box<dyn BodySource>>,
    limit: u64,
    read: u64,
    /// Set once the body ended or failed.
    done: bool,
}

impl ResponseBody {
    /// A body read from `source`, failing with [`HttpError::TooLarge`] past
    /// `limit` bytes.
    #[must_use]
    pub fn new(source: impl BodySource, limit: u64) -> Self {
        Self {
            source: Box::pin(source),
            limit,
            read: 0,
            done: false,
        }
    }

    /// A body of `bytes`, with no limit of its own.
    #[must_use]
    pub fn from_bytes(bytes: impl Into<Vec<u8>>) -> Self {
        Self::new(Whole(Some(bytes.into())), u64::MAX)
    }

    /// The next chunk, `None` at the end.
    ///
    /// # Errors
    ///
    /// The source's failure, or [`HttpError::TooLarge`] once the bytes read
    /// pass the limit. Every later call answers `None`.
    pub fn poll_chunk(
        &mut self,
        ctx: &mut Context<'_>,
    ) -> Poll<Option<Result<Vec<u8>, HttpError>>> {
        if self.done {
            return Poll::Ready(None);
        }
        let chunk = match self.source.as_mut().poll_chunk(ctx) {
            Poll::Pending => return Poll::Pending,
            Poll::Ready(chunk) => chunk,
        };
        let chunk = match chunk {
            Some(Ok(bytes)) => {
                let len = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
                self.read = self.read.saturating_add(len);
                if self.read > self.limit {
                    Some(Err(HttpError::TooLarge { limit: self.limit }))
                } else {
                    Some(Ok(bytes))
                }
            }
            other => other,
        };
        if !matches!(chunk, Some(Ok(_))) {
            self.done = true;
        }
        Poll::Ready(chunk)
    }

    /// The next chunk, `None` at the end; see [`Self::poll_chunk`].
    pub fn next_chunk(&mut self) -> impl Future<Output = Option<Result<Vec<u8>, HttpError>>> + '_ {
        std::future::poll_fn(move |ctx| self.poll_chunk(ctx))
    }

    /// The whole body.
    ///
    /// # Errors
    ///
    /// The first failure [`Self::next_chunk`] answers.
    pub async fn into_bytes(mut self) -> Result<Vec<u8>, HttpError> {
        let mut bytes = Vec::new();
        while let Some(chunk) = self.next_chunk().await {
            bytes.extend_from_slice(&chunk?);
        }
        Ok(bytes)
    }
}

impl fmt::Debug for ResponseBody {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ResponseBody")
            .field("limit", &self.limit)
            .field("read", &self.read)
            .finish_non_exhaustive()
    }
}

/// Why an HTTP request failed. A response with any status is not a
/// failure.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum HttpError {
    /// The URL is not one a client can request.
    #[error("{url:?} is not an HTTP URL: {reason}")]
    InvalidUrl {
        /// The URL as given, with `..` for a user, a password, a query and a fragment.
        url: String,
        /// The rule it breaks.
        reason: InvalidUrl,
    },
    /// The request has a body, and its method sends none.
    #[error("a {method} request carries no body")]
    BodyNotAllowed {
        /// The request's method.
        method: Method,
    },
    /// No connection to the server: its name did not resolve, or it
    /// refused or dropped the connection.
    #[error("could not connect: {detail}")]
    Connect {
        /// What the network stack reported.
        detail: String,
    },
    /// The TLS handshake failed, or the server's certificate is not trusted.
    #[error("TLS failed: {detail}")]
    Tls {
        /// What the network stack reported.
        detail: String,
    },
    /// The request passed its deadline, or the server its idle limit.
    #[error("the request timed out")]
    Timeout,
    /// The response body passed the request's limit.
    #[error("the response body is over the {limit}-byte limit")]
    TooLarge {
        /// The limit the request set.
        limit: u64,
    },
    /// The server's response broke HTTP, or the connection ended inside it.
    #[error("the response is broken: {detail}")]
    Protocol {
        /// What the network stack reported.
        detail: String,
    },
    /// The host dropped the request before it was answered, or its body
    /// before it ended: its lanes shut down under it.
    #[error("the request was cancelled")]
    Cancelled,
    /// The host's lanes refused to send the request: they are full, unable
    /// to start, or shutting down.
    #[error("the host's lanes refused the request: {0}")]
    Refused(crate::executor::SpawnError),
    /// The host's network stack could not run the request: its bridge to the
    /// stack failed outside the exchange itself.
    #[error("the host's network stack failed: {detail}")]
    Host {
        /// What the bridge reported.
        detail: String,
    },
}
