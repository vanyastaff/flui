//! The app's side of a command's connection, played by a test: it answers the hello and then
//! whatever the test answers.
//!
//! An app a session file names may be reached over a loopback port, which every host has; one the
//! environment names is a local endpoint, which the tests that use it bind as a Unix socket.

use std::io::{self, BufRead as _, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
#[cfg(unix)]
use std::os::unix::net::{UnixListener, UnixStream};
use std::time::{Duration, Instant};

use flui_protocol::framing::Frame;
use flui_protocol::version::PROTOCOL_VERSION;
use serde_json::{Value, json};

pub(crate) const TOKEN: &str = "0123456789abcdef0123456789abcdef";

/// How long a stand-in waits for a client, and for its next line: a command that never comes fails the
/// test, not the run.
const WAIT: Duration = Duration::from_secs(20);

/// Polls `accept` until it is not `WouldBlock`, for [`WAIT`].
fn until_ready<T>(mut accept: impl FnMut() -> io::Result<T>) -> io::Result<T> {
    let until = Instant::now() + WAIT;
    loop {
        match accept() {
            Err(error) if error.kind() == io::ErrorKind::WouldBlock && Instant::now() < until => {
                std::thread::sleep(Duration::from_millis(1));
            }
            accepted => return accepted,
        }
    }
}

/// Where a stand-in app is reached.
pub(crate) trait Listens {
    type Stream: Wire;

    /// The next client.
    fn next(&self) -> Self::Stream;
}

/// A stream a stand-in app speaks over.
pub(crate) trait Wire: Read + Write + Sized {
    /// A second handle to the same stream.
    fn twin(&self) -> Self;
    /// How long a read waits.
    fn wait_at_most(&self, within: Duration);
}

macro_rules! wire {
    ($listener:ty, $stream:ty) => {
        impl Listens for $listener {
            type Stream = $stream;

            fn next(&self) -> $stream {
                self.set_nonblocking(true).expect("a listener to poll");
                let (stream, _) = until_ready(|| self.accept()).expect("a client");
                stream.set_nonblocking(false).expect("a blocking stream");
                stream
            }
        }

        impl Wire for $stream {
            fn twin(&self) -> Self {
                self.try_clone().expect("a second handle")
            }

            fn wait_at_most(&self, within: Duration) {
                self.set_read_timeout(Some(within)).expect("a timeout");
            }
        }
    };
}

wire!(TcpListener, TcpStream);
#[cfg(unix)]
wire!(UnixListener, UnixStream);

/// One accepted conversation, past its hello.
pub(crate) struct Peer<S = TcpStream> {
    lines: io::Lines<BufReader<S>>,
    out: S,
    /// The client's hello.
    pub(crate) hello: String,
}

impl<S: Wire> Peer<S> {
    /// A conversation whose app says that its agent serves `methods`.
    pub(crate) fn serving(listener: &impl Listens<Stream = S>, methods: &[&str]) -> Self {
        let mut peer = Self::greeted(listener);
        let hello = json!({ "hello": {
            "protocol": PROTOCOL_VERSION,
            "epoch": "0000001",
            "run_tag": "1",
            "capabilities": {
                "paths": [], "pointers": [], "captures": [], "methods": methods,
            },
        } });
        peer.send(&hello.to_string());
        peer
    }

    /// Refuses the next client at its hello, with `code`.
    pub(crate) fn refusing(listener: &impl Listens<Stream = S>, code: &str) {
        let refusal = json!({ "error": {
            "code": code, "message": "not this client", "retry": "soon",
        } });
        Self::greeted(listener).send(&refusal.to_string());
    }

    /// A client that said hello and has yet to be answered.
    fn greeted(listener: &impl Listens<Stream = S>) -> Self {
        let stream = listener.next();
        stream.wait_at_most(WAIT);
        let out = stream.twin();
        let mut lines = BufReader::new(stream).lines();
        let hello = lines.next().expect("a hello").expect("a line");
        assert!(hello.contains(TOKEN), "{hello}");
        Self { lines, out, hello }
    }

    pub(crate) fn send(&mut self, line: &str) {
        writeln!(self.out, "{line}").expect("send");
    }

    /// Writes `frame` as the agent does: behind an answer that announced it, a payload.
    pub(crate) fn send_frame(&mut self, frame: Frame) {
        self.out
            .write_all(&frame.into_runs().concat())
            .expect("send");
    }

    /// The next request: its id, its method and its parameters.
    pub(crate) fn request(&mut self) -> (Value, String, Value) {
        self.next_request().expect("a request")
    }

    /// The next request; `None` once the client left.
    pub(crate) fn next_request(&mut self) -> Option<(Value, String, Value)> {
        let line = self.lines.next()?.ok()?;
        let request: Value = serde_json::from_str(&line).expect("json");
        Some((
            request["id"].clone(),
            request["method"].as_str().expect("a method").to_owned(),
            request["params"].clone(),
        ))
    }

    pub(crate) fn answer(&mut self, id: &Value, result: &Value) {
        self.send(&json!({ "id": id, "result": result }).to_string());
    }

    /// Whether the client has gone by now, a moment allowed for the news of it to arrive.
    pub(crate) fn is_gone(&mut self) -> bool {
        self.heard_soon().is_none_or(|line| {
            // How a port tells of a client that left with something unread.
            line.is_err_and(|error| error.kind() == io::ErrorKind::ConnectionReset)
        })
    }

    /// Whether the client sent more than was read, within the moment it would take.
    pub(crate) fn has_more(&mut self) -> bool {
        matches!(self.heard_soon(), Some(Ok(_)))
    }

    /// The next line, waited for a moment: `None` at the end of the connection.
    fn heard_soon(&mut self) -> Option<io::Result<String>> {
        self.out.wait_at_most(Duration::from_millis(100));
        let heard = self.lines.next();
        self.out.wait_at_most(WAIT);
        heard
    }

    /// Refuses request `id` with `message`, as the agent answers a request it cannot serve.
    pub(crate) fn refuse(&mut self, id: &Value, message: &str) {
        self.send(
            &json!({ "id": id, "error": { "code": "busy", "message": message, "retry": "soon" } })
                .to_string(),
        );
    }
}
