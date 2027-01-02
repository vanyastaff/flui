//! The native hosts without a system HTTP stack (Linux and the BSDs) send
//! through `ureq`, a blocking client, over rustls with the platform's
//! verifier, so the system's trust store decides and the proxy comes from
//! the environment (`HTTPS_PROXY`, `NO_PROXY`, ...).
//!
//! Each request runs on a thread of the client (the `blocking` module's model)
//! on an `ureq` agent of its own, because an agent is what `ureq` interrupts:
//! [`ureq::Agent::shutdown`] closes the agent's connection under a blocked
//! connect handshake, send or read, which is how a dropped request, a dropped
//! body and a passed deadline end it. An agent whose body ended goes back to
//! a small pool of idle agents, so the next request to the same origin reuses
//! its connection. Which of the two happens is decided once, under the slot's
//! lock: an abort that comes after the agent went back to the pool finds the
//! slot empty and reaches no later request.
//!
//! A shutdown does not reach a name lookup, which is libc's: a request that is
//! gone leaves its thread there until libc gives up, and the connect after it
//! is refused. An agent asks for a server's addresses at most once a minute
//! ([`Names`]), not before each request.

use flui_foundation::sync::{CrossThreadMutex, CrossThreadMutexGuard};
use std::collections::VecDeque;
use std::io::Read;
use std::sync::Arc;
use std::time::{Duration, Instant};

use flui_platform::http::{
    HeaderName, HeaderValue, Headers, HttpClient, HttpError, HttpFuture, HttpRequest, HttpResponse,
    Method, RequestBody, StatusCode,
};
use ureq::config::Config;
use ureq::http::header::CONTENT_LENGTH;
use ureq::http::{Request, Uri};
use ureq::tls::{RootCerts, TlsConfig, TlsProvider};
use ureq::unversioned::resolver::{DefaultResolver, ResolvedSocketAddrs, Resolver};
use ureq::unversioned::transport::{DefaultConnector, NextTimeout};
use ureq::{Agent, Body, Error, SendBody};

use super::blocking::coding::Decodes;
use super::blocking::{Abort, BlockingClient, Connection, Head, KeptAnswers, Stack, Upload};

/// The longest limit `ureq` is given on a connect: a longer one is none, and
/// its clock cannot count to the longest there is.
const LONGEST_LIMIT: Duration = Duration::from_hours(24);

/// How long an agent goes by the addresses a lookup answered, as browsers do.
const NAME_KEPT: Duration = Duration::from_mins(1);

/// Idle agents the pool keeps, each holding the connection its last request
/// left open.
const IDLE_AGENTS: usize = 8;

/// Bytes read from a body per chunk.
const CHUNK: usize = 16 * 1024;

/// The built-in [`HttpClient`] of the native hosts without a system stack.
pub struct UreqClient(BlockingClient<Agents>);

impl UreqClient {
    /// A client with a pool of its own.
    #[must_use]
    pub fn new() -> Self {
        Self(BlockingClient::new(Agents::new(), None))
    }

    /// The same, which keeps the answers a request asks to keep in `kept`
    /// ([`HttpRequest::keep`]).
    #[must_use]
    pub fn keeping(kept: Arc<KeptAnswers>) -> Self {
        Self(BlockingClient::new(Agents::new(), Some(kept)))
    }
}

impl Default for UreqClient {
    fn default() -> Self {
        Self::new()
    }
}

impl std::fmt::Debug for UreqClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("UreqClient").finish_non_exhaustive()
    }
}

impl HttpClient for UreqClient {
    fn authority(&self) -> flui_platform::http::HttpAuthority {
        self.0.authority()
    }

    fn send(&self, request: HttpRequest) -> HttpFuture<HttpResponse> {
        self.0.send(request)
    }

    fn forget_kept(&self) -> HttpFuture<()> {
        self.0.forget_kept()
    }
}

/// The stack: agents taken from, and given back to, one pool.
pub(super) struct Agents {
    pool: Arc<Pool>,
}

impl Agents {
    fn new() -> Self {
        Self {
            pool: Arc::new(Pool::new()),
        }
    }
}

impl Stack for Agents {
    const DECODES: Decodes = Decodes::Client;

    fn open(&self, request: &HttpRequest) -> Result<Box<dyn Connection>, HttpError> {
        // `HttpUrl` writes a subset of what `ureq` reads.
        let refused = |error: ureq::http::Error| HttpError::Host {
            detail: format!("ureq refuses the request: {error}"),
        };
        let mut outgoing = Request::builder()
            .method(request.method.as_str())
            .uri(request.url.as_str());
        for (name, value) in request.headers.iter() {
            outgoing = outgoing.header(name.as_str(), value.as_bytes());
        }
        // `ureq` reads the body, and would send it in chunks; and would send
        // chunks of none where a method has a body and this request has not.
        if !request.body.is_empty()
            || matches!(request.method, Method::Post | Method::Put | Method::Patch)
        {
            outgoing = outgoing.header(CONTENT_LENGTH, request.body.as_bytes().len());
        }
        let outgoing = outgoing.body(()).map_err(refused)?;
        let origin = request.url.origin();
        let agent = self.pool.take(origin);
        // An abort closes a connection there is; a connect ends by its own
        // limit, or it would keep the thread of a request that is gone.
        let limit = Some(request.idle_limit).filter(|limit| *limit <= LONGEST_LIMIT);
        let outgoing = agent
            .configure_request(outgoing)
            .timeout_connect(limit)
            .build();
        Ok(Box::new(UreqConnection {
            slot: Arc::new(Slot(CrossThreadMutex::new(Some(agent.clone())))),
            agent,
            pool: Arc::clone(&self.pool),
            origin: origin.to_owned(),
            request: Some(outgoing),
            body: request.body.clone(),
            answered: None,
        }))
    }
}

/// Looks a server's name up as libc does, on the request's own thread, and
/// goes by the answer for [`NAME_KEPT`], and on while the system has no newer
/// one: `ureq` asks before every request, one that a kept connection serves
/// included.
#[derive(Debug, Default)]
struct Names<R = DefaultResolver> {
    system: R,
    /// The one server an agent serves at a time, or its proxy.
    last: CrossThreadMutex<Option<LookupResult>>,
}

/// What a lookup answered.
#[derive(Debug)]
struct LookupResult {
    /// The server, as `host:port`.
    server: String,
    addresses: ResolvedSocketAddrs,
    since: Instant,
}

impl<R: Resolver> Resolver for Names<R> {
    fn resolve(
        &self,
        uri: &Uri,
        config: &Config,
        _timeout: NextTimeout,
    ) -> Result<ResolvedSocketAddrs, Error> {
        let server = uri
            .scheme()
            .zip(uri.authority())
            .and_then(|(scheme, authority)| DefaultResolver::host_and_port(scheme, authority));
        let now = Instant::now();
        if let Some(lookup_result) = self.last.lock().as_ref()
            && Some(&lookup_result.server) == server.as_ref()
            && now.duration_since(lookup_result.since) < NAME_KEPT
        {
            return Ok(lookup_result.addresses.clone());
        }
        // With a limit, which a proxy's name is looked up under, `ureq` would
        // start a thread for the lookup and leave it behind.
        let asked = self.system.resolve(uri, config, NextTimeout::default());
        let mut last = self.last.lock();
        let lookup_result =
            last.take_if(|lookup_result| Some(&lookup_result.server) == server.as_ref());
        let addresses = match (asked, lookup_result) {
            (Ok(addresses), _) => addresses,
            // A name server that is gone ends no connection that is kept.
            (Err(_), Some(lookup_result)) => lookup_result.addresses,
            (Err(error), None) => return Err(error),
        };
        *last = server.map(|server| LookupResult {
            server,
            addresses: addresses.clone(),
            since: now,
        });
        Ok(addresses)
    }
}

/// The idle agents, each with the origin its last request named, the longest
/// idle first.
pub(super) struct Pool {
    config: Config,
    idle: CrossThreadMutex<VecDeque<(String, Agent)>>,
}

impl Pool {
    fn new() -> Self {
        let tls = TlsConfig::builder()
            .provider(TlsProvider::Rustls)
            .root_certs(RootCerts::PlatformVerifier)
            .unversioned_rustls_crypto_provider(Arc::new(
                rustls::crypto::aws_lc_rs::default_provider(),
            ))
            .build();
        let config = Agent::config_builder()
            .tls_config(tls)
            // A status is the caller's to read, not a failure of the exchange.
            .http_status_as_error(false)
            // A redirect too: `HttpRequest::follow` decides on every host.
            .max_redirects(0)
            .build();
        Self {
            config,
            idle: CrossThreadMutex::default(),
        }
    }

    fn lock(&self) -> CrossThreadMutexGuard<'_, VecDeque<(String, Agent)>> {
        self.idle.lock()
    }

    /// The agent last used for `origin`, whose connection is the likeliest to
    /// be open still, else a new one.
    fn take(&self, origin: &str) -> Agent {
        let reused = {
            let mut idle = self.lock();
            idle.iter()
                .rposition(|(last, _)| last == origin)
                .and_then(|at| idle.remove(at))
        };
        reused.map_or_else(
            || {
                Agent::with_parts(
                    self.config.clone(),
                    DefaultConnector::default(),
                    <Names>::default(),
                )
            },
            |(_, agent)| agent,
        )
    }

    /// Keeps `agent`, whose last request named `origin`, for the next
    /// request; the agent idle the longest makes room.
    fn give_back(&self, origin: String, agent: Agent) {
        let evicted = {
            let mut idle = self.lock();
            let evicted = (idle.len() == IDLE_AGENTS)
                .then(|| idle.pop_front())
                .flatten();
            idle.push_back((origin, agent));
            evicted
        };
        // Outside the lock: dropping an agent closes its connection.
        drop(evicted);
    }
}

/// The request's agent until either the abort shuts it down or the ended
/// request gives it back to the pool: whichever takes it first.
struct Slot(CrossThreadMutex<Option<Agent>>);

impl Slot {
    fn take(&self) -> Option<Agent> {
        self.0.lock().take()
    }
}

impl Abort for Slot {
    fn abort(&self) {
        // Outside the lock: the shutdown closes sockets.
        if let Some(agent) = self.take() {
            agent.shutdown();
        }
    }
}

struct UreqConnection {
    /// The request runs on this clone; the slot holds the one the pool or the
    /// abort takes.
    agent: Agent,
    slot: Arc<Slot>,
    pool: Arc<Pool>,
    origin: String,
    request: Option<Request<()>>,
    body: RequestBody,
    /// The response's body, once its head arrived and until its end.
    answered: Option<ureq::BodyReader<'static>>,
}

/// A request's body as `ureq` takes it, which says when the first and the last
/// of it are taken. `ureq` writes what one read gave it before the next read,
/// so the last byte has a read of its own: by then the rest went out.
struct Outgoing<'a> {
    rest: &'a [u8],
    started: bool,
    upload: &'a dyn Fn(Upload),
}

impl Read for Outgoing<'_> {
    fn read(&mut self, into: &mut [u8]) -> std::io::Result<usize> {
        if !std::mem::replace(&mut self.started, true) {
            (self.upload)(Upload::Started);
        }
        let most = into.len().min(self.rest.len().saturating_sub(1).max(1));
        let read = self.rest.read(&mut into[..most])?;
        if read > 0 && self.rest.is_empty() {
            (self.upload)(Upload::Finished);
        }
        Ok(read)
    }
}

impl Connection for UreqConnection {
    fn aborter(&self) -> Arc<dyn Abort> {
        self.slot.clone()
    }

    fn send(&mut self, upload: &dyn Fn(Upload)) -> Result<Head, HttpError> {
        let request = self.request.take().ok_or_else(|| HttpError::Host {
            detail: "the request was already sent".to_owned(),
        })?;
        let answer = if self.body.is_empty() {
            self.agent.run(request)
        } else {
            let mut body = Outgoing {
                rest: self.body.as_bytes(),
                started: false,
                upload,
            };
            self.agent
                .run(request.map(|()| SendBody::from_reader(&mut body)))
        };
        let response = answer.map_err(|error| failure(&error))?;
        let status = StatusCode::try_new(response.status().as_u16())?;
        let mut headers = Headers::new();
        for (name, value) in response.headers() {
            let broken = || HttpError::Protocol {
                detail: format!("a response header the contract refuses: {name}"),
            };
            headers.append(
                HeaderName::try_new(name.as_str()).map_err(|_| broken())?,
                HeaderValue::try_new(value.as_bytes()).map_err(|_| broken())?,
            );
        }
        self.answered = Some(Body::into_reader(response.into_body()));
        Ok(Head { status, headers })
    }

    fn read(&mut self) -> Result<Option<Vec<u8>>, HttpError> {
        let Some(body) = self.answered.as_mut() else {
            return Ok(None);
        };
        let mut chunk = vec![0; CHUNK];
        loop {
            match body.read(&mut chunk) {
                Ok(0) => {
                    // At its end the body handed its connection back to the
                    // agent, which can go back to the pool with it.
                    self.answered = None;
                    if let Some(agent) = self.slot.take() {
                        self.pool.give_back(std::mem::take(&mut self.origin), agent);
                    }
                    return Ok(None);
                }
                Ok(read) => {
                    chunk.truncate(read);
                    return Ok(Some(chunk));
                }
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
                Err(error) => {
                    return Err(failure(&Error::from(error)));
                }
            }
        }
    }

    /// `ureq` speaks HTTP/1.1.
    fn multiplexes(&self) -> bool {
        false
    }
}

/// The [`HttpError`] `error` stands for.
fn failure(error: &Error) -> HttpError {
    let detail = || error.to_string();
    match error {
        Error::Timeout(_) => HttpError::Timeout,
        // Its address and headers were checked: what ureq refuses is not theirs.
        Error::BadUri(_) | Error::Http(_) | Error::RequireHttpsOnly(_) => {
            HttpError::Host { detail: detail() }
        }
        Error::Tls(_) | Error::Pem(_) | Error::Rustls(_) | Error::TlsRequired => {
            HttpError::Tls { detail: detail() }
        }
        Error::Protocol(_)
        | Error::TooManyRedirects
        | Error::RedirectFailed
        | Error::LargeResponseHeader(..)
        | Error::BodyStalled => HttpError::Protocol { detail: detail() },
        Error::Io(io) => {
            if let Some(tls) = tls_failure(io) {
                HttpError::Tls {
                    detail: tls.to_string(),
                }
            } else if io.kind() == std::io::ErrorKind::TimedOut {
                HttpError::Timeout
            } else {
                HttpError::Connect { detail: detail() }
            }
        }
        // A name not found, a connect refused, a proxy that is no use, and
        // what names nothing more: the server was not reached.
        _ => HttpError::Connect { detail: detail() },
    }
}

/// The TLS failure behind `error`. An `io::Error`'s `source` skips the error
/// it wraps, so the walk steps into each wrapped error instead.
fn tls_failure(error: &std::io::Error) -> Option<&rustls::Error> {
    let mut link: Option<&(dyn std::error::Error + 'static)> = error
        .get_ref()
        .map(|wrapped| wrapped as &(dyn std::error::Error + 'static));
    while let Some(current) = link {
        if let Some(tls) = current.downcast_ref::<rustls::Error>() {
            return Some(tls);
        }
        if let Some(Error::Rustls(tls)) = current.downcast_ref::<Error>() {
            return Some(tls);
        }
        link = match current.downcast_ref::<std::io::Error>() {
            Some(io) => io
                .get_ref()
                .map(|wrapped| wrapped as &(dyn std::error::Error + 'static)),
            None => current.source(),
        };
    }
    None
}

#[cfg(test)]
mod tests;
