//! The `ureq` stack against a loopback server: what a request carries and
//! answers, when an agent goes back to the pool, and what each `ureq` error
//! means to the caller.

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use flui_platform::http::{HeaderName, HeaderValue, HttpError, HttpRequest, HttpUrl, Method};

use ureq::config::Config;
use ureq::http::Uri;
use ureq::unversioned::resolver::{ResolvedSocketAddrs, Resolver};
use ureq::unversioned::transport::NextTimeout;

use super::super::blocking::{Connection, Stack, Upload};
use super::{Agents, NAME_KEPT, Names, failure};
use crate::testing::http_server::{ReceivedRequest, Server, response};

fn answer(received_request: &ReceivedRequest) -> Vec<u8> {
    match received_request.target() {
        // Headers, then a body that never ends.
        "/stream" => b"HTTP/1.1 200 OK\r\nContent-Length: 1000000\r\n\r\npartial".to_vec(),
        "/missing" => response("404 Not Found", &["X-Reply: none here"], b"gone"),
        "/moved" => response("302 Found", &["Location: /a"], b""),
        _ => response("200 OK", &[], b"abc"),
    }
}

/// The body of `connection` read to its end.
fn drain(connection: &mut dyn Connection) -> Result<Vec<u8>, HttpError> {
    let mut body = Vec::new();
    while let Some(chunk) = connection.read()? {
        body.extend(chunk);
    }
    Ok(body)
}

/// An agent whose body ended goes back to the pool and serves the next
/// request on its connection; an abort that comes after that reaches no later
/// request, and an aborted agent never goes back.
///
/// Red-check: keep the agent in the abort's hands after it went back (the
/// late abort shuts the next request down); give an agent back whatever ended
/// its request (the aborted agent fails the next request); never give one
/// back (each request opens a connection of its own).
/// ```diff linux
/// src/http/ureq_stack.rs
/// -                    if let Some(agent) = self.slot.take() {
/// +                    if let Some(agent) = self.slot.0.lock().clone() {
/// ```
/// ```diff linux
/// src/http/ureq_stack.rs
/// +                    self.pool.give_back(self.origin.clone(), self.agent.clone());
///                      return Err(failure(&Error::from(error)));
/// ```
/// ```diff linux
/// src/http/ureq_stack.rs
/// -                        self.pool.give_back(std::mem::take(&mut self.origin), agent);
/// ```
#[test]
fn an_agent_goes_back_to_the_pool_only_when_its_body_ended_unaborted() {
    let server = Server::start(answer);
    let stack = Agents::new();
    let get = |path: &str| HttpRequest::get(server.url(path));

    let mut first = stack.open(&get("/a")).expect("the request opens");
    let late = first.aborter();
    assert_eq!(first.send(&|_| ()).expect("the head").status.as_u16(), 200);
    assert_eq!(drain(first.as_mut()).expect("the body"), b"abc");
    drop(first);
    late.abort();

    let mut second = stack.open(&get("/a")).expect("the request opens");
    assert_eq!(
        second.send(&|_| ()).map(|head| head.status.as_u16()),
        Ok(200),
        "an abort after the body ended reaches no later request"
    );
    assert_eq!(drain(second.as_mut()).expect("the body"), b"abc");
    drop(second);
    assert_eq!(server.accepted(), 1, "the connection served both requests");

    let mut cut = stack.open(&get("/stream")).expect("the request opens");
    cut.send(&|_| ()).expect("the head");
    assert_eq!(cut.read().expect("a chunk"), Some(b"partial".to_vec()));
    cut.aborter().abort();
    assert!(cut.read().is_err(), "the abort ends the blocked read");
    drop(cut);

    let mut after = stack.open(&get("/a")).expect("the request opens");
    assert_eq!(
        after.send(&|_| ()).map(|head| head.status.as_u16()),
        Ok(200)
    );
    assert_eq!(drain(after.as_mut()).expect("the body"), b"abc");
    assert_eq!(
        server.accepted(),
        2,
        "the aborted agent stayed out of the pool"
    );
}

/// A request carries its method, headers and body; any status is an answer,
/// with its headers, a redirect too; and a server that does not speak TLS fails
/// the handshake.
///
/// Red-check: leave `http_status_as_error` on (the 404 is an error); drop the
/// request's body.
/// ```diff linux
/// src/http/ureq_stack.rs
/// -            .http_status_as_error(false)
/// +            .http_status_as_error(true)
/// ```
/// ```diff linux
/// src/http/ureq_stack.rs
/// -            outgoing = outgoing.header(CONTENT_LENGTH, request.body.as_bytes().len());
/// +            outgoing = outgoing.header(CONTENT_LENGTH, 0_usize);
/// @@
/// -            body: request.body.clone(),
/// +            body: RequestBody::default(),
/// ```
#[test]
fn a_request_carries_its_parts_and_any_status_answers() {
    let server = Server::start(answer);
    let stack = Agents::new();
    let request = HttpRequest::new(Method::Post, server.url("/missing"))
        .header(
            HeaderName::try_new("X-Name").expect("a token"),
            HeaderValue::try_new(b"value").expect("a value"),
        )
        .body(b"ping".to_vec());
    let mut connection = stack.open(&request).expect("the request opens");
    let told = std::cell::RefCell::new(Vec::new());
    let head = connection
        .send(&|upload| told.borrow_mut().push(upload))
        .expect("a 404 is an answer");
    assert_eq!(told.take(), [Upload::Started, Upload::Finished]);
    assert_eq!(head.status.as_u16(), 404);
    assert_eq!(
        head.headers.get("x-reply").and_then(|value| value.to_str()),
        Some("none here")
    );
    assert_eq!(drain(connection.as_mut()).expect("the body"), b"gone");
    {
        let received_requests = server.received_requests();
        let [received_request] = received_requests.as_slice() else {
            panic!("one request reached the server: {received_requests:?}");
        };
        assert!(
            received_request
                .head
                .starts_with("POST /missing HTTP/1.1\r\n"),
            "{received_request:?}"
        );
        assert!(
            received_request.head.contains("x-name: value\r\n"),
            "{received_request:?}"
        );
        assert_eq!(received_request.body, b"ping");
        assert!(
            received_request.head.contains("content-length: 4\r\n"),
            "{received_request:?}"
        );
    }
    let empty = HttpRequest::new(Method::Post, server.url("/a"));
    let mut empty = stack.open(&empty).expect("the request opens");
    empty.send(&|_| ()).expect("the head");
    let received_request = server
        .received_requests()
        .pop()
        .expect("the request arrived");
    assert_eq!(
        received_request.header("content-length"),
        Some("0"),
        "{received_request:?}"
    );

    let mut moved = stack
        .open(&HttpRequest::get(server.url("/moved")))
        .expect("the request opens");
    assert_eq!(
        moved.send(&|_| ()).map(|head| head.status.as_u16()),
        Ok(302),
        "a redirect is the client's to follow"
    );

    // A server that answers in plain HTTP as soon as it accepts.
    let plain = TcpListener::bind("127.0.0.1:0").expect("a loopback port binds");
    let plain_address = plain.local_addr().expect("a bound listener has an address");
    std::thread::spawn(move || {
        for stream in plain.incoming() {
            let Ok(mut stream) = stream else { return };
            let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n");
            let mut rest = [0_u8; 512];
            while matches!(stream.read(&mut rest), Ok(read) if read > 0) {}
        }
    });
    let mut secure = stack
        .open(&HttpRequest::get(
            HttpUrl::try_new(&format!("https://{plain_address}/a")).expect("an address"),
        ))
        .expect("the request opens");
    let handshake = secure.send(&|_| ()).map(|_| ());
    assert!(
        matches!(handshake, Err(HttpError::Tls { .. })),
        "a server that does not speak TLS fails the handshake: {handshake:?}"
    );
}

/// A system that answers every name with one address, and counts the
/// questions.
#[derive(Debug, Default)]
struct CountingResolver {
    times: AtomicUsize,
    /// The name server is gone.
    unanswered: AtomicBool,
}

impl Resolver for CountingResolver {
    fn resolve(
        &self,
        _uri: &Uri,
        _config: &Config,
        timeout: NextTimeout,
    ) -> Result<ResolvedSocketAddrs, ureq::Error> {
        assert!(
            timeout.after.is_not_happening(),
            "a limit starts a thread for the lookup"
        );
        self.times.fetch_add(1, Ordering::SeqCst);
        if self.unanswered.load(Ordering::SeqCst) {
            return Err(ureq::Error::HostNotFound);
        }
        let mut addresses = self.empty();
        addresses.push(SocketAddr::from(([192, 0, 2, 1], 80)));
        Ok(addresses)
    }
}

/// An agent goes by the addresses it was told for a minute, for the server
/// they are of alone, and asks for them on the request's own thread. Where the
/// system then answers nothing it goes on with those it has.
///
/// Red-check: ask the system each time; keep the addresses for ever, or for
/// whatever server is asked for; pass the limit of a proxy's connect on; fail
/// with the system.
/// ```diff linux
/// src/http/ureq_stack.rs
/// -            && now.duration_since(lookup_result.since) < NAME_KEPT
/// +            && false
/// ```
/// ```diff linux
/// src/http/ureq_stack.rs
/// -            && now.duration_since(lookup_result.since) < NAME_KEPT
/// ```
/// ```diff linux
/// src/http/ureq_stack.rs
/// -            && Some(&lookup_result.server) == server.as_ref()
/// ```
/// ```diff linux
/// src/http/ureq_stack.rs
/// -        _timeout: NextTimeout,
/// +        timeout: NextTimeout,
/// @@
/// -        let asked = self.system.resolve(uri, config, NextTimeout::default());
/// +        let asked = self.system.resolve(uri, config, timeout);
/// ```
/// ```diff linux
/// src/http/ureq_stack.rs
/// -            (Err(_), Some(lookup_result)) => lookup_result.addresses,
/// +            (Err(error), Some(_)) => return Err(error),
/// ```
#[test]
fn an_agent_asks_for_a_name_once_a_minute() {
    let names = Names::<CountingResolver>::default();
    let limited = NextTimeout {
        after: Duration::from_secs(5).into(),
        ..NextTimeout::default()
    };
    let asked = |uri: &str| {
        let uri = uri.parse().expect("an address");
        let answer = names.resolve(&uri, &Config::default(), limited);
        let found = answer.is_ok_and(|addresses| addresses.len() == 1);
        (names.system.times.load(Ordering::SeqCst), found)
    };
    let a_minute_passes = || {
        let old = Instant::now().checked_sub(NAME_KEPT);
        names.last.lock().as_mut().expect("the last answer").since =
            old.expect("the clock is past a minute");
    };
    assert_eq!(asked("http://one.test/a"), (1, true));
    assert_eq!(asked("http://one.test/b"), (1, true));
    assert_eq!(asked("https://one.test/a"), (2, true), "another port");
    assert_eq!(asked("https://two.test/a"), (3, true));
    assert_eq!(asked("https://two.test/b"), (3, true));
    a_minute_passes();
    assert_eq!(asked("https://two.test/c"), (4, true));

    names.system.unanswered.store(true, Ordering::SeqCst);
    assert_eq!(asked("https://three.test/a"), (5, false), "never known");
    a_minute_passes();
    assert_eq!(asked("https://two.test/d"), (6, true), "known before");
    assert_eq!(asked("https://two.test/e"), (6, true), "for a minute more");
}

/// Each `ureq` error maps to the error the caller can act on, a TLS failure
/// inside an I/O error included.
///
/// Red-check: read an I/O error by its kind alone (a certificate error reads
/// as a failed connection).
/// ```diff linux
/// src/http/ureq_stack.rs
/// -            if let Some(tls) = tls_failure(io) {
/// +            if let Some(tls) = None::<&rustls::Error> {
/// ```
#[test]
fn ureq_errors_map_to_what_the_caller_can_act_on() {
    use std::io::{Error as Io, ErrorKind};

    use rustls::{CertificateError, Error as Tls};
    use ureq::{Error, Timeout};

    type Expected = fn(&HttpError) -> bool;

    let expired = || Tls::InvalidCertificate(CertificateError::Expired);
    let cases: [(Error, Expected); 10] = [
        (Error::Timeout(Timeout::Connect), |error| {
            *error == HttpError::Timeout
        }),
        (Error::HostNotFound, |error| {
            matches!(error, HttpError::Connect { .. })
        }),
        (Error::Rustls(expired()), |error| {
            matches!(error, HttpError::Tls { .. })
        }),
        (Error::Io(Io::other(expired())), |error| {
            matches!(error, HttpError::Tls { .. })
        }),
        (
            Error::Io(Io::new(ErrorKind::ConnectionRefused, "refused")),
            |error| matches!(error, HttpError::Connect { .. }),
        ),
        (Error::Io(Io::new(ErrorKind::TimedOut, "slow")), |error| {
            *error == HttpError::Timeout
        }),
        (Error::BodyStalled, |error| {
            matches!(error, HttpError::Protocol { .. })
        }),
        (Error::TooManyRedirects, |error| {
            matches!(error, HttpError::Protocol { .. })
        }),
        (Error::BadUri("no".to_owned()), |error| {
            matches!(error, HttpError::Host { .. })
        }),
        (Error::ConnectionFailed, |error| {
            matches!(error, HttpError::Connect { .. })
        }),
    ];
    for (error, expected) in cases {
        let mapped = failure(&error);
        assert!(expected(&mapped), "{error:?} became {mapped:?}");
    }
}
