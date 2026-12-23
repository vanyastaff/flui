//! The blocking client over a scripted stack: what a request answers, how
//! its body waits for the reader, and how a dropped request, a dropped body
//! and a passed deadline end the request's thread.

use std::sync::Arc;
use std::sync::atomic::Ordering as AtomicOrdering;
use std::task::{Context, Poll};
use std::time::{Duration, Instant};

use flui_platform::http::{
    HeaderName, HeaderValue, Http, HttpError, HttpRequest, Method, StatusCode,
};

use super::{BlockingClient, CHUNKS_IN_FLIGHT};
use crate::testing::http::{Body, Scripted};

/// Polls `future` to its end on this thread; a future still pending after
/// five seconds fails the test.
fn block_on<F: std::future::Future>(future: F) -> F::Output {
    let thread = std::thread::current();
    let waker = flui_foundation::testing::CountingWaker::calling(move || thread.unpark())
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

fn http(stack: Scripted) -> Http {
    Http::new(Arc::new(BlockingClient::new(stack)))
}

/// A request answers its head and its whole body, and a stack's failure
/// reaches the caller as it is.
#[test]
fn a_request_on_its_own_thread_answers_its_head_and_body() {
    let (stack, counters) = Scripted::new(Body::Chunks(3));
    let http = http(stack);
    let response =
        block_on(http.send(HttpRequest::get("https://example.test/a"))).expect("the stack answers");
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(block_on(response.into_body().into_bytes()), Ok(vec![7; 24]));
    eventually("the request's thread leaves", || {
        counters.closed.load(AtomicOrdering::SeqCst) == 1
    });
    assert_eq!(counters.aborted.load(AtomicOrdering::SeqCst), 0);

    assert_eq!(
        block_on(http.send(HttpRequest::get("ftp://example.test/a"))).map(|_| ()),
        Err(HttpError::InvalidUrl {
            url: "ftp://example.test/a".to_owned()
        })
    );

    let (mut declared, _) = Scripted::new(Body::Chunks(1));
    declared.headers.append(
        HeaderName::try_new("content-length").expect("a token"),
        HeaderValue::try_new("1000").expect("a value"),
    );
    assert_eq!(
        block_on(
            Http::new(Arc::new(BlockingClient::new(declared)))
                .send(HttpRequest::get("https://example.test/large").body_limit(100))
        )
        .map(|_| ()),
        Err(HttpError::TooLarge { limit: 100 })
    );
}

/// A `HEAD` answers the head of a resource larger than the request accepts:
/// its `Content-Length` is the resource's, and no body follows it.
#[test]
fn a_head_request_answers_the_length_of_a_resource_past_its_limit() {
    let (mut declared, _) = Scripted::new(Body::Chunks(0));
    declared.headers.append(
        HeaderName::try_new("content-length").expect("a token"),
        HeaderValue::try_new("1000").expect("a value"),
    );
    let request = HttpRequest::new(Method::Head, "https://example.test/large").body_limit(100);
    let response = block_on(http(declared).send(request)).expect("the head is answered");
    assert_eq!(
        response
            .headers()
            .get("content-length")
            .and_then(HeaderValue::to_str),
        Some("1000")
    );
    assert_eq!(block_on(response.into_body().into_bytes()), Ok(Vec::new()));
}

/// The request's thread reads ahead only as far as the queue holds, and a
/// body dropped while the thread waits for room aborts the connection and
/// ends the thread.
#[test]
fn a_body_left_unread_holds_the_download_until_it_is_dropped() {
    let (stack, counters) = Scripted::new(Body::Endless);
    let http = http(stack);
    let response = block_on(http.send(HttpRequest::get("https://example.test/stream")))
        .expect("the stack answers");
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

/// A request dropped before its head aborts the connection and ends its
/// thread; a passed deadline does the same and answers `Timeout`, before the
/// head and while the reader holds the body unread, and the connection is
/// aborted before its thread releases it.
#[test]
fn a_request_left_or_past_its_deadline_aborts_its_connection() {
    let (mut silent, counters) = Scripted::new(Body::Endless);
    silent.silent = true;
    let http = http(silent);
    let pending = http.send(HttpRequest::get("https://example.test/silent"));
    std::thread::sleep(Duration::from_millis(20));
    drop(pending);
    eventually("the dropped request ends its thread", || {
        counters.closed.load(AtomicOrdering::SeqCst) == 1
    });
    assert_eq!(counters.aborted.load(AtomicOrdering::SeqCst), 1);

    let late =
        block_on(http.send(
            HttpRequest::get("https://example.test/silent").deadline(Duration::from_millis(50)),
        ));
    assert_eq!(late.map(|_| ()), Err(HttpError::Timeout));
    eventually("the deadline ends the request's thread", || {
        counters.closed.load(AtomicOrdering::SeqCst) == 2
    });

    // A slow abort: the stop aborts the connection before its thread may
    // leave and release it.
    let (mut stack, counters) = Scripted::new(Body::Endless);
    stack.abort_delay = Duration::from_millis(100);
    let held = block_on(Http::new(Arc::new(BlockingClient::new(stack))).send(
        HttpRequest::get("https://example.test/stream").deadline(Duration::from_millis(100)),
    ))
    .expect("the head arrives within the deadline");
    eventually(
        "a body held unread past its deadline ends the thread",
        || counters.closed.load(AtomicOrdering::SeqCst) == 1,
    );
    assert_eq!(counters.aborted.load(AtomicOrdering::SeqCst), 1);
    assert_eq!(
        block_on(held.into_body().into_bytes()),
        Err(HttpError::Timeout),
        "the reader learns the deadline passed after the chunks it left"
    );
}

#[test]
fn timed_out_body_stream_emits_timeout_once_then_terminates_and_watchdog_exits_after_drop() {
    use super::{Chunks, Exchange, Stop};
    use flui_platform::http::BodySource;

    // Direct `BodySource::poll_chunk` check on `Chunks` itself (without `ResponseBody`'s outer fuse).
    let exchange = Arc::new(Exchange::default());
    exchange.stop(Stop::Timeout);
    let mut chunks = Chunks { exchange };
    let noop_waker = flui_foundation::testing::CountingWaker::new()
        .shared()
        .waker();
    let mut ctx = Context::from_waker(&noop_waker);
    assert_eq!(
        std::pin::Pin::new(&mut chunks).poll_chunk(&mut ctx),
        Poll::Ready(Some(Err(HttpError::Timeout))),
        "first Chunks::poll_chunk after Stop::Timeout must emit HttpError::Timeout"
    );
    assert_eq!(
        std::pin::Pin::new(&mut chunks).poll_chunk(&mut ctx),
        Poll::Ready(None),
        "second Chunks::poll_chunk after Stop::Timeout must terminate with None"
    );
    drop(chunks);

    let (stack, counters) = Scripted::new(Body::Endless);
    let client = Arc::new(BlockingClient::new(stack));
    let response = block_on(
        Http::new(Arc::clone(&client) as Arc<dyn flui_platform::http::HttpClient>).send(
            HttpRequest::get("https://example.test/stream").deadline(Duration::from_millis(40)),
        ),
    )
    .expect("head arrives");
    let mut body = response.into_body();
    // The endless body answers a chunk for each one read until the watchdog
    // stops it, however late the host's timer wakes the watchdog.
    eventually("the deadline aborts the connection", || {
        counters.aborted.load(AtomicOrdering::SeqCst) == 1
    });
    // Drain any prefetched chunks, then observe `Timeout` once followed by `None`.
    let mut saw_timeout = false;
    for _ in 0..(CHUNKS_IN_FLIGHT + 4) {
        match block_on(body.next_chunk()) {
            Some(Ok(_)) => {}
            Some(Err(HttpError::Timeout)) => {
                saw_timeout = true;
                break;
            }
            other => panic!("unexpected chunk before timeout: {other:?}"),
        }
    }
    assert!(saw_timeout, "stream must emit HttpError::Timeout");
    assert_eq!(
        block_on(body.next_chunk()),
        None,
        "after emitting Timeout once, subsequent body polls must terminate with None"
    );
    drop(body);
    drop(client);

    // Watchdog spawn failure leaves `running == false` and preserves any pre-queued deadlines,
    // and dropping `BlockingClient` while an `Exchange` (`resp`) is still held alive exits
    // promptly as soon as `Exchange::drop` wakes the closed watchdog!
    let (fast_stack, _) = Scripted::new(Body::Chunks(1));
    let fast_client = Arc::new(BlockingClient::new(fast_stack));
    let watchdog = Arc::clone(&fast_client.watchdog);
    watchdog.fail_next_spawn.store(true, AtomicOrdering::SeqCst);
    let fast_http = Http::new(fast_client as Arc<dyn flui_platform::http::HttpClient>);
    assert!(matches!(
        block_on(fast_http.send(
            HttpRequest::get("https://example.test/fail").deadline(Duration::from_secs(3600)),
        )),
        Err(HttpError::Host { .. })
    ));
    assert!(
        !watchdog.is_running(),
        "failed thread spawn must leave Watchdog::running false"
    );

    let resp =
        block_on(fast_http.send(
            HttpRequest::get("https://example.test/fast").deadline(Duration::from_secs(3600)),
        ))
        .expect("fast head");
    // Drop `BlockingClient` (`fast_http`) BEFORE reading/dropping `resp`, so `Watchdog::close()`
    // runs while `Exchange` is still alive (`strong_count >= 1`) and `Exchange::drop` must wake it!
    drop(fast_http);
    assert_eq!(block_on(resp.into_body().into_bytes()), Ok(vec![7; 8]));

    eventually(
        "the watchdog prunes dead deadlines and exits once the exchange drops after the client",
        || !watchdog.is_running(),
    );
}
