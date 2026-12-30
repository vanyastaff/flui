//! How a dropped request, a dropped body, a deadline and a silent server end
//! a request's work.

use flui_platform::http::BodySource;

use super::super::exchange::{Chunks, Exchange, Stop};
use super::super::kept::Era;
use super::super::workers::SURE;
use super::*;

/// A request dropped before its head aborts the connection and ends its
/// thread; a passed deadline does the same and answers `Timeout`, before the
/// head and while the reader holds the body unread, and the connection is
/// aborted before its thread releases it.
#[test]
fn a_request_left_or_past_its_deadline_aborts_its_connection() {
    let (silent, counters) = Scripted::answering(|_| Ok(Reply::silent()));
    let http = http(silent);
    let pending = http.send(get("https://example.test/silent"));
    eventually("the request is sent", || counters.opened() == 1);
    drop(pending);
    eventually("the dropped request ends its thread", || {
        counters.closed.load(AtomicOrdering::SeqCst) == 1
    });
    assert_eq!(counters.aborted.load(AtomicOrdering::SeqCst), 1);

    let late =
        block_on(http.send(get("https://example.test/silent").deadline(Duration::from_millis(50))));
    assert_eq!(late.map(|_| ()), Err(HttpError::Timeout));
    eventually("the deadline ends the request's thread", || {
        counters.closed.load(AtomicOrdering::SeqCst) == 2
    });

    // A slow abort: the stop aborts the connection before its thread may
    // leave and release it.
    let (mut stack, counters) = Scripted::new(Body::Endless);
    stack.abort_delay = Duration::from_millis(100);
    let held = block_on(
        Http::new(Arc::new(BlockingClient::new(stack, None)))
            .send(get("https://example.test/stream").deadline(Duration::from_millis(100))),
    )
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
    // Direct `BodySource::poll_chunk` check on `Chunks` itself (without `ResponseBody`'s outer fuse).
    let exchange = Arc::new(Exchange::new(
        get("https://example.test/a"),
        Instant::now(),
        Era::default(),
    ));
    exchange.stop(Stop::Timeout);
    let mut chunks = Chunks { exchange };
    let noop_waker = CountingWaker::new().shared().waker();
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

    let (stack, _counters) = Scripted::new(Body::Endless);
    let client = Arc::new(BlockingClient::new(stack, None));
    let response = block_on(
        Http::new(Arc::clone(&client) as Arc<dyn HttpClient>)
            .send(get("https://example.test/stream").deadline(Duration::from_millis(40))),
    )
    .expect("head arrives");
    let mut body = response.into_body();
    // The body never ends of itself, so only the deadline stops the reads, however
    // late a busy machine runs the watchdog.
    let limit = Instant::now() + Duration::from_secs(20);
    let mut saw_timeout = false;
    while Instant::now() < limit {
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
    let fast_client = Arc::new(BlockingClient::new(fast_stack, None));
    let watchdog = Arc::clone(&fast_client.service.watchdog);
    watchdog.fail_next_spawn.store(true, AtomicOrdering::SeqCst);
    let fast_http = Http::new(fast_client as Arc<dyn HttpClient>);
    assert!(matches!(
        block_on(
            fast_http.send(get("https://example.test/fail").deadline(Duration::from_secs(3600)),)
        ),
        Err(HttpError::Host { .. })
    ));
    assert!(
        !watchdog.is_running(),
        "failed thread spawn must leave Watchdog::running false"
    );

    let resp = block_on(
        fast_http.send(get("https://example.test/fast").deadline(Duration::from_secs(3600))),
    )
    .expect("fast head");
    // Drop `BlockingClient` (`fast_http`) BEFORE reading/dropping `resp`, so `Watchdog::close()`
    // runs while `Exchange` is still alive (`strong_count >= 1`) and `Exchange::drop` must wake it!
    drop(fast_http);
    assert_eq!(block_on(resp.into_body().into_bytes()), Ok(vec![7; 8]));

    let deadline = Instant::now() + Duration::from_millis(300);
    while watchdog.is_running() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(
        !watchdog.is_running(),
        "Watchdog thread must prune dead Weak deadlines and exit promptly once Exchange drops after client close"
    );
}

/// A server silent for the idle limit ends the request, before its connection
/// is made, before its head and inside its body, and the connection is
/// aborted.
///
/// Red-check: count from the send alone (the body's silence lasts to the
/// deadline); count a request's body as on its way from the send (a server
/// that is never reached is waited for as long).
/// ```diff
/// src/http/blocking/body.rs
/// -        self.exchange.listen();
///          let read = self.connection.read();
/// ```
/// ```diff
/// src/http/blocking/serving.rs
/// -        exchange.listen();
/// +        if request.body.is_empty() {
/// +            exchange.listen();
/// +        }
///          let head = connection.send(&|upload| match upload {
/// ```
#[test]
fn a_silent_server_ends_the_request_at_its_idle_limit() {
    let limit = Duration::from_millis(40);
    let upload = HttpRequest::new(Method::Post, address("https://example.test/a")).body(vec![7; 8]);
    for (reply, request) in [
        (Reply::silent(), get("https://example.test/a")),
        (Reply::silent(), upload.clone()),
        (Reply::unreached(), upload),
    ] {
        let (response, counters) = answer(reply, request.idle_limit(limit));
        assert_eq!(response.map(|_| ()), Err(HttpError::Timeout));
        eventually("the silent connection is aborted", || {
            counters.aborted.load(AtomicOrdering::SeqCst) == 1
        });
    }

    let stalled = Reply::new(200, Body::Stalled([vec![7; 8]].into()));
    let (response, _) = answer(stalled, get("https://example.test/a").idle_limit(limit));
    let mut body = response.expect("the head arrives").into_body();
    assert_eq!(block_on(body.next_chunk()), Some(Ok(vec![7; 8])));
    assert_eq!(
        block_on(body.next_chunk()),
        Some(Err(HttpError::Timeout)),
        "the body's silence counts too"
    );
}

/// The idle limit counts the server's silence alone: not the time the
/// request's own body takes to go out, not a reader's pause, and not the wait
/// for a place.
///
/// Red-check: count from the send (the upload times out); leave the count on
/// while the queue is full (the paused reader's body fails).
/// ```diff
/// src/http/blocking/serving.rs
/// -            Upload::Started => exchange.heard(),
/// +            Upload::Started => {}
/// ```
/// ```diff
/// src/http/blocking/body.rs
///          let read = self.connection.read();
/// -        self.exchange.heard();
/// ```
#[test]
fn only_the_servers_silence_counts() {
    let limit = Duration::from_millis(40);
    let pause = limit * 4;

    let upload = HttpRequest::new(Method::Post, address("https://example.test/a"))
        .body(vec![7; 8])
        .idle_limit(limit);
    let slow = Reply::new(200, Body::Chunks(1)).after_upload(pause);
    let (response, _) = answer(slow, upload);
    assert!(response.is_ok(), "{response:?}");

    let (response, counters) = answer(
        Reply::new(200, Body::Endless),
        get("https://example.test/a").idle_limit(limit),
    );
    let mut body = response.expect("the head arrives").into_body();
    std::thread::sleep(pause);
    assert_eq!(counters.aborted.load(AtomicOrdering::SeqCst), 0);
    for _ in 0..2 * CHUNKS_IN_FLIGHT {
        assert_eq!(block_on(body.next_chunk()), Some(Ok(vec![7; 8])));
    }

    let (stack, counters) = Scripted::answering(|request| {
        Ok(match request.url.path_and_query() {
            "/silent" => Reply::silent(),
            _ => Reply::new(200, Body::Chunks(1)),
        })
    });
    let http = http(stack);
    let silent: Vec<_> = (0..SURE)
        .map(|_| http.send(get("https://example.test/silent")))
        .collect();
    eventually("the origin's room is taken", || counters.opened() == SURE);
    let waiting = http.send(get("https://example.test/a").idle_limit(limit));
    std::thread::sleep(pause);
    drop(silent);
    assert!(block_on(waiting).is_ok());
}

/// A request that stopped while it waited gives its body up at once, not when
/// its turn comes.
#[test]
fn a_stopped_request_gives_its_body_up() {
    let exchange = Exchange::new(
        get("https://example.test/a"),
        Instant::now(),
        Era::default(),
    );
    exchange.stop(Stop::Left);
    assert!(exchange.take_request().is_none());

    let exchange = Exchange::new(
        get("https://example.test/a"),
        Instant::now(),
        Era::default(),
    );
    let request = exchange.take_request().expect("the first hop takes it");
    exchange.stop(Stop::Left);
    exchange.put_back(request);
    assert!(exchange.take_request().is_none(), "nor is it sent on");
}

/// Nothing would end the wait for a server whose request is answered already:
/// its connection is not armed.
///
/// Red-check: look at the stop alone, and the thread and its place are held
/// for as long as the server is silent.
/// ```diff
/// src/http/blocking/exchange.rs
///      pub(super) fn arm(&self, abort: Arc<dyn Abort>) -> bool {
///          {
///              let mut state = self.lock();
/// -            if !state.is_over() {
/// +            if state.stop.is_none() {
/// ```
#[test]
fn a_request_its_reserve_answered_opens_no_connection() {
    struct Aborted(AtomicUsize);
    impl super::super::Abort for Aborted {
        fn abort(&self) {
            self.0.fetch_add(1, AtomicOrdering::SeqCst);
        }
    }
    let exchange = Exchange::new(
        get("https://example.test/a"),
        Instant::now(),
        Era::default(),
    );
    let head = super::super::Head {
        status: StatusCode::OK,
        headers: flui_platform::http::Headers::new(),
    };
    exchange.hold_in_reserve(head, b"kept".to_vec(), true);
    exchange.stop(Stop::Timeout);
    let aborted = Arc::new(Aborted(AtomicUsize::new(0)));
    assert!(!exchange.arm(Arc::clone(&aborted) as Arc<dyn super::super::Abort>));
    assert_eq!(aborted.0.load(AtomicOrdering::SeqCst), 1);
}

/// A caller's waker that panics as its deadline falls leaves the next
/// request its deadline.
///
/// Red-check: let the panic end the watchdog's thread (the second request
/// waits for ever).
/// ```diff
/// src/http/blocking/watchdog.rs
/// -            let next = catch(|| exchange?.upgrade()?.look(now)).unwrap_or_else(|panic| {
/// -                discard_payload(panic.into_payload());
/// -                None
/// -            });
/// +            let next = exchange.and_then(|exchange| exchange.upgrade()?.look(now));
/// ```
#[test]
fn a_panicking_waker_leaves_the_other_deadlines() {
    let (stack, _) = Scripted::answering(|_| Ok(Reply::silent()));
    let http = http(stack);
    let silent = || get("https://example.test/silent").deadline(Duration::from_millis(50));
    let (waker, panics) = panicking();
    let mut first = http.send(silent());
    assert!(
        first
            .as_mut()
            .poll(&mut Context::from_waker(&waker))
            .is_pending()
    );
    eventually("the deadline woke the caller", || {
        panics.load(AtomicOrdering::SeqCst) == 1
    });
    assert_eq!(
        block_on(http.send(silent())).map(|_| ()),
        Err(HttpError::Timeout)
    );
    assert_eq!(block_on(first).map(|_| ()), Err(HttpError::Timeout));
}
