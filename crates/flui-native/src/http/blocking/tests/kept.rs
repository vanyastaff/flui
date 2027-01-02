//! What a client answers from its disk, and what it asks a server after it (ADR-0612).

use crate::hold::hold_for;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicU16, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use flui_platform::http::{
    HeaderName, HeaderValue, Http, HttpError, HttpRequest, HttpUrl, Keep, Method, StatusCode,
};

use super::super::workers::SURE;
use super::{block_on, eventually, get};
use crate::http::blocking::{BlockingClient, CHUNKS_IN_FLIGHT, KeptAnswers};
use crate::testing::http::{Body, Counters, Reply, Scripted};

const TILE: &str = "https://tiles.test/1/2/3.png";

/// A server that holds one document of a version, under a word on how long it holds, and is up or
/// fails in some way.
#[derive(Default)]
struct Server {
    version: AtomicUsize,
    /// The status of its answers; 0 is up, 1 is not reached and 2 is silent.
    failing: AtomicU16,
}

const NOT_REACHED: u16 = 1;
const SILENT: u16 = 2;

impl Server {
    fn answer(&self, request: &HttpRequest, says: &str) -> Result<Reply, HttpError> {
        let version = self.version.load(Ordering::SeqCst);
        let tag = format!("\"{version}\"");
        let holds = (request.headers.get("if-none-match")).and_then(HeaderValue::to_str)
            == Some(tag.as_str());
        let (status, body) = match self.failing.load(Ordering::SeqCst) {
            NOT_REACHED => {
                return Err(HttpError::Connect {
                    detail: "no network".to_owned(),
                });
            }
            SILENT => return Ok(Reply::silent()),
            0 if holds => (304, Vec::new()),
            0 => (200, format!("version {version}").into_bytes()),
            status => (status, b"a page of the failure".to_vec()),
        };
        Ok(Reply::new(status, Body::Sent([body].into()))
            .header("cache-control", says)
            .header("etag", &tag))
    }
}

/// A client over `folder` and a server whose answers say `says`.
fn client(folder: &Path, says: &'static str) -> (Http, Arc<Server>, Arc<Counters>) {
    let server = Arc::new(Server::default());
    let answering = Arc::clone(&server);
    let (stack, counters) = Scripted::answering(move |request| answering.answer(request, says));
    (over(folder, stack), server, counters)
}

fn over(folder: &Path, stack: Scripted) -> Http {
    within(1 << 20, folder, stack)
}

fn within(limit: u64, folder: &Path, stack: Scripted) -> Http {
    let folder = folder.join("kept");
    let kept = KeptAnswers::new(limit, move || Some(folder.clone()));
    Http::new(Arc::new(BlockingClient::new(stack, Some(Arc::new(kept)))))
}

/// The status and the text of what `http` answers.
fn load(http: &Http, request: HttpRequest) -> (u16, String) {
    try_load(http, request).expect("an answer")
}

fn try_load(http: &Http, request: HttpRequest) -> Result<(u16, String), HttpError> {
    let response = block_on(http.send(request))?;
    let status = response.status().as_u16();
    let body = block_on(response.into_body().into_bytes())?;
    Ok((status, String::from_utf8(body).expect("text")))
}

fn version(version: usize) -> (u16, String) {
    (200, format!("version {version}"))
}

/// How many answers are kept in `folder`, each whole.
fn kept_in(folder: &Path) -> usize {
    std::fs::read_dir(folder.join("kept")).map_or(0, |files| {
        files
            .filter(|file| {
                file.as_ref()
                    .is_ok_and(|file| file.path().extension().is_none())
            })
            .count()
    })
}

fn is_kept(folder: &Path) {
    eventually("the answer is on the disk", || kept_in(folder) == 1);
}

/// Waits until one more answer is kept than what `http` was given before: whatever was to be
/// written is, or never will be.
fn all_is_written(http: &Http, counters: &Counters) {
    let last = || get("https://tiles.test/last").keep(Keep::ByTheServer);
    eventually("the last answer is on the disk", || {
        let opened = counters.opened();
        load(http, last());
        counters.opened() == opened
    });
}

#[test]
fn an_answer_that_holds_asks_no_server_at_the_next_start() {
    let folder = tempfile::tempdir().expect("a folder");
    let (http, _, counters) = client(folder.path(), "max-age=3600");
    let picture = || get(TILE).keep(Keep::ByTheServer);
    assert_eq!(load(&http, picture()), version(0));
    is_kept(folder.path());
    assert_eq!(load(&http, picture()), version(0));
    assert_eq!(counters.opened(), 1);

    let (next, server, counters) = client(folder.path(), "max-age=3600");
    server.version.store(1, Ordering::SeqCst);
    assert_eq!(load(&next, picture()), version(0));
    assert_eq!(load(&next, picture().keep(Keep::OldFirst)), version(0));
    assert_eq!(counters.opened(), 0);
    // One that does not ask for it has the server's.
    assert_eq!(load(&next, get(TILE)), version(1));
    assert_eq!(counters.opened(), 1);
}

#[test]
fn a_request_that_does_not_ask_keeps_nothing() {
    let folder = tempfile::tempdir().expect("a folder");
    let (http, _, counters) = client(folder.path(), "public, max-age=3600");
    assert_eq!(load(&http, get(TILE)), version(0));
    all_is_written(&http, &counters);
    assert_eq!(kept_in(folder.path()), 1);
}

/// A body that says no length is too long for its reader once it is there, and for the disk too.
#[test]
fn what_is_longer_than_its_request_admits_is_not_kept() {
    let folder = tempfile::tempdir().expect("a folder");
    let (http, _, counters) = client(folder.path(), "max-age=3600");
    let short = get(TILE).keep(Keep::ByTheServer).body_limit(4);
    assert!(matches!(
        try_load(&http, short),
        Err(HttpError::TooLarge { limit: 4 })
    ));
    all_is_written(&http, &counters);
    assert_eq!(kept_in(folder.path()), 1);
}

/// What is kept is the document, whatever the server coded it in.
#[test]
fn a_coded_answer_is_kept_decoded() {
    let folder = tempfile::tempdir().expect("a folder");
    let document = b"a document ".repeat(100);
    let coded = super::codings::gzip(&document, 1000);
    let (stack, counters) = Scripted::answering(move |_| {
        Ok(Reply::new(200, Body::Sent(coded.clone()))
            .header("content-encoding", "gzip")
            .header("cache-control", "max-age=60"))
    });
    let http = over(folder.path(), stack);
    load(&http, get(TILE).keep(Keep::ByTheServer));
    is_kept(folder.path());
    let kept = block_on(http.send(get(TILE).keep(Keep::ByTheServer))).expect("the disk answers");
    assert_eq!(counters.opened(), 1);
    assert!(kept.headers().get("content-encoding").is_none());
    assert_eq!(block_on(kept.into_body().into_bytes()), Ok(document));
}

/// A server may say with a 304 that its answer is not to be kept any more.
#[test]
fn a_304_may_take_the_kept_answer_away() {
    let folder = tempfile::tempdir().expect("a folder");
    let (stack, _) = Scripted::answering(|request| {
        Ok(if request.headers.get("if-none-match").is_some() {
            Reply::new(304, Body::Chunks(0)).header("cache-control", "no-store")
        } else {
            Reply::new(200, Body::Sent([b"version 0".to_vec()].into()))
                .header("cache-control", "max-age=0")
                .header("etag", "\"0\"")
        })
    });
    let http = over(folder.path(), stack);
    let picture = || get(TILE).keep(Keep::ByTheServer);
    assert_eq!(load(&http, picture()), version(0));
    is_kept(folder.path());
    assert_eq!(load(&http, picture()), version(0), "it holds this once");
    assert_eq!(kept_in(folder.path()), 0);
}

#[test]
fn one_that_is_out_of_date_is_asked_for_by_its_tag() {
    let folder = tempfile::tempdir().expect("a folder");
    let (http, server, counters) = client(folder.path(), "max-age=0");
    let picture = || get(TILE).keep(Keep::ByTheServer);
    assert_eq!(load(&http, picture()), version(0));
    is_kept(folder.path());

    assert_eq!(
        load(&http, picture()),
        version(0),
        "a 304 answers with the kept body"
    );
    let asked = counters.sent.lock()[1]
        .headers
        .get("if-none-match")
        .cloned();
    assert_eq!(
        asked.and_then(|tag| tag.to_str().map(str::to_owned)),
        Some("\"0\"".to_owned())
    );

    server.version.store(1, Ordering::SeqCst);
    assert_eq!(load(&http, picture()), version(1));
    eventually("the new one takes its place", || {
        let opened = counters.opened();
        load(&http, picture()) == version(1)
            && counters.sent.lock()[opened].headers.get("if-none-match")
                == HeaderValue::try_new("\"1\"").ok().as_ref()
    });
}

/// Red-check: renew an answer for each request that takes it, and three connections are opened
/// where one is owed.
/// ```diff
/// src/http/blocking/kept.rs
/// -        state.renewing.len() < MOST_RENEWALS && state.renewing.insert(name)
/// +        state.renewing.insert(name) || true
/// ```
#[test]
fn an_old_answer_goes_first_and_is_renewed_behind() {
    let folder = tempfile::tempdir().expect("a folder");
    let (http, server, counters) = client(folder.path(), "max-age=0");
    let picture = || get(TILE).keep(Keep::OldFirst);
    assert_eq!(load(&http, picture()), version(0));
    is_kept(folder.path());

    // The server takes the connection and says nothing: nobody waits for it.
    server.failing.store(SILENT, Ordering::SeqCst);
    for _ in 0..3 {
        assert_eq!(load(&http, picture()), version(0));
    }
    eventually("one renewal is under way for all of them", || {
        counters.opened() == 2
    });
    // Another one would be on its way by now.
    hold_for(Duration::from_millis(30));
    assert_eq!(counters.opened(), 2);

    // Another start, with a server that has a new one.
    drop(http);
    let (http, server, _) = client(folder.path(), "max-age=3600");
    server.version.store(1, Ordering::SeqCst);
    assert_eq!(load(&http, picture()), version(0));
    eventually("the next request has the new one", || {
        load(&http, picture()) == version(1)
    });
}

/// An answer is renewed as often as it goes first.
#[test]
fn a_renewal_that_ended_leaves_room_for_the_next() {
    let folder = tempfile::tempdir().expect("a folder");
    let (http, server, _) = client(folder.path(), "max-age=0");
    let picture = || get(TILE).keep(Keep::OldFirst);
    assert_eq!(load(&http, picture()), version(0));
    is_kept(folder.path());
    for failing_or_new in 1..4 {
        server.failing.store(503, Ordering::SeqCst);
        load(&http, picture());
        server.failing.store(0, Ordering::SeqCst);
        server.version.store(failing_or_new, Ordering::SeqCst);
        eventually("the next one is renewed", || {
            load(&http, picture()) == version(failing_or_new)
        });
    }
}

/// The user opened another page: its picture does not wait for those that are renewed for later.
///
/// Red-check: let the renewals wait their turn.
/// ```diff
/// src/http/blocking/serving.rs
///              origin,
/// -            is_awaited: !serving.0.is_unread(),
/// +            is_awaited: true,
/// ```
#[test]
fn a_request_somebody_waits_for_goes_before_the_renewals() {
    let folder = tempfile::tempdir().expect("a folder");
    let picture = |of: usize| get(&format!("https://tiles.test/{of}.png")).keep(Keep::OldFirst);
    let (http, server, counters) = client(folder.path(), "max-age=0");
    for of in 0..2 * SURE {
        load(&http, picture(of));
    }
    eventually("all are kept", || kept_in(folder.path()) == 2 * SURE);
    server.failing.store(SILENT, Ordering::SeqCst);
    let before = counters.opened();
    let mut silent: Vec<_> = (0..SURE)
        .map(|_| http.send(get("https://tiles.test/silent")))
        .collect();
    eventually("the server's places are taken", || {
        counters.opened() == before + SURE
    });
    for of in 0..2 * SURE {
        assert_eq!(load(&http, picture(of)), version(0));
    }
    // The renewals wait by now, and one that does not yet comes behind it all the same.
    hold_for(Duration::from_millis(30));
    let opened = http.send(get("https://tiles.test/opened.png"));
    drop(silent.pop());
    eventually("the free place is taken", || {
        counters.opened() > before + SURE
    });
    drop(opened);
    let next = counters.sent.lock()[before + SURE].url.to_string();
    assert_eq!(next, "https://tiles.test/opened.png");
}

/// The page is told another picture, and the old one goes, though the new one is too long to keep.
///
/// Red-check: leave the old one there.
/// ```diff
/// src/http/blocking/serving.rs
/// -                replaces: revalidation.is_some(),
/// +                replaces: false,
/// ```
#[test]
fn a_new_answer_that_is_too_long_to_keep_takes_the_old_one_away() {
    let folder = tempfile::tempdir().expect("a folder");
    let longer = AtomicUsize::new(0);
    let (stack, _) = Scripted::answering(move |_| {
        let length = [5, 1001][longer.fetch_add(1, Ordering::SeqCst).min(1)];
        Ok(Reply::new(200, Body::Sent([vec![b'a'; length]].into()))
            .header("cache-control", "max-age=0")
            .header("etag", "\"1\""))
    });
    let http = within(8000, folder.path(), stack);
    let picture = || get(TILE).keep(Keep::ByTheServer);
    assert_eq!(load(&http, picture()).1.len(), 5);
    is_kept(folder.path());
    assert_eq!(load(&http, picture()).1.len(), 1001);
    assert_eq!(kept_in(folder.path()), 0);
}

/// An application that wants none now leaves nothing of an earlier run there.
///
/// Red-check: only keep nothing new.
/// ```diff
/// src/http/blocking.rs
/// -            let _ = client.forget(kept);
/// +            drop(kept);
/// ```
#[test]
fn a_run_that_wants_none_takes_away_what_an_earlier_one_kept() {
    let folder = tempfile::tempdir().expect("a folder");
    let (http, ..) = client(folder.path(), "max-age=3600");
    let picture = || get(TILE).keep(Keep::ByTheServer);
    load(&http, picture());
    is_kept(folder.path());
    drop(http);

    let (stack, counters) =
        Scripted::answering(|request| Server::default().answer(request, "max-age=3600"));
    let http = within(0, folder.path(), stack);
    eventually("it is gone", || kept_in(folder.path()) == 0);
    for _ in 0..2 {
        load(&http, picture());
    }
    assert_eq!((counters.opened(), kept_in(folder.path())), (2, 0));
}

/// A page of pictures is whole at once at the next start: fresh ones open no connection, and old
/// ones wait neither for a server that takes each connection and says nothing nor for a network
/// that is gone.
#[test]
fn two_hundred_pictures_wait_for_nobody_at_the_next_start() {
    const PICTURES: usize = 200;
    let picture = |of: usize| get(&format!("https://tiles.test/{of}.png")).keep(Keep::OldFirst);
    for (says, failing) in [
        ("max-age=3600", SILENT),
        ("max-age=0", SILENT),
        ("max-age=0", NOT_REACHED),
    ] {
        let folder = tempfile::tempdir().expect("a folder");
        let (http, _, counters) = client(folder.path(), says);
        for of in 0..PICTURES {
            assert_eq!(load(&http, picture(of)), version(0));
        }
        eventually("all are kept", || kept_in(folder.path()) == PICTURES);
        assert_eq!(counters.opened(), PICTURES);
        drop(http);

        let (http, server, counters) = client(folder.path(), says);
        server.failing.store(failing, Ordering::SeqCst);
        let since = Instant::now();
        let on_their_way: Vec<_> = (0..PICTURES).map(|of| http.send(picture(of))).collect();
        for answer in on_their_way {
            let body = block_on(answer).expect("a head").into_body();
            assert_eq!(
                block_on(body.into_bytes()).as_deref(),
                Ok(b"version 0".as_slice())
            );
        }
        assert!(since.elapsed() < HttpRequest::DEFAULT_IDLE_LIMIT / 3);
        if says == "max-age=3600" {
            assert_eq!(counters.opened(), 0);
        }
    }
}

#[test]
fn a_kept_answer_stands_in_for_a_server_that_does_not_answer() {
    let folder = tempfile::tempdir().expect("a folder");
    let (http, server, _) = client(folder.path(), "max-age=0");
    let picture = || get(TILE).keep(Keep::ByTheServer);
    assert_eq!(load(&http, picture()), version(0));
    is_kept(folder.path());
    for (failing, answer) in [
        (NOT_REACHED, version(0)),
        (SILENT, version(0)),
        (503, version(0)),
        // What the server says of the request is the answer, and says nothing of the picture.
        (429, (429, "a page of the failure".to_owned())),
        (NOT_REACHED, version(0)),
        // The picture is gone.
        (404, (404, "a page of the failure".to_owned())),
        (503, (503, "a page of the failure".to_owned())),
    ] {
        server.failing.store(failing, Ordering::SeqCst);
        let request = if failing == SILENT {
            picture().idle_limit(Duration::from_millis(60))
        } else {
            picture()
        };
        assert_eq!(load(&http, request), answer, "{failing}");
    }
    assert_eq!(kept_in(folder.path()), 0);
}

#[test]
fn an_answer_that_must_be_asked_for_stands_in_for_nobody() {
    let folder = tempfile::tempdir().expect("a folder");
    let (http, server, _) = client(folder.path(), "max-age=0, must-revalidate");
    let picture = || get(TILE).keep(Keep::OldFirst);
    assert_eq!(load(&http, picture()), version(0));
    is_kept(folder.path());
    assert_eq!(
        load(&http, picture()),
        version(0),
        "its server says that it holds"
    );
    server.failing.store(503, Ordering::SeqCst);
    assert_eq!(load(&http, picture()).0, 503);
    server.failing.store(SILENT, Ordering::SeqCst);
    let request = picture().idle_limit(Duration::from_millis(60));
    assert_eq!(try_load(&http, request), Err(HttpError::Timeout));
}

#[test]
fn a_request_that_changes_an_address_takes_away_what_is_kept_of_it() {
    let folder = tempfile::tempdir().expect("a folder");
    let (http, server, _) = client(folder.path(), "max-age=3600");
    let picture = || get(TILE).keep(Keep::ByTheServer);
    let put = || {
        let url = HttpUrl::try_new(TILE).expect("an address");
        HttpRequest::new(Method::Put, url).body(*b"new")
    };
    assert_eq!(load(&http, picture()), version(0));
    is_kept(folder.path());
    server.failing.store(403, Ordering::SeqCst);
    load(&http, put());
    assert_eq!(kept_in(folder.path()), 1);
    server.failing.store(0, Ordering::SeqCst);
    server.version.store(1, Ordering::SeqCst);
    load(&http, put());
    assert_eq!(load(&http, picture()), version(1));
}

#[test]
fn a_reader_that_leaves_keeps_nothing() {
    let folder = tempfile::tempdir().expect("a folder");
    let (stack, counters) = Scripted::answering(|request| {
        let body = if request.url.as_str() == TILE {
            Body::Endless
        } else {
            Body::Chunks(1)
        };
        Ok(Reply::new(200, body).header("cache-control", "max-age=60"))
    });
    let http = over(folder.path(), stack);
    let response = block_on(http.send(get(TILE).keep(Keep::ByTheServer))).expect("a head");
    let mut body = response.into_body();
    assert!(block_on(body.next_chunk()).is_some());
    drop(body);
    eventually("its thread left", || {
        counters.closed.load(Ordering::SeqCst) == 1
    });
    all_is_written(&http, &counters);
    assert_eq!(kept_in(folder.path()), 1);
}

#[test]
fn a_redirect_is_followed_anew_and_its_goal_is_kept() {
    let folder = tempfile::tempdir().expect("a folder");
    let (stack, counters) = Scripted::answering(|request| {
        Ok(if request.url.as_str() == TILE {
            Reply::new(302, Body::Chunks(0))
                .header("location", "https://far.test/3.png")
                .header("cache-control", "max-age=60")
        } else {
            Reply::new(200, Body::Chunks(1)).header("cache-control", "max-age=60")
        })
    });
    let http = over(folder.path(), stack);
    for _ in 0..2 {
        load(&http, get(TILE).keep(Keep::ByTheServer));
        is_kept(folder.path());
    }
    let asked: Vec<String> = (counters.sent.lock().iter())
        .map(|request| request.url.origin().to_owned())
        .collect();
    assert_eq!(
        asked,
        [
            "https://tiles.test",
            "https://far.test",
            "https://tiles.test"
        ]
    );
}

/// Red-check: judge it by when its answer came, and the one that waited for a place is kept.
/// ```diff
/// src/http/blocking/serving.rs
/// -                era: exchange.era,
/// +                era: kept.era(),
/// ```
#[test]
fn what_is_forgotten_is_gone_also_when_it_was_on_its_way() {
    let folder = tempfile::tempdir().expect("a folder");
    let (stack, counters) = Scripted::answering(|request| {
        let url = request.url.as_str();
        if url.ends_with("silent") {
            return Ok(Reply::silent());
        }
        // More than waits for a reader, so that its end is not here before one reads it.
        let chunks = if url.ends_with("long") {
            CHUNKS_IN_FLIGHT + 2
        } else {
            1
        };
        Ok(Reply::new(200, Body::Chunks(chunks)).header("cache-control", "max-age=3600"))
    });
    let http = over(folder.path(), stack);
    let picture = || get(TILE).keep(Keep::ByTheServer);
    load(&http, picture());
    is_kept(folder.path());

    let long = get("https://tiles.test/long").keep(Keep::ByTheServer);
    let long = block_on(http.send(long)).expect("a head");
    let silent: Vec<_> = (1..SURE)
        .map(|_| http.send(get("https://tiles.test/silent")))
        .collect();
    eventually("the server's places are taken", || {
        counters.opened() == 2 + silent.len()
    });
    let waits = http.send(get("https://tiles.test/waits").keep(Keep::ByTheServer));
    assert_eq!(block_on(http.forget_kept()), Ok(()));
    assert_eq!(kept_in(folder.path()), 0);
    drop(silent);
    for answer in [long, block_on(waits).expect("a head")] {
        assert!(block_on(answer.into_body().into_bytes()).is_ok());
    }
    let opened = counters.opened();
    load(&http, picture());
    assert_eq!(counters.opened(), opened + 1);
    all_is_written(&http, &counters);
    assert_eq!(kept_in(folder.path()), 2, "what was asked for since");
}

#[test]
fn an_answer_to_another_language_is_asked_for() {
    let folder = tempfile::tempdir().expect("a folder");
    let (stack, counters) = Scripted::answering(|_| {
        Ok(Reply::new(200, Body::Chunks(1))
            .header("cache-control", "max-age=60")
            .header("vary", "accept-language"))
    });
    let http = over(folder.path(), stack);
    let page = |language: &str| {
        let name = HeaderName::try_new("accept-language").expect("a name");
        let value = HeaderValue::try_new(language).expect("a value");
        get(TILE).keep(Keep::ByTheServer).header(name, value)
    };
    load(&http, page("de"));
    is_kept(folder.path());
    load(&http, page("de"));
    assert_eq!(counters.opened(), 1);
    load(&http, page("fr"));
    assert_eq!(counters.opened(), 2);
}

#[test]
fn a_client_with_no_folder_and_one_that_is_refused_answer_all_the_same() {
    let folder = tempfile::tempdir().expect("a folder");
    // A file stands where the folder is to be.
    std::fs::write(folder.path().join("kept"), b"").expect("a file");
    let (http, _, _) = client(folder.path(), "max-age=60");
    let (stack, _) = Scripted::new(Body::Chunks(1));
    let kept = KeptAnswers::new(1 << 20, || None);
    let nowhere = Http::new(Arc::new(BlockingClient::new(stack, Some(Arc::new(kept)))));
    for http in [http, nowhere] {
        for _ in 0..2 {
            let (status, _) = load(&http, get(TILE).keep(Keep::OldFirst));
            assert_eq!(status, StatusCode::OK.as_u16());
        }
    }
}
