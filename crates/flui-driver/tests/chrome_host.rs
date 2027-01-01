//! What the Chrome lane runs on the host beside the browser: the page's server, reached through
//! `testing::chrome` (ADR-0243).

use crate::hold::hold_for;
use std::io::{Read as _, Write as _};
use std::net::TcpStream;
use std::time::{Duration, Instant};

use flui_driver::testing::chrome::{CONNECTION_DEADLINE, MAX_HEAD, PageServer, page_file};

/// The address the server bound, as a `Host` names it.
fn authority(server: &PageServer) -> String {
    server
        .url()
        .trim_start_matches("http://")
        .trim_end_matches('/')
        .to_owned()
}

/// The status line and body of `request` sent to `server`.
fn http(server: &PageServer, request: &[u8]) -> (String, Vec<u8>) {
    let mut stream = TcpStream::connect(authority(server)).expect("the server accepts");
    stream.write_all(request).expect("the request goes out");
    let mut answer = Vec::new();
    stream
        .read_to_end(&mut answer)
        .expect("the answer comes back");
    let text = String::from_utf8_lossy(&answer).into_owned();
    let status = text.lines().next().unwrap_or("").to_owned();
    let body = text
        .split_once("\r\n\r\n")
        .map_or_else(Vec::new, |(_, body)| body.as_bytes().to_vec());
    (status, body)
}

/// `method target` with the server's own `Host`.
fn get(server: &PageServer, method: &str, target: &str) -> (String, Vec<u8>) {
    let request = format!(
        "{method} {target} HTTP/1.1\r\nHost: {}\r\n\r\n",
        authority(server)
    );
    http(server, request.as_bytes())
}

fn site() -> (tempfile::TempDir, std::path::PathBuf) {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let root = dir.path().join("site");
    std::fs::create_dir_all(root.join("pkg")).expect("the build's directories");
    std::fs::write(root.join("index.html"), "<p>app</p>").expect("the page");
    std::fs::write(root.join("pkg").join("app_bg.wasm"), b"\0asm").expect("the module");
    std::fs::write(dir.path().join("secret.txt"), "outside").expect("a file outside");
    (dir, root)
}

#[test]
fn the_page_server_serves_its_root_and_nothing_outside_it() {
    let (_dir, root) = site();
    let server = PageServer::serve(&root).expect("the build is served");

    let (status, body) = get(&server, "GET", "/");
    assert_eq!(
        (status.as_str(), body.as_slice()),
        ("HTTP/1.1 200 OK", b"<p>app</p>".as_slice())
    );
    let (status, body) = get(&server, "GET", "/pkg/app_bg.wasm?v=1");
    assert_eq!(
        (status.as_str(), body.as_slice()),
        ("HTTP/1.1 200 OK", b"\0asm".as_slice())
    );
    let (status, body) = get(&server, "HEAD", "/index.html");
    assert_eq!((status.as_str(), body.len()), ("HTTP/1.1 200 OK", 0));
    for target in [
        "/../secret.txt",
        "/pkg/../../secret.txt",
        "/%2e%2e/secret.txt",
        "/pkg\\..\\..\\secret.txt",
        "/missing.js",
        "//etc/passwd",
    ] {
        let (status, _) = get(&server, "GET", target);
        assert_eq!(status, "HTTP/1.1 404 Not Found", "{target}");
    }
    let (status, _) = get(&server, "POST", "/");
    assert_eq!(status, "HTTP/1.1 405 Method Not Allowed");
    let mut long = format!("GET / HTTP/1.1\r\nHost: {}\r\nX: ", authority(&server)).into_bytes();
    long.extend(std::iter::repeat_n(b'a', MAX_HEAD));
    long.extend(b"\r\n\r\n");
    let (status, _) = http(&server, &long);
    assert_eq!(status, "HTTP/1.1 431 Request Header Fields Too Large");

    let canonical = root.canonicalize().expect("the root");
    assert_eq!(
        page_file(&canonical, "/"),
        Some(canonical.join("index.html"))
    );
    assert_eq!(
        page_file(&canonical, "index.html"),
        None,
        "a target starts at the root"
    );
    assert_eq!(page_file(&canonical, "/pkg/./app_bg.wasm"), None);
    assert_eq!(
        page_file(&canonical, "/pkg"),
        None,
        "a directory is no file"
    );
}

/// A page of another origin whose name was rebound to the loopback names its own host: it reads
/// nothing, and neither does a request that names none.
#[test]
fn a_request_for_another_host_is_refused() {
    let (_dir, root) = site();
    let server = PageServer::serve(&root).expect("the build is served");
    let port = authority(&server)
        .rsplit_once(':')
        .map(|(_, port)| port.to_owned())
        .expect("a port");
    for host in [
        format!("Host: evil.example:{port}\r\n"),
        format!("Host: localhost:{port}\r\n"),
        "Host: 127.0.0.1:1\r\n".to_owned(),
        String::new(),
    ] {
        let request = format!("GET / HTTP/1.1\r\n{host}\r\n");
        let (status, body) = http(&server, request.as_bytes());
        assert_eq!(status, "HTTP/1.1 421 Misdirected Request", "{host:?}");
        assert!(!body.windows(3).any(|w| w == b"app"), "{host:?}");
    }
    let host_case = format!("GET / HTTP/1.1\r\nhOsT:  {} \r\n\r\n", authority(&server));
    assert_eq!(http(&server, host_case.as_bytes()).0, "HTTP/1.1 200 OK");
}

/// A client that asks for a large file and reads it a trickle at a time cannot hold the server:
/// the connection ends at its deadline, so dropping the server returns.
#[test]
fn a_slow_reader_cannot_hold_the_server_past_its_deadline() {
    let (_dir, root) = site();
    std::fs::write(root.join("large.bin"), vec![7_u8; 64 << 20]).expect("a large file");
    let server = PageServer::serve(&root).expect("the build is served");
    let mut stream = TcpStream::connect(authority(&server)).expect("the server accepts");
    let request = format!(
        "GET /large.bin HTTP/1.1\r\nHost: {}\r\n\r\n",
        authority(&server)
    );
    stream
        .write_all(request.as_bytes())
        .expect("the request goes out");
    let reader = std::thread::spawn(move || {
        let mut chunk = [0_u8; 4096];
        let started = Instant::now();
        // A little at a time, enough that each of the server's writes makes progress.
        while started.elapsed() < Duration::from_secs(60) {
            match stream.read(&mut chunk) {
                Ok(0) | Err(_) => return,
                Ok(_) => hold_for(Duration::from_millis(50)),
            }
        }
    });
    hold_for(Duration::from_millis(500));
    let started = Instant::now();
    drop(server);
    assert!(
        started.elapsed() < CONNECTION_DEADLINE + Duration::from_secs(3),
        "the drop waited {:?}",
        started.elapsed()
    );
    drop(reader);
}
