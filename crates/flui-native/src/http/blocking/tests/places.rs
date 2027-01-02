//! How many requests a server is sent at once, which request goes next, and
//! the threads they run on.

use crate::hold::hold_for;
use std::collections::VecDeque;

use super::super::workers::{MOST, MULTIPLEXED, SURE, Workers};
use super::*;

/// Answers `/silent` with nothing, `/many` over a connection that carries
/// many requests, `/there?<address>` with a redirect to the address, and
/// anything else at once.
fn servers() -> (Scripted, Arc<Counters>) {
    Scripted::answering(|request| {
        let (path, query) = request
            .url
            .path_and_query()
            .split_once('?')
            .unwrap_or((request.url.path_and_query(), ""));
        Ok(match path {
            "/silent" => Reply::silent(),
            "/many" => Reply::new(200, Body::Endless).multiplexed(),
            "/there" => Reply::new(302, Body::Chunks(0)).header("location", query),
            _ => Reply::new(200, Body::Chunks(1)),
        })
    })
}

/// The requests the stack was given after the first `from`, in order.
fn sent(counters: &Counters, from: usize) -> Vec<String> {
    let sent = counters.sent.lock();
    sent[from..]
        .iter()
        .map(|request| request.url.to_string())
        .collect()
}

/// An origin is sent [`SURE`] requests at once and the rest wait their turn,
/// without holding another origin back; a request that waits still has its
/// deadline, and one given up while it waited is never sent.
///
/// Red-check: count no origin (every request opens at once); hold every origin
/// to one count (the other origin waits too).
/// ```diff
/// src/http/blocking/workers.rs
/// -        let sure = waiting.min(SURE.saturating_sub(self.taken));
/// +        let sure = waiting;
/// ```
/// ```diff
/// src/http/blocking/workers.rs
/// -        state.wait(origin, job, true);
/// +        state.wait("", job, true);
/// ```
#[test]
fn an_origin_is_sent_a_few_requests_at_once() {
    let (stack, counters) = servers();
    let http = http(stack);
    let mut silent: Vec<_> = (0..SURE)
        .map(|_| http.send(get("https://example.test/silent")))
        .collect();
    eventually("the origin's room is taken", || counters.opened() == SURE);

    let waiting = http.send(get("https://example.test/waiting"));
    let left = http.send(get("https://example.test/left"));
    assert_eq!(
        block_on(http.send(get("https://example.test/late").deadline(Duration::from_millis(50))))
            .map(|_| ()),
        Err(HttpError::Timeout),
        "a deadline counts while the request waits"
    );
    drop(left);
    for other in ["https://other.test/a", "https://example.test:8443/a"] {
        assert!(block_on(http.send(get(other))).is_ok(), "{other}");
    }
    assert_eq!(
        counters.opened(),
        SURE + 2,
        "the origin's own requests wait"
    );

    drop(silent.pop());
    let answered = block_on(waiting).expect("the next in line is sent");
    assert_eq!(block_on(answered.into_body().into_bytes()), Ok(vec![7; 8]));
    let after = block_on(http.send(get("https://example.test/after")));
    assert!(after.is_ok(), "the room is given on");
    assert_eq!(
        sent(&counters, SURE + 2),
        ["https://example.test/waiting", "https://example.test/after"]
    );
}

/// An origin whose connection carries many requests is sent more of them at
/// once, up to [`MULTIPLEXED`], and what one origin takes past its sure places
/// is not there for the next, whose sure places are.
///
/// Red-check: give every origin the larger room (an HTTP/1.1 server is opened
/// a connection for each); count no shared places (the second origin takes as
/// many, and leaves the client's threads to nobody else).
/// ```diff
/// src/http/blocking/workers.rs
/// -        let shared = if self.multiplexes {
/// +        let shared = if true {
/// ```
/// ```diff
/// src/http/blocking/workers.rs
/// -            self.shared += 1;
/// @@
/// -            self.shared -= 1;
/// ```
#[test]
fn a_connection_that_carries_many_makes_room_for_more() {
    {
        let (stack, counters) = servers();
        let plain = http(stack);
        let _silent: Vec<_> = (0..=SURE)
            .map(|_| plain.send(get("https://plain.test/silent")))
            .collect();
        eventually("the origin's room is taken", || counters.opened() >= SURE);
        hold_for(Duration::from_millis(30));
        assert_eq!(counters.opened(), SURE, "one that carries one at a time");
    }

    let (stack, counters) = servers();
    let http = http(stack);
    // The heads arrived, and their bodies are never read.
    let mut unread = VecDeque::new();
    let mut silent = Vec::new();
    for (origin, room) in [
        ("https://one.test", MULTIPLEXED),
        ("https://two.test", SURE),
    ] {
        let before = counters.opened();
        let many = http.send(get(&format!("{origin}/many")));
        unread.push_back(block_on(many).expect("the head arrives"));
        let request = get(&format!("{origin}/silent"));
        silent.extend((0..MULTIPLEXED).map(|_| http.send(request.clone())));
        eventually("the origin's room is taken", || {
            counters.opened() >= before + room
        });
        hold_for(Duration::from_millis(30));
        assert_eq!(counters.opened(), before + room, "{origin}");
    }

    // The first origin gives up its places, and the second takes the shared
    // ones among them.
    // The one that waits first, or it would take a place that is given up.
    silent.drain(..MULTIPLEXED).rev().for_each(drop);
    drop(unread.pop_front());
    eventually("the shared places go to who waits", || {
        counters.opened() == 2 * MULTIPLEXED
    });
}

/// All origins together are sent [`MOST`] requests at once, and the next place
/// goes to the origin with the fewest under way, not to the request that waits
/// longest.
///
/// Red-check: take the longest waiting (the busy origin's request is next).
/// ```diff
/// src/http/blocking/workers.rs
/// -                Some((origin, (is_behind, entry.taken, turn)))
/// +                Some((origin, (is_behind, turn)))
/// ```
#[test]
fn the_next_place_goes_to_the_origin_with_the_fewest_under_way() {
    let (stack, counters) = servers();
    let http = http(stack);
    let mut silent: Vec<_> = (0..MOST)
        .map(|at| http.send(get(&format!("https://{}.test/silent", at / SURE))))
        .collect();
    eventually("every place is taken", || counters.opened() == MOST);

    // One more than there are places for its origin, whose others are under way.
    let busy = http.send(get(&format!("https://{}.test/busy", MOST / SURE)));
    let new = http.send(get("https://new.test/a"));
    hold_for(Duration::from_millis(30));
    assert_eq!(counters.opened(), MOST);

    drop(silent.swap_remove(0));
    assert!(block_on(new).is_ok());
    assert!(block_on(busy).is_ok(), "the place is given on");
    assert_eq!(
        sent(&counters, MOST),
        [
            "https://new.test/a".to_owned(),
            format!("https://{}.test/busy", MOST / SURE)
        ]
    );
}

/// A redirect to another origin waits for a place there, and leaves its own to
/// the next request; its deadline counts meanwhile.
///
/// Red-check: follow it on the place it has (the other origin is sent one
/// more than its room).
/// ```diff
/// src/http/blocking/serving.rs
/// -                    if self.first_of(&request) != from.origin() {
/// +                    if false {
/// ```
#[test]
fn a_redirect_waits_for_a_place_at_its_new_origin() {
    let (stack, counters) = servers();
    let http = http(stack);
    let mut silent: Vec<_> = (0..SURE)
        .map(|_| http.send(get("https://other.test/silent")))
        .collect();
    eventually("the origin's room is taken", || counters.opened() == SURE);

    let there = get("https://example.test/there?https://other.test/a");
    let late = http.send(there.clone().deadline(Duration::from_millis(50)));
    assert_eq!(block_on(late).map(|_| ()), Err(HttpError::Timeout));
    let redirected: Vec<_> = (0..SURE).map(|_| http.send(there.clone())).collect();
    eventually("the redirects are answered", || {
        counters.opened() == 2 * SURE + 1
    });
    assert!(
        block_on(http.send(get("https://example.test/a"))).is_ok(),
        "the redirects hold no place at the origin they came from"
    );
    assert_eq!(counters.opened(), 2 * SURE + 2, "the redirects wait");

    drop(silent.pop());
    for request in redirected {
        let response = block_on(request).expect("the new origin answers");
        assert_eq!(response.status(), StatusCode::OK);
    }
    assert_eq!(
        sent(&counters, 2 * SURE + 2),
        vec!["https://other.test/a"; SURE]
    );
}

/// Requests one after another run on one thread, and what a request's limits
/// kept is given up as it ends rather than when they fall.
///
/// Red-check: start a thread per request; leave the deadline to fall.
/// ```diff
/// src/http/blocking/workers.rs
/// -            .saturating_sub(state.idle + state.starting + free)
/// +            .saturating_sub(state.starting + free)
/// ```
/// ```diff
/// src/http/blocking/watchdog.rs
/// -            watch_list.set(self.id, None);
/// ```
#[test]
fn requests_in_a_row_leave_one_thread_and_no_deadline() {
    let (stack, _) = Scripted::new(Body::Chunks(1));
    let client = Arc::new(BlockingClient::new(stack, None));
    let http = Http::new(Arc::clone(&client) as Arc<dyn HttpClient>);
    for _ in 0..50 {
        let response = block_on(http.send(get("https://example.test/a"))).expect("an answer");
        assert_eq!(block_on(response.into_body().into_bytes()), Ok(vec![7; 8]));
        eventually("the thread is free again", || client.workers.idle() == 1);
    }
    assert_eq!(client.workers.threads(), 1);
    assert_eq!(client.service.watchdog.kept(), 0);
}

/// A thread that finds nothing to do leaves after a while, and the next
/// request starts another.
#[test]
fn an_idle_thread_leaves() {
    let (stack, _) = Scripted::new(Body::Chunks(1));
    let workers = Workers::new(Duration::from_millis(20));
    let client = Arc::new(BlockingClient::with_workers(stack, None, workers));
    let http = Http::new(Arc::clone(&client) as Arc<dyn HttpClient>);
    for _ in 0..2 {
        assert!(block_on(http.send(get("https://example.test/a"))).is_ok());
        eventually("the thread left", || client.workers.threads() == 0);
    }
}

/// A request that no thread can start for is refused at once and gives its
/// place up; while other threads run, it waits for one of them.
///
/// Red-check: answer nothing (the caller waits for its deadline).
/// ```diff
/// src/http/blocking/workers.rs
/// -            Err(error) if state.threads == 0 => {
/// +            Err(error) if false => {
/// ```
#[test]
fn a_request_no_thread_starts_for_is_refused_or_waits() {
    let (stack, counters) = servers();
    let client = Arc::new(BlockingClient::new(stack, None));
    let http = Http::new(Arc::clone(&client) as Arc<dyn HttpClient>);
    let fail = || {
        let fails = &client.workers.fail_next_spawn;
        fails.store(true, AtomicOrdering::SeqCst);
    };
    fail();
    assert!(matches!(
        block_on(http.send(get("https://example.test/a"))),
        Err(HttpError::Host { .. })
    ));
    assert_eq!(counters.opened(), 0, "nor is it sent later");

    let silent = http.send(get("https://example.test/silent"));
    eventually("a thread runs", || counters.opened() == 1);
    fail();
    let waiting = http.send(get("https://example.test/waiting"));
    drop(silent);
    assert!(block_on(waiting).is_ok(), "the thread there is gets to it");
    assert_eq!(client.workers.threads(), 1);
}

/// A caller's waker that panics takes neither the thread that called it nor
/// the request's place.
///
/// Red-check: let the panic through (the thread ends, and its place with it).
/// ```diff
/// src/http/blocking/workers.rs
/// -            let moved = catch(|| job(&place)).unwrap_or_else(|panic| {
/// -                discard_payload(panic.into_payload());
/// -                None
/// -            });
/// +            let moved = job(&place);
/// ```
#[test]
fn a_panicking_waker_costs_neither_a_thread_nor_a_place() {
    let (stack, _) = Scripted::answering(|_| {
        Ok(Reply::new(200, Body::Chunks(1)).after_upload(Duration::from_millis(30)))
    });
    let client = Arc::new(BlockingClient::new(stack, None));
    let http = Http::new(Arc::clone(&client) as Arc<dyn HttpClient>);
    let (waker, panics) = panicking();
    for woken in 1..=SURE + 1 {
        let mut request = http.send(get("https://example.test/a"));
        let mut ctx = Context::from_waker(&waker);
        assert!(request.as_mut().poll(&mut ctx).is_pending());
        eventually("the thread woke the caller", || {
            panics.load(AtomicOrdering::SeqCst) == woken
        });
        // Until then the next request would start a second thread.
        eventually("the thread is free again", || client.workers.idle() == 1);
    }
    assert_eq!(client.workers.threads(), 1);
    assert!(block_on(http.send(get("https://example.test/a"))).is_ok());
}
