//! A browser's messages, as JSON over its WebSocket or its pipes. Both dialects answer a request
//! with the message that carries its `id`; every message without one is an event, kept in order
//! until it is read, including those that arrive while a request waits for its answer.

use std::collections::VecDeque;
use std::io;
use std::net::{IpAddr, SocketAddr, TcpStream, ToSocketAddrs as _};
#[cfg(unix)]
use std::process::{ChildStdin, ChildStdout};
use std::time::{Duration, Instant};

use flui_protocol::framing::MAX_PAYLOAD;
use serde_json::{Map, Value};
use tungstenite::protocol::WebSocketConfig;
use tungstenite::{Message, Utf8Bytes, WebSocket};

#[cfg(unix)]
use super::pipe::Pipe;
use super::relay::MAX_CLIENTS;
use super::{Late, LinkError};

/// The longest message read from the browser: the base64 of a payload of the protocol's longest,
/// four characters for three bytes, and its envelope.
const MAX_MESSAGE: usize = 96 << 20;
const _: () = assert!(MAX_MESSAGE as u64 > MAX_PAYLOAD / 3 * 4 + (1 << 20));

/// How long the browser has to read a command from its pipe, which it does on a thread of its own.
#[cfg(unix)]
const PIPE_WRITE: Duration = Duration::from_secs(10);

/// The most events kept while a request waits for its answer.
const MAX_EVENTS: usize = 4096;

/// The most bytes of them: a payload of the protocol's longest for each client the relay carries. One
/// past it ends the link for all of them, so it is no less than what they may all have asked for.
const MAX_EVENT_BYTES: usize = MAX_CLIENTS * MAX_MESSAGE;

/// The most answers kept that no request waits for any more; past it the oldest goes.
const MAX_LATE: usize = 64;

/// The events that arrived while a request waited for its answer, oldest first, each with how
/// many bytes its message was: at most [`MAX_EVENTS`] of them and [`MAX_EVENT_BYTES`].
#[derive(Default)]
struct Events {
    kept: VecDeque<(Value, usize)>,
    bytes: usize,
}

impl Events {
    /// Keeps `event`, read from a message of `len` bytes.
    ///
    /// # Errors
    ///
    /// [`LinkError::Gone`] for one past a bound: a page that reports faster than the relay reads
    /// is no agent's page.
    fn keep(&mut self, event: Value, len: usize) -> Result<(), LinkError> {
        if self.kept.len() >= MAX_EVENTS || self.bytes.saturating_add(len) > MAX_EVENT_BYTES {
            return Err(LinkError::Gone(format!(
                "the page reported more than {MAX_EVENTS} times or {MAX_EVENT_BYTES} bytes during \
                 one command"
            )));
        }
        self.bytes += len;
        self.kept.push_back((event, len));
        Ok(())
    }

    /// Takes the oldest.
    fn take(&mut self) -> Option<Value> {
        let (event, len) = self.kept.pop_front()?;
        self.bytes -= len;
        Some(event)
    }
}

/// What carries the messages to a browser on this host and back.
enum Wire {
    /// The WebSocket the browser opened on the loopback.
    WebSocket(Box<WebSocket<TcpStream>>),
    /// The pipes the browser was started with.
    #[cfg(unix)]
    Pipe(Pipe),
}

/// The messages of one browser on this host.
pub(super) struct Socket {
    wire: Wire,
    events: Events,
    /// What answers that came after their request gave up waiting hold in the page, oldest
    /// first, at most [`MAX_LATE`]: the link's to release ([`Socket::take_late`]).
    late: VecDeque<Late>,
    /// Where an answer names the page object it holds, once the dialect is known
    /// ([`Socket::hold_late_at`]): an answer that holds nothing is not kept.
    held: Option<&'static str>,
    /// The ID of the next request; never reused.
    next_id: u64,
}

impl Socket {
    /// Connects to the browser's WebSocket at `url` (`ws://127.0.0.1:9222/…`), which must be on
    /// a loopback address.
    pub(super) fn connect(url: &str, timeout: Duration) -> Result<Self, LinkError> {
        let address = loopback_address(url)?;
        let stream = TcpStream::connect_timeout(&address, timeout).map_err(broken)?;
        stream.set_nodelay(true).map_err(broken)?;
        stream.set_read_timeout(Some(timeout)).map_err(broken)?;
        stream.set_write_timeout(Some(timeout)).map_err(broken)?;
        let config = WebSocketConfig::default()
            .max_message_size(Some(MAX_MESSAGE))
            .max_frame_size(Some(MAX_MESSAGE));
        let (ws, _) = tungstenite::client::client_with_config(url, stream, Some(config))
            .map_err(|error| LinkError::Gone(format!("the WebSocket handshake failed: {error}")))?;
        Ok(Self::over(Wire::WebSocket(Box::new(ws))))
    }

    /// Takes the pipes of a browser started with `--remote-debugging-pipe`: it reads its commands
    /// from `commands` and writes its messages to `messages`.
    #[cfg(unix)]
    pub(super) fn piped(commands: ChildStdin, messages: ChildStdout) -> Result<Self, LinkError> {
        let pipe = Pipe::try_new(commands, messages, MAX_MESSAGE).map_err(broken)?;
        Ok(Self::over(Wire::Pipe(pipe)))
    }

    fn over(wire: Wire) -> Self {
        Self {
            wire,
            events: Events::default(),
            late: VecDeque::new(),
            held: None,
            next_id: 1,
        }
    }

    /// Sends `message` with a fresh `id` and waits no later than `deadline` for the message
    /// that answers it. A late answer to an earlier request is kept aside
    /// ([`Socket::take_late`]), and an event is kept for [`Socket::next_event`] where `heeds` has a
    /// use for it.
    pub(super) fn request(
        &mut self,
        mut message: Map<String, Value>,
        deadline: Instant,
        heeds: &mut dyn FnMut(&Value) -> bool,
    ) -> Result<Value, LinkError> {
        let id = self.next_id;
        self.next_id = id
            .checked_add(1)
            .ok_or_else(|| LinkError::Gone("the link ran out of request IDs".into()))?;
        message.insert("id".into(), Value::from(id));
        self.send(&Value::Object(message))?;
        loop {
            let Some((message, len)) = self.read(deadline)? else {
                return Err(LinkError::Timeout);
            };
            match message.get("id") {
                Some(answered) if answered.as_u64() == Some(id) => return Ok(message),
                Some(_) => self.keep_late(message),
                None if heeds(&message) => {
                    self.events.keep(message, len)?;
                }
                None => {}
            }
        }
    }

    /// The next event `heeds` has a use for, waiting no later than `deadline`; `None` once it has
    /// passed. An event kept while a request waited was asked about when it arrived.
    pub(super) fn next_event(
        &mut self,
        deadline: Instant,
        heeds: &mut dyn FnMut(&Value) -> bool,
    ) -> Result<Option<Value>, LinkError> {
        if let Some(event) = self.events.take() {
            return Ok(Some(event));
        }
        loop {
            match self.read(deadline)? {
                None => return Ok(None),
                Some((message, _)) if message.get("id").is_none() => {
                    if heeds(&message) {
                        return Ok(Some(message));
                    }
                }
                // An answer no request waits for any more.
                Some((message, _)) => self.keep_late(message),
            }
        }
    }

    /// What the answers that came after their request gave up waiting hold, oldest first; the
    /// link hands back what it did not release ([`Socket::keep_unreleased`]).
    pub(super) fn take_late(&mut self) -> VecDeque<Late> {
        std::mem::take(&mut self.late)
    }

    /// Keeps `unreleased` ahead of the answers kept since [`Socket::take_late`], within the
    /// bound.
    pub(super) fn keep_unreleased(&mut self, unreleased: VecDeque<Late>) {
        let kept = std::mem::take(&mut self.late);
        self.late = ahead_of(unreleased, kept);
    }

    /// Keeps from now on what late answers hold at `field` of their value (`objectId`,
    /// `handle`): until it is called, a late answer is dropped, as nothing it could hold is the
    /// link's yet.
    pub(super) fn hold_late_at(&mut self, field: &'static str) {
        self.held = Some(field);
    }

    /// Keeps what `answer` holds in the page, if it holds anything: an answer that holds nothing
    /// (the answer to a release that timed out, among others) never pushes out one that does.
    fn keep_late(&mut self, answer: Value) {
        if let Some(field) = self.held {
            for late in Late::all(&answer, field) {
                keep_within_bound(&mut self.late, late);
            }
        }
    }

    fn send(&mut self, message: &Value) -> Result<(), LinkError> {
        let message = message.to_string();
        match &mut self.wire {
            Wire::WebSocket(ws) => ws.send(Message::text(message)).map_err(broken),
            #[cfg(unix)]
            Wire::Pipe(pipe) => pipe
                .send(&message, Instant::now() + PIPE_WRITE)
                .map_err(broken),
        }
    }

    /// The next message with its length in bytes, or `None` once `deadline` has passed. One that is
    /// no JSON is passed over ([`message`]).
    fn read(&mut self, deadline: Instant) -> Result<Option<(Value, usize)>, LinkError> {
        loop {
            let (message, len) = match &mut self.wire {
                Wire::WebSocket(ws) => {
                    let Some(text) = read_text(ws, deadline)? else {
                        return Ok(None);
                    };
                    (flui_driver::browser::parse(text.as_bytes()), text.len())
                }
                #[cfg(unix)]
                Wire::Pipe(pipe) => {
                    let next = pipe.next(deadline).map_err(|error| match error.kind() {
                        io::ErrorKind::UnexpectedEof => {
                            LinkError::Gone("the browser closed its pipe".into())
                        }
                        _ => broken(error),
                    })?;
                    let Some(bytes) = next else {
                        return Ok(None);
                    };
                    (flui_driver::browser::parse(bytes), bytes.len())
                }
            };
            if let Some(message) = message {
                return Ok(Some((message, len)));
            }
        }
    }
}

/// The next text message of `ws`, or `None` once `deadline` has passed.
fn read_text(
    ws: &mut WebSocket<TcpStream>,
    deadline: Instant,
) -> Result<Option<Utf8Bytes>, LinkError> {
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Ok(None);
        }
        ws.get_ref().set_read_timeout(Some(left)).map_err(broken)?;
        match ws.read() {
            Ok(Message::Text(text)) => return Ok(Some(text)),
            Ok(Message::Close(_)) => {
                return Err(LinkError::Gone("the browser closed its WebSocket".into()));
            }
            // Pings are answered as the socket reads; nothing else carries a message.
            Ok(_) => {}
            Err(tungstenite::Error::Io(error))
                if matches!(
                    error.kind(),
                    io::ErrorKind::WouldBlock
                        | io::ErrorKind::TimedOut
                        | io::ErrorKind::Interrupted
                ) => {}
            Err(error) => return Err(broken(error)),
        }
    }
}

/// Keeps `answer` after `late`, the oldest going past [`MAX_LATE`].
fn keep_within_bound<T>(late: &mut VecDeque<T>, answer: T) {
    if late.len() >= MAX_LATE {
        late.pop_front();
    }
    late.push_back(answer);
}

/// `unreleased` ahead of `kept`, the oldest going past [`MAX_LATE`].
fn ahead_of<T>(mut unreleased: VecDeque<T>, mut kept: VecDeque<T>) -> VecDeque<T> {
    unreleased.append(&mut kept);
    while unreleased.len() > MAX_LATE {
        unreleased.pop_front();
    }
    unreleased
}

/// The loopback address `url` names; an error for any other host.
fn loopback_address(url: &str) -> Result<SocketAddr, LinkError> {
    let refused = || {
        LinkError::Gone(format!(
            "`{url}` is not a WebSocket on this host's loopback"
        ))
    };
    let rest = url.strip_prefix("ws://").ok_or_else(refused)?;
    let authority = rest.split('/').next().unwrap_or(rest);
    let host = if let Some(after_open) = authority.strip_prefix('[') {
        let (inside, tail) = after_open.split_once(']').ok_or_else(refused)?;
        if !tail.is_empty() && !tail.starts_with(':') {
            return Err(refused());
        }
        inside
    } else {
        authority
            .rsplit_once(':')
            .map_or(authority, |(host, _)| host)
    };
    if host != "localhost" && !host.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback()) {
        return Err(refused());
    }
    authority
        .to_socket_addrs()
        .map_err(|_| refused())?
        .find(|address| address.ip().is_loopback())
        .ok_or_else(refused)
}

fn broken(error: impl std::fmt::Display) -> LinkError {
    LinkError::Gone(error.to_string())
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;
    use std::net::TcpListener;
    use std::sync::mpsc;
    use std::thread::JoinHandle;
    use std::time::{Duration, Instant};

    use serde_json::{Map, Value, json};
    use tungstenite::{Message, WebSocket};

    use super::super::Remote;
    use super::{
        Events, LinkError, MAX_EVENT_BYTES, MAX_EVENTS, MAX_LATE, Socket, ahead_of,
        keep_within_bound, loopback_address,
    };

    /// How long the link waits for what the browser's side sends at once.
    const WAIT: Duration = Duration::from_secs(10);

    /// A browser's WebSocket on the loopback, driven by `browser` on its own thread.
    fn browser(
        browser: impl FnOnce(WebSocket<std::net::TcpStream>) + Send + 'static,
    ) -> (String, JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").expect("a loopback listener");
        let url = format!("ws://{}/", listener.local_addr().expect("an address"));
        let thread = std::thread::spawn(move || {
            let (stream, _) = listener.accept().expect("the link connects");
            browser(tungstenite::accept(stream).expect("the handshake"));
        });
        (url, thread)
    }

    /// The `id` of the next request the browser's side reads.
    fn read_id(ws: &mut WebSocket<std::net::TcpStream>) -> Value {
        let request = ws.read().expect("a request");
        serde_json::from_str::<Value>(&request.into_text().expect("text")).expect("JSON")["id"]
            .clone()
    }

    fn holding(id: &Value, object: &str) -> Message {
        Message::text(
            json!({ "id": id, "result": { "result": { "objectId": object } } }).to_string(),
        )
    }

    fn call() -> Map<String, Value> {
        let mut message = Map::new();
        message.insert("method".into(), Value::from("call"));
        message
    }

    /// What a page reports during one command is bounded by its bytes as by its count, and an
    /// event taken makes room for the next. Fails if either bound is lost, or a taken event still
    /// counts.
    #[test]
    fn what_a_page_reports_during_a_command_is_bounded() {
        let mut events = Events::default();
        events.keep(json!(1), MAX_EVENT_BYTES - 1).expect("room");
        assert!(matches!(events.keep(json!(2), 2), Err(LinkError::Gone(_))));
        assert_eq!(events.take(), Some(json!(1)));
        events.keep(json!(3), 2).expect("the first was taken");
        assert_eq!(events.take(), Some(json!(3)));
        for _ in 0..MAX_EVENTS {
            events.keep(json!(4), 0).expect("room");
        }
        assert!(matches!(events.keep(json!(5), 0), Err(LinkError::Gone(_))));
    }

    /// An answer that comes after its request gave up, while the link waits for an event, is
    /// kept for the link, apart from the events. Fails if it is dropped: what it holds in the
    /// page would stay held for the life of the document.
    #[test]
    fn a_late_answer_read_while_waiting_for_an_event_is_kept() {
        let (gave_up, given_up) = mpsc::channel::<()>();
        let (url, thread) = browser(move |mut ws| {
            let id = read_id(&mut ws);
            given_up.recv().expect("the request gave up");
            ws.send(holding(&id, "late")).expect("the answer goes");
            ws.send(Message::text(json!({ "method": "after" }).to_string()))
                .expect("the event goes");
            let _ = ws.read();
        });
        let mut socket = Socket::connect(&url, WAIT).expect("the socket");
        socket.hold_late_at("objectId");
        let asked = socket.request(
            call(),
            Instant::now() + Duration::from_millis(50),
            &mut |_| true,
        );
        assert_eq!(asked.map(drop), Err(LinkError::Timeout));
        gave_up.send(()).expect("the browser's side waits");
        let event = socket
            .next_event(Instant::now() + WAIT, &mut |_| true)
            .expect("the link reads")
            .expect("the event");
        assert_eq!(event["method"], "after");
        let late = socket.take_late();
        assert_eq!(late.len(), 1);
        assert_eq!(late[0].remote, Remote("late".to_owned()));
        drop(socket);
        thread.join().expect("the browser's side");
    }

    /// An answer that comes after its request gave up, while the link waits for the answer to
    /// another request, is kept for the link. Fails if it is passed over: what it holds in the
    /// page would stay held for the life of the document.
    #[test]
    fn a_late_answer_read_while_waiting_for_another_is_kept() {
        let (url, thread) = browser(|mut ws| {
            let first = read_id(&mut ws);
            // The second request comes once the first gave up.
            let second = read_id(&mut ws);
            ws.send(holding(&first, "late"))
                .expect("the late answer goes");
            ws.send(holding(&second, "answer"))
                .expect("the answer goes");
            let _ = ws.read();
        });
        let mut socket = Socket::connect(&url, WAIT).expect("the socket");
        socket.hold_late_at("objectId");
        let asked = socket.request(
            call(),
            Instant::now() + Duration::from_millis(50),
            &mut |_| true,
        );
        assert_eq!(asked.map(drop), Err(LinkError::Timeout));
        let answered = socket
            .request(call(), Instant::now() + WAIT, &mut |_| true)
            .expect("the second is answered");
        assert_eq!(answered["result"]["result"]["objectId"], "answer");
        let late = socket.take_late();
        assert_eq!(late.len(), 1);
        assert_eq!(late[0].remote, Remote("late".to_owned()));
        drop(socket);
        thread.join().expect("the browser's side");
    }

    /// A late answer that holds nothing in the page is not kept: the answers to releases that
    /// timed out never push out answers that hold an object no release has been tried for.
    /// Fails if every late answer counts against [`MAX_LATE`].
    #[test]
    fn a_late_answer_that_holds_nothing_is_not_kept() {
        let (url, thread) = browser(|mut ws| {
            let ids = (0..=MAX_LATE)
                .map(|_| read_id(&mut ws))
                .collect::<Vec<Value>>();
            let (held, released) = ids.split_first().expect("a first request");
            ws.send(holding(held, "held")).expect("the answer goes");
            for id in released {
                ws.send(Message::text(json!({ "id": id, "result": {} }).to_string()))
                    .expect("the answer goes");
            }
            ws.send(Message::text(json!({ "method": "after" }).to_string()))
                .expect("the event goes");
            let _ = ws.read();
        });
        let mut socket = Socket::connect(&url, WAIT).expect("the socket");
        socket.hold_late_at("objectId");
        for _ in 0..=MAX_LATE {
            let asked = socket.request(call(), Instant::now(), &mut |_| true);
            assert_eq!(asked.map(drop), Err(LinkError::Timeout));
        }
        let event = socket
            .next_event(Instant::now() + WAIT, &mut |_| true)
            .expect("the link reads")
            .expect("the event");
        assert_eq!(event["method"], "after");
        let late = socket.take_late();
        assert_eq!(
            late.iter()
                .map(|held| &held.remote)
                .collect::<Vec<&Remote>>(),
            [&Remote("held".to_owned())]
        );
        drop(socket);
        thread.join().expect("the browser's side");
    }

    /// At most [`MAX_LATE`] late answers are kept, the oldest going first, and what the link did
    /// not release goes back ahead of what came since, within the same bound. Fails if the
    /// answers kept grow without bound, or the newest are the ones dropped.
    #[test]
    fn the_late_answers_kept_are_bounded() {
        let answer = |n: usize| json!({ "n": n });
        let mut late = VecDeque::new();
        for n in 0..=MAX_LATE {
            keep_within_bound(&mut late, answer(n));
        }
        assert_eq!(late.len(), MAX_LATE);
        assert_eq!(late.front(), Some(&answer(1)), "the oldest went");
        assert_eq!(late.back(), Some(&answer(MAX_LATE)));

        let unreleased = (0..2).map(answer).collect::<VecDeque<Value>>();
        let kept = (2..=MAX_LATE).map(answer).collect::<VecDeque<Value>>();
        let merged = ahead_of(unreleased, kept);
        assert_eq!(merged.len(), MAX_LATE);
        assert_eq!(merged.front(), Some(&answer(1)), "the oldest went");
        assert_eq!(merged.back(), Some(&answer(MAX_LATE)), "the newest stayed");
    }

    #[test]
    fn a_browser_socket_is_reached_on_the_loopback_alone() {
        for (url, loopback) in [
            ("ws://127.0.0.1:9222/devtools/browser/abc", true),
            ("ws://localhost:9222/session", true),
            ("ws://[::1]:9222/session", true),
            ("ws://[::1]evil:9222/session", false),
            ("ws://10.0.0.2:9222/session", false),
            ("ws://example.com:9222/session", false),
            ("wss://127.0.0.1:9222/session", false),
            ("http://127.0.0.1:9222/", false),
        ] {
            assert_eq!(loopback_address(url).is_ok(), loopback, "{url}");
        }
    }
}
