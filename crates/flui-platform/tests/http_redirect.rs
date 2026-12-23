//! What a redirect makes of a request.

use flui_platform::http::{
    HeaderName, HeaderValue, Headers, HttpError, HttpRequest, HttpUrl, Method, StatusCode,
};

fn header(name: &str, value: &str) -> (HeaderName, HeaderValue) {
    (
        HeaderName::try_new(name).expect("a token"),
        HeaderValue::try_new(value).expect("a value"),
    )
}

fn request(method: Method, url: &str) -> HttpRequest {
    let mut request = HttpRequest::new(method, HttpUrl::try_new(url).expect("an address"));
    for (name, value) in [
        ("accept", "image/*"),
        ("authorization", "Bearer secret"),
        ("cookie", "id=1"),
        ("content-encoding", "gzip"),
        ("content-type", "text/plain"),
        ("x-api-key", "secret"),
    ] {
        let (name, value) = header(name, value);
        request = request.header(name, value);
    }
    request.body(b"sent".to_vec())
}

fn follow(request: &mut HttpRequest, status: u16, location: &str) -> Result<bool, HttpError> {
    let mut headers = Headers::new();
    let (name, value) = header("location", location);
    headers.append(name, value);
    request.follow(StatusCode::try_new(status).expect("a status"), &headers)
}

fn names(request: &HttpRequest) -> Vec<&str> {
    request
        .headers
        .iter()
        .map(|(name, _)| name.as_str())
        .collect()
}

/// The method and the body each status leaves: the Fetch standard's table.
#[test]
fn a_redirect_repeats_the_request_or_fetches_anew() {
    use Method::{Delete, Get, Head, Post, Put};

    for (status, method, next) in [
        (301, Get, Get),
        (301, Post, Get),
        (301, Put, Put),
        (302, Head, Head),
        (302, Post, Get),
        (302, Delete, Delete),
        (303, Get, Get),
        (303, Head, Head),
        (303, Post, Get),
        (303, Put, Get),
        (307, Post, Post),
        (308, Post, Post),
        (308, Put, Put),
    ] {
        let mut sent = request(method, "https://example.test/a/b");
        assert_eq!(follow(&mut sent, status, "../c"), Ok(true));
        assert_eq!(sent.url.as_str(), "https://example.test/c");
        assert_eq!(sent.method, next, "{method} answered {status}");
        let anew = method != next;
        assert_eq!(
            sent.body.as_bytes(),
            if anew { b"".as_slice() } else { b"sent" },
            "the body of a {method} answered {status}"
        );
        for name in ["content-encoding", "content-type"] {
            assert_eq!(
                names(&sent).contains(&name),
                !anew,
                "what describes the body goes with it"
            );
        }
        assert!(names(&sent).contains(&"authorization"), "the origin is one");
    }
}

/// Only what describes the request goes to another origin: another host, port
/// or scheme.
#[test]
fn another_origin_is_sent_no_credential() {
    for (location, stays) in [
        ("https://example.test:443/c", true),
        ("https://EXAMPLE.test/c", true),
        ("https://other.test/c", false),
        ("https://example.test:8443/c", false),
        ("https://sub.example.test/c", false),
    ] {
        let mut sent = request(Method::Post, "https://example.test/a");
        assert_eq!(follow(&mut sent, 307, location), Ok(true));
        let expected: &[&str] = if stays {
            &[
                "accept",
                "authorization",
                "cookie",
                "content-encoding",
                "content-type",
                "x-api-key",
            ]
        } else {
            &["accept", "content-encoding", "content-type"]
        };
        assert_eq!(names(&sent), expected, "sent on to {location}");
    }
    let mut up = request(Method::Get, "http://example.test/a");
    assert_eq!(follow(&mut up, 301, "https://example.test/a"), Ok(true));
    assert_eq!(names(&up), ["accept", "content-encoding", "content-type"]);

    // Each header of HTTP's own that says what is asked for, on which
    // conditions and what the body is; and names near them that do not.
    let goes = [
        "accept",
        "accept-language",
        "cache-control",
        "content-digest",
        "content-disposition",
        "content-encoding",
        "content-language",
        "content-location",
        "content-md5",
        "content-range",
        "content-type",
        "if-match",
        "if-modified-since",
        "if-none-match",
        "if-range",
        "if-unmodified-since",
        "pragma",
        "range",
        "user-agent",
    ];
    let stays = [
        "accept-token",
        "acceptance-token",
        "authorization",
        "cookie",
        "content",
        "content-signature",
        "if-schedule-tag-match",
        "forwarded",
        "origin",
        "proxy-authorization",
        "referer",
        "x-api-key",
        "x-content-token",
    ];
    let mut sent = HttpRequest::new(
        Method::Put,
        HttpUrl::try_new("https://example.test/a").expect("an address"),
    );
    for name in goes.iter().chain(&stays) {
        let (name, value) = header(name, "1");
        sent = sent.header(name, value);
    }
    assert_eq!(follow(&mut sent, 308, "https://other.test/a"), Ok(true));
    assert_eq!(names(&sent), goes);
}

/// Any other status, and a redirect without a `Location`, is the caller's
/// answer and leaves the request as it was.
#[test]
fn what_is_no_redirect_is_an_answer() {
    let mut sent = request(Method::Post, "https://example.test/a");
    for status in [200, 201, 300, 304, 305, 306, 400] {
        assert_eq!(follow(&mut sent, status, "/c"), Ok(false), "{status}");
    }
    let bare = sent.follow(StatusCode::try_new(302).expect("a status"), &Headers::new());
    assert_eq!(bare, Ok(false));
    assert_eq!(sent.url.as_str(), "https://example.test/a");
    assert_eq!(sent.method, Method::Post);
}

/// A redirect that is not followed fails the request: past the bound, to plain
/// `http`, or to no address.
#[test]
fn a_redirect_that_is_not_followed_fails_the_request() {
    let mut around = request(Method::Get, "https://example.test/a");
    for _ in 0..HttpRequest::MAX_REDIRECTS {
        assert_eq!(follow(&mut around, 302, "/a"), Ok(true));
    }
    assert!(matches!(
        follow(&mut around, 302, "/a"),
        Err(HttpError::Protocol { .. })
    ));
    for location in [
        "http://example.test/a",
        "file:///etc/hosts",
        "https://user:secret@example.test/",
    ] {
        let mut sent = request(Method::Get, "https://example.test/a");
        let refused = follow(&mut sent, 302, location);
        assert!(
            matches!(&refused, Err(HttpError::Protocol { detail }) if !detail.contains("secret")),
            "{location}: {refused:?}"
        );
    }
    let mut unreadable = Headers::new();
    unreadable.append(
        HeaderName::try_new("location").expect("a token"),
        HeaderValue::try_new(b"/ol\xe9").expect("a value"),
    );
    let mut sent = request(Method::Get, "https://example.test/a");
    let refused = sent.follow(StatusCode::try_new(302).expect("a status"), &unreadable);
    assert!(
        matches!(refused, Err(HttpError::Protocol { .. })),
        "an address in no encoding the header names: {refused:?}"
    );
    let mut plain = request(Method::Get, "http://example.test/a");
    assert_eq!(follow(&mut plain, 302, "http://other.test/"), Ok(true));
}
