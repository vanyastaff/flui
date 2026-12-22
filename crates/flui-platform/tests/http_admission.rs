//! Which responses a request refuses by their head alone.

use flui_platform::http::{
    HeaderName, HeaderValue, Headers, HttpError, HttpRequest, Method, StatusCode,
};

/// A declared length past the request's limit refuses the response before its
/// body is read, but only where the response has a body: a `HEAD`, a `204`
/// and a `304` may name the length of one they do not carry.
#[test]
fn a_declared_length_refuses_only_a_response_with_a_body() {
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
        let request = HttpRequest::new(method, "https://example.test/").body_limit(100);
        assert_eq!(
            request.admit_head(status, &headers),
            expected,
            "{method} answered {status}, {declared:?} bytes declared"
        );
    }
}
