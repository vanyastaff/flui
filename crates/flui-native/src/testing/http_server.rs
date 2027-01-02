//! A keep-alive HTTP/1.1 server on the loopback interface, for the clients
//! that run over a real network stack.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use flui_foundation::sync::CrossThreadMutex;
use flui_platform::http::HttpUrl;

/// A request as the server read it.
#[derive(Clone, Debug)]
pub(crate) struct ReceivedRequest {
    /// The request line and the headers, one character for each byte.
    pub(crate) head: String,
    pub(crate) body: Vec<u8>,
}

impl ReceivedRequest {
    pub(crate) fn method(&self) -> &str {
        self.head.split(' ').next().unwrap_or_default()
    }

    /// What the request line asks for.
    pub(crate) fn target(&self) -> &str {
        self.head.split(' ').nth(1).unwrap_or_default()
    }

    /// The first header `name`, given in lowercase.
    pub(crate) fn header(&self, name: &str) -> Option<&str> {
        self.head.lines().skip(1).find_map(|line| {
            let (found, value) = line.split_once(':')?;
            found.eq_ignore_ascii_case(name).then(|| value.trim())
        })
    }
}

/// The header line of a response after which the server closes the connection.
pub(crate) const CLOSE: &str = "Connection: close";

/// Answers every request on a connection with `respond`, until the client
/// closes it or a response says [`CLOSE`]; an empty response ends the
/// connection without a byte of an answer. Its threads end with the process.
pub(crate) struct Server {
    pub(crate) address: SocketAddr,
    log: Arc<Log>,
}

#[derive(Default)]
struct Log {
    accepted: AtomicUsize,
    received_requests: CrossThreadMutex<Vec<ReceivedRequest>>,
}

impl Server {
    pub(crate) fn start(
        respond: impl Fn(&ReceivedRequest) -> Vec<u8> + Send + Sync + 'static,
    ) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("a loopback port binds");
        let address = listener
            .local_addr()
            .expect("a bound listener has an address");
        let log = Arc::new(Log::default());
        let kept = Arc::clone(&log);
        let respond = Arc::new(respond);
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(stream) = stream else { return };
                kept.accepted.fetch_add(1, Ordering::SeqCst);
                let (log, respond) = (Arc::clone(&kept), Arc::clone(&respond));
                std::thread::spawn(move || serve(stream, respond.as_ref(), &log));
            }
        });
        Self { address, log }
    }

    pub(crate) fn url(&self, path: &str) -> HttpUrl {
        HttpUrl::try_new(&format!("http://{}{path}", self.address)).expect("an address")
    }

    /// How many connections it accepted.
    pub(crate) fn accepted(&self) -> usize {
        self.log.accepted.load(Ordering::SeqCst)
    }

    /// The requests it read, in order.
    pub(crate) fn received_requests(&self) -> Vec<ReceivedRequest> {
        self.log.received_requests.lock().clone()
    }
}

fn serve(stream: TcpStream, respond: &(impl Fn(&ReceivedRequest) -> Vec<u8> + ?Sized), log: &Log) {
    let Ok(mut writer) = stream.try_clone() else {
        return;
    };
    let mut reader = BufReader::new(stream);
    loop {
        let mut head = Vec::new();
        while !head.ends_with(b"\r\n\r\n") {
            if !matches!(reader.read_until(b'\n', &mut head), Ok(read) if read > 0) {
                return;
            }
        }
        let mut received_request = ReceivedRequest {
            head: head.into_iter().map(char::from).collect(),
            body: Vec::new(),
        };
        let length = received_request
            .header("content-length")
            .and_then(|length| length.parse::<usize>().ok());
        received_request.body = vec![0; length.unwrap_or(0)];
        if reader.read_exact(&mut received_request.body).is_err() {
            return;
        }
        log.received_requests.lock().push(received_request.clone());
        let response = respond(&received_request);
        if response.is_empty() {
            return;
        }
        let closes = response
            .windows(CLOSE.len())
            .any(|bytes| bytes == CLOSE.as_bytes());
        if writer.write_all(&response).is_err() || closes {
            return;
        }
    }
}

/// A whole response: `status` with its reason, the header lines and the body
/// under its length.
pub(crate) fn response(status: &str, headers: &[&str], body: &[u8]) -> Vec<u8> {
    let mut response: Vec<u8> =
        format!("HTTP/1.1 {status}\r\nContent-Length: {}\r\n", body.len()).into_bytes();
    for header in headers {
        // One byte for each character.
        response.extend(
            header.chars().map(|c| {
                u8::try_from(u32::from(c)).expect("a test writes a header of single bytes")
            }),
        );
        response.extend_from_slice(b"\r\n");
    }
    response.extend_from_slice(b"\r\n");
    response.extend_from_slice(body);
    response
}
