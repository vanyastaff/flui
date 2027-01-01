//! The conversation over a local socket: a named pipe on Windows, a Unix domain socket elsewhere,
//! or the loopback port `adb forward` carries to an Android app's abstract socket.
//!
//! One thread of the connection's own owns the stream, which it keeps non-blocking: it writes the
//! lines the driver sends, reads what the app sends, and hands complete lines over. An app that
//! stops answering, or stops reading, costs the call's budget instead of a stuck driver.
//!
//! - **The stream goes with the driver.** The thread is the stream's only owner. When the
//!   connection is dropped, by a close, an error the caller returns, or a panic unwinding past it,
//!   the thread sees the driver's channel close within [`IDLE`], shuts the stream down and ends, and
//!   the drop joins it: the app sees the driver leave and lets go of the input it held.
//! - **Bounded.** At most [`INCOMING_ROOM`] frames wait for the caller, a line at most
//!   [`MAX_REPLY`] bytes and a payload at most [`MAX_PAYLOAD`], and together at most
//!   [`INCOMING_BYTES`]. Past that the thread stops reading until the caller takes one, so the
//!   app's own bound on what a client leaves unread applies, and nothing is dropped unseen.
//! - **Reads while it writes.** A request the app has no room for is written as the app makes some,
//!   and meanwhile what the app sends is taken in: an app in the middle of a payload takes a request
//!   only once the payload is out, so a thread that waited for the write alone would wait for ever.
//!   An app that sends lines and takes nothing has stopped reading, and is given up on. A driver
//!   that leaves in the middle of a write is let go after [`LEAVING`].
//! - **One owner of the broken state.** Every line reaches the caller through
//!   [`SocketConnection::next_frame`], and why the connection broke is recorded in one place
//!   ([`SocketConnection::take`]) the first time it is heard; once broken, every later call fails
//!   at once as the app's process gone, never waiting. The lines that came before the break still
//!   reach the caller, in order: whether the app closed or a write to it failed, the thread hands
//!   over every complete line it read, and those the stream has ready up to [`INCOMING_BYTES`] bytes
//!   more, before why it ended, which names what was not handed over; a send that finds the
//!   thread ended keeps the lines it reads off the channel to learn why.
//! - **An event has one reader.** With a sink ([`EventSink`]) each event goes to it on the thread, in the
//!   order the app sent it, before anything behind it is read: an answer that reaches the caller
//!   finds every event sent before it with the sink. A sink that blocks stops the reading, so
//!   the app's bound applies to it as to a caller. A sink that panics loses the event it held,
//!   which is counted with the events dropped. A line that cannot be read may have been an event, so
//!   it ends a conversation with a sink there, and no event reaches the sink past a hole. Without a
//!   sink the caller takes the events: the call that meets such a line fails, and one met between
//!   two calls is counted with the events dropped.
//! - A call whose caller stops waiting, or whose budget ends, is withdrawn by a line of its own
//!   (ADR-0421 §4): the app says within a moment whether it had begun, or drops it unrun.
//! - A call takes the first line that answers its id: a late answer to an earlier call that timed
//!   out is passed over.

use std::collections::VecDeque;
use std::io::{self, Read, Write};
use std::net::{Shutdown, SocketAddr, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, SyncSender, TryRecvError, TrySendError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use flui_foundation::panic::catch;
use flui_protocol::endpoint::{PollPace, PolledStream};
use flui_protocol::envelope::ServerLine;
use flui_protocol::error::Retry;
use flui_protocol::events::Event;
use flui_protocol::framing::{Frame, FrameReader, FramingError, MAX_PAYLOAD};
use flui_protocol::session::{ClientRole, HelloReply};
use interprocess::local_socket::Stream;
use interprocess::local_socket::traits::Stream as _;
#[cfg(unix)]
use interprocess::local_socket::traits::StreamCommon as _;
use serde_json::Value;

use super::waiting::{self, LOOK, Wire};
use super::{
    AppFrame, Call, EventSink, Events, MAX_REPLY, PendingReply, Reply, Requests, Transport,
};
use crate::Interrupt;
use crate::error::{AwaitedCondition, Error, Result};

/// The longest one hello waits for its answer, before the endpoint is opened and greeted again.
const HELLO_TIMEOUT: Duration = Duration::from_secs(10);

/// The shortest, however little is left of the caller's wait: an app that is starting is slow to
/// answer, and a wait shorter than its answer would never meet it.
const HELLO_LEAST: Duration = Duration::from_secs(2);

/// How long a connection to a forwarded port may take to open.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(2);

/// How long to wait before opening an endpoint nothing listens at once more.
const REOPEN: Duration = Duration::from_millis(50);

/// How long to wait before greeting an endpoint that closed the conversation once more: it may be
/// full, and each attempt costs it a client.
const REGREET: Duration = Duration::from_millis(200);

/// How long the connection's thread waits for a line to send while the app sends nothing: how
/// soon it sees input on a pipe that cannot wake it, and the driver leaving.
const IDLE: Duration = Duration::from_millis(2);

/// How many complete frames wait for the caller before the thread stops reading.
pub(crate) const INCOMING_ROOM: usize = 16;

/// How many bytes of them: a payload of the longest and the line that announced it.
pub(crate) const INCOMING_BYTES: usize = (64 << 20) + MAX_REPLY;
const _: () = assert!(INCOMING_BYTES as u64 == MAX_PAYLOAD + MAX_REPLY as u64);

/// How long a write may make no progress before the connection is called broken: an app that
/// stopped reading.
const WRITE_TIMEOUT: Duration = Duration::from_secs(5);

/// How long a write that has begun goes on without room once the driver has left.
const LEAVING: Duration = Duration::from_millis(250);

/// Where the app's agent listens.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum Endpoint {
    /// A pipe name on Windows, a socket path elsewhere, `@name` for a Linux abstract socket.
    Local(String),
    /// A loopback port carried to an Android app's abstract socket.
    Forwarded(SocketAddr),
}

impl std::fmt::Display for Endpoint {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Local(address) => f.write_str(address),
            Self::Forwarded(address) => write!(f, "{address} (adb forward)"),
        }
    }
}

/// What the connection's thread hands over: a frame, or why the conversation
/// ended.
type Incoming = std::result::Result<Frame, String>;

/// What the connection's thread is handed.
enum ToSend {
    /// A line for the app.
    Line(Vec<u8>),
    /// Who takes the events from here on.
    Sink(EventSink),
}

/// Why an attempt to connect met no app.
enum NotMet {
    /// Nothing listens, or what listens has not answered: an app that is starting.
    Unheard(Error),
    /// What listens closed the conversation at the hello: `adb` for an app that has not bound its
    /// socket, an app being replaced, an endpoint with no room for a client.
    Closed(Error),
    /// The app answered, and does not serve this client.
    Refused(Error),
}

impl From<Error> for NotMet {
    fn from(error: Error) -> Self {
        Self::Refused(error)
    }
}

/// A conversation over a socket.
pub(crate) struct SocketConnection {
    /// For the connection's thread; dropping it is the driver leaving.
    outgoing: Option<mpsc::Sender<ToSend>>,
    incoming: mpsc::Receiver<Incoming>,
    /// What the thread reads of this side.
    caller: Arc<CallerState>,
    io: Option<JoinHandle<()>>,
    requests: Requests,
    events: Events,
    /// Why the connection broke, once it did.
    broken: Option<String>,
    /// Frames the thread handed over before it ended, read off its channel to learn why: the caller
    /// takes them before the break.
    held: VecDeque<Frame>,
    opened: Instant,
}

impl SocketConnection {
    /// Connect to `endpoint` and present `token` in `role`, trying again while nothing answers
    /// there until `wait` has passed, `interrupt` is raised or `alive` says the app it waits for is gone:
    /// a launched app may still be starting.
    pub(crate) fn connect(
        endpoint: &Endpoint,
        token: &str,
        role: ClientRole,
        wait: Duration,
        interrupt: &Interrupt,
        alive: &mut dyn FnMut() -> bool,
    ) -> Result<(Self, HelloReply)> {
        // A wait past what an `Instant` names waits for as long as the app lives.
        let deadline = Instant::now().checked_add(wait);
        loop {
            if interrupt.is_raised() {
                return Err(Error::Timeout {
                    awaited: AwaitedCondition::Agent,
                    effect: None,
                    message: "nobody waits for the connection to the app any more".into(),
                    retry: Retry::Soon,
                });
            }
            let begun = Instant::now();
            let answered_by = deadline
                .map_or(begun + HELLO_TIMEOUT, |deadline| {
                    deadline.min(begun + HELLO_TIMEOUT)
                })
                .max(begun + HELLO_LEAST);
            let (error, pause) = match Self::meet(endpoint, token, role, answered_by, interrupt) {
                Ok(met) => return Ok(met),
                Err(NotMet::Refused(error)) => return Err(error),
                Err(NotMet::Unheard(error)) => (error, REOPEN),
                Err(NotMet::Closed(error)) => (error, REGREET),
            };
            if interrupt.is_raised() {
                continue;
            }
            if deadline.is_some_and(|deadline| Instant::now() >= deadline) || !alive() {
                return Err(error);
            }
            #[expect(
                clippy::disallowed_methods,
                reason = "ADR-0634: nothing tells when another process listens or lets go of a seat"
            )]
            thread::sleep(pause);
        }
    }

    /// One attempt to connect to `endpoint` and be greeted there by `answered_by`, or until `interrupt`
    /// is raised.
    fn meet(
        endpoint: &Endpoint,
        token: &str,
        role: ClientRole,
        answered_by: Instant,
        interrupt: &Interrupt,
    ) -> std::result::Result<(Self, HelloReply), NotMet> {
        let stream = Io::open(endpoint).map_err(|error| {
            let error = Error::Io(io::Error::new(
                error.kind(),
                format!("could not connect to the app's agent at {endpoint}: {error}"),
            ));
            NotMet::Unheard(error)
        })?;
        let (outgoing, to_send) = mpsc::channel::<ToSend>();
        let (frames, incoming) = mpsc::sync_channel::<Incoming>(INCOMING_ROOM);
        let state = Arc::new(CallerState::default());
        let caller = HandOver {
            frames,
            state: Arc::clone(&state),
        };
        let io = thread::Builder::new()
            .name("flui-driver-connection".into())
            .spawn(move || converse(&stream, to_send, &caller))
            .map_err(Error::from)?;
        let mut connection = Self {
            outgoing: Some(outgoing),
            incoming,
            caller: state,
            io: Some(io),
            requests: Requests::default(),
            events: Events::default(),
            broken: None,
            held: VecDeque::new(),
            opened: Instant::now(),
        };
        let hello = connection.greet(token, role, answered_by, interrupt)?;
        connection.requests.greeted(&hello);
        Ok((connection, hello))
    }

    /// Present `token`: what the agent introduces itself with by `deadline`, or until
    /// `interrupt` is raised.
    fn greet(
        &mut self,
        token: &str,
        role: ClientRole,
        deadline: Instant,
        interrupt: &Interrupt,
    ) -> std::result::Result<HelloReply, NotMet> {
        let closed = |why: &dyn std::fmt::Display| {
            let error = Error::Protocol {
                message: format!(
                    "the app closed the connection at the hello ({why}): the token is wrong, it \
                     serves as many clients as it can, or the endpoint is not a FLUI agent"
                ),
            };
            NotMet::Closed(error)
        };
        self.send(super::hello_line(token, role)?, deadline)
            .map_err(|why| closed(&why))?;
        loop {
            let look = deadline.min(Instant::now() + LOOK);
            let Some(line) = self.next_frame(Some(look)).map_err(|why| closed(&why))? else {
                if Instant::now() < deadline && !interrupt.is_raised() {
                    continue;
                }
                return Err(NotMet::Unheard(Error::Protocol {
                    message: "the app did not answer the hello".into(),
                }));
            };
            match PendingReply::default().hear(line)? {
                AppFrame::Hello(hello) => return Ok(*hello),
                AppFrame::Answer(Err(refused)) => return Err(NotMet::Refused(refused)),
                AppFrame::Event(event) => self.events.push(event),
                AppFrame::Queued | AppFrame::Answer(Ok(_)) | AppFrame::Other => {}
            }
        }
    }

    /// Hand every event to `sink` from here on. The app sends none before a call asks it to, so a
    /// sink that is set before the first call has them all.
    pub(crate) fn hand_events_to(&mut self, sink: EventSink) {
        // A thread that has ended drops the sink, as one that ends later does.
        if let Some(outgoing) = &self.outgoing {
            let _ = outgoing.send(ToSend::Sink(sink));
        }
    }

    /// Hands `line` to the thread; `Err` with why the connection broke when none of it was sent.
    /// Learning why waits until `deadline` for the lines that came before the break.
    fn send(&mut self, line: Vec<u8>, deadline: Instant) -> std::result::Result<(), String> {
        if let Some(why) = &self.broken {
            return Err(why.clone());
        }
        let sent = self
            .outgoing
            .as_ref()
            .is_some_and(|outgoing| outgoing.send(ToSend::Line(line)).is_ok());
        if sent {
            return Ok(());
        }
        // The conversation ended: why is on the thread's channel, after the lines it hands over
        // before. Those lines are kept for the caller, and the first failure is the one reported.
        loop {
            match self.take(Some(deadline)) {
                Ok(Some(line)) => self.held.push_back(line),
                Err(why) => return Err(why),
                Ok(None) => return Err("the connection to the app closed".to_owned()),
            }
        }
    }

    /// The next line, waiting until `deadline` for it (not at all with `None`): `Ok(None)` when
    /// none came by then, `Err` with why once the connection broke and every line before the break
    /// was taken.
    fn next_frame(
        &mut self,
        deadline: Option<Instant>,
    ) -> std::result::Result<Option<Frame>, String> {
        if let Some(line) = self.held.pop_front() {
            return Ok(Some(line));
        }
        self.take(deadline)
    }

    /// The next line off the thread's channel, as [`Self::next_frame`] answers it: the one place the
    /// broken state is recorded, the first failure kept.
    fn take(&mut self, deadline: Option<Instant>) -> std::result::Result<Option<Frame>, String> {
        if let Some(why) = &self.broken {
            return Err(why.clone());
        }
        let heard = match deadline {
            Some(deadline) => {
                let left = deadline.saturating_duration_since(Instant::now());
                self.incoming
                    .recv_timeout(left)
                    .map_err(|error| match error {
                        RecvTimeoutError::Timeout => None,
                        RecvTimeoutError::Disconnected => Some(()),
                    })
            }
            None => self.incoming.try_recv().map_err(|error| match error {
                TryRecvError::Empty => None,
                TryRecvError::Disconnected => Some(()),
            }),
        };
        let why = match heard {
            Ok(Ok(line)) => {
                self.caller
                    .unread
                    .fetch_sub(frame_len(&line), Ordering::AcqRel);
                return Ok(Some(line));
            }
            Err(None) => return Ok(None),
            Ok(Err(why)) => why,
            Err(Some(())) => "the connection to the app closed".to_owned(),
        };
        self.broken = Some(why.clone());
        Err(why)
    }

    /// Keeps the events among the lines already read, so nothing the app sent before is left out,
    /// and learns of a break they end with. A line that cannot be read may have been an event, and is
    /// counted as one dropped.
    fn keep_events(&mut self) {
        while let Ok(Some(line)) = self.next_frame(None) {
            match PendingReply::default().hear(line) {
                Ok(AppFrame::Event(event)) => self.events.push(event),
                Ok(_) => {}
                Err(_) => self.events.count_dropped(1),
            }
        }
    }
}

impl Wire for SocketConnection {
    fn withdraw(&mut self, line: &[u8]) {
        if let Some(outgoing) = &self.outgoing {
            let _ = outgoing.send(ToSend::Line(line.to_vec()));
        }
    }

    fn receive(&mut self, until: Instant) -> std::result::Result<Option<Frame>, String> {
        self.next_frame(Some(until))
    }

    fn keep(&mut self, event: Event) {
        self.events.push(event);
    }
}

impl Transport for SocketConnection {
    fn call(&mut self, mut call: Call) -> Result<Reply> {
        let (id, line) = self.requests.line(&call)?;
        let until = Instant::now() + call.longest();
        self.send(line, until)
            .map_err(|why| Error::process_gone(why, None))?;
        waiting::answer(self, id, &mut call, until)
    }

    fn ended(&mut self) -> Option<String> {
        self.keep_events();
        self.broken.clone()
    }

    fn take_events(&mut self) -> (Vec<Event>, u64) {
        self.keep_events();
        self.events
            .count_dropped(self.caller.lost.swap(0, Ordering::AcqRel));
        self.events.take()
    }

    fn keep_events_at_most(&mut self, room: usize) {
        self.events.keep_at_most(room);
    }

    fn clock(&self) -> Duration {
        self.opened.elapsed()
    }
}

impl Drop for SocketConnection {
    fn drop(&mut self) {
        // The driver leaves: the thread sees its channel close, shuts the stream down and ends.
        // One in the middle of a write sees it by the state.
        self.caller.left.store(true, Ordering::Release);
        drop(self.outgoing.take());
        if let Some(io) = self.io.take() {
            // Take what the thread still hands over, so one waiting for room is let go.
            while !io.is_finished() {
                let _ = self.incoming.recv_timeout(IDLE);
            }
            let _ = io.join();
        }
    }
}

/// What one read found.
enum ReadOutcome {
    Bytes(usize),
    Nothing,
    End,
}

/// The stream, as the connection's thread owns it, non-blocking. A local endpoint is polled by
/// the rule its app reads and writes it by ([`PolledStream`]); a TCP stream ends with `Ok(0)`.
enum Io {
    Local(PolledStream<Stream>),
    Tcp(TcpStream),
}

impl Io {
    fn open(endpoint: &Endpoint) -> io::Result<Self> {
        match endpoint {
            Endpoint::Local(address) => {
                let stream = connect_local(address)?;
                stream.set_nonblocking(true)?;
                Ok(Self::Local(PolledStream::new(stream)))
            }
            Endpoint::Forwarded(address) => {
                let stream = TcpStream::connect_timeout(address, CONNECT_TIMEOUT)?;
                // One line is one request: send it whole, now.
                stream.set_nodelay(true)?;
                stream.set_nonblocking(true)?;
                Ok(Self::Tcp(stream))
            }
        }
    }

    fn read(&self, buffer: &mut [u8]) -> io::Result<ReadOutcome> {
        let read = match self {
            Self::Local(stream) => (&*stream).read(buffer),
            Self::Tcp(stream) => (&*stream).read(buffer),
        };
        match read {
            Ok(0) => Ok(ReadOutcome::End),
            Ok(count) => Ok(ReadOutcome::Bytes(count)),
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                ) =>
            {
                Ok(ReadOutcome::Nothing)
            }
            Err(error) => Err(error),
        }
    }

    /// Close the stream for both directions. A local stream closes when its one owner drops it,
    /// right after this.
    fn shutdown(&self) {
        if let Self::Tcp(stream) = self {
            let _ = stream.shutdown(Shutdown::Both);
        }
    }
}

/// Why the connection's thread stops conversing.
#[derive(Debug, PartialEq, Eq)]
enum Stop {
    /// The driver left, and nobody takes what the app still sends.
    DriverLeft,
    /// The conversation broke, and why.
    Broken(String),
    /// The app sent what cannot be framed: the reader names it from then on.
    Unframed,
    /// The app sent a line that is not one of the protocol's to a session whose events go to a sink.
    Unread(String),
}

/// What the thread took in from the app at one look.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TakenIn {
    /// Nothing: nothing has come, or the caller has no room for more.
    Nothing,
    /// Part of a payload whose end has not come: the app is busy writing it, and may read nothing
    /// until it is out.
    Payload,
    /// Anything else. An app that sends lines reads them too, so they say nothing of a request it
    /// does not take.
    Other,
}

/// Write `line` whole to `stream`, a non-blocking stream, giving up once `stall_limit` passes
/// without progress: a write that takes a byte starts the span again, and so does a payload the
/// app is sending. Where the stream has no room, `take_in` takes what the app sent meanwhile; it
/// says when the thread has to stop.
///
/// No room is `WouldBlock` on both kinds of stream the driver writes (a [`PolledStream`] maps a
/// pipe's write that took nothing to it), so a write of something that takes nothing is a
/// stream that will take no more: an error, not a wait.
fn write_whole(
    mut stream: impl Write,
    line: &[u8],
    stall_limit: Duration,
    mut take_in: impl FnMut() -> std::result::Result<TakenIn, Stop>,
) -> std::result::Result<(), Stop> {
    let broken = |why: String| Stop::Broken(format!("could not write to the app: {why}"));
    let mut progress = Instant::now();
    let mut pace = PollPace::default();
    let mut written = 0;
    while written < line.len() {
        match stream.write(&line[written..]) {
            Ok(0) => return Err(broken("it took nothing".to_owned())),
            Ok(count) => {
                written += count;
                progress = Instant::now();
                pace.moved();
                continue;
            }
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                ) => {}
            Err(error) => return Err(broken(error.to_string())),
        }
        // Asked after a write that found no room, never after `take_in`: a sink that held an event for
        // long gave the app that long to make some.
        if progress.elapsed() >= stall_limit {
            return Err(Stop::Broken(
                "the app stopped reading what the driver sends".to_owned(),
            ));
        }
        match take_in()? {
            TakenIn::Payload => {
                progress = Instant::now();
                pace.moved();
            }
            TakenIn::Other => pace.moved(),
            TakenIn::Nothing => {}
        }
        if !pace.again() {
            #[expect(
                clippy::disallowed_methods,
                reason = "ADR-0634: std has no wait for room to write and for bytes to read at once"
            )]
            thread::sleep(Duration::from_millis(1));
        }
    }
    Ok(())
}

/// What the connection's thread reads of its caller besides the lines to send.
#[derive(Default)]
struct CallerState {
    /// How many bytes of frames were handed over and not yet taken.
    unread: AtomicUsize,
    /// Whether the driver has left. The channel of lines says so too, but not to a thread that is
    /// writing one.
    left: AtomicBool,
    /// How many events the sink lost by panicking over them.
    lost: AtomicU64,
}

/// The thread's side of the hand-over: frames wait for the caller up to [`INCOMING_ROOM`] of them
/// and [`INCOMING_BYTES`].
struct HandOver {
    frames: SyncSender<Incoming>,
    state: Arc<CallerState>,
}

/// Why a frame was not handed over.
enum NotHandedOver {
    /// The caller has no room for it now.
    NoRoom(Frame),
    /// The caller is gone.
    NoCaller,
}

impl HandOver {
    /// Hand `frame` over where the caller has room for it. A frame longer than the bytes left goes
    /// where nothing else waits.
    fn offer(&self, frame: Frame) -> std::result::Result<(), NotHandedOver> {
        let len = frame_len(&frame);
        let unread = self.state.unread.load(Ordering::Acquire);
        if unread > 0 && unread.saturating_add(len) > INCOMING_BYTES {
            return Err(NotHandedOver::NoRoom(frame));
        }
        // Counted before it is sent: the caller may take it at once.
        self.state.unread.fetch_add(len, Ordering::AcqRel);
        self.frames.try_send(Ok(frame)).map_err(|refused| {
            self.state.unread.fetch_sub(len, Ordering::AcqRel);
            match refused {
                TrySendError::Full(Ok(frame)) => NotHandedOver::NoRoom(frame),
                TrySendError::Full(Err(_)) | TrySendError::Disconnected(_) => {
                    NotHandedOver::NoCaller
                }
            }
        })
    }

    /// Hand `last` over once the caller makes room for it, whatever its length: what is left when
    /// the conversation ends is bounded by what [`finish`](Conversation::finish) reads. Whether the caller is still
    /// there.
    fn send(&self, last: Incoming) -> bool {
        let len = last.as_ref().map_or(0, frame_len);
        self.state.unread.fetch_add(len, Ordering::AcqRel);
        self.frames.send(last).is_ok()
    }
}

/// How many bytes `frame` holds.
fn frame_len(frame: &Frame) -> usize {
    match frame {
        Frame::Line(bytes) | Frame::Payload { bytes, .. } => bytes.len(),
    }
}

/// The connection's thread: send what the driver hands over, hand over what the app sends, until
/// the driver leaves or the conversation ends. See the [module docs](self).
fn converse(stream: &Io, to_send: mpsc::Receiver<ToSend>, caller: &HandOver) {
    let mut conversation = Conversation {
        stream,
        caller,
        sink: None,
        reader: FrameReader::new(MAX_REPLY, MAX_PAYLOAD),
        chunk: vec![0_u8; 64 << 10],
        waiting: None,
        pace: PollPace::default(),
    };
    let stop = conversation.run(&to_send);
    // Closed before anybody can hear of the end: a request made from then on is refused as not
    // sent, never taken for one that may have run.
    // It may hold a sink nobody took, whose captures are the caller's code.
    let _ = catch(|| drop(to_send));
    match stop {
        Stop::DriverLeft => {}
        Stop::Broken(why) => conversation.finish(Some(why)),
        // The reader's refusal ends the conversation, and `finish` names it.
        Stop::Unframed => conversation.finish(None),
        Stop::Unread(why) => {
            conversation.caller.send(Err(why));
        }
    }
    stream.shutdown();
}

/// What the connection's thread holds of the conversation.
struct Conversation<'a> {
    stream: &'a Io,
    caller: &'a HandOver,
    /// Who takes the events, when it is not the caller.
    sink: Option<EventSink>,
    reader: FrameReader,
    /// Where a read goes first.
    chunk: Vec<u8>,
    /// A whole frame the caller had no room for yet.
    waiting: Option<Frame>,
    pace: PollPace,
}

impl Conversation<'_> {
    /// Sends and takes in, until something stops it.
    fn run(&mut self, to_send: &mpsc::Receiver<ToSend>) -> Stop {
        loop {
            // Take what the driver handed over; its channel closing is the driver leaving.
            loop {
                match to_send.try_recv() {
                    Ok(handed) => {
                        if let Err(stop) = self.obey(handed) {
                            return stop;
                        }
                    }
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => return Stop::DriverLeft,
                }
            }
            match self.take_in() {
                Ok(TakenIn::Nothing) => {}
                Ok(TakenIn::Payload | TakenIn::Other) => {
                    self.pace.moved();
                    continue;
                }
                Err(stop) => return stop,
            }
            if self.pace.again() {
                continue;
            }
            match to_send.recv_timeout(IDLE) {
                Ok(handed) => {
                    if let Err(stop) = self.obey(handed) {
                        return stop;
                    }
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return Stop::DriverLeft,
            }
        }
    }

    fn obey(&mut self, handed: ToSend) -> std::result::Result<(), Stop> {
        match handed {
            ToSend::Line(line) => self.send(&line),
            ToSend::Sink(sink) => {
                self.sink = Some(sink);
                Ok(())
            }
        }
    }

    /// Write `line` whole ([`write_whole`]), taking in what the app sends where it has no room, and
    /// for [`LEAVING`] once the driver has left.
    fn send(&mut self, line: &[u8]) -> std::result::Result<(), Stop> {
        let stream = self.stream;
        let mut left_at: Option<Instant> = None;
        let take_in = || {
            if self.caller.state.left.load(Ordering::Acquire)
                && left_at.get_or_insert_with(Instant::now).elapsed() >= LEAVING
            {
                return Err(Stop::DriverLeft);
            }
            self.take_in()
        };
        match stream {
            Io::Local(stream) => write_whole(stream, line, WRITE_TIMEOUT, take_in),
            Io::Tcp(stream) => write_whole(stream, line, WRITE_TIMEOUT, take_in),
        }?;
        // The answer is on its way.
        self.pace.moved();
        Ok(())
    }

    /// Hand over what is whole, and read once more where the caller has room for what comes.
    fn take_in(&mut self) -> std::result::Result<TakenIn, Stop> {
        self.hand_over()?;
        if self.waiting.is_some() {
            return Ok(TakenIn::Nothing);
        }
        match self.stream.read(&mut self.chunk) {
            Ok(ReadOutcome::Bytes(count)) => self.reader.push(&self.chunk[..count]),
            Ok(ReadOutcome::Nothing) => return Ok(TakenIn::Nothing),
            Ok(ReadOutcome::End) => {
                return Err(Stop::Broken("the app closed the connection".to_owned()));
            }
            Err(error) => {
                return Err(Stop::Broken(format!(
                    "the connection to the app broke: {error}"
                )));
            }
        }
        self.hand_over()?;
        Ok(if self.reader.is_in_payload() {
            TakenIn::Payload
        } else {
            TakenIn::Other
        })
    }

    /// `frame`, unless it is an event for the sink, which has it now; or why no line after it can be
    /// trusted to the sink: one that is not the protocol's may have been an event.
    fn past_sink(&mut self, frame: Frame) -> std::result::Result<Option<Frame>, String> {
        let (Some(sink), Frame::Line(line)) = (&mut self.sink, &frame) else {
            return Ok(Some(frame));
        };
        let event = match serde_json::from_slice::<ServerLine<Value>>(line) {
            Ok(ServerLine::Event(event)) => event,
            Ok(_) => return Ok(Some(frame)),
            Err(error) => {
                return Err(format!(
                    "the app sent a line that is not one of the protocol's: {error}"
                ));
            }
        };
        // A driver that left waits for the event the sink holds, not for those behind it.
        if self.caller.state.left.load(Ordering::Acquire) {
            return Ok(None);
        }
        if catch(|| sink(event)).is_err() {
            self.caller.state.lost.fetch_add(1, Ordering::AcqRel);
        }
        Ok(None)
    }

    /// Hand over the whole frames, while the caller has room.
    fn hand_over(&mut self) -> std::result::Result<(), Stop> {
        loop {
            let frame = match self.waiting.take() {
                Some(frame) => frame,
                None => match self.reader.next_frame() {
                    Ok(Some(frame)) => match self.past_sink(frame) {
                        Ok(Some(frame)) => frame,
                        Ok(None) => continue,
                        Err(why) => return Err(Stop::Unread(why)),
                    },
                    Ok(None) => return Ok(()),
                    Err(_) => return Err(Stop::Unframed),
                },
            };
            match self.caller.offer(frame) {
                Ok(()) => {}
                Err(NotHandedOver::NoRoom(frame)) => {
                    self.waiting = Some(frame);
                    return Ok(());
                }
                Err(NotHandedOver::NoCaller) => return Err(Stop::DriverLeft),
            }
        }
    }

    /// The end of the conversation, for `why`, its first failure, or for the line too long that the
    /// reader refuses when `why` is `None`.
    ///
    /// Handed over in order, each as the caller makes room: the frame waiting for room, the complete
    /// ones the reader holds, and the complete ones among what the stream has ready, of which at most
    /// [`INCOMING_BYTES`] bytes are read, and one more to learn whether the app sent anything past
    /// them. Then why it ended, naming what was not handed over: a line too long and what follows
    /// it, an unfinished last line, or what the app sent past the bound when it sent any. A driver
    /// that leaves meanwhile takes what is left in its drop, so no hand-over waits for ever.
    fn finish(&mut self, why: Option<String>) {
        let mut residue = INCOMING_BYTES;
        let lost = loop {
            let frame = match self.waiting.take() {
                Some(frame) => frame,
                None => match self.reader.next_frame() {
                    Ok(Some(frame)) => match self.past_sink(frame) {
                        Ok(Some(frame)) => frame,
                        Ok(None) => continue,
                        Err(why) => {
                            break Some(format!("{why}, and nothing after it is handed over"));
                        }
                    },
                    Ok(None) => {
                        // Once the bound is spent, one byte more tells whether the app sent
                        // anything past it.
                        let room = residue.min(self.chunk.len()).max(1);
                        match self.stream.read(&mut self.chunk[..room]) {
                            Ok(ReadOutcome::Bytes(_)) if residue == 0 => {
                                break Some(format!(
                                    "the driver read {INCOMING_BYTES} bytes more, and what the \
                                     app sent after them is not handed over"
                                ));
                            }
                            Ok(ReadOutcome::Bytes(count)) => {
                                self.reader.push(&self.chunk[..count]);
                                residue -= count;
                                continue;
                            }
                            // Nothing ready, the end or a break: only an unfinished line is left.
                            Ok(ReadOutcome::Nothing | ReadOutcome::End) | Err(_) => {
                                break match self.reader.buffered() {
                                    0 => None,
                                    left => Some(format!(
                                        "an unfinished line of {left} bytes is not handed over"
                                    )),
                                };
                            }
                        }
                    }
                    Err(FramingError::LineTooLong { .. }) => {
                        break Some(format!(
                            "the app sent a line longer than {MAX_REPLY} bytes, which is not \
                             handed over, nor what follows it"
                        ));
                    }
                    Err(error) => {
                        break Some(format!("{error}, and nothing after it is handed over"));
                    }
                },
            };
            if !self.caller.send(Ok(frame)) {
                return;
            }
        };
        let why = match (why, lost) {
            (Some(why), Some(lost)) => format!("{why}; {lost}"),
            (Some(why), None) => why,
            (None, lost) => lost.unwrap_or_else(|| "the connection to the app closed".to_owned()),
        };
        let _ = self.caller.send(Err(why));
    }
}

/// A connection to the local endpoint at `address` (a pipe name on Windows, a socket's path or on
/// Linux `@name` elsewhere), which on Unix this process's own user has to serve.
///
/// A run that was killed leaves its session file. Once its directory is gone from the temporary
/// directory any user may make one of that name and listen there, to be told the token and answer
/// in the app's place. The kernel names the user whose process listens, so neither the directory
/// nor the socket has to be asked who made it. On Windows nothing asks (`docs/gaps.md`).
///
/// # Errors
///
/// Nothing listens there, or, as [`io::ErrorKind::PermissionDenied`], another user does.
fn connect_local(address: &str) -> io::Result<Stream> {
    let stream = Stream::connect(local_name(address)?)?;
    #[cfg(unix)]
    refuse_unless_served_by(&stream, rustix::process::geteuid().as_raw())?;
    Ok(stream)
}

/// Refuses `stream` unless a process of `user` listens at its other end.
#[cfg(unix)]
fn refuse_unless_served_by(stream: &Stream, user: u32) -> io::Result<()> {
    if stream.peer_creds()?.euid() == Some(user) {
        return Ok(());
    }
    Err(io::Error::new(
        io::ErrorKind::PermissionDenied,
        "another user listens there",
    ))
}

/// The name of the local endpoint at `address`, for the side that binds it and the side that
/// connects to it.
///
/// # Errors
///
/// `address` is no name of a local endpoint on this system.
pub fn local_name(address: &str) -> io::Result<interprocess::local_socket::Name<'_>> {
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
        #[cfg(target_os = "linux")]
        if let Some(name) = address.strip_prefix('@') {
            use interprocess::local_socket::ToNsName as _;
            use interprocess::os::unix::local_socket::AbstractNsUdSocket;
            return name.to_ns_name::<AbstractNsUdSocket>();
        }
        use interprocess::local_socket::{GenericFilePath, ToFsName as _};
        address.to_fs_name::<GenericFilePath>()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::Ordering;
    use std::sync::mpsc;
    use std::time::{Duration, Instant};

    use flui_protocol::testing::{PipeAnswer, ScriptedPipe};

    use super::{
        CallerState, Frame, HandOver, INCOMING_BYTES, INCOMING_ROOM, Incoming, NotHandedOver, Stop,
        TakenIn, WRITE_TIMEOUT, frame_len, write_whole,
    };

    /// How long the tests of a stalled write let it make no progress.
    const STALL: Duration = Duration::from_millis(250);

    /// Whether `stop` is a break whose reason holds `words`.
    fn says(stop: &Stop, words: &str) -> bool {
        matches!(stop, Stop::Broken(why) if why.contains(words))
    }

    /// A line goes whole across partial and interrupted writes and a write that found no room; a
    /// write of something that takes nothing, or that fails, ends it at once. Fails if a write
    /// that takes nothing is waited on, which would retry it without end.
    #[test]
    fn a_line_is_written_whole_or_ends_at_a_stream_that_takes_nothing() {
        let line = b"{\"id\":1}\n";
        let written = |answers: Vec<PipeAnswer>| {
            let pipe = ScriptedPipe::new([], answers);
            let outcome = write_whole(&pipe, line, WRITE_TIMEOUT, || Ok(TakenIn::Nothing));
            assert!(pipe.is_spent(), "every scripted write is made");
            outcome
        };
        assert_eq!(
            written(vec![
                PipeAnswer::Bytes(3),
                PipeAnswer::WouldBlock,
                PipeAnswer::Interrupted,
                PipeAnswer::Bytes(line.len()),
            ]),
            Ok(())
        );
        let took_nothing = written(vec![PipeAnswer::Bytes(3), PipeAnswer::Bytes(0)]);
        assert!(
            took_nothing
                .as_ref()
                .is_err_and(|stop| says(stop, "took nothing")),
            "{took_nothing:?}"
        );
        let failed = written(vec![PipeAnswer::Closed]);
        assert!(
            failed
                .as_ref()
                .is_err_and(|stop| says(stop, "could not write")),
            "{failed:?}"
        );
    }

    /// A stream that never has room is called broken once the stall limit passes, not before.
    /// Fails if a write that finds no room is waited on without end, or given up on early.
    #[test]
    fn a_write_that_never_finds_room_gives_up_after_the_stall_limit() {
        // More tries than the limit leaves time for: each one sleeps at least a millisecond.
        let pipe = ScriptedPipe::new([], [PipeAnswer::WouldBlock; 1000]);
        let started = Instant::now();
        let outcome = write_whole(&pipe, b"{\"id\":1}\n", STALL, || Ok(TakenIn::Nothing));
        assert!(
            started.elapsed() >= STALL,
            "gave up after {:?}",
            started.elapsed()
        );
        assert!(
            outcome
                .as_ref()
                .is_err_and(|stop| says(stop, "stopped reading")),
            "{outcome:?}"
        );
    }

    /// What the app sends may keep the thread for longer than the stall limit, in a sink that holds
    /// an event: the line is tried again after it, not given up on.
    #[test]
    fn a_long_look_at_what_came_is_followed_by_another_write() {
        let line = b"{\"id\":1}\n";
        let pipe = ScriptedPipe::new([], [PipeAnswer::WouldBlock, PipeAnswer::Bytes(line.len())]);
        let outcome = write_whole(&pipe, line, STALL, || {
            #[expect(
                clippy::disallowed_methods,
                reason = "ADR-0634: the test is about a caller that takes this long"
            )]
            std::thread::sleep(STALL * 2);
            Ok(TakenIn::Other)
        });
        assert_eq!(outcome, Ok(()));
    }

    /// A stream that takes a byte at a time, with no room between, is written to for longer
    /// than the stall limit and the line still goes whole. Fails if the span is measured from
    /// the first write rather than from the last progress.
    #[test]
    fn a_write_that_keeps_making_progress_outlasts_the_stall_limit() {
        // Each byte waits for one try that finds no room, which takes at least a millisecond,
        // so the line takes longer than the limit.
        let line = vec![b'x'; 300];
        let answers = line
            .iter()
            .flat_map(|_| [PipeAnswer::WouldBlock, PipeAnswer::Bytes(1)])
            .collect::<Vec<PipeAnswer>>();
        let pipe = ScriptedPipe::new([], answers);
        let started = Instant::now();
        let outcome = write_whole(&pipe, &line, STALL, || {
            #[expect(
                clippy::disallowed_methods,
                reason = "ADR-0634: the test is about a write that takes this long"
            )]
            std::thread::sleep(Duration::from_millis(1));
            Ok(TakenIn::Nothing)
        });
        assert!(
            started.elapsed() > STALL,
            "the write took only {:?}",
            started.elapsed()
        );
        assert_eq!(outcome, Ok(()));
        assert!(pipe.is_spent(), "every scripted write is made");
        assert_eq!(pipe.written(), line, "written whole");
    }

    /// An app that sends lines and takes nothing is given up on after the stall limit, as one that
    /// is silent is, and one in the middle of a payload is waited for until the payload is out.
    /// Fails if whatever comes counts as progress, when an app that reports each frame and reads
    /// no request holds the driver for as long as it lives.
    #[test]
    fn only_a_payload_on_its_way_excuses_an_app_that_takes_nothing() {
        let without_room = || ScriptedPipe::new([], vec![PipeAnswer::WouldBlock; 4000]);
        let started = Instant::now();
        let paced = |taken: TakenIn| {
            #[expect(
                clippy::disallowed_methods,
                reason = "ADR-0634: the test is about time that passes with nothing written"
            )]
            std::thread::sleep(Duration::from_millis(1));
            Ok(taken)
        };
        let outcome = write_whole(&without_room(), b"{\"id\":1}\n", STALL, || {
            paced(TakenIn::Other)
        });
        assert!(started.elapsed() >= STALL);
        assert!(
            outcome
                .as_ref()
                .is_err_and(|stop| says(stop, "stopped reading")),
            "{outcome:?}"
        );
        let started = Instant::now();
        let outcome = write_whole(&without_room(), b"{\"id\":1}\n", STALL, || {
            if started.elapsed() < 2 * STALL {
                paced(TakenIn::Payload)
            } else {
                Err(Stop::DriverLeft)
            }
        });
        assert_eq!(outcome, Err(Stop::DriverLeft), "still writing at the end");
    }

    /// What waits for the caller is bounded by its bytes: one frame past them is handed back
    /// until the caller has taken another, and a frame that is longer than all of them goes where
    /// nothing waits, or it never would.
    #[test]
    fn what_waits_for_the_caller_is_bounded_by_its_bytes() {
        let (frames, incoming) = mpsc::sync_channel::<Incoming>(INCOMING_ROOM);
        let state = Arc::new(CallerState::default());
        let caller = HandOver {
            frames,
            state: Arc::clone(&state),
        };
        let line = |len: usize| Frame::Line(vec![b'x'; len]);
        let take = || {
            let taken = incoming.try_recv().expect("a frame waits");
            let len = taken.as_ref().map_or(0, frame_len);
            state.unread.fetch_sub(len, Ordering::AcqRel);
        };
        assert!(caller.offer(line(INCOMING_BYTES + 1)).is_ok(), "alone");
        assert!(matches!(
            caller.offer(line(1)),
            Err(NotHandedOver::NoRoom(_))
        ));
        take();
        assert!(caller.offer(line(INCOMING_BYTES - 1)).is_ok());
        assert!(caller.offer(line(1)).is_ok(), "up to the bound");
        assert!(matches!(
            caller.offer(line(1)),
            Err(NotHandedOver::NoRoom(Frame::Line(back))) if back == b"x"
        ));
        take();
        assert!(caller.offer(line(1)).is_ok(), "a taken frame makes room");
        drop(incoming);
        assert!(matches!(
            caller.offer(line(1)),
            Err(NotHandedOver::NoCaller)
        ));
    }

    /// An endpoint is told the token only where a process of the driver's own user listens.
    #[cfg(unix)]
    #[test]
    fn an_endpoint_another_user_serves_is_refused() {
        let dir = tempfile::tempdir().expect("a directory");
        let path = dir.path().join("agent.sock");
        let _app = std::os::unix::net::UnixListener::bind(&path).expect("bind");
        let address = path.to_str().expect("a UTF-8 path");
        let stream = super::connect_local(address).expect("this user's own process listens");
        let another = rustix::process::geteuid().as_raw() + 1;
        let refused = super::refuse_unless_served_by(&stream, another)
            .expect_err("a listener of another user than the one that asks");
        assert_eq!(refused.kind(), std::io::ErrorKind::PermissionDenied);
    }

    /// The connection's thread over a real socket, against an app played by the test.
    #[cfg(target_os = "linux")]
    mod thread {
        use std::io::{Read as _, Write as _};
        use std::os::unix::net::{UnixListener, UnixStream};
        use std::sync::atomic::Ordering;
        use std::sync::{Arc, mpsc};
        use std::thread::JoinHandle;
        use std::time::{Duration, Instant};

        use flui_protocol::framing::{BlobId, Frame};

        use super::super::{
            CallerState, Endpoint, HandOver, INCOMING_ROOM, Incoming, Io, ToSend, WRITE_TIMEOUT,
            converse,
        };

        /// What the thread is given and gives.
        struct Driver {
            lines: mpsc::Sender<ToSend>,
            frames: mpsc::Receiver<Incoming>,
            state: Arc<CallerState>,
            thread: JoinHandle<()>,
        }

        /// The connection's thread, connected to the app's end of a socket.
        fn connected() -> (Driver, UnixStream) {
            let dir = tempfile::tempdir().expect("a directory");
            let path = dir.path().join("agent.sock");
            let listener = UnixListener::bind(&path).expect("bind");
            let address = path.to_str().expect("a UTF-8 path").to_owned();
            let stream = Io::open(&Endpoint::Local(address)).expect("connect");
            let (app, _) = listener.accept().expect("accept");
            let (lines, to_send) = mpsc::channel();
            let (frames, incoming) = mpsc::sync_channel(INCOMING_ROOM);
            let state = Arc::new(CallerState::default());
            let caller = HandOver {
                frames,
                state: Arc::clone(&state),
            };
            let thread = std::thread::spawn(move || converse(&stream, to_send, &caller));
            let driver = Driver {
                lines,
                frames: incoming,
                state,
                thread,
            };
            (driver, app)
        }

        /// A payload crosses a socket of a small buffer as fast as it is written: the thread reads
        /// on while a frame is on its way. Fails if it waits after each part of one, which here
        /// takes over seven seconds: a buffer of the least a Linux socket has, for each
        /// [`IDLE`](super::super::IDLE).
        #[test]
        fn a_payload_is_read_as_fast_as_it_comes() {
            const PAYLOAD: usize = 16 << 20;
            let (driver, mut app) = connected();
            rustix::net::sockopt::set_socket_send_buffer_size(&app, 1).expect("a small buffer");
            let payload = Frame::Payload {
                id: BlobId::new(1),
                bytes: vec![7; PAYLOAD],
            };
            let sent = payload.clone();
            let app = std::thread::spawn(move || {
                for run in sent.into_runs() {
                    app.write_all(&run).expect("the driver reads");
                }
                app
            });
            let came = driver.frames.recv_timeout(Duration::from_secs(4));
            assert!(
                came.is_ok_and(|frame| frame == Ok(payload)),
                "the payload did not come in time"
            );
            drop(driver.lines);
            driver.thread.join().expect("the thread ends");
            drop(app.join().expect("the app"));
        }

        /// A driver that leaves while it writes to an app that reads nothing, and keeps sending, is
        /// let go: long before the write would be given up on. Fails if the thread learns of it
        /// only between two lines.
        #[test]
        fn a_driver_leaves_in_the_middle_of_a_write() {
            let (driver, mut app) = connected();
            let mut request = vec![b'x'; 4 << 20];
            request.push(b'\n');
            driver
                .lines
                .send(ToSend::Line(request))
                .expect("the thread serves");
            // The write has begun, and the rest of it has no room.
            app.read_exact(&mut [0]).expect("the request begins");
            let events = app.try_clone().expect("clone");
            let sending = std::thread::spawn(move || {
                let mut events = events;
                while events.write_all(b"{\"event\":{}}\n").is_ok() {
                    #[expect(
                        clippy::disallowed_methods,
                        reason = "ADR-0634: the pace of the app that this thread stands in for"
                    )]
                    std::thread::sleep(Duration::from_millis(1));
                }
            });
            let left = Instant::now();
            driver.state.left.store(true, Ordering::Release);
            drop(driver.lines);
            while !driver.thread.is_finished() {
                let _ = driver.frames.recv_timeout(Duration::from_millis(2));
                assert!(left.elapsed() < WRITE_TIMEOUT / 2, "the write went on");
            }
            driver.thread.join().expect("the thread ends");
            sending.join().expect("the app sees the driver leave");
        }
    }
}
