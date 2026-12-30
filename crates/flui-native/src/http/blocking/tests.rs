//! The blocking client over a scripted stack: what a request answers and
//! follows, and how a body waits for its reader; its codings, its places and
//! its limits in the modules beside.

mod codings;
mod kept;
mod limits;
mod places;

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering as AtomicOrdering};
use std::task::{Context, Poll, Waker};
use std::time::{Duration, Instant};

use flui_foundation::testing::CountingWaker;
use flui_platform::http::{
    HeaderName, HeaderValue, Http, HttpClient, HttpError, HttpRequest, HttpResponse, HttpUrl,
    Method, StatusCode,
};

use super::{BlockingClient, CHUNKS_IN_FLIGHT};
use crate::testing::http::{Body, Counters, Decoding, Reply, Scripted};

fn address(url: &str) -> HttpUrl {
    HttpUrl::try_new(url).expect("an address")
}

fn get(url: &str) -> HttpRequest {
    HttpRequest::get(address(url))
}

fn text<'a>(response: &'a HttpResponse, header: &str) -> Option<&'a str> {
    response.headers().get(header).and_then(HeaderValue::to_str)
}

/// Polls `future` to its end on this thread; a future still pending after
/// five seconds fails the test.
fn block_on<F: std::future::Future>(future: F) -> F::Output {
    let thread = std::thread::current();
    let waker = CountingWaker::calling(move || thread.unpark())
        .shared()
        .waker();
    let mut ctx = Context::from_waker(&waker);
    let mut future = std::pin::pin!(future);
    let until = Instant::now() + Duration::from_secs(5);
    loop {
        if let Poll::Ready(output) = future.as_mut().poll(&mut ctx) {
            return output;
        }
        assert!(Instant::now() < until, "timed out waiting for a future");
        std::thread::park_timeout(Duration::from_millis(50));
    }
}

/// Waits up to five seconds for `done`.
fn eventually(what: &str, done: impl Fn() -> bool) {
    let until = Instant::now() + Duration::from_secs(5);
    while !done() {
        assert!(Instant::now() < until, "timed out waiting: {what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// A caller's waker that panics whenever it is woken, and how often it was.
fn panicking() -> (Waker, Arc<AtomicUsize>) {
    let woken = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&woken);
    let waker = CountingWaker::calling(move || {
        counted.fetch_add(1, AtomicOrdering::SeqCst);
        panic!("the caller's waker");
    });
    (waker.shared().waker(), woken)
}

fn http(stack: Scripted) -> Http {
    Http::new(Arc::new(BlockingClient::new(stack, None)))
}

/// A request answers its head and its whole body, and a stack's failure
/// reaches the caller as it is.
#[test]
fn a_request_on_the_clients_threads_answers_its_head_and_body() {
    let (stack, counters) = Scripted::new(Body::Chunks(3));
    let response = block_on(http(stack).send(get("https://example.test/a")));
    let response = response.expect("the stack answers");
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(block_on(response.into_body().into_bytes()), Ok(vec![7; 24]));
    eventually("the request's thread lets the connection go", || {
        counters.closed.load(AtomicOrdering::SeqCst) == 1
    });
    assert_eq!(counters.aborted.load(AtomicOrdering::SeqCst), 0);

    let failure = HttpError::Tls {
        detail: "not trusted".to_owned(),
    };
    let failed = failure.clone();
    let (stack, _) = Scripted::answering(move |_| Err(failed.clone()));
    assert_eq!(
        block_on(http(stack).send(get("https://example.test/a"))).map(|_| ()),
        Err(failure)
    );

    let declared = Reply::new(200, Body::Chunks(1)).header("content-length", "1000");
    let (stack, _) = Scripted::answering(move |_| Ok(declared.clone()));
    assert_eq!(
        block_on(http(stack).send(get("https://example.test/large").body_limit(100))).map(|_| ()),
        Err(HttpError::TooLarge { limit: 100 })
    );
}

/// A `HEAD` answers the head of a resource larger than the request accepts,
/// a coded one too: what the head says is of the body a `GET` would answer,
/// and none follows it.
#[test]
fn a_head_request_answers_the_length_of_a_resource_past_its_limit() {
    let declared = Reply::new(200, Body::Chunks(0))
        .header("content-length", "1000")
        .header("content-encoding", "gzip");
    let (stack, _) = Scripted::answering(move |_| Ok(declared.clone()));
    let request = HttpRequest::new(Method::Head, address("https://example.test/large"));
    let response =
        block_on(http(stack).send(request.body_limit(100))).expect("the head is answered");
    assert_eq!(text(&response, "content-length"), Some("1000"));
    assert_eq!(text(&response, "content-encoding"), Some("gzip"));
    assert_eq!(block_on(response.into_body().into_bytes()), Ok(Vec::new()));
}

/// The client follows a redirect itself: each
/// hop is one request to the stack, with what [`HttpRequest::follow`] made of
/// it, and the caller sees the last answer alone.
///
/// Red-check: answer the redirect (the caller sees 302); read every redirect's
/// body (the second never ends).
/// ```diff
/// src/http/blocking/serving.rs
/// -        if !request.follow(head.status, &head.headers)? {
/// +        if true {
/// ```
/// ```diff
/// src/http/blocking/serving.rs
/// -        if length.is_some_and(|length| length <= REDIRECT_BODY) {
/// +        if true {
/// ```
#[test]
fn a_redirect_is_followed_to_its_answer() {
    let (stack, counters) = Scripted::answering(|request| {
        Ok(match request.url.path_and_query() {
            "/a" => Reply::new(302, Body::Chunks(2))
                .header("location", "/b?q")
                .header("content-length", "16"),
            "/b?q" => Reply::new(307, Body::Endless).header("location", "https://other.test/c"),
            _ => Reply::new(200, Body::Chunks(1)),
        })
    });
    let http = http(stack);
    let request = HttpRequest::new(Method::Post, address("https://example.test/a"))
        .header(
            HeaderName::try_new("x-api-key").expect("a token"),
            HeaderValue::try_new("secret").expect("a value"),
        )
        .body(b"sent".to_vec());
    let response = block_on(http.send(request)).expect("the last hop answers");
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(block_on(response.into_body().into_bytes()), Ok(vec![7; 8]));
    let sent: Vec<(String, Method, usize, bool)> = counters
        .sent
        .lock()
        .iter()
        .map(|request| {
            (
                request.url.to_string(),
                request.method,
                request.body.as_bytes().len(),
                request.headers.get("x-api-key").is_some(),
            )
        })
        .collect();
    assert_eq!(
        sent,
        [
            ("https://example.test/a".to_owned(), Method::Post, 4, true),
            ("https://example.test/b?q".to_owned(), Method::Get, 0, true),
            ("https://other.test/c".to_owned(), Method::Get, 0, false),
        ]
    );
    assert_eq!(
        counters.read.load(AtomicOrdering::SeqCst),
        2 + 1,
        "a redirect's body is read when its head says that it is short"
    );

    let (stack, counters) =
        Scripted::answering(|_| Ok(Reply::new(302, Body::Chunks(0)).header("location", "/a")));
    let around = block_on(self::http(stack).send(get("https://example.test/a")));
    assert!(
        matches!(around, Err(HttpError::Protocol { .. })),
        "{around:?}"
    );
    assert_eq!(
        counters.opened(),
        usize::from(HttpRequest::MAX_REDIRECTS) + 1
    );
}

/// A body whose type the application did not name goes out as bytes of no known
/// type, on every hop that carries it; a request without one names none.
///
/// Red-check: leave the type out (two systems send the body as a form's
/// fields).
/// ```diff
/// src/http/blocking/serving.rs
/// -        name_the_body(request);
/// ```
#[test]
fn a_body_goes_out_with_a_type() {
    let types = |request: HttpRequest| {
        let (stack, counters) = Scripted::answering(|request| {
            Ok(match request.url.path_and_query() {
                "/a" => Reply::new(307, Body::Chunks(0)).header("location", "/b"),
                _ => Reply::new(200, Body::Chunks(0)),
            })
        });
        assert!(block_on(http(stack).send(request)).is_ok());
        let sent = counters.sent.lock();
        sent.iter()
            .map(|request| {
                let types = request
                    .headers
                    .iter()
                    .filter(|(name, _)| name.as_str() == "content-type");
                types
                    .filter_map(|(_, value)| value.to_str())
                    .collect::<Vec<_>>()
                    .join("|")
            })
            .collect::<Vec<_>>()
    };
    let post = || HttpRequest::new(Method::Post, address("https://example.test/a"));
    let json = HeaderValue::try_new("application/json").expect("a value");
    let named = post()
        .body(b"{}".to_vec())
        .header(HeaderName::try_new("Content-Type").expect("a token"), json);
    assert_eq!(
        types(post().body(b"sent".to_vec())),
        ["application/octet-stream"; 2]
    );
    assert_eq!(types(named), ["application/json"; 2]);
    assert_eq!(types(post()), [""; 2]);
}

fn answer(reply: Reply, request: HttpRequest) -> (Result<HttpResponse, HttpError>, Arc<Counters>) {
    let (stack, counters) = Scripted::answering(move |_| Ok(reply.clone()));
    (block_on(http(stack).send(request)), counters)
}

/// The request's thread reads ahead only as far as the queue holds, and a
/// body dropped while the thread waits for room aborts the connection and
/// ends the thread.
#[test]
fn a_body_left_unread_holds_the_download_until_it_is_dropped() {
    let (stack, counters) = Scripted::new(Body::Endless);
    let http = http(stack);
    let response =
        block_on(http.send(get("https://example.test/stream"))).expect("the stack answers");
    // The queue fills, and one more chunk waits for room.
    eventually("the queue fills", || {
        counters.read.load(AtomicOrdering::SeqCst) == CHUNKS_IN_FLIGHT + 1
    });
    std::thread::sleep(Duration::from_millis(50));
    assert_eq!(
        counters.read.load(AtomicOrdering::SeqCst),
        CHUNKS_IN_FLIGHT + 1,
        "no chunk is read past the queue"
    );
    let mut body = response.into_body();
    assert_eq!(block_on(body.next_chunk()), Some(Ok(vec![7; 8])));
    eventually("a chunk read makes room for one more", || {
        counters.read.load(AtomicOrdering::SeqCst) == CHUNKS_IN_FLIGHT + 2
    });
    drop(body);
    eventually("the dropped body ends the request's thread", || {
        counters.closed.load(AtomicOrdering::SeqCst) == 1
    });
    assert_eq!(counters.aborted.load(AtomicOrdering::SeqCst), 1);
}
