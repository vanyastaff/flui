//! One table for every host whose tests reach a loopback server: what the
//! host's own client sends, follows and hands on, whatever its stack would do
//! by itself (ADR-0498).

use crate::hold::hold_for;
use flui_foundation::testing::eventually;
use std::io::Write;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::task::{Context, Poll};
use std::time::{Duration, Instant};

use flui_platform::http::{
    HeaderName, HeaderValue, HttpClient, HttpError, HttpRequest, HttpResponse, Keep, Method,
};

use super::KeptAnswers;
#[cfg(ureq_host)]
use super::UreqClient as HostClient;
#[cfg(target_os = "macos")]
use super::UrlSessionClient as HostClient;
#[cfg(target_os = "windows")]
use super::WinHttpClient as HostClient;
use crate::testing::http_server::{CLOSE, Server, response};

/// Polls `future` to its end on this thread, for at most half a minute.
fn block_on<F: std::future::Future>(future: F) -> F::Output {
    let thread = std::thread::current();
    let waker = flui_foundation::testing::CountingWaker::calling(move || thread.unpark())
        .shared()
        .waker();
    let mut ctx = Context::from_waker(&waker);
    let mut future = std::pin::pin!(future);
    let until = Instant::now() + Duration::from_secs(30);
    loop {
        if let Poll::Ready(output) = future.as_mut().poll(&mut ctx) {
            return output;
        }
        assert!(Instant::now() < until, "the future is still not ready");
        std::thread::park_timeout(Duration::from_millis(50));
    }
}

fn with(request: HttpRequest, name: &str, value: impl AsRef<[u8]>) -> HttpRequest {
    request.header(
        HeaderName::try_new(name).expect("a token"),
        HeaderValue::try_new(value).expect("a value"),
    )
}

/// `request`'s status, headers and whole body.
fn fetch(client: &HostClient, request: HttpRequest) -> Result<(HttpResponse, Vec<u8>), HttpError> {
    block_on(async {
        let answered = client.send(request).await?;
        let head = HttpResponse::new(
            answered.status(),
            answered.headers().clone(),
            flui_platform::http::ResponseBody::from_bytes(Vec::new()),
        );
        let body = answered.into_body().into_bytes().await?;
        Ok((head, body))
    })
}

fn bytes<'a>(response: &'a HttpResponse, name: &str) -> Option<&'a [u8]> {
    response.headers().get(name).map(HeaderValue::as_bytes)
}

/// The request line names the address as it is written, and a header's value
/// keeps its bytes both ways.
#[test]
fn an_address_and_a_header_are_sent_as_they_are_written() {
    let server = Server::start(|_| response("200 OK", &["X-Reply: ol\u{e9}"], b""));
    let client = HostClient::new();
    for target in ["/", "/a%20b/%C3%A9;x=1", "/a?q=%22%27()*!~&b=/?:@", "/?"] {
        let request = with(HttpRequest::get(server.url(target)), "x-name", b"ol\xe9");
        let (head, _) = fetch(&client, request).expect("the server answers");
        assert_eq!(bytes(&head, "x-reply"), Some(b"ol\xe9".as_slice()));
        let seen = server
            .received_requests()
            .pop()
            .expect("the request arrived");
        assert_eq!(seen.target(), target);
        assert_eq!(seen.header("x-name"), Some("ol\u{e9}"));
    }
}

/// A request names the length and the type of the body it has, and frames none
/// where it has none: a `POST` without a body is no body in chunks.
#[test]
fn a_request_says_what_its_body_is() {
    let server = Server::start(|_| response("200 OK", &[], b""));
    let client = HostClient::new();
    let framed = |request: HttpRequest| {
        fetch(&client, request).expect("the server answers");
        let seen = server
            .received_requests()
            .pop()
            .expect("the request arrived");
        let said = |name: &str| seen.header(name).map(str::to_owned);
        assert_eq!(said("transfer-encoding"), None, "{seen:?}");
        (said("content-length"), said("content-type"), seen.body)
    };
    for method in [Method::Post, Method::Put, Method::Patch] {
        // A type may be there: Android names a form of no fields.
        let (length, ..) = framed(HttpRequest::new(method, server.url("/a")));
        assert!(matches!(length.as_deref(), None | Some("0")), "{length:?}");
        assert_eq!(
            framed(HttpRequest::new(method, server.url("/a")).body(b"sent".to_vec())),
            (
                Some("4".to_owned()),
                Some("application/octet-stream".to_owned()),
                b"sent".to_vec()
            )
        );
    }
}

/// The length a `HEAD` answers and the bytes a range answers are those of the
/// document as it is sent; a body that ends before its length is a failure.
#[test]
fn a_body_is_held_to_what_its_head_says() {
    let server = Server::start(|seen| match (seen.method(), seen.target()) {
        ("HEAD", _) => b"HTTP/1.1 200 OK\r\nContent-Length: 10\r\n\r\n".to_vec(),
        (_, "/cut") => {
            let head = format!("HTTP/1.1 200 OK\r\nContent-Length: 10\r\n{CLOSE}\r\n\r\ncut");
            head.into_bytes()
        }
        _ => response(
            "206 Partial Content",
            &["Content-Range: bytes 2-4/10"],
            b"cde",
        ),
    });
    let client = HostClient::new();
    let uncoded = || {
        let seen = server
            .received_requests()
            .pop()
            .expect("the request arrived");
        assert_eq!(seen.header("accept-encoding"), Some("identity"), "{seen:?}");
    };

    let head = HttpRequest::new(Method::Head, server.url("/a")).body_limit(5);
    let (head, body) = fetch(&client, head).expect("the server answers");
    assert_eq!(bytes(&head, "content-length"), Some(b"10".as_slice()));
    assert_eq!(body, b"");
    uncoded();

    let range = with(HttpRequest::get(server.url("/a")), "range", "bytes=2-4");
    let (head, body) = fetch(&client, range).expect("the server answers");
    assert_eq!((head.status().as_u16(), body), (206, b"cde".to_vec()));
    uncoded();

    let cut = fetch(&client, HttpRequest::get(server.url("/cut"))).map(|_| ());
    assert!(matches!(cut, Err(HttpError::Protocol { .. })), "{cut:?}");
}

/// A connection that is reset inside a body breaks the response, as one that is
/// closed there does, though the stack says that a connection failed.
/// Red-check: hand on what the stack says of a read, and it failed to connect.
/// What `NSURLSession` says of a reset has not been run.
/// ```diff
/// src/http/blocking/body.rs
/// -            Err(HttpError::Connect { detail } | HttpError::Tls { detail }) => {
/// -                Err(HttpError::Protocol { detail })
/// -            }
/// ```
#[cfg(not(target_os = "macos"))]
#[test]
fn a_connection_reset_inside_a_body_breaks_the_response() {
    use std::io::Read as _;
    use std::net::TcpListener;
    use std::sync::mpsc;

    let listener = TcpListener::bind("127.0.0.1:0").expect("a loopback port binds");
    let address = listener.local_addr().expect("a bound listener has one");
    let (answered, head_arrived) = mpsc::channel();
    let server = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("the client connects");
        let mut head = Vec::new();
        while !head.ends_with(b"\r\n\r\n") {
            let mut byte = [0];
            stream.read_exact(&mut byte).expect("the request's head");
            head.extend(byte);
        }
        stream
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 10\r\n\r\ncut")
            .expect("the client listens");
        head_arrived.recv().expect("the client has the head");
        // A socket closed over bytes it did not read, the request's body, resets.
    });
    let client = HostClient::new();
    let url = flui_platform::http::HttpUrl::try_new(&format!("http://{address}/"));
    let url = url.expect("an address");
    let request = HttpRequest::new(Method::Post, url).body(b"unread".to_vec());
    let body = block_on(async {
        let response = client.send(request).await.expect("the head");
        answered.send(()).expect("the server waits");
        response.into_body().into_bytes().await
    });
    server.join().expect("the server ends");
    assert!(matches!(body, Err(HttpError::Protocol { .. })), "{body:?}");
}

/// A connection the server ends before any byte of an answer failed to
/// connect: the cut above is a broken response only because its head came.
/// Pinned where it ran, on `NSURLSession`; what WinHTTP and ureq answer has
/// not been run.
#[cfg(target_os = "macos")]
#[test]
fn a_connection_ended_before_an_answer_failed_to_connect() {
    // Every connection, a retry's too, is ended unanswered.
    let server = Server::start(|_| Vec::new());
    let ended = fetch(&HostClient::new(), HttpRequest::get(server.url("/"))).map(|_| ());
    assert!(matches!(ended, Err(HttpError::Connect { .. })), "{ended:?}");
    assert!(
        !server.received_requests().is_empty(),
        "the request reached the server"
    );
}

/// A redirect is followed by [`HttpRequest::follow`], not by the stack: a
/// `POST` answered 302 asks again with a `GET`, and another origin is sent no
/// key.
#[test]
fn a_redirect_is_followed_by_the_clients_rules() {
    let other = Server::start(|_| response("200 OK", &[], b"there"));
    let onward = format!("Location: {}", other.url("/there"));
    let server = Server::start(move |seen| match seen.target() {
        "/post" => response("302 Found", &["Location: next?a"], b"moved"),
        "/next?a" => response("307 Temporary Redirect", &[&onward], b""),
        _ => response("302 Found", &["Location: /around"], b""),
    });
    let client = HostClient::new();
    let request = HttpRequest::new(Method::Post, server.url("/post")).body(b"form".to_vec());
    let (head, body) = fetch(&client, with(request, "x-api-key", "secret")).expect("an answer");
    assert_eq!((head.status().as_u16(), body), (200, b"there".to_vec()));
    let hops: Vec<(String, String, Vec<u8>, bool)> = server
        .received_requests()
        .into_iter()
        .chain(other.received_requests())
        .map(|seen| {
            (
                seen.method().to_owned(),
                seen.target().to_owned(),
                seen.body.clone(),
                seen.header("x-api-key").is_some(),
            )
        })
        .collect();
    assert_eq!(
        hops,
        [
            (
                "POST".to_owned(),
                "/post".to_owned(),
                b"form".to_vec(),
                true
            ),
            ("GET".to_owned(), "/next?a".to_owned(), Vec::new(), true),
            ("GET".to_owned(), "/there".to_owned(), Vec::new(), false),
        ]
    );
    let around = fetch(&client, HttpRequest::get(server.url("/around"))).map(|_| ());
    assert!(
        matches!(around, Err(HttpError::Protocol { .. })),
        "{around:?}"
    );
}

/// Nothing is kept from one request to the next unasked: no cookie is sent
/// back, and an answer that may be stored is asked for again.
#[test]
fn a_client_keeps_no_cookie_and_no_answer_unasked() {
    let server = Server::start(|seen| {
        let headers = ["Cache-Control: max-age=1000", "Set-Cookie: id=1; Path=/"];
        let told = if seen.target() == "/cookie" { 2 } else { 1 };
        response("200 OK", &headers[..told], b"fresh")
    });
    let folder = tempfile::tempdir().expect("a folder");
    let path = folder.path().to_path_buf();
    let kept = KeptAnswers::new(1 << 20, move || Some(path.clone()));
    let client = HostClient::keeping(Arc::new(kept));
    for path in ["/cookie", "/cookie", "/plain", "/plain"] {
        let (head, body) =
            fetch(&client, HttpRequest::get(server.url(path))).expect("the server answers");
        assert_eq!(
            head.headers().get("set-cookie").is_some(),
            path == "/cookie"
        );
        assert_eq!(body, b"fresh");
    }
    let seen = server.received_requests();
    assert_eq!(seen.len(), 4);
    assert!(
        seen.iter()
            .all(|request| request.header("cookie").is_none())
    );
    drop(client);
    let kept = folder.path().read_dir().expect("the folder").count();
    assert_eq!(kept, 0);
}

/// The files are written, found and removed on this system's own disk.
#[test]
fn a_client_answers_from_the_disk_what_it_kept() {
    let server = Server::start(|_| {
        let headers = ["Content-Type: image/png", "Cache-Control: max-age=1000"];
        response("200 OK", &headers, b"a picture")
    });
    let folder = tempfile::tempdir().expect("a folder");
    let path = folder.path().join("answers").join("http");
    let client = || {
        let path = path.clone();
        HostClient::keeping(Arc::new(KeptAnswers::new(1 << 20, move || {
            Some(path.clone())
        })))
    };
    let picture = || HttpRequest::get(server.url("/a")).keep(Keep::ByTheServer);
    let first = fetch(&client(), picture()).expect("the server answers");
    assert_eq!(first.1, b"a picture");
    // It is written behind its reader, on the client's thread.
    eventually("something is kept", Duration::from_secs(10), || {
        (path.read_dir().is_ok_and(|mut files| {
            files.any(|file| file.is_ok_and(|f| f.path().extension().is_none()))
        }))
        .then_some(())
    });

    let second = client();
    let (head, body) = fetch(&second, picture()).expect("the disk answers");
    assert_eq!(body, b"a picture");
    assert_eq!(bytes(&head, "content-type"), Some(b"image/png".as_slice()));
    assert_eq!(
        server.received_requests().len(),
        1,
        "the second client asked no server"
    );
    assert_eq!(block_on(second.forget_kept()), Ok(()));
    assert!(fetch(&second, picture()).is_ok());
    assert_eq!(server.received_requests().len(), 2);
}

/// A body travels in gzip where the server can, and arrives decoded under a
/// head that says nothing of it.
#[test]
fn a_body_travels_compressed_and_arrives_decoded() {
    let server = Server::start(|seen| {
        let document = b"a document ".repeat(1000);
        let offered = seen.header("accept-encoding").unwrap_or_default();
        if !offered.contains("gzip") {
            return response("200 OK", &[], &document);
        }
        let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::best());
        encoder.write_all(&document).expect("a vector takes it");
        let coded = encoder.finish().expect("a vector takes it");
        response("200 OK", &["Content-Encoding: gzip"], &coded)
    });
    let client = HostClient::new();
    let (head, body) =
        fetch(&client, HttpRequest::get(server.url("/a"))).expect("the server answers");
    let offered = server.received_requests()[0]
        .header("accept-encoding")
        .map(str::to_owned);
    assert!(
        offered
            .as_deref()
            .is_some_and(|offered| offered.contains("gzip")),
        "{offered:?}"
    );
    assert!(body == b"a document ".repeat(1000), "{} bytes", body.len());
    assert_eq!(bytes(&head, "content-encoding"), None);
    assert_eq!(bytes(&head, "content-length"), None);
}

/// A server that speaks HTTP/1.1 is opened at most six connections, whatever
/// is asked of it at once, and each serves request after request.
#[test]
fn one_server_is_opened_a_few_connections() {
    const REQUESTS: usize = 24;

    let busy = Arc::new((AtomicUsize::new(0), AtomicUsize::new(0)));
    let counted = Arc::clone(&busy);
    let server = Server::start(move |_| {
        let (now, most) = &*counted;
        most.fetch_max(now.fetch_add(1, Ordering::SeqCst) + 1, Ordering::SeqCst);
        hold_for(Duration::from_millis(30));
        now.fetch_sub(1, Ordering::SeqCst);
        response("200 OK", &[], b"abc")
    });
    let client = HostClient::new();
    let sent: Vec<_> = (0..REQUESTS)
        .map(|_| client.send(HttpRequest::get(server.url("/a"))))
        .collect();
    for request in sent {
        let body = block_on(async { request.await?.into_body().into_bytes().await });
        assert_eq!(body, Ok(b"abc".to_vec()));
    }
    assert_eq!(server.received_requests().len(), REQUESTS);
    let most = busy.1.load(Ordering::SeqCst);
    assert!((2..=6).contains(&most), "{most} requests at once");
    assert!(
        server.accepted() <= 12,
        "{} connections for {REQUESTS} requests",
        server.accepted()
    );
}
