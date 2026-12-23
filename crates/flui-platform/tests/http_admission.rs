//! Which requests are sent at all, and which responses a request refuses by
//! their head alone.

use std::future::Future;
use std::pin::pin;
use std::task::{Context, Poll, Waker};

use flui_platform::http::{
    HeaderName, HeaderValue, Headers, HttpError, HttpRequest, HttpUrl, Method, StatusCode,
};
use flui_platform::testing::{ScriptedHttp, ScriptedResponse};

/// A `GET` and a `HEAD` with a body are refused before any client is asked;
/// every other method sends its body, and any method sends none.
#[test]
fn a_get_or_a_head_with_a_body_is_never_sent() {
    const URL: &str = "https://example.test/";
    use Method::{Delete, Get, Head, Options, Patch, Post, Put};

    for method in [Get, Head, Post, Put, Patch, Delete, Options] {
        for body in [&b""[..], b"sent"] {
            let client = ScriptedHttp::new();
            client.respond(URL, ScriptedResponse::ok("answer"));
            let url = HttpUrl::try_new(URL).expect("an address");
            let request = HttpRequest::new(method, url).body(body);
            let answered = pin!(client.handle().send(request))
                .poll(&mut Context::from_waker(Waker::noop()))
                .map_ok(|response| response.status());
            let refused = matches!(method, Get | Head) && !body.is_empty();
            let expected = if refused {
                Err(HttpError::BodyNotAllowed { method })
            } else {
                Ok(StatusCode::OK)
            };
            assert_eq!(answered, Poll::Ready(expected), "{method} with {body:?}");
            assert_eq!(client.requests().len(), usize::from(!refused));
        }
    }
}
/// A declared length past the request's limit refuses the response before its
/// body is read, but only where the response has a body: a `HEAD`, a `204`
/// and a `304` may name the length of one they do not carry.
#[test]
fn a_declared_length_refuses_only_a_response_with_a_body() {
    let url = HttpUrl::try_new("https://example.test/").expect("an address");
    let refused = Err(HttpError::TooLarge { limit: 100 });
    for (method, status, declared, expected) in [
        (Method::Get, 200, Some("100"), Ok(())),
        (Method::Get, 200, Some("101"), refused.clone()),
        (Method::Get, 206, Some(" 1000 "), refused.clone()),
        (Method::Post, 500, Some("1000"), refused),
        (Method::Get, 200, None, Ok(())),
        (Method::Get, 200, Some("many"), Ok(())),
        (Method::Head, 200, Some("1000"), Ok(())),
        (Method::Get, 304, Some("1000"), Ok(())),
        (Method::Get, 204, Some("1000"), Ok(())),
    ] {
        let mut headers = Headers::new();
        if let Some(length) = declared {
            headers.append(
                HeaderName::try_new("Content-Length").expect("a token"),
                HeaderValue::try_new(length).expect("a value"),
            );
        }
        let status = StatusCode::try_new(status).expect("a status");
        let request = HttpRequest::new(method, url.clone()).body_limit(100);
        assert_eq!(
            request.admit_head(status, &headers),
            expected,
            "{method} answered {status}, {declared:?} bytes declared"
        );
    }
}

/// What frames a message and names its server is written by the client alone:
/// a length the application gave beside the body's own would split the message
/// in two.
#[test]
fn a_request_does_not_frame_itself() {
    const URL: &str = "https://example.test/";
    let own = [
        "Connection",
        "content-length",
        "expect",
        "host",
        "keep-alive",
        "te",
        "trailer",
        "transfer-encoding",
        "Upgrade",
    ];
    let kept = ["accept", "content-type", "hosted-by", "x-connection"];
    let mut request = HttpRequest::get(HttpUrl::try_new(URL).expect("an address"));
    for name in own.iter().chain(&kept) {
        request = request.header(
            HeaderName::try_new(name).expect("a token"),
            HeaderValue::try_new("1").expect("a value"),
        );
    }
    let client = ScriptedHttp::new();
    drop(client.handle().send(request));
    let sent = client.requests();
    let names: Vec<&str> = sent[0]
        .headers
        .iter()
        .map(|(name, _)| name.as_str())
        .collect();
    assert_eq!(names, kept);
}
