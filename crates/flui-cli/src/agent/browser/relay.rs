//! The session's local endpoint, served by this command for an app in a page: each connection
//! a client (`flui mcp`) makes is carried, line for line, to a connection of the page's export.
//!
//! One thread does all of it, polling: the listener and every client are nonblocking, and the
//! wait for the tab's next event is the pause between turns ([`TICK`]). A client's lines wait
//! in order until its page connection is open: the export appears only once the app's module
//! has started, and again after each reload. A reload ends every page connection, so the relay
//! closes their clients, which connect again; a client whose connection the page had ended
//! first is written what the page sent it before it is closed.
//!
//! What the relay holds of each connection in the page, and what letting its client go must do
//! there, is one value, the client's [`Page`]: every transition is a change of it, and
//! [`Turns::leave`] reads it alone. What letting go owes the page (a close, a release) waits in
//! a queue that no client waits on ([`Upkeep`]), and what the relay owes the page for connect
//! calls it did not answer in time is kept apart ([`Abandons`]): both are owed to the page
//! rather than to a client, and each turn ends with one short wait for both.

mod abandons;
mod upkeep;

use std::collections::{BTreeMap, VecDeque};
use std::io::{self, Read as _};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use flui_protocol::endpoint::{PollPace, PolledStream};
use flui_protocol::framing::{Frame, LineReader, MAX_LINE, MAX_PAYLOAD};
use interprocess::local_socket::traits::Listener as _;
use interprocess::local_socket::{Listener, Stream};

#[cfg(test)]
pub(super) use self::abandons::ABANDON_TRIES;
use self::abandons::Abandons;
use self::upkeep::Upkeep;
use super::super::listener::{bind, polled};
use super::super::unwritten::Unwritten;
use super::{
    ABANDON_FUNCTION, BrowserLink, COMMAND_TIMEOUT, HOUSEKEEPING_TIMEOUT, LinkError, LinkEvent,
    PageOrigin, Remote, SEND_FUNCTION, connect_function, read_report,
};

/// The longest pause between two turns of the relay, and the longest one client is read or written
/// in its turn.
const TICK: Duration = Duration::from_millis(10);

/// How often a client waiting for the page's export tries it again.
const CONNECT_RETRY: Duration = Duration::from_millis(100);

/// How long a client waits for the page's export before it is closed.
const CONNECT_WAIT: Duration = Duration::from_secs(30);

/// The most clients the relay holds at once; one past them is closed as it connects.
pub(super) const MAX_CLIENTS: usize = 8;

/// Maximum `accept` attempts in a single turn so a reconnect storm cannot starve active turns.
const MAX_ACCEPTS_PER_TURN: usize = MAX_CLIENTS * 2;

/// The most lines a client sends before its page connection is open.
const MAX_QUEUED: usize = 16;

/// The most bytes kept for a client that does not read: one that falls further behind is
/// closed at once, its page connection with it. Two payloads of the longest fit with the lines
/// around them: one a client gave up waiting for, and the one it asked for again.
pub(super) const MAX_UNWRITTEN: usize = (2 * 64 + 16) << 20;
const _: () = assert!(MAX_UNWRITTEN as u64 > 2 * MAX_PAYLOAD + (8 << 20));

/// The pause after the first unanswered try of an abandon; it doubles with each try after.
const ABANDON_BACKOFF: Duration = Duration::from_millis(100);

/// The relay's thread: dropping the handle stops it, ending every connection.
pub(crate) struct Relay {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Relay {
    /// Serves `endpoint`, carrying each connection to the export named `export` of the app served
    /// at `origin`, in the tab `link` drives.
    ///
    /// # Errors
    ///
    /// The endpoint could not be bound, or the thread not started.
    pub(crate) fn start(
        link: Box<dyn BrowserLink>,
        endpoint: &str,
        export: String,
        origin: &PageOrigin,
    ) -> io::Result<Self> {
        Self::serve(link, endpoint, export, origin, ABANDON_BACKOFF)
    }

    /// [`Self::start`], pausing `abandon_backoff` before the second try of an unanswered
    /// abandon.
    pub(super) fn serve(
        link: Box<dyn BrowserLink>,
        endpoint: &str,
        export: String,
        origin: &PageOrigin,
        abandon_backoff: Duration,
    ) -> io::Result<Self> {
        let listener = bind(endpoint)?;
        let connect = connect_function(origin);
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = Arc::clone(&stop);
        let thread = thread::Builder::new()
            .name("flui-agent-relay".into())
            .spawn(move || {
                let mut relay = Turns {
                    link,
                    export,
                    connect,
                    clients: BTreeMap::new(),
                    next_id: 0,
                    drains: 0,
                    abandons: Abandons::new(abandon_backoff),
                    upkeep: Upkeep::default(),
                };
                if let Err(error) = relay.run(&listener, &stopped) {
                    let _ = crate::ui::warning(format!("the agent's page link ended: {error}"));
                }
                relay.end();
            })?;
        Ok(Self {
            stop,
            thread: Some(thread),
        })
    }

    /// Whether the relay still serves: it ends when the browser or its tab goes.
    pub(crate) fn is_serving(&self) -> bool {
        self.thread
            .as_ref()
            .is_some_and(|thread| !thread.is_finished())
    }
}

impl Drop for Relay {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// The relay's state, owned by its thread.
struct Turns {
    link: Box<dyn BrowserLink>,
    export: String,
    /// [`connect_function`], made once.
    connect: String,
    clients: BTreeMap<u64, Client>,
    next_id: u64,
    /// How many times the tab's events were delivered: the drain a refused connection waits
    /// one past ([`Connection::Refused`]).
    drains: u64,
    abandons: Abandons,
    /// The closes and releases owed for the page connections the relay let go of.
    upkeep: Upkeep,
}

/// One client's connection and the page connection it is carried to.
struct Client {
    stream: PolledStream<Stream>,
    reader: LineReader,
    /// What is still to be written to the client.
    unwritten: Unwritten,
    /// Lines read before the page connection opened.
    queued: VecDeque<String>,
    page: Page,
}

/// Where a client's page connection is: what the relay holds of it in the page, and so what
/// letting the client go does there ([`Turns::leave`]).
enum Page {
    /// The page defines no export yet; tried again at `retry`. Nothing is in the page.
    Waiting { since: Instant, retry: Instant },
    /// A connection the page made, held by `remote` until it is released.
    Connected { remote: Remote, state: Connection },
}

/// What a connection the page made is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Connection {
    /// Open, as the page keeps it. Letting go closes it in the page.
    Open,
    /// The page threw at a line sent on it during the turn before the drain numbered `drain`.
    /// Either the page ended the connection, and its end and the lines before it reached the
    /// link before the throw did, so that drain delivers them and the connection becomes
    /// [`Connection::Ended`]; or the connection broke, and the turn after that drain closes it in
    /// the page and writes the client what it is owed, as for an ended one. Letting go closes it
    /// in the page, which does nothing to a connection the page ended.
    Refused { drain: u64 },
    /// Nothing is left open in the page: the page ended the connection, or the relay closed it
    /// after a refusal. The client is written what it was sent, a reload notwithstanding, since
    /// those bytes are the relay's already. Letting go never closes it again.
    Ended,
}

/// What a client's turn decided.
enum Outcome {
    Keep,
    /// The client goes, and its connection in the page as its [`Page`] says.
    Leave,
}

impl Turns {
    /// Snapshots active client IDs on the stack without heap allocation.
    fn snapshot_ids(&self, mut keep: impl FnMut(&Client) -> bool) -> ([u64; MAX_CLIENTS], usize) {
        let mut ids = [0_u64; MAX_CLIENTS];
        let mut len = 0;
        for (&id, client) in &self.clients {
            if len < MAX_CLIENTS && keep(client) {
                ids[len] = id;
                len += 1;
            }
        }
        (ids, len)
    }

    fn run(&mut self, listener: &Listener, stop: &AtomicBool) -> Result<(), LinkError> {
        while !stop.load(Ordering::SeqCst) {
            self.accept(listener);
            let (ids, len) = self.snapshot_ids(|_| true);
            for &id in &ids[..len] {
                if let Outcome::Leave = self.turn(id)? {
                    self.leave(id);
                }
            }
            let upkeep_by = Instant::now() + HOUSEKEEPING_TIMEOUT;
            self.abandon(upkeep_by)?;
            self.upkeep.run(&mut *self.link, upkeep_by)?;
            let deadline = Instant::now() + TICK;
            while let Some(event) = self.link.next_event(deadline)? {
                self.deliver(event);
            }
            self.drains = self.drains.saturating_add(1);
        }
        Ok(())
    }

    /// Takes waiting clients from the listener, bounded per turn.
    fn accept(&mut self, listener: &Listener) {
        for _ in 0..MAX_ACCEPTS_PER_TURN {
            let stream = match listener.accept() {
                Ok(stream) => stream,
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => return,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) => {
                    crate::ui::debug(format!("the agent relay accepted no client: {error}"));
                    return;
                }
            };
            if self.clients.len() >= MAX_CLIENTS {
                // Dropped: the client reads the end of its connection.
                crate::ui::debug("the agent relay closed a client past MAX_CLIENTS");
                continue;
            }
            let stream = match polled(stream) {
                Ok(stream) => stream,
                Err(error) => {
                    // Dropped: the client reads the end of its connection.
                    crate::ui::debug(format!("the agent relay could not poll a client: {error}"));
                    continue;
                }
            };
            let Some(next) = self.next_id.checked_add(1) else {
                // Refused: an ID is never used twice.
                continue;
            };
            let id = self.next_id;
            self.next_id = next;
            let now = Instant::now();
            self.clients.insert(
                id,
                Client {
                    stream,
                    reader: LineReader::new(MAX_LINE),
                    unwritten: Unwritten::default(),
                    queued: VecDeque::new(),
                    page: Page::Waiting {
                        since: now,
                        retry: now,
                    },
                },
            );
        }
    }

    /// Reads what the client `id` sent, opens its page connection, carries its lines and
    /// writes what it was sent.
    fn turn(&mut self, id: u64) -> Result<Outcome, LinkError> {
        let Some(client) = self.clients.get_mut(&id) else {
            return Ok(Outcome::Keep);
        };
        let read = client.read();
        let now = Instant::now();
        let connection = id.to_string();
        if let Page::Waiting { since, retry } = client.page
            && now >= retry
        {
            match self.link.call(
                &self.connect,
                &[&self.export, &connection],
                now + COMMAND_TIMEOUT,
            ) {
                Ok(Some(remote)) => {
                    client.page = Page::Connected {
                        remote,
                        state: Connection::Open,
                    };
                }
                Ok(None) if now.duration_since(since) < CONNECT_WAIT => {
                    client.page = Page::Waiting {
                        since,
                        retry: now + CONNECT_RETRY,
                    };
                }
                Ok(None) => {
                    crate::ui::debug("the page defined no agent export in time");
                    return Ok(Outcome::Leave);
                }
                Err(LinkError::Gone(why)) => return Err(LinkError::Gone(why)),
                // Unanswered is not unopened: the page may still run the call.
                // The abandon is tried at once, so every ID the bound of the abandons owed gives
                // up has had a try.
                Err(LinkError::Timeout) => {
                    crate::ui::debug("the page did not answer a connection in time");
                    self.abandons.owe(id, Instant::now());
                    self.abandon(Instant::now() + HOUSEKEEPING_TIMEOUT)?;
                    return Ok(Outcome::Leave);
                }
                // The page answered: the call opened nothing.
                Err(error) => {
                    crate::ui::debug(format!("the page refused a connection: {error}"));
                    return Ok(Outcome::Leave);
                }
            }
        }
        let Page::Connected { remote, state } = &mut client.page else {
            return Ok(if read { Outcome::Keep } else { Outcome::Leave });
        };
        if *state == Connection::Open {
            while let Some(line) = client.queued.pop_front() {
                match self.link.call_on(
                    remote,
                    SEND_FUNCTION,
                    &[&line],
                    Instant::now() + COMMAND_TIMEOUT,
                ) {
                    Ok(()) => {}
                    Err(LinkError::Gone(why)) => return Err(LinkError::Gone(why)),
                    Err(LinkError::Threw(_)) => {
                        client.queued.clear();
                        *state = Connection::Refused { drain: self.drains };
                    }
                    // Unanswered, or refused by the browser: the connection may be open.
                    Err(_) => return Ok(Outcome::Leave),
                }
            }
        }
        // Resolved before the client's own state is looked at: what the page sent before it
        // broke is owed to a client that has stopped sending as much as to one that has not.
        if let Connection::Refused { drain } = *state
            && self.drains > drain
        {
            // The drain after the refusal brought no end: the connection broke in the page.
            self.upkeep.close(remote.clone(), id);
            *state = Connection::Ended;
        }
        if *state == Connection::Ended {
            return Ok(match client.write() {
                Ok(true) | Err(_) => Outcome::Leave,
                Ok(false) => Outcome::Keep,
            });
        }
        // A client that stopped is let go of once nothing more is owed it: a refused connection
        // owes it what the page sent before it broke, which the next drain delivers.
        if !read && !matches!(*state, Connection::Refused { .. }) {
            return Ok(Outcome::Leave);
        }
        Ok(match client.write() {
            Ok(_) => Outcome::Keep,
            Err(_) => Outcome::Leave,
        })
    }

    /// Makes the abandon owed, if one is due: one call for every ID owed, whatever their count,
    /// waiting for the page no later than `deadline`. The page's answer, an error it threw
    /// included, settles every ID ([`ABANDON_FUNCTION`]); no answer, or the browser's refusal of
    /// the command, which never ran the function, counts as a try.
    fn abandon(&mut self, deadline: Instant) -> Result<(), LinkError> {
        let Some(ids) = self.abandons.due(Instant::now()) else {
            return Ok(());
        };
        match self.link.call(ABANDON_FUNCTION, &[&ids], deadline) {
            // The link is unusable: the stop has no try left to make.
            Err(LinkError::Gone(why)) => {
                self.abandons.clear();
                return Err(LinkError::Gone(why));
            }
            Err(
                error @ (LinkError::Timeout | LinkError::Refused(_) | LinkError::Unsupported(_)),
            ) => {
                if error != LinkError::Timeout {
                    crate::ui::debug(format!("the browser refused the relay's abandons: {error}"));
                }
                self.abandons
                    .unanswered(Instant::now(), error == LinkError::Timeout);
            }
            answered => {
                if let Err(error) = answered {
                    crate::ui::debug(format!("the page refused the relay's abandons: {error}"));
                }
                self.abandons.clear();
            }
        }
        Ok(())
    }

    /// Hands the tab's event to the client it concerns.
    fn deliver(&mut self, event: LinkEvent) {
        match event {
            LinkEvent::Report(report) => {
                let Some((id, message)) = read_report(&report) else {
                    return;
                };
                let Some(client) = self.clients.get_mut(&id) else {
                    return;
                };
                // Only a connection the relay holds open reports to its client: one the page
                // ended reports nothing after its end.
                let Page::Connected { state, .. } = &mut client.page else {
                    return;
                };
                if *state == Connection::Ended {
                    return;
                }
                match message {
                    Some(message) => {
                        // What is no frame goes on as the page wrote it: the client is the one
                        // that reads the protocol.
                        let runs = Frame::of_page_message(&message, MAX_PAYLOAD)
                            .unwrap_or_else(|_| Frame::Line(message.into_bytes()))
                            .into_runs();
                        let len = runs.iter().map(Vec::len).sum::<usize>();
                        if client.unwritten.len() + len > MAX_UNWRITTEN {
                            // A client this far behind is given up on at once: a line written
                            // after a gap would read as one it was sent whole.
                            self.leave(id);
                            return;
                        }
                        for run in runs {
                            client.unwritten.extend_from_slice(&run);
                        }
                    }
                    None => *state = Connection::Ended,
                }
            }
            // The document goes, and every connection open in it, so their clients are closed.
            // Each is closed in the page all the same, and released: one opened while the event
            // was on its way belongs to the next document, and would hold its place in the
            // app's agent. A connection the page ended is left to finish writing its client, and
            // a client still waiting for the export connects to the next document. An abandon
            // owed is settled when a try naming its ID reached the link: the ID was tried as it
            // was owed, before this delivery, so that try is on the link behind its connect call,
            // and the page runs the two in order, in whichever document the late call lands. One
            // whose every try the browser refused stays owed ([`Abandons::clear_sent`]).
            LinkEvent::Navigated => {
                self.abandons.clear_sent();
                let (ids, len) = self.snapshot_ids(|client| {
                    matches!(
                        client.page,
                        Page::Connected {
                            state: Connection::Open | Connection::Refused { .. },
                            ..
                        }
                    )
                });
                for &id in &ids[..len] {
                    self.leave(id);
                }
            }
        }
    }

    /// Lets go of the client `id`, owing the page what its [`Page`] says ([`Upkeep`]): a
    /// connection open there, or refused, is closed and released, an ended one released.
    fn leave(&mut self, id: u64) {
        let Some(client) = self.clients.remove(&id) else {
            return;
        };
        let Page::Connected { remote, state } = client.page else {
            return;
        };
        if state != Connection::Ended {
            self.upkeep.close(remote.clone(), id);
        }
        self.upkeep.release(remote);
    }

    /// Ends every connection: the relay stops, and what it owes its clients is dropped. The
    /// abandons owed get one try in all, and the closes and releases owed what fits, the last
    /// the relay can make, each waiting no longer than [`HOUSEKEEPING_TIMEOUT`].
    fn end(&mut self) {
        let (ids, len) = self.snapshot_ids(|_| true);
        for &id in &ids[..len] {
            self.leave(id);
        }
        if !self.abandons.is_empty() {
            let _ = self.link.call(
                ABANDON_FUNCTION,
                &[&self.abandons.argument()],
                Instant::now() + HOUSEKEEPING_TIMEOUT,
            );
            self.abandons.clear();
        }
        let _ = self
            .upkeep
            .run(&mut *self.link, Instant::now() + HOUSEKEEPING_TIMEOUT);
    }
}

impl Client {
    /// Reads what the client sent, queueing its lines, and the rest of a line that has begun while
    /// it keeps coming, for at most its turn; `false` once it went or broke the protocol.
    fn read(&mut self) -> bool {
        let until = Instant::now() + TICK;
        let mut pace = PollPace::default();
        let mut chunk = [0_u8; 16 << 10];
        while Instant::now() < until {
            match (&self.stream).read(&mut chunk) {
                Ok(0) => return false,
                Ok(read) => {
                    self.reader.push(&chunk[..read]);
                    pace.moved();
                }
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    if self.reader.buffered() > 0 && pace.again() {
                        continue;
                    }
                    break;
                }
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(_) => return false,
            }
            loop {
                match self.reader.next_line() {
                    Ok(Some(line)) => {
                        let Ok(line) = String::from_utf8(line) else {
                            return false;
                        };
                        // A line can go only on a connection open or still to open.
                        if !matches!(
                            self.page,
                            Page::Waiting { .. }
                                | Page::Connected {
                                    state: Connection::Open,
                                    ..
                                }
                        ) {
                            continue;
                        }
                        if self.queued.len() >= MAX_QUEUED {
                            return false;
                        }
                        self.queued.push_back(line);
                    }
                    Ok(None) => break,
                    Err(_) => return false,
                }
            }
        }
        true
    }

    /// Writes what the client takes in its turn of what it was sent: `true` once all of it is
    /// written.
    fn write(&mut self) -> io::Result<bool> {
        self.unwritten.write_for(&self.stream, TICK)
    }
}
