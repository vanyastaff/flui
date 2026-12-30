//! Which answers a host keeps, how long one holds, and what a server is asked after it
//! (ADR-0610 §2, RFC 9111).

use flui_platform::http::{
    AnswerTimes, HeaderName, HeaderValue, Headers, HttpRequest, HttpUrl, Keep, KeptHead, Method,
    Standing, StatusCode,
};

/// Wed, 30 Dec 2026 08:00:00 GMT, when every answer here is asked for and answered.
const THEN: u64 = 1_798_617_600;
const DATE: &str = "date: Wed, 30 Dec 2026 08:00:00 GMT";
const HOUR: u64 = 60 * 60;
const DAY: u64 = 24 * HOUR;

/// Headers written a line each, as a server sends them.
fn headers(lines: &[&str]) -> Headers {
    let mut headers = Headers::new();
    for line in lines {
        let (name, value) = line.split_once(": ").expect("a header line");
        headers.append(
            HeaderName::try_new(name).expect("a name"),
            HeaderValue::try_new(value).expect("a value"),
        );
    }
    headers
}

/// Asked for and answered at `time`.
fn at(time: u64) -> AnswerTimes {
    AnswerTimes {
        asked: time,
        answered: time,
    }
}

fn request(method: Method, own: &[&str]) -> HttpRequest {
    let url = HttpUrl::try_new("https://tiles.test/3/1/2.png").expect("an address");
    let mut request = HttpRequest::new(method, url).keep(Keep::ByTheServer);
    request.headers = headers(own);
    request
}

/// The head kept of a 200 with `answer` to a `GET` with `own` headers.
fn kept(own: &[&str], answer: &[&str]) -> Option<KeptHead> {
    let request = request(Method::Get, own);
    KeptHead::of(&request, StatusCode::OK, &headers(answer), at(THEN))
}

#[test]
fn what_a_server_allows_and_names_nobody_is_kept() {
    let hour = "cache-control: max-age=3600";
    for (own, answer, is_kept) in [
        (&[][..], &[hour][..], true),
        // Neither a time nor a way to ask again: there is nothing to keep it by.
        (&[], &[], false),
        (&[], &["etag: \"a\""], true),
        (
            &[],
            &["last-modified: Tue, 29 Dec 2026 08:00:00 GMT", DATE],
            true,
        ),
        (&[], &["cache-control: no-store, max-age=3600"], false),
        (&[], &[hour, "cache-control: No-Store"], false),
        // `private` speaks to the caches many share.
        (&[], &["cache-control: private, max-age=3600"], true),
        (&[], &[hour, "set-cookie: id=1"], false),
        (&[], &[hour, "vary: *"], false),
        (&["accept: image/*", "user-agent: map/1"], &[hour], true),
        // A header nobody knows may be a key.
        (&["authorization: Bearer x"], &[hour], false),
        (&["x-api-key: x"], &[hour], false),
        (
            &["x-api-key: x"],
            &["cache-control: public, max-age=3600"],
            true,
        ),
        // What it varies by would be written down.
        (
            &["x-api-key: x"],
            &["cache-control: public, max-age=3600", "vary: X-Api-Key"],
            false,
        ),
        (&["range: bytes=0-9"], &[hour], false),
        (&["if-none-match: \"a\""], &[hour], false),
        (&["cache-control: no-cache"], &[hour], false),
    ] {
        let is = kept(own, answer).is_some();
        assert_eq!(is, is_kept, "{own:?} answered {answer:?}");
    }
}

#[test]
fn an_answer_is_kept_only_for_a_get_that_asks_and_was_answered_in_full() {
    let hour = headers(&["cache-control: max-age=3600"]);
    let is_kept = |request: &HttpRequest, status: u16| {
        let status = StatusCode::try_new(status).expect("a status");
        KeptHead::of(request, status, &hour, at(THEN)).is_some()
    };
    assert!(is_kept(&request(Method::Get, &[]), 200));
    for status in [204, 206, 304, 404, 429, 500] {
        assert!(!is_kept(&request(Method::Get, &[]), status), "{status}");
    }
    assert!(!is_kept(&request(Method::Head, &[]), 200));
    assert!(!is_kept(&request(Method::Post, &[]), 200));
    assert!(!is_kept(&request(Method::Get, &[]).keep(Keep::Never), 200));
    let url = HttpUrl::try_new("https://tiles.test/").expect("an address");
    assert_eq!(HttpRequest::get(url).keep, Keep::Never);
}

#[test]
fn a_key_a_redirect_left_behind_still_names_a_person() {
    let mut request = request(Method::Get, &["x-api-key: x"]);
    let elsewhere = headers(&["location: https://pictures.test/me.png"]);
    let status = StatusCode::try_new(302).expect("a status");
    assert_eq!(request.follow(status, &elsewhere), Ok(true));
    assert!(request.headers.is_empty(), "the key stayed with its server");
    let hour = headers(&["cache-control: max-age=3600"]);
    assert_eq!(
        KeptHead::of(&request, StatusCode::OK, &hour, at(THEN)),
        None
    );
}

/// Red-check: take any header left behind for a person's, and no picture behind a redirect is kept.
/// ```diff
/// src/http/redirect.rs
/// -                .any(|(name, _)| !goes_to_another_origin(name) && !kept::is_of_nobody(name));
/// +                .any(|(name, _)| !goes_to_another_origin(name));
/// ```
#[test]
fn what_a_host_offers_of_its_own_names_nobody_past_a_redirect() {
    let mut request = request(Method::Get, &["accept-encoding: gzip"]);
    let elsewhere = headers(&["location: https://pictures.test/me.png"]);
    let status = StatusCode::try_new(302).expect("a status");
    assert_eq!(request.follow(status, &elsewhere), Ok(true));
    let hour = headers(&["cache-control: max-age=3600"]);
    assert!(KeptHead::of(&request, StatusCode::OK, &hour, at(THEN)).is_some());
}

#[test]
fn an_answer_holds_as_long_as_its_server_says() {
    use Standing::{Fresh, InReserve, Refused};

    for (answer, after, standing) in [
        (&["cache-control: max-age=3600"][..], HOUR - 1, Fresh),
        (&["cache-control: max-age=3600"], HOUR, InReserve),
        (&["cache-control: max-age=\"3600\""], HOUR - 1, Fresh),
        // Of two times the shorter one, and what is no number is none.
        (&["cache-control: max-age=3600, max-age=60"], 61, InReserve),
        (&["cache-control: max-age=1h", "etag: \"a\""], 0, InReserve),
        (
            &["cache-control: max-age=99999999999999999999"],
            900 * DAY,
            Fresh,
        ),
        // The word of a comma inside quotes is no word.
        (&["cache-control: x=\"a, no-store\", max-age=60"], 1, Fresh),
        (&["cache-control: max-age=3600", "age: 3000"], 599, Fresh),
        (
            &["cache-control: max-age=3600", "age: 3000"],
            600,
            InReserve,
        ),
        // It was made an hour before it arrived.
        (
            &[
                "cache-control: max-age=3600",
                "date: Wed, 30 Dec 2026 07:00:00 GMT",
            ],
            0,
            InReserve,
        ),
        // A server whose clock is an hour ahead: `expires` counts from its own time.
        (
            &[
                "date: Wed, 30 Dec 2026 09:00:00 GMT",
                "expires: Wed, 30 Dec 2026 10:00:00 GMT",
            ],
            HOUR - 1,
            Fresh,
        ),
        (
            &[
                "date: Wed, 30 Dec 2026 09:00:00 GMT",
                "expires: Wed, 30 Dec 2026 10:00:00 GMT",
            ],
            HOUR,
            InReserve,
        ),
        (&["expires: 0", "etag: \"a\"", DATE], 0, InReserve),
        // A tenth of the time since it changed, a day at most.
        (
            &["last-modified: Tue, 29 Dec 2026 22:00:00 GMT", DATE],
            HOUR - 1,
            Fresh,
        ),
        (
            &["last-modified: Tue, 29 Dec 2026 22:00:00 GMT", DATE],
            HOUR,
            InReserve,
        ),
        (
            &["last-modified: Wed, 30 Dec 2015 08:00:00 GMT", DATE],
            DAY,
            InReserve,
        ),
        (&["etag: \"a\""], 0, InReserve),
        // Nothing stands in for a server that says so.
        (&["cache-control: max-age=60, must-revalidate"], 59, Fresh),
        (&["cache-control: max-age=60, must-revalidate"], 60, Refused),
        (
            &["cache-control: max-age=60, no-cache", "etag: \"a\""],
            0,
            Refused,
        ),
        (&["pragma: no-cache", "etag: \"a\""], 0, Refused),
    ] {
        let kept = kept(&[], answer).unwrap_or_else(|| panic!("{answer:?} is kept"));
        let is = kept.standing(Keep::ByTheServer, THEN + after);
        assert_eq!(is, standing, "{answer:?} after {after} s");
    }
}

#[test]
fn an_old_answer_goes_first_for_a_week_where_the_request_takes_it() {
    let minute = kept(&[], &["cache-control: max-age=60"]).expect("kept");
    let strict = kept(&[], &["cache-control: max-age=60, must-revalidate"]).expect("kept");
    let first = |head: &KeptHead, now: u64| head.standing(Keep::OldFirst, now);
    assert_eq!(first(&minute, THEN + 59), Standing::Fresh);
    assert_eq!(first(&minute, THEN + 60), Standing::OldFirst);
    assert_eq!(first(&minute, THEN + 60 + 7 * DAY), Standing::OldFirst);
    assert_eq!(first(&minute, THEN + 61 + 7 * DAY), Standing::InReserve);
    assert_eq!(first(&strict, THEN + 60), Standing::Refused);
    // The clock went back: nobody knows how old it is.
    assert_eq!(first(&minute, THEN - 1), Standing::OldFirst);
    assert_eq!(
        minute.standing(Keep::ByTheServer, THEN - 1),
        Standing::InReserve
    );
}

#[test]
fn a_server_is_asked_by_what_it_gave() {
    for (answer, asked) in [
        (
            &[
                "etag: \"a\"",
                "last-modified: Tue, 29 Dec 2026 08:00:00 GMT",
            ][..],
            &["if-none-match: \"a\""][..],
        ),
        (
            &["last-modified: Tue, 29 Dec 2026 08:00:00 GMT"],
            &["if-modified-since: Tue, 29 Dec 2026 08:00:00 GMT"],
        ),
        (&["cache-control: max-age=60"], &[]),
    ] {
        let mut request = request(Method::Get, &[]);
        let kept = kept(&[], answer).expect("kept");
        kept.ask_whether_it_holds(&mut request);
        assert_eq!(request.headers, headers(asked), "{answer:?}");
    }
}

#[test]
fn a_304_renews_the_head_and_says_nothing_of_the_body() {
    let old = kept(
        &[],
        &[
            "content-type: image/png",
            "cache-control: max-age=60",
            "etag: \"a\"",
            "x-tile: 1",
            DATE,
        ],
    )
    .expect("kept");
    let news = [
        "etag: \"a\"",
        "cache-control: max-age=3600",
        "date: Wed, 30 Dec 2026 09:00:00 GMT",
        "content-encoding: gzip",
        "content-length: 0",
        "content-type: text/html",
    ];
    let now = THEN + HOUR;
    let asked = request(Method::Get, &[]);
    let renewed = |news: &[&str]| old.clone().renewed(&asked, &headers(news), at(now));
    let new = renewed(&news).expect("still kept");
    assert_eq!(
        new.headers,
        headers(&[
            "content-type: image/png",
            "x-tile: 1",
            "etag: \"a\"",
            "cache-control: max-age=3600",
            "date: Wed, 30 Dec 2026 09:00:00 GMT",
        ])
    );
    assert_eq!(new.standing(Keep::ByTheServer, now + 3599), Standing::Fresh);
    // One that says no time of its own is as old as its arrival, whatever the first one said.
    let new = renewed(&[]).expect("still kept");
    assert_eq!(new.standing(Keep::ByTheServer, now + 59), Standing::Fresh);
    for not_any_more in ["cache-control: no-store", "set-cookie: id=1", "vary: *"] {
        assert_eq!(renewed(&[not_any_more]), None, "{not_any_more}");
    }
}

#[test]
fn a_304_that_takes_back_a_permission_takes_the_answer() {
    let own = ["x-api-key: x"];
    let public = ["cache-control: public, max-age=60", "etag: \"a\""];
    let old = kept(&own, &public).expect("kept");
    let private = headers(&["cache-control: private, max-age=60"]);
    let asked = request(Method::Get, &own);
    assert!(
        old.clone()
            .renewed(&asked, &Headers::new(), at(THEN))
            .is_some()
    );
    assert_eq!(old.renewed(&asked, &private, at(THEN)), None);
}

#[test]
fn what_answers_a_change_is_not_kept() {
    let mut request = request(Method::Post, &[]);
    let elsewhere = headers(&["location: /3/1/3.png"]);
    let status = StatusCode::try_new(303).expect("a status");
    assert_eq!(request.follow(status, &elsewhere), Ok(true));
    assert_eq!(request.method, Method::Get);
    assert!(!request.looks_among_the_kept());
}

#[test]
fn an_answer_that_varies_answers_the_same_question_alone() {
    let answer = [
        "cache-control: max-age=60",
        "vary: Accept, Origin, Accept-Encoding",
    ];
    let webp = kept(&["accept: image/webp"], &answer).expect("kept");
    let answers = |own: &[&str]| webp.answers(&request(Method::Get, own));
    assert!(answers(&["accept: image/webp"]));
    assert!(answers(&["accept: image/webp", "user-agent: map/2"]));
    assert!(!answers(&["accept: image/png"]));
    assert!(!answers(&[]));
    assert!(!answers(&["accept: image/webp", "origin: https://a.test"]));
}

#[test]
fn what_changes_an_address_outdates_what_is_kept_of_it() {
    let outdates = |method, status| {
        let status = StatusCode::try_new(status).expect("a status");
        request(method, &[])
            .keep(Keep::Never)
            .outdates_the_kept(status)
    };
    for method in [Method::Put, Method::Post, Method::Patch, Method::Delete] {
        assert!(outdates(method, 204), "{method}");
        assert!(outdates(method, 303), "{method}");
        assert!(!outdates(method, 403), "{method}");
        assert!(!outdates(method, 500), "{method}");
    }
    for status in [301, 308, 404, 410] {
        assert!(outdates(Method::Get, status), "{status}");
    }
    // A login page and a hotel network lead elsewhere for a while.
    for status in [302, 303, 304, 307] {
        assert!(!outdates(Method::Get, status), "{status}");
    }
    // A busy server says nothing of the address.
    assert!(!outdates(Method::Get, 200) && !outdates(Method::Get, 429));
    assert!(!outdates(Method::Head, 404) && !outdates(Method::Options, 204));
}
