//! A connection to an app's driver agent (ADR-0239).
//!
//! The conversation is `flui-protocol`'s (`flui_protocol::envelope`): newline-delimited JSON, a
//! [`Greeting`] first, answered by the app's hello (or a `version` refusal when the app does not
//! serve this client's protocol), then [`Request`]s, each answered by a [`ServerLine`] carrying
//! its id. One request is in flight at a time. The events the app sends unasked (a recording's
//! rows) are handed to the caller that waits for them ([`Connection::next_event`]) or that waits
//! for an answer meanwhile ([`Connection::request_seeing`]).
//!
//! A thread of the connection's own reads every line the app sends and another writes, so a
//! peer that stops answering, or stops reading, costs a bounded wait ([`REPLY_TIMEOUT`], past
//! the time a wait asked the app to hold its answer) instead of a stuck command; dropping the
//! connection shuts its socket down, which ends both threads ([`Closer`]); a Windows named pipe
//! has no shutdown, so there the reader ends when the app closes the pipe. A request
//! takes the first line that answers its id: a late answer to an earlier request that timed out
//! is passed over.

use std::io::{self, Read, Write};
use std::net::{Shutdown, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant};

use flui_protocol::framing::{Frame, FrameReader, FramingError, MAX_PAYLOAD};
use flui_protocol::session::{ClientRole, Hello};
use flui_protocol::version::PROTOCOL_VERSION;
use flui_protocol::{
    envelope::Greeting, envelope::Request, envelope::RequestId, envelope::ServerLine,
    error::ErrorCode, events::Event,
};
use interprocess::local_socket::Name;
#[cfg(not(unix))]
use interprocess::local_socket::{Stream, traits::Stream as _};
use serde_json::Value;

use super::{Credentials, Endpoint};

/// How the CLI names itself in its hello.
const CLIENT: &str = concat!("flui-cli/", env!("CARGO_PKG_VERSION"));

/// How long one request waits for its reply. The app's own reply timeout is
/// 5 s, so this only fires for a peer that is not an agent server.
pub(crate) const REPLY_TIMEOUT: Duration = Duration::from_secs(15);

/// The longest reply line read, in bytes. The server caps requests at 1 MiB
/// and bounds reads with `max_nodes`; a reply past this is not one of its.
const MAX_REPLY: usize = 16 << 20;

/// Why a request produced no result.
#[derive(Debug)]
pub(crate) enum Failure {
    /// The app answered with ADR-0080's error object.
    Wire(Value),
    /// The endpoint could not be reached, or the conversation broke. The
    /// connection is unusable afterwards.
    Transport(String),
    /// The request never reached the app whole: the connection was already
    /// broken when it was written. The connection is unusable afterwards.
    Unsent(String),
}

/// Bounded capacity for CLI agent IPC channels so a streaming app exerts
/// OS pipe/socket backpressure instead of growing memory without bound.
const IPC_CHANNEL_CAPACITY: usize = 256;

/// One authenticated connection to an app's endpoint.
pub(crate) struct Connection {
    /// Lines for the writing thread.
    outgoing: mpsc::SyncSender<String>,
    /// Every line the app sent, and the failure that ended either thread.
    incoming: mpsc::Receiver<Result<String, Failure>>,
    /// Set once the reading thread meets the end of the conversation (the app closed its end, a
    /// read failed, a line could not be read), before it reports it: a request is not sent then.
    ended: Arc<AtomicBool>,
    next_id: u64,
    /// Shuts the socket down when the connection is dropped.
    closer: Closer,
}

impl Drop for Connection {
    fn drop(&mut self) {
        self.closer.close();
    }
}

impl Connection {
    /// Connects and authenticates in `role`, retrying until `wait` has passed: the app
    /// may still be building, or restarting after a change.
    pub(crate) fn connect(
        credentials: &Credentials,
        role: ClientRole,
        wait: Duration,
    ) -> Result<Self, String> {
        let deadline = Instant::now() + wait;
        loop {
            match Self::connect_once(credentials, role) {
                Ok(connection) => return Ok(connection),
                Err(error) if Instant::now() >= deadline => return Err(error),
                Err(_) => thread::sleep(Duration::from_millis(200)),
            }
        }
    }

    fn connect_once(credentials: &Credentials, role: ClientRole) -> Result<Self, String> {
        let Opened {
            reader,
            writer,
            closer,
        } = open(&credentials.endpoint)
            .map_err(|e| format!("could not connect to {}: {e}", credentials.endpoint))?;

        let (outgoing, to_write) = mpsc::sync_channel::<String>(IPC_CHANNEL_CAPACITY);
        let (lines, incoming) = mpsc::sync_channel(IPC_CHANNEL_CAPACITY);
        let failures = lines.clone();
        let ended = Arc::new(AtomicBool::new(false));
        let read_to_end = Arc::clone(&ended);
        thread::Builder::new()
            .name("flui-agent-client-write".into())
            .spawn(move || send(writer, &to_write, &failures))
            .map_err(|e| format!("could not start the connection's writer: {e}"))?;
        thread::Builder::new()
            .name("flui-agent-client-read".into())
            .spawn(move || receive(reader, &lines, &read_to_end))
            .map_err(|e| format!("could not start the connection's reader: {e}"))?;

        let connection = Self {
            outgoing,
            incoming,
            ended,
            next_id: 1,
            closer,
        };
        let hello = Hello::new(credentials.token.clone(), PROTOCOL_VERSION)
            .client(CLIENT)
            .with_role(role);
        let refused = |why: String| {
            // The server closes unread on a wrong token.
            format!(
                "the app refused the connection ({why}); the session is stale or belongs to another run"
            )
        };
        let greeting = serde_json::to_string(&Greeting::new(hello))
            .map_err(|e| format!("the hello did not serialize: {e}"))?;
        connection.send(greeting).map_err(|e| match e {
            Failure::Transport(why) | Failure::Unsent(why) => refused(why),
            Failure::Wire(error) => error.to_string(),
        })?;
        match connection.next(Instant::now() + REPLY_TIMEOUT, REPLY_TIMEOUT) {
            Ok(ServerLine::Hello { .. }) => Ok(connection),
            // A `version` refusal names what the app speaks; a `not_driver` one, that another
            // client drives the app (ADR-0288 §8).
            Ok(ServerLine::Failed { id: None, error }) => Err(match error.code {
                ErrorCode::Version => format!(
                    "the app refused protocol {PROTOCOL_VERSION}: {}",
                    error.message
                ),
                ErrorCode::NotDriver => format!(
                    "another client drives the app; close it and try again ({})",
                    error.message
                ),
                _ => format!("the app refused the connection: {error}"),
            }),
            Ok(_) => Err("the peer did not answer with a hello; it is not a flui agent".into()),
            Err(Failure::Transport(why) | Failure::Unsent(why)) => Err(refused(why)),
            Err(Failure::Wire(error)) => Err(error.to_string()),
        }
    }

    /// Calls `method` with `params` and returns its result. `holds` is how long the app may
    /// hold the answer past serving it (a wait's timeout, `Addressed::holds_for`); the reply is
    /// awaited that much longer. The events that arrive meanwhile are passed over.
    pub(crate) fn request(
        &mut self,
        method: &str,
        params: Value,
        holds: Duration,
    ) -> Result<Value, Failure> {
        self.exchange(method, params, holds, |_| {})
    }

    /// Calls `method` with `params` and returns its result, handing `event` each event that
    /// arrives before it, in the order the app sent them.
    pub(crate) fn request_seeing(
        &mut self,
        method: &str,
        params: Value,
        event: impl FnMut(Event),
    ) -> Result<Value, Failure> {
        self.exchange(method, params, Duration::ZERO, event)
    }

    fn exchange(
        &mut self,
        method: &str,
        params: Value,
        holds: Duration,
        mut event: impl FnMut(Event),
    ) -> Result<Value, Failure> {
        let id = RequestId::Number(self.next_id);
        self.next_id += 1;
        let line = serde_json::to_string(&Request::new(id.clone(), method, params))
            .map_err(|e| Failure::Unsent(format!("the request did not serialize: {e}")))?;
        self.send(line)?;
        // A wait's hold is at most `WaitParams::MAX_TIMEOUT_MS` (a day), which an `Instant`
        // names on every host.
        let wait = REPLY_TIMEOUT.saturating_add(holds);
        let deadline = Instant::now() + wait;
        loop {
            match self.next(deadline, wait)? {
                ServerLine::Event(arrived) => event(arrived),
                ServerLine::Answered {
                    id: answered,
                    result,
                } if answered == id => {
                    return Ok(result);
                }
                ServerLine::Failed {
                    id: Some(answered),
                    error,
                } if answered == id => return Err(wire(&error)),
                // The app could not read the line as a request: this one, as only one is out.
                ServerLine::Failed { id: None, error } => return Err(wire(&error)),
                ServerLine::Hello { .. } => {
                    return Err(Failure::Transport("the app said hello again".into()));
                }
                // The late answer to an earlier request that timed out, or a line of a newer
                // app's that this client does not know.
                _ => {}
            }
        }
    }

    /// The next event the app sends, waiting until `deadline` for it: `None` when none came by
    /// then. A late answer to an earlier request is passed over.
    pub(crate) fn next_event(&self, deadline: Instant) -> Result<Option<Event>, Failure> {
        loop {
            match self.line(deadline)? {
                None => return Ok(None),
                Some(ServerLine::Event(event)) => return Ok(Some(event)),
                Some(ServerLine::Hello { .. }) => {
                    return Err(Failure::Transport("the app said hello again".into()));
                }
                // A late answer to an earlier request, or a line this client does not know.
                Some(_) => {}
            }
        }
    }

    fn send(&self, line: String) -> Result<(), Failure> {
        // An app that restarted since the last call closed this connection: what is sent now
        // reaches nobody, so it is unsent, and a caller sends it again on a new connection.
        if self.ended.load(Ordering::SeqCst) {
            return Err(Failure::Unsent("the app closed the connection".into()));
        }
        self.outgoing
            .send(line)
            .map_err(|_| Failure::Unsent("the connection closed".into()))
    }

    /// The next line the app sent, waiting until `deadline` for it; a reply that has not come
    /// by then, `waited` after the request, is a failure.
    fn next(&self, deadline: Instant, waited: Duration) -> Result<ServerLine<Value>, Failure> {
        self.line(deadline)?
            .ok_or_else(|| Failure::Transport(format!("no reply within {} s", waited.as_secs())))
    }

    /// The next line the app sent, waiting until `deadline` for it: `None` when none came.
    fn line(&self, deadline: Instant) -> Result<Option<ServerLine<Value>>, Failure> {
        let left = deadline.saturating_duration_since(Instant::now());
        match self.incoming.recv_timeout(left) {
            Ok(Ok(line)) => serde_json::from_str::<ServerLine<Value>>(&line)
                .map(Some)
                .map_err(|e| Failure::Transport(format!("the app sent a malformed line: {e}"))),
            Ok(Err(failure)) => Err(failure),
            Err(RecvTimeoutError::Timeout) => Ok(None),
            Err(RecvTimeoutError::Disconnected) => {
                Err(Failure::Transport("the connection closed".into()))
            }
        }
    }
}

/// The app's error object as the agent hands it on.
fn wire(error: &flui_protocol::error::ErrorObject) -> Failure {
    match serde_json::to_value(error) {
        Ok(error) => Failure::Wire(error),
        Err(e) => Failure::Transport(format!("the app's error did not serialize: {e}")),
    }
}

/// Writes each line handed over until the connection drops it or a write fails; a failure
/// is reported once, on the lines' channel.
fn send(
    mut stream: Box<dyn Write + Send>,
    lines: &mpsc::Receiver<String>,
    failures: &mpsc::SyncSender<Result<String, Failure>>,
) {
    while let Ok(line) = lines.recv() {
        if let Err(failure) = write_line(&mut stream, &line) {
            let _ = failures.send(Err(failure));
            return;
        }
    }
}

/// Reads every line the app sends, passing over the payloads between them, which no request made
/// here asks for, until it closes, a read fails or a line runs past
/// [`MAX_REPLY`]; the end is reported once, on the lines' channel, after `ended` is set, so a
/// request made once the end is queued is never written.
fn receive(
    mut stream: Box<dyn Read + Send>,
    lines: &mpsc::SyncSender<Result<String, Failure>>,
    ended: &AtomicBool,
) {
    let mut reader = FrameReader::new(MAX_REPLY, MAX_PAYLOAD);
    let mut chunk = vec![0_u8; 64 << 10];
    loop {
        loop {
            let line = match reader.next_frame() {
                Ok(Some(Frame::Line(line))) => String::from_utf8(line).map_err(|_| {
                    Failure::Transport("the app sent a line that is not UTF-8".into())
                }),
                Ok(Some(Frame::Payload { .. })) => continue,
                Ok(None) => break,
                Err(FramingError::LineTooLong { .. }) => Err(Failure::Transport(
                    "the reply is longer than the client reads".into(),
                )),
                Err(error) => Err(Failure::Transport(format!(
                    "the app sent what no client reads: {error}"
                ))),
            };
            let failed = line.is_err();
            if failed {
                ended.store(true, Ordering::SeqCst);
            }
            if lines.send(line).is_err() || failed {
                return;
            }
        }
        let read = match stream.read(&mut chunk) {
            Ok(0) => Err("the app closed the connection".to_owned()),
            Ok(read) => Ok(read),
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => Err(format!("could not read the reply: {e}")),
        };
        match read {
            Ok(read) => reader.push(&chunk[..read]),
            Err(why) => {
                ended.store(true, Ordering::SeqCst);
                let _ = lines.send(Err(Failure::Transport(why)));
                return;
            }
        }
    }
}

/// Sends `line` and its newline. A failure before the newline is written
/// leaves the request unsent (the app dispatches whole lines only); one in
/// the flush after it may have delivered it.
fn write_line(stream: &mut impl Write, line: &str) -> Result<(), Failure> {
    stream
        .write_all(line.as_bytes())
        .and_then(|()| stream.write_all(b"\n"))
        .map_err(|e| Failure::Unsent(format!("could not send: {e}")))?;
    stream
        .flush()
        .map_err(|e| Failure::Transport(format!("the request may not have arrived: {e}")))
}

/// How long a connection to a forwarded port may take to open. `adb` accepts at once, even
/// before the app binds its socket; a port nobody holds is refused at once.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(2);

/// A connection, opened: the halves its reader and its writer own, and the [`Closer`] the
/// connection keeps.
struct Opened {
    reader: Box<dyn Read + Send>,
    writer: Box<dyn Write + Send>,
    closer: Closer,
}

/// A connection to `endpoint`.
fn open(endpoint: &Endpoint) -> io::Result<Opened> {
    match endpoint {
        #[cfg(unix)]
        Endpoint::Local(address) => {
            // The app binds a socket at this path (`name`, `GenericFilePath`).
            let stream = std::os::unix::net::UnixStream::connect(address)?;
            Ok(Opened {
                reader: Box::new(stream.try_clone()?),
                writer: Box::new(stream.try_clone()?),
                closer: Closer::Local(stream),
            })
        }
        #[cfg(not(unix))]
        Endpoint::Local(address) => {
            let stream = Arc::new(Stream::connect(name(address)?)?);
            Ok(Opened {
                reader: Box::new(SharedStream(Arc::clone(&stream))),
                writer: Box::new(SharedStream(stream)),
                closer: Closer::Pipe,
            })
        }
        Endpoint::Forwarded(address) => {
            let stream = TcpStream::connect_timeout(address, CONNECT_TIMEOUT)?;
            // One line is one request: send it whole, now.
            stream.set_nodelay(true)?;
            // Share one handle rather than duplicating with `try_clone()`, which
            // produces an inheritable socket handle on Windows (rust-lang/rust#70719).
            let stream = Arc::new(stream);
            Ok(Opened {
                reader: Box::new(SharedTcp(Arc::clone(&stream))),
                writer: Box::new(SharedTcp(Arc::clone(&stream))),
                closer: Closer::Forwarded(stream),
            })
        }
    }
}

/// What ends the reader's blocked read once its connection is dropped: one more handle on the
/// same socket, shut down both ways, so the read returns and the reader thread and the socket go
/// with the connection instead of living until the app closes its end. A Windows named pipe has
/// no such handle: its reader ends when the app closes the pipe.
enum Closer {
    #[cfg(unix)]
    Local(std::os::unix::net::UnixStream),
    Forwarded(Arc<TcpStream>),
    #[cfg(not(unix))]
    Pipe,
}

impl Closer {
    fn close(&self) {
        // The app may have closed its end first; a socket already shut down needs nothing more.
        let _ = match self {
            #[cfg(unix)]
            Self::Local(stream) => stream.shutdown(Shutdown::Both),
            Self::Forwarded(stream) => stream.shutdown(Shutdown::Both),
            #[cfg(not(unix))]
            Self::Pipe => Ok(()),
        };
    }
}

/// One TCP connection read by one owner and written by another. `&TcpStream`
/// reads and writes, so both owners and [`Closer`] share a single OS handle
/// without `try_clone()`.
struct SharedTcp(Arc<TcpStream>);

impl Read for SharedTcp {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        (&*self.0).read(buf)
    }
}

impl Write for SharedTcp {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        (&*self.0).write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        (&*self.0).flush()
    }
}

/// One local-socket connection read by one owner and written by another. `&Stream` reads and
/// writes, so both owners share the stream; the socket closes when the last one drops.
#[cfg(not(unix))]
struct SharedStream(Arc<Stream>);

#[cfg(not(unix))]
impl Read for SharedStream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        (&*self.0).read(buf)
    }
}

#[cfg(not(unix))]
impl Write for SharedStream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        (&*self.0).write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        (&*self.0).flush()
    }
}

/// The endpoint's name for `address`, as the app binds it.
pub(super) fn name(address: &str) -> io::Result<Name<'_>> {
    #[cfg(windows)]
    {
        use interprocess::local_socket::{GenericNamespaced, ToNsName as _};
        address
            .strip_prefix(r"\\.\pipe\")
            .unwrap_or(address)
            .to_ns_name::<GenericNamespaced>()
    }
    #[cfg(unix)]
    {
        use interprocess::local_socket::{GenericFilePath, ToFsName as _};
        address.to_fs_name::<GenericFilePath>()
    }
}

#[cfg(test)]
mod tests {
    use std::io::{self, Write};

    use super::{Failure, write_line};

    /// Takes `accept` bytes, then fails; fails its flush when `flush_fails`.
    struct Pipe {
        accept: usize,
        flush_fails: bool,
    }

    impl Write for Pipe {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            if self.accept == 0 {
                return Err(io::Error::from(io::ErrorKind::BrokenPipe));
            }
            let taken = buf.len().min(self.accept);
            self.accept -= taken;
            Ok(taken)
        }

        fn flush(&mut self) -> io::Result<()> {
            if self.flush_fails {
                Err(io::Error::from(io::ErrorKind::BrokenPipe))
            } else {
                Ok(())
            }
        }
    }

    #[test]
    fn a_request_is_unsent_only_while_its_newline_is_not_written() {
        let line = r#"{"id":1}"#;
        for (accept, flush_fails, unsent) in [
            (0, false, true),
            // The whole request but its newline: the app never dispatches it.
            (line.len(), false, true),
            // Written whole, then the flush failed: it may have arrived.
            (line.len() + 1, true, false),
        ] {
            let mut pipe = Pipe {
                accept,
                flush_fails,
            };
            let failure = write_line(&mut pipe, line).expect_err("the pipe fails");
            assert_eq!(
                matches!(failure, Failure::Unsent(_)),
                unsent,
                "{accept} bytes taken, flush fails: {flush_fails}: {failure:?}"
            );
        }
    }

    /// A dropped connection shuts its socket down: the app reads the end of the conversation at
    /// once, though the connection's reader was blocked in a read. Fails if the reader's handle
    /// keeps the socket open until the app closes it.
    #[cfg(unix)]
    #[test]
    fn a_dropped_connection_closes_its_socket() {
        use std::io::{BufRead as _, BufReader, Read as _};
        use std::os::unix::net::UnixListener;
        use std::time::Duration;

        use flui_protocol::session::ClientRole;
        use flui_protocol::version::PROTOCOL_VERSION;

        use super::Connection;
        use crate::agent::{Credentials, Endpoint};

        let dir = tempfile::tempdir().expect("a temporary directory");
        let socket = dir.path().join("agent.sock");
        let listener = UnixListener::bind(&socket).expect("bind");
        let credentials = Credentials {
            endpoint: Endpoint::Local(socket.to_str().expect("a UTF-8 path").to_owned()),
            token: "0123456789abcdef0123456789abcdef".into(),
            pid: 0,
            run: None,
        };
        let app = std::thread::spawn(move || {
            let (stream, _) = listener.accept().expect("accept");
            stream
                .set_read_timeout(Some(Duration::from_secs(10)))
                .expect("a read timeout");
            let mut reader = BufReader::new(stream.try_clone().expect("clone"));
            let mut hello = String::new();
            reader.read_line(&mut hello).expect("a hello");
            let mut out = stream;
            writeln!(
                out,
                r#"{{"hello":{{"protocol":"{PROTOCOL_VERSION}","epoch":"0000001","run_tag":"1"}}}}"#
            )
            .expect("hello");
            // The client sends nothing more: the read ends when its socket is shut down, or
            // times out when the connection's reader keeps it open.
            let mut rest = Vec::new();
            reader.read_to_end(&mut rest).map(|_| rest.len())
        });
        let connection =
            Connection::connect(&credentials, ClientRole::Observer, Duration::from_secs(5))
                .expect("the stand-in greets");
        drop(connection);
        let read = app.join().expect("the stand-in app");
        assert_eq!(
            read.map_err(|error| error.kind()),
            Ok(0),
            "the app reads the end of the conversation"
        );
    }

    /// The payload behind an answer is passed over, whatever its bytes look like, and the next
    /// request is answered: this client asks for no pixels, and an app may still send some. Fails
    /// if a payload is read as lines or ends the connection.
    #[cfg(unix)]
    #[test]
    fn a_payload_nobody_asked_for_is_passed_over() {
        use std::io::{BufRead as _, BufReader};
        use std::os::unix::net::UnixListener;
        use std::time::Duration;

        use flui_protocol::framing::{BlobId, Frame};
        use flui_protocol::session::ClientRole;
        use flui_protocol::version::PROTOCOL_VERSION;
        use serde_json::json;

        use super::Connection;
        use crate::agent::{Credentials, Endpoint};

        let dir = tempfile::tempdir().expect("a temporary directory");
        let socket = dir.path().join("agent.sock");
        let listener = UnixListener::bind(&socket).expect("bind");
        let credentials = Credentials {
            endpoint: Endpoint::Local(socket.to_str().expect("a UTF-8 path").to_owned()),
            token: "0123456789abcdef0123456789abcdef".into(),
            pid: 0,
            run: None,
        };
        let app = std::thread::spawn(move || {
            let (stream, _) = listener.accept().expect("accept");
            let mut requests = BufReader::new(stream.try_clone().expect("clone")).lines();
            let mut out = stream;
            requests.next().expect("a hello").expect("a line");
            writeln!(
                out,
                r#"{{"hello":{{"protocol":"{PROTOCOL_VERSION}","epoch":"0000001","run_tag":"1"}}}}"#
            )
            .expect("hello");
            for request in requests {
                let request = serde_json::from_str::<serde_json::Value>(&request.expect("a line"))
                    .expect("a request");
                let payload = Frame::Payload {
                    id: BlobId::new(1),
                    bytes: b"\n{\"id\":2,\"result\":\"forged\"}\n".to_vec(),
                };
                // In one write: the client may close as soon as it has read the answer.
                let answer = json!({ "id": request["id"], "result": {} });
                let mut sent = format!("{answer}\n").into_bytes();
                sent.extend(payload.into_runs().concat());
                out.write_all(&sent).expect("an answer and a payload");
            }
        });
        let mut connection =
            Connection::connect(&credentials, ClientRole::Driver, Duration::from_secs(5))
                .expect("the stand-in greets");
        for _ in 0..2 {
            let answer = connection.request("window.list", json!({}), Duration::ZERO);
            assert_eq!(answer.expect("an answer"), json!({}));
        }
        drop(connection);
        app.join().expect("the stand-in app");
    }

    /// A request on a connection whose app closed its end since the last call is unsent, not
    /// lost: a caller sends it again on a new connection, whatever the method. Fails if it is
    /// handed to the writer and answered with the failure the reader queued.
    #[cfg(unix)]
    #[test]
    fn a_request_after_the_app_closed_the_connection_is_unsent() {
        use std::io::{BufRead as _, BufReader};
        use std::os::unix::net::UnixListener;
        use std::time::{Duration, Instant};

        use flui_protocol::session::ClientRole;
        use flui_protocol::version::PROTOCOL_VERSION;
        use serde_json::json;

        use super::Connection;
        use crate::agent::{Credentials, Endpoint};

        let dir = tempfile::tempdir().expect("a temporary directory");
        let socket = dir.path().join("agent.sock");
        let listener = UnixListener::bind(&socket).expect("bind");
        let credentials = Credentials {
            endpoint: Endpoint::Local(socket.to_str().expect("a UTF-8 path").to_owned()),
            token: "0123456789abcdef0123456789abcdef".into(),
            pid: 0,
            run: None,
        };
        let app = std::thread::spawn(move || {
            let (stream, _) = listener.accept().expect("accept");
            let mut hello = String::new();
            BufReader::new(stream.try_clone().expect("clone"))
                .read_line(&mut hello)
                .expect("a hello");
            let mut out = stream;
            writeln!(
                out,
                r#"{{"hello":{{"protocol":"{PROTOCOL_VERSION}","epoch":"0000001","run_tag":"1"}}}}"#
            )
            .expect("hello");
            // The app restarts: this conversation ends with it.
        });
        let mut connection =
            Connection::connect(&credentials, ClientRole::Driver, Duration::from_secs(5))
                .expect("the stand-in greets");
        app.join().expect("the stand-in app");
        let deadline = Instant::now() + Duration::from_secs(10);
        while !connection.ended.load(std::sync::atomic::Ordering::SeqCst) {
            assert!(Instant::now() < deadline, "the reader sees the end");
            std::thread::sleep(Duration::from_millis(5));
        }
        let outcome = connection.request("element.perform_action", json!({}), Duration::ZERO);
        assert!(matches!(outcome, Err(Failure::Unsent(_))), "{outcome:?}");
    }

    #[test]
    fn forwarded_connection_is_not_inherited_by_child_processes() {
        use std::io::Read as _;
        use std::net::TcpListener;
        use std::process::{Command, Stdio};
        use std::time::Duration;

        use super::open;
        use crate::agent::Endpoint;

        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let addr = listener.local_addr().expect("addr");

        let peer = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accept");
            stream
                .set_read_timeout(Some(Duration::from_millis(500)))
                .expect("timeout");
            let mut buf = Vec::new();
            stream.read_to_end(&mut buf)
        });

        let opened = open(&Endpoint::Forwarded(addr)).expect("open forwarded");

        #[cfg(windows)]
        let mut child = Command::new("findstr")
            .arg("^")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn child");
        #[cfg(not(windows))]
        let mut child = Command::new("cat")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn child");

        // Drop all handles held by this process without calling `shutdown`; if the
        // child inherited a cloned socket handle, the peer will not see EOF until
        // the child exits.
        drop(opened);

        let peer_result = peer.join().expect("peer thread");

        drop(child.stdin.take());
        let _ = child.kill();
        let _ = child.wait();

        peer_result.expect(
            "peer must see EOF once the client drops its socket, even while a child process is alive",
        );
    }
}
