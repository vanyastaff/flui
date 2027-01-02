//! The input method's bus, served on the background executor: one task that
//! holds the connection to IBus or Fcitx5 (or, with neither on D-Bus, to an
//! XIM server), makes and destroys each window's input context, sends what
//! the owner asks, and posts what it hears back to the owner in the order the
//! daemon sent it.
//!
//! The answers to keys and the daemon's signals arrive on one stream, so a
//! string the input method committed for a key reaches the owner before the
//! answer that the key was taken, as the daemon sent them. A context is sent
//! its next call once it answered the last (`Context::asked`); the owner
//! waits for none of them.
//!
//! Nothing here runs on the owner thread or reaches application code: what
//! is heard waits in [`Inbox`] until the owner's turn takes it.

use std::collections::VecDeque;
use std::num::NonZeroU32;
use std::sync::Arc;
use std::time::Duration;

use flui_foundation::sync::CrossThreadMutex;
use futures_util::StreamExt;
use rustc_hash::{FxHashMap, FxHashSet};
use tokio::sync::mpsc::{self, error::TrySendError};
use zbus::message::Type as MessageType;
use zbus::{Connection, Message, MessageStream};
use zbus::{OwnedObjectPath, Variant as Value};

use super::fence::Fence;
use super::xim::{self, XimReach};
use crate::owner::linux::x11::ForwardedKey;
use crate::text::linux::input_context::{
    Daemon, IBUS_CAPABILITIES, IBUS_RELEASE, MAX_HELD_KEYS, Ticket, X_KEYCODE_OFFSET, endpoints,
    fcitx_capability, ibus_content,
};
use crate::text::linux::text_input::ContentType;

/// A D-Bus `a{sv}` dictionary: the map type zbus serializes it from.
#[expect(
    clippy::disallowed_types,
    reason = "the dictionary type zbus (de)serializes, keyed by the peer's strings"
)]
pub(super) type DBusDict<K, V> = std::collections::HashMap<K, V>;

/// How long a daemon has to answer the connection and the question whether
/// it runs.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(2);

/// The most requests waiting for the bus task. Past it a key is not asked
/// and is delivered as typed; a field's state is stated again by its next
/// change.
const MAX_COMMANDS: usize = 1024;

/// The most things heard and not yet taken by the owner. Past it what the
/// daemon sends is dropped, its keys' answers among it: those keys run out
/// of time and are delivered as typed.
pub(super) const MAX_HEARD: usize = 4096;

/// The most requests one context holds, while the daemon makes it and behind
/// the call it has not answered: twice the keys the owner holds, whose own
/// bound comes first.
pub(super) const MAX_WAITING: usize = MAX_HELD_KEYS * 2;

/// How long the daemon has to make a context before it counts as lost.
pub(super) const CREATE_TIMEOUT: Duration = Duration::from_secs(5);

/// The most context makings given up on whose late answer still destroys
/// what they made. Past it the oldest is forgotten: a daemon that slow
/// leaves its contexts to the connection's end.
const MAX_ABANDONED: usize = 64;

/// The message bus's own name, the sender of what it says about names.
const BUS_NAME: &str = "org.freedesktop.DBus";

/// Names one window's input context.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(crate) struct ContextId(u64);

impl ContextId {
    /// The context after `self`.
    pub(crate) fn next(self) -> Self {
        Self(
            self.0
                .checked_add(1)
                .expect("BUG: a process opens fewer than 2^64 windows"),
        )
    }
}

/// What the owner asks of a window's input context.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Request {
    /// The window's field took the focus.
    FocusIn {
        /// Named again by [`BusEvent::Fenced`] once the daemon answered it:
        /// what it sent before is the earlier field's.
        fence: Fence,
    },
    /// It lost the focus.
    FocusOut,
    /// The client ended the composition: the engine forgets it.
    Reset,
    /// Does the input method take this key? Its answer names `ticket`.
    Key {
        ticket: Ticket,
        keysym: u32,
        keycode: u8,
        state: u16,
        release: bool,
        time: u32,
    },
    /// The text around the caret, the cursor and anchor in characters.
    Surrounding {
        text: String,
        cursor: u32,
        anchor: u32,
    },
    /// The field's purpose and hints.
    Content(ContentType),
    /// Where the caret is on the screen, in pixels of the root window.
    Cursor {
        x: i32,
        y: i32,
        width: i32,
        height: i32,
    },
}

impl Request {
    /// It states the field as it stands: the last of its kind is all the
    /// daemon needs.
    fn states_field(&self) -> bool {
        matches!(
            self,
            Self::Surrounding { .. } | Self::Content(_) | Self::Cursor { .. }
        )
    }
}

/// What the bus task hears for a context, in the order the daemon sent it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum BusEvent {
    /// The daemon made the context: it may be asked about keys.
    Ready(ContextId),
    /// Whether the input method took the key asked about under the ticket.
    Answer(ContextId, Ticket, bool),
    /// The input method committed `text`.
    Commit(ContextId, String),
    /// The preedit is `text` with the caret at byte `caret` of it; empty
    /// text clears it.
    Preedit(ContextId, String, i32),
    /// Delete `chars` characters from `offset` characters past the cursor.
    Delete(ContextId, i32, u32),
    /// The input method sends the window a key of its own.
    Forward(ContextId, ForwardedKey),
    /// The engine asks for the field's state: one attached after the field
    /// last told it heard nothing of it.
    StateAsked(ContextId),
    /// The context's stream has a gap (something it sent was dropped,
    /// the owner behind, or a focus went unanswered): nothing more of it is
    /// queued, and the owner retires it.
    Spilled(ContextId),
    /// The daemon answered the [`Request::FocusIn`] of this fence, or its
    /// context went: what it sends from here is for the field it names.
    Fenced(ContextId, Fence),
    /// The context is gone (the daemon refused it, or the bus went): what
    /// waits on it is answered as not taken.
    Lost(ContextId),
}

impl BusEvent {
    /// The context it is of.
    pub(crate) fn context(&self) -> ContextId {
        match self {
            Self::Ready(context)
            | Self::Answer(context, ..)
            | Self::Commit(context, _)
            | Self::Preedit(context, ..)
            | Self::Delete(context, ..)
            | Self::Forward(context, _)
            | Self::StateAsked(context)
            | Self::Spilled(context)
            | Self::Fenced(context, _)
            | Self::Lost(context) => *context,
        }
    }

    /// The answer to `request` the daemon never gives: a key not taken, a
    /// focus that fences nothing. `None` for a request no answer awaits.
    pub(super) fn unanswered(context: ContextId, request: &Request) -> Option<Self> {
        match *request {
            Request::Key { ticket, .. } => Some(Self::Answer(context, ticket, false)),
            Request::FocusIn { fence } => Some(Self::Fenced(context, fence)),
            _ => None,
        }
    }
}

/// What the bus task heard, waiting for the owner's turn, and what wakes
/// the owner for it.
pub(crate) struct Inbox {
    heard: CrossThreadMutex<Heards>,
    wake: Box<dyn Fn() + Send + Sync>,
    /// How long the owner waits for the answer to a key.
    pub(super) answer_timeout: Duration,
    /// How many calls the task awaits an answer to, as its last turn left
    /// them.
    #[cfg(test)]
    pub(crate) awaited: std::sync::atomic::AtomicUsize,
}

/// The queue the owner takes from, at most [`MAX_HEARD`] past the entries
/// kept beyond it.
#[derive(Default)]
struct Heards {
    queue: VecDeque<BusEvent>,
    /// The contexts something was dropped of: until the owner takes their
    /// [`BusEvent::Spilled`], nothing more of them is queued, so no answer or
    /// edit applies past the gap.
    spilled: FxHashSet<ContextId>,
}

impl Inbox {
    pub(super) fn post(&self, bus_event: BusEvent) {
        {
            let mut heards = self.heard.lock();
            let Heards { queue, spilled } = &mut *heards;
            let context = bus_event.context();
            // A fence or a loss is kept past the bound: one comes of each
            // focus and each context the owner asked for, and without it the
            // owner would wait on that context for good.
            let kept = matches!(bus_event, BusEvent::Fenced(..) | BusEvent::Lost(_));
            if !kept && spilled.contains(&context) {
                return;
            }
            if let BusEvent::Spilled(_) = bus_event {
                // The one mark of a context retired.
                spilled.insert(context);
                queue.push_back(bus_event);
            } else if queue.len() >= MAX_HEARD && !kept {
                tracing::debug!(
                    ?bus_event,
                    "the input method's messages are not taken: its context is retired"
                );
                // An edit or an answer lost leaves the rest of that context's
                // stream wrong: it is retired, as one past a key's deadline.
                // One mark per context, so the bound still holds.
                spilled.insert(context);
                queue.push_back(BusEvent::Spilled(context));
            } else {
                queue.push_back(bus_event);
            }
        }
        (self.wake)();
    }

    /// How long a context's call is awaited: past the owner's own deadline a
    /// key's answer is dropped there anyway.
    pub(super) fn call_timeout(&self) -> Duration {
        self.answer_timeout.saturating_mul(2)
    }

    /// How many things heard wait for the owner.
    #[cfg(test)]
    pub(crate) fn queued(&self) -> usize {
        self.heard.lock().queue.len()
    }

    /// The first thing heard and not taken yet.
    pub(crate) fn take(&self) -> Option<BusEvent> {
        let mut heards = self.heard.lock();
        let bus_event = heards.queue.pop_front()?;
        if let BusEvent::Spilled(context) = bus_event {
            heards.spilled.remove(&context);
        }
        Some(bus_event)
    }
}

/// How the bus task finds the input method.
#[derive(Clone, Debug)]
pub(crate) enum Reach {
    /// As the session names it: the environment and the session bus.
    Session,
    /// `endpoint` alone at bus `address`: a stand-in on a test's private bus.
    #[cfg(test)]
    Address {
        endpoint: crate::text::linux::input_context::Endpoint,
        address: String,
    },
    /// An XIM server alone, no D-Bus daemon tried: a stand-in on a test's
    /// X server.
    #[cfg(test)]
    Xim(super::xim::XimReach),
}

pub(super) enum Command {
    Open(ContextId, x11rb::protocol::xproto::Window),
    Send(ContextId, Request),
    Close(ContextId),
}

/// The owner's end of the bus task.
pub(crate) struct Bus {
    commands: mpsc::Sender<Command>,
    /// The contexts to make and destroy, apart from the bounded commands and
    /// taken before them: a window's context is never dropped while the task
    /// is behind, and is made before anything is sent on it. One of each per
    /// window and per replacement, so bounded by what the owner does.
    lifecycle: mpsc::UnboundedSender<Command>,
    inbox: Arc<Inbox>,
    task: tokio::task::JoinHandle<()>,
}

impl std::fmt::Debug for Bus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Bus").finish_non_exhaustive()
    }
}

impl Bus {
    /// Start the bus task on `runtime`, finding the input method by
    /// `reach`; a key's answer is awaited `answer_timeout`, and `wake` wakes
    /// the owner when something was heard.
    pub(crate) fn start(
        runtime: &tokio::runtime::Handle,
        reach: Reach,
        answer_timeout: Duration,
        wake: Box<dyn Fn() + Send + Sync>,
    ) -> Self {
        let (commands, receiver) = mpsc::channel(MAX_COMMANDS);
        let (lifecycle, lifecycles) = mpsc::unbounded_channel();
        let inbox = Arc::new(Inbox {
            heard: CrossThreadMutex::new(Heards::default()),
            #[cfg(test)]
            awaited: std::sync::atomic::AtomicUsize::new(0),
            wake,
            answer_timeout,
        });
        let task = runtime.spawn(serve(reach, receiver, lifecycles, Arc::clone(&inbox)));
        Self {
            commands,
            lifecycle,
            inbox,
            task,
        }
    }

    /// What the task heard.
    pub(crate) fn inbox(&self) -> &Inbox {
        &self.inbox
    }

    /// Make context `context` for the X window `window` (an XIM context is
    /// bound to it); it is [`BusEvent::Ready`] once the daemon made
    /// it, else [`BusEvent::Lost`].
    pub(crate) fn open(&self, context: ContextId, window: x11rb::protocol::xproto::Window) {
        // Fails only once the task ended, and its connection with it.
        if self.lifecycle.send(Command::Open(context, window)).is_err() {
            self.inbox.post(BusEvent::Lost(context));
        }
    }

    /// Send `request` on `context`: `false` when the task takes no more
    /// now, and the request is not sent.
    pub(crate) fn send(&self, context: ContextId, request: Request) -> bool {
        self.commands
            .try_send(Command::Send(context, request))
            .is_ok()
    }

    /// All the room for requests, held until it drops, once the task took what it was sent:
    /// it is behind for as long.
    #[cfg(test)]
    pub(super) fn all_room(&self) -> Option<mpsc::PermitIterator<'_, Command>> {
        (self.commands)
            .try_reserve_many(self.commands.max_capacity())
            .ok()
    }

    /// Ask `requests` of `context` in order, as far as there is room: the rest stays in
    /// them. One behind it, taken without it, could be of a field the daemon was not
    /// told of.
    pub(crate) fn send_all(&self, context: ContextId, requests: &mut VecDeque<Request>) {
        while !requests.is_empty() {
            match self.commands.try_reserve() {
                Ok(room) => {
                    if let Some(request) = requests.pop_front() {
                        room.send(Command::Send(context, request));
                    }
                }
                Err(TrySendError::Full(())) => return,
                // The task ended, and its connection with it.
                Err(TrySendError::Closed(())) => requests.clear(),
            }
        }
    }

    /// Destroy `context`; nothing more is heard of it.
    pub(crate) fn close(&self, context: ContextId) {
        // Fails only once the task ended, and its connection with it.
        if self.lifecycle.send(Command::Close(context)).is_err() {
            tracing::debug!("an input context closes with its bus already gone");
        }
    }
}

impl Drop for Bus {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// How one daemon is reached on a connection.
#[derive(Clone, Copy, Debug)]
struct Names {
    daemon: Daemon,
    destination: &'static str,
    /// Where `CreateInputContext` is asked.
    path: &'static str,
    interface: &'static str,
}

impl Names {
    fn of(daemon: Daemon, sandboxed: bool) -> Self {
        match daemon {
            // The names of IBus's portal, which IBus starts beside its daemon and
            // a sandbox lets through. The daemon also serves a bus of its own,
            // but signs the signals it sends there `org.freedesktop.IBus`: a
            // sender D-Bus asks to be a unique name, at which zbus gives up the
            // connection.
            Daemon::IBus => Self {
                daemon,
                destination: "org.freedesktop.portal.IBus",
                path: "/org/freedesktop/IBus",
                interface: "org.freedesktop.IBus.Portal",
            },
            Daemon::Fcitx5 => Self {
                daemon,
                destination: if sandboxed {
                    "org.freedesktop.portal.Fcitx"
                } else {
                    "org.fcitx.Fcitx5"
                },
                path: "/org/freedesktop/portal/inputmethod",
                interface: "org.fcitx.Fcitx.InputMethod1",
            },
        }
    }

    /// The input context's interface.
    fn context_interface(self) -> &'static str {
        match self.daemon {
            Daemon::IBus => "org.freedesktop.IBus.InputContext",
            Daemon::Fcitx5 => "org.fcitx.Fcitx.InputContext1",
        }
    }
}

/// A connection to the daemon `names` reaches.
struct Link {
    connection: Connection,
    names: Names,
}

/// Connect to the first endpoint whose daemon runs, or that the bus starts
/// for a session that names it.
async fn connect(reach: Reach) -> Option<Link> {
    let (bus, tried, sandboxed) = match reach {
        #[cfg(test)]
        Reach::Xim(_) => return None,
        #[cfg(test)]
        Reach::Address { endpoint, address } => (
            zbus::connection::Builder::address(address.as_str()),
            vec![endpoint],
            false,
        ),
        Reach::Session => (
            zbus::connection::Builder::session(),
            endpoints(|name| std::env::var(name).ok()).to_vec(),
            flui_platform::sandbox::is_flatpak(),
        ),
    };
    let connection = connect_to(bus).await?;
    for endpoint in tried {
        let names = Names::of(endpoint.daemon, sandboxed);
        if runs(&connection, names.destination).await
            || (endpoint.starts_when_asked() && starts(&connection, names.destination).await)
        {
            return Some(Link { connection, names });
        }
    }
    None
}

async fn connect_to(builder: zbus::connection::Builder<'_>) -> Option<Connection> {
    let built = tokio::time::timeout(
        CONNECT_TIMEOUT,
        builder.method_timeout(CONNECT_TIMEOUT).build(),
    )
    .await;
    match built {
        Ok(Ok(connection)) => Some(connection),
        Ok(Err(error)) => {
            tracing::debug!(%error, "an input method's bus did not answer");
            None
        }
        Err(_) => {
            tracing::debug!("an input method's bus timed out");
            None
        }
    }
}

/// Whether `name` has an owner on `connection`'s bus.
async fn runs(connection: &Connection, name: &str) -> bool {
    let asked = connection
        .call_method(
            Some("org.freedesktop.DBus"),
            "/org/freedesktop/DBus",
            Some("org.freedesktop.DBus"),
            "NameHasOwner",
            &(name,),
        )
        .await;
    asked
        .ok()
        .and_then(|reply| reply.body().deserialize::<bool>().ok())
        .unwrap_or(false)
}

/// Whether the bus starts what owns `name`, as a service it knows.
async fn starts(connection: &Connection, name: &str) -> bool {
    connection
        .call_method(
            Some("org.freedesktop.DBus"),
            "/org/freedesktop/DBus",
            Some("org.freedesktop.DBus"),
            "StartServiceByName",
            &(name, 0_u32),
        )
        .await
        .is_ok()
}

/// One context as the task holds it.
#[derive(Default)]
struct Context {
    /// Its object, once the daemon made it.
    path: Option<OwnedObjectPath>,
    /// What it is asked next, in order, at most [`MAX_WAITING`].
    waiting: VecDeque<Request>,
    /// It has a call to answer, and is sent nothing until it does. IBus
    /// handles calls made at once in any order: the letters of a word typed
    /// fast would change places, and a focus could come after its field's
    /// first key.
    asked: bool,
    /// IBus's preedit as last updated, which `Show` and `Hide` show again
    /// and hide.
    preedit: (String, i32),
}

impl Context {
    /// Queue `request` behind what waits: `false` with the queue full. One that
    /// states the field takes the place of the statement of its kind it
    /// supersedes, with only statements between them.
    fn queue(&mut self, request: Request) -> bool {
        let superseded = self
            .waiting
            .iter_mut()
            .rev()
            .take_while(|waiting| waiting.states_field() && request.states_field())
            .find(|waiting| std::mem::discriminant(&**waiting) == std::mem::discriminant(&request));
        if let Some(superseded) = superseded {
            *superseded = request;
        } else if self.waiting.len() < MAX_WAITING {
            self.waiting.push_back(request);
        } else {
            return false;
        }
        true
    }
}

/// What a call sent waits to hear.
#[derive(Clone, Copy)]
enum AwaitedReply {
    Create(ContextId),
    Key(ContextId, Ticket),
    Focus(ContextId, Fence),
    /// Only that the daemon handled it.
    Handled(ContextId),
}

impl AwaitedReply {
    /// What the owner hears of a call unsent or given up on; `None` where it
    /// hears nothing, and for a context's making, which is handled apart. A
    /// focus never answered leaves no point past which what the daemon sends
    /// is for the field it names: the context is retired, as one whose
    /// stream has a gap.
    fn unanswered(self) -> Option<BusEvent> {
        match self {
            Self::Create(_) | Self::Handled(_) => None,
            Self::Key(context, ticket) => Some(BusEvent::Answer(context, ticket, false)),
            Self::Focus(context, _) => Some(BusEvent::Spilled(context)),
        }
    }

    /// The context it waits for an answer about.
    fn context(self) -> ContextId {
        match self {
            Self::Create(context)
            | Self::Key(context, _)
            | Self::Focus(context, _)
            | Self::Handled(context) => context,
        }
    }
}

/// The bus task's state on a live connection.
struct Session {
    link: Link,
    inbox: Arc<Inbox>,
    contexts: FxHashMap<ContextId, Context>,
    #[expect(
        clippy::disallowed_types,
        reason = "keyed by object paths the IBus daemon names"
    )]
    paths: std::collections::HashMap<OwnedObjectPath, ContextId>,
    /// The calls awaiting an answer, each until its deadline: one for a
    /// context made, and those that make one.
    calls: FxHashMap<NonZeroU32, (tokio::time::Instant, AwaitedReply)>,
    /// The calls making a context that were given up on, newest last, at most
    /// [`MAX_ABANDONED`]: a context made late after all is destroyed.
    abandoned: VecDeque<NonZeroU32>,
}

async fn serve(
    reach: Reach,
    mut commands: mpsc::Receiver<Command>,
    mut lifecycle: mpsc::UnboundedReceiver<Command>,
    inbox: Arc<Inbox>,
) {
    let xim = match &reach {
        Reach::Session => XimReach::session(),
        #[cfg(test)]
        Reach::Address { .. } => None,
        #[cfg(test)]
        Reach::Xim(xim) => Some(xim.clone()),
    };
    let Some(link) = connect(reach).await else {
        // With no daemon on D-Bus, the X server's own input method protocol.
        if let Some(server) = match xim {
            Some(xim) => xim::open(&xim).await,
            None => None,
        } {
            tracing::info!("no input method answers on D-Bus: X11 windows speak XIM");
            if xim::serve(server, &mut commands, &mut lifecycle, &inbox).await {
                return;
            }
        } else {
            tracing::info!(
                "no input method answers on D-Bus or XIM: X11 windows take keys as typed (docs/gaps.md#native-linux-host-wayland-and-x11)"
            );
        }
        // Every context is lost at once, so no key waits on it.
        refuse(&mut commands, &mut lifecycle, &inbox).await;
        return;
    };
    // The daemon's signals reach this connection alone; a bus that
    // broadcasts them (a portal's) is asked for them.
    let rule = format!("type='signal',sender='{}'", link.names.destination);
    if let Err(error) = link
        .connection
        .call_method(
            Some("org.freedesktop.DBus"),
            "/org/freedesktop/DBus",
            Some("org.freedesktop.DBus"),
            "AddMatch",
            &(rule.as_str(),),
        )
        .await
    {
        tracing::debug!(%error, "the input method's signals are not asked for");
    }
    // A daemon that stops leaves a session bus running, so the stream does
    // not end: its name losing its owner says it went.
    let owner = format!(
        "type='signal',sender='{BUS_NAME}',interface='{BUS_NAME}',member='NameOwnerChanged',arg0='{}'",
        link.names.destination
    );
    if let Err(error) = link
        .connection
        .call_method(
            Some(BUS_NAME),
            "/org/freedesktop/DBus",
            Some(BUS_NAME),
            "AddMatch",
            &(owner.as_str(),),
        )
        .await
    {
        tracing::debug!(%error, "the input method's going is not watched");
    }
    let mut stream = MessageStream::from(&link.connection);
    let mut session = Session {
        link,
        inbox,
        contexts: FxHashMap::default(),
        #[expect(
            clippy::disallowed_types,
            reason = "keyed by object paths the IBus daemon names"
        )]
        paths: std::collections::HashMap::default(),
        calls: FxHashMap::default(),
        abandoned: VecDeque::new(),
    };
    loop {
        let due = session.next_due();
        tokio::select! {
            // A context is made or destroyed before any command is taken:
            // the owner sends a context's making before anything on it, so a
            // command sent on it finds it made, and one sent on a context
            // destroyed is answered as not taken.
            biased;
            Some(command) = lifecycle.recv() => {
                session.command(command).await;
            }
            () = tokio::time::sleep_until(due.unwrap_or_else(tokio::time::Instant::now)), if due.is_some() => {
                session.expire(tokio::time::Instant::now()).await;
            }
            command = commands.recv() => {
                let Some(command) = command else {
                    return;
                };
                session.command(command).await;
            }
            message = stream.next() => {
                match message {
                    Some(Ok(message)) => session.heard(&message).await,
                    Some(Err(error)) => {
                        tracing::debug!(%error, "an unreadable message from the input method");
                    }
                    None => break,
                }
            }
        }
        #[cfg(test)]
        session
            .inbox
            .awaited
            .store(session.calls.len(), std::sync::atomic::Ordering::Relaxed);
    }
    tracing::debug!("the input method's bus went: its contexts are lost");
    for context in session.contexts.keys() {
        session.inbox.post(BusEvent::Lost(*context));
    }
    refuse(&mut commands, &mut lifecycle, &session.inbox).await;
}

impl Session {
    async fn command(&mut self, command: Command) {
        match command {
            Command::Open(context, _) => {
                self.contexts.insert(context, Context::default());
                let names = self.link.names;
                let call = match names.daemon {
                    Daemon::IBus => message(
                        names.destination,
                        names.path,
                        names.interface,
                        "CreateInputContext",
                    )
                    .build(&("FLUI",)),
                    Daemon::Fcitx5 => {
                        let args: Vec<(&str, &str)> = vec![("program", "flui")];
                        message(
                            names.destination,
                            names.path,
                            names.interface,
                            "CreateInputContext",
                        )
                        .build(&(args,))
                    }
                };
                if !self.send(call, Some(AwaitedReply::Create(context))).await {
                    self.lost(context);
                }
            }
            Command::Send(context, request) => {
                let Some(held) = self.contexts.get_mut(&context) else {
                    // Closed, or never opened: a key's answer is that it was
                    // not taken.
                    if let Some(bus_event) = BusEvent::unanswered(context, &request) {
                        self.inbox.post(bus_event);
                    }
                    return;
                };
                if !held.queue(request) {
                    // What the field told the context is no longer whole, its
                    // last focus perhaps among what went: the context is
                    // retired, and the keys asked of it go as typed, one
                    // dropped here with them.
                    self.inbox.post(BusEvent::Spilled(context));
                    return;
                }
                self.ask_next(context).await;
            }
            Command::Close(context) => {
                let Some(held) = self.contexts.remove(&context) else {
                    return;
                };
                // Its answers have no one to reach; the call that makes it
                // stays, so a context made after all is destroyed.
                self.calls.retain(|_, (_, awaited_reply)| {
                    matches!(awaited_reply, AwaitedReply::Create(_))
                        || awaited_reply.context() != context
                });
                let Some(path) = held.path else {
                    return;
                };
                self.paths.remove(&path);
                let call = destroy(self.link.names, &path);
                self.send(call, None).await;
            }
        }
    }

    /// Send what `context` is asked next, once it answered the call before.
    async fn ask_next(&mut self, context: ContextId) {
        loop {
            let Some(held) = self.contexts.get_mut(&context) else {
                return;
            };
            if held.asked {
                return;
            }
            let Some(path) = held.path.clone() else {
                return;
            };
            let Some(request) = held.waiting.pop_front() else {
                return;
            };
            let (call, awaited_reply) = self.build(context, &path, request);
            if self.ask(call, awaited_reply).await {
                return;
            }
            if let Some(bus_event) = awaited_reply.unanswered() {
                self.inbox.post(bus_event);
            }
        }
    }

    /// Send `call` to the context `awaited_reply` names, which is asked nothing
    /// more until it answers: `false` when it was not sent.
    async fn ask(&mut self, call: zbus::Result<Message>, awaited_reply: AwaitedReply) -> bool {
        let sent = self.send(call, Some(awaited_reply)).await;
        if let Some(held) = self.contexts.get_mut(&awaited_reply.context()) {
            held.asked = sent;
        }
        sent
    }

    /// `context` answered its call, or was given up on: it is asked the next.
    async fn answered(&mut self, context: ContextId) {
        if let Some(held) = self.contexts.get_mut(&context) {
            held.asked = false;
        }
        self.ask_next(context).await;
    }

    /// `request` on the context at `path` as a call, and what its answer is
    /// awaited for.
    fn build(
        &self,
        context: ContextId,
        path: &OwnedObjectPath,
        request: Request,
    ) -> (zbus::Result<Message>, AwaitedReply) {
        let names = self.link.names;
        let on = |member: &'static str| {
            message(
                names.destination,
                path.as_str(),
                names.context_interface(),
                member,
            )
        };
        match (names.daemon, request) {
            (_, Request::FocusIn { fence }) => (
                on("FocusIn").build(&()),
                AwaitedReply::Focus(context, fence),
            ),
            (_, Request::FocusOut) => (on("FocusOut").build(&()), AwaitedReply::Handled(context)),
            (_, Request::Reset) => (on("Reset").build(&()), AwaitedReply::Handled(context)),
            (
                Daemon::IBus,
                Request::Key {
                    ticket,
                    keysym,
                    keycode,
                    state,
                    release,
                    ..
                },
            ) => {
                let state = u32::from(state) | if release { IBUS_RELEASE } else { 0 };
                let keycode = u32::from(keycode).saturating_sub(X_KEYCODE_OFFSET);
                (
                    on("ProcessKeyEvent").build(&(keysym, keycode, state)),
                    AwaitedReply::Key(context, ticket),
                )
            }
            (
                Daemon::Fcitx5,
                Request::Key {
                    ticket,
                    keysym,
                    keycode,
                    state,
                    release,
                    time,
                },
            ) => (
                on("ProcessKeyEvent").build(&(
                    keysym,
                    u32::from(keycode),
                    u32::from(state),
                    release,
                    time,
                )),
                AwaitedReply::Key(context, ticket),
            ),
            (
                Daemon::IBus,
                Request::Surrounding {
                    text,
                    cursor,
                    anchor,
                },
            ) => (
                on("SetSurroundingText").build(&(ibus_text(&text), cursor, anchor)),
                AwaitedReply::Handled(context),
            ),
            (
                Daemon::Fcitx5,
                Request::Surrounding {
                    text,
                    cursor,
                    anchor,
                },
            ) => (
                on("SetSurroundingText").build(&(text.as_str(), cursor, anchor)),
                AwaitedReply::Handled(context),
            ),
            (Daemon::IBus, Request::Content(content)) => (
                message(
                    names.destination,
                    path.as_str(),
                    "org.freedesktop.DBus.Properties",
                    "Set",
                )
                .build(&(
                    names.context_interface(),
                    "ContentType",
                    Value::from(ibus_content(content)),
                )),
                AwaitedReply::Handled(context),
            ),
            (Daemon::Fcitx5, Request::Content(content)) => (
                on("SetCapability").build(&(fcitx_capability(content),)),
                AwaitedReply::Handled(context),
            ),
            (
                Daemon::IBus,
                Request::Cursor {
                    x,
                    y,
                    width,
                    height,
                },
            ) => (
                on("SetCursorLocation").build(&(x, y, width, height)),
                AwaitedReply::Handled(context),
            ),
            (
                Daemon::Fcitx5,
                Request::Cursor {
                    x,
                    y,
                    width,
                    height,
                },
            ) => (
                on("SetCursorRect").build(&(x, y, width, height)),
                AwaitedReply::Handled(context),
            ),
        }
    }

    /// Send `call`, keeping what its answer is awaited for: `false` when it
    /// could not be built or sent.
    async fn send(
        &mut self,
        call: zbus::Result<Message>,
        awaited_reply: Option<AwaitedReply>,
    ) -> bool {
        let call = match call {
            Ok(call) => call,
            Err(error) => {
                tracing::debug!(%error, "a request to the input method could not be built");
                return false;
            }
        };
        if let Some(awaited_reply) = awaited_reply {
            let timeout = match awaited_reply {
                AwaitedReply::Create(_) => CREATE_TIMEOUT,
                AwaitedReply::Key(..) | AwaitedReply::Focus(..) | AwaitedReply::Handled(_) => {
                    self.inbox.call_timeout()
                }
            };
            self.calls.insert(
                call.primary_header().serial_num(),
                (tokio::time::Instant::now() + timeout, awaited_reply),
            );
        }
        match self.link.connection.send(&call).await {
            Ok(()) => true,
            Err(error) => {
                self.calls.remove(&call.primary_header().serial_num());
                tracing::debug!(%error, "a request to the input method was not sent");
                false
            }
        }
    }

    /// When the first call awaiting an answer runs out of time.
    fn next_due(&self) -> Option<tokio::time::Instant> {
        self.calls.values().map(|(due, _)| *due).min()
    }

    /// Give up on the calls unanswered by `now`, each context asked what
    /// comes next. A key's late answer would be dropped anyway, the owner
    /// having delivered the key at its own deadline; a focus retires its
    /// context, as nothing it sends can be told to be for the field it
    /// names; a context the daemon did not make in time is lost, so no key
    /// waits on it, and destroyed should the daemon make it late.
    async fn expire(&mut self, now: tokio::time::Instant) {
        let mut overdue = Vec::new();
        let abandoned = &mut self.abandoned;
        self.calls.retain(|serial, (due, awaited_reply)| {
            let live = *due > now;
            if !live {
                overdue.push(*awaited_reply);
                if matches!(awaited_reply, AwaitedReply::Create(_)) {
                    if abandoned.len() == MAX_ABANDONED {
                        abandoned.pop_front();
                    }
                    abandoned.push_back(*serial);
                }
            }
            live
        });
        for awaited_reply in overdue {
            let context = awaited_reply.context();
            match awaited_reply {
                AwaitedReply::Create(_) if self.contexts.contains_key(&context) => {
                    tracing::debug!("the input method did not make an input context in time");
                    self.lost(context);
                }
                // Its window closed meanwhile: nothing waits on it.
                AwaitedReply::Create(_) => {}
                AwaitedReply::Key(..) | AwaitedReply::Focus(..) | AwaitedReply::Handled(_) => {
                    if let Some(bus_event) = awaited_reply.unanswered() {
                        self.inbox.post(bus_event);
                    }
                    self.answered(context).await;
                }
            }
        }
    }

    /// `context` is gone: what waits on it is answered.
    fn lost(&mut self, context: ContextId) {
        if let Some(held) = self.contexts.remove(&context) {
            if let Some(path) = held.path {
                self.paths.remove(&path);
            }
            for request in held.waiting {
                if let Some(bus_event) = BusEvent::unanswered(context, &request) {
                    self.inbox.post(bus_event);
                }
            }
        }
        self.inbox.post(BusEvent::Lost(context));
    }

    /// The bus says who owns a name: when the daemon's name loses the owner
    /// that made the contexts, every context is lost with it.
    fn owner_changed(&mut self, message: &Message) {
        let body = message.body();
        let Ok((name, old, _new)) = body.deserialize::<(&str, &str, &str)>() else {
            return;
        };
        if name != self.link.names.destination || old.is_empty() {
            return;
        }
        tracing::debug!("the input method left the bus: its contexts are lost");
        let contexts: Vec<ContextId> = self.contexts.keys().copied().collect();
        for context in contexts {
            self.lost(context);
        }
    }

    /// The path of the context an answer to `CreateInputContext` made, if it
    /// made one.
    fn made_path(&self, message: &Message) -> Option<OwnedObjectPath> {
        if message.message_type() == MessageType::Error {
            return None;
        }
        let body = message.body();
        match self.link.names.daemon {
            Daemon::IBus => body.deserialize::<OwnedObjectPath>().ok(),
            Daemon::Fcitx5 => body
                .deserialize::<(OwnedObjectPath, Vec<u8>)>()
                .ok()
                .map(|(path, _)| path),
        }
    }

    /// A message from the bus: an answer to a call, or a signal of a context.
    async fn heard(&mut self, message: &Message) {
        let header = message.header();
        match message.message_type() {
            MessageType::MethodReturn | MessageType::Error => {
                let Some(serial) = header.reply_serial() else {
                    return;
                };
                let Some((_, awaited_reply)) = self.calls.remove(&serial) else {
                    // A context made after it was given up on is destroyed.
                    if let Some(index) = self.abandoned.iter().position(|late| *late == serial) {
                        self.abandoned.remove(index);
                        if let Some(path) = self.made_path(message) {
                            let call = destroy(self.link.names, &path);
                            self.send(call, None).await;
                        }
                    }
                    return;
                };
                let failed = message.message_type() == MessageType::Error;
                match awaited_reply {
                    AwaitedReply::Key(context, ticket) => {
                        let taken =
                            !failed && message.body().deserialize::<bool>().unwrap_or(false);
                        self.inbox.post(BusEvent::Answer(context, ticket, taken));
                        self.answered(context).await;
                    }
                    // Refused or not, the daemon handled it in its turn: what
                    // it sent before came before this answer.
                    AwaitedReply::Focus(context, fence) => {
                        self.inbox.post(BusEvent::Fenced(context, fence));
                        self.answered(context).await;
                    }
                    AwaitedReply::Handled(context) => self.answered(context).await,
                    AwaitedReply::Create(context) => {
                        if let Some(path) = self.made_path(message) {
                            self.made(context, path).await;
                        } else {
                            tracing::debug!("the input method refused an input context");
                            self.lost(context);
                        }
                    }
                }
            }
            MessageType::Signal => {
                if header.sender().is_some_and(|sender| sender == BUS_NAME) {
                    if header
                        .member()
                        .is_some_and(|member| member == "NameOwnerChanged")
                    {
                        self.owner_changed(message);
                    }
                    return;
                }
                let Some(context) = header
                    .path()
                    .and_then(|path| self.paths.get(&OwnedObjectPath::from(path.to_owned())))
                    .copied()
                else {
                    return;
                };
                let Some(member) = header.member() else {
                    return;
                };
                if let Some(bus_event) = self.signal(context, member.as_str(), message) {
                    self.inbox.post(bus_event);
                }
            }
            MessageType::MethodCall => {}
        }
    }

    /// What a signal of `context` tells the owner.
    fn signal(&mut self, context: ContextId, member: &str, message: &Message) -> Option<BusEvent> {
        let body = message.body();
        match (self.link.names.daemon, member) {
            (Daemon::IBus, "CommitText") => {
                let (text,): (Value<'_>,) = body.deserialize().ok()?;
                Some(BusEvent::Commit(context, ibus_text_of(&text)?))
            }
            (Daemon::IBus, "UpdatePreeditText" | "UpdatePreeditTextWithMode") => {
                let (text, cursor, visible): (Value<'_>, u32, bool) =
                    body.deserialize_ignore_signature().ok()?;
                let text = ibus_text_of(&text)?;
                let caret = crate::text::linux::input_context::preedit_caret(&text, cursor);
                let held = self.contexts.get_mut(&context)?;
                held.preedit = (text.clone(), caret);
                Some(if visible {
                    BusEvent::Preedit(context, text, caret)
                } else {
                    BusEvent::Preedit(context, String::new(), 0)
                })
            }
            (Daemon::IBus, "ShowPreeditText") => {
                let (text, caret) = self.contexts.get(&context)?.preedit.clone();
                Some(BusEvent::Preedit(context, text, caret))
            }
            (Daemon::IBus, "HidePreeditText") => Some(BusEvent::Preedit(context, String::new(), 0)),
            (Daemon::Fcitx5, "CommitString") => {
                let text: String = body.deserialize().ok()?;
                Some(BusEvent::Commit(context, text))
            }
            (Daemon::Fcitx5, "UpdateFormattedPreedit") => {
                let (parts, caret): (Vec<(String, i32)>, i32) = body.deserialize().ok()?;
                let text: String = parts.into_iter().map(|(part, _)| part).collect();
                Some(BusEvent::Preedit(context, text, caret))
            }
            (Daemon::IBus, "RequireSurroundingText") => Some(BusEvent::StateAsked(context)),
            (_, "DeleteSurroundingText") => {
                let (offset, chars): (i32, u32) = body.deserialize().ok()?;
                Some(BusEvent::Delete(context, offset, chars))
            }
            (Daemon::IBus, "ForwardKeyEvent") => {
                let (keysym, keycode, state): (u32, u32, u32) = body.deserialize().ok()?;
                Some(BusEvent::Forward(
                    context,
                    ibus_forwarded(keysym, keycode, state),
                ))
            }
            (Daemon::Fcitx5, "ForwardKey") => {
                let (keysym, state, release): (u32, u32, bool) = body.deserialize().ok()?;
                Some(BusEvent::Forward(
                    context,
                    fcitx_forwarded(keysym, state, release),
                ))
            }
            _ => None,
        }
    }

    /// The daemon made `context` at `path`: its capabilities are stated and
    /// what waited for it is sent, in order before anything newer, and the
    /// owner may ask it about keys. One closed while it was made goes.
    async fn made(&mut self, context: ContextId, path: OwnedObjectPath) {
        let names = self.link.names;
        let Some(held) = self.contexts.get_mut(&context) else {
            let call = destroy(names, &path);
            self.send(call, None).await;
            return;
        };
        held.path = Some(path.clone());
        self.paths.insert(path.clone(), context);
        let capabilities = match names.daemon {
            Daemon::IBus => message(
                names.destination,
                path.as_str(),
                names.context_interface(),
                "SetCapabilities",
            )
            .build(&(IBUS_CAPABILITIES,)),
            Daemon::Fcitx5 => message(
                names.destination,
                path.as_str(),
                names.context_interface(),
                "SetCapability",
            )
            .build(&(fcitx_capability(ContentType {
                hint: 0,
                purpose: ContentType::NORMAL,
            }),)),
        };
        self.ask(capabilities, AwaitedReply::Handled(context)).await;
        self.inbox.post(BusEvent::Ready(context));
        self.ask_next(context).await;
    }
}

/// The call that destroys the context at `path`.
fn destroy(names: Names, path: &OwnedObjectPath) -> zbus::Result<Message> {
    match names.daemon {
        Daemon::IBus => message(
            names.destination,
            path.as_str(),
            "org.freedesktop.IBus.Service",
            "Destroy",
        )
        .build(&()),
        Daemon::Fcitx5 => message(
            names.destination,
            path.as_str(),
            names.context_interface(),
            "DestroyIC",
        )
        .build(&()),
    }
}

/// A method call to `member` of `interface` at `path` of `destination`.
fn message<'a>(
    destination: &'static str,
    path: &'a str,
    interface: &'static str,
    member: &'static str,
) -> zbus::message::Builder<'a> {
    Message::method_call(path, member)
        .destination(destination)
        .interface(interface)
}

/// `text` as an `IBusText`: the serialized object IBus passes text as,
/// `("IBusText", {}, text, ("IBusAttrList", {}, []))`.
fn ibus_text(text: &str) -> Value<'static> {
    let attributes = Value::from((
        "IBusAttrList",
        DBusDict::<String, Value<'static>>::new(),
        Vec::<Value<'static>>::new(),
    ));
    Value::from((
        "IBusText",
        DBusDict::<String, Value<'static>>::new(),
        text.to_owned(),
        attributes,
    ))
}

/// IBus's `IBUS_SUPER_MASK` and Fcitx5's `Super2`: Super held where the
/// keymap names it no core modifier.
const SUPER_BIT: u32 = 1 << 26;
/// IBus's `IBUS_META_MASK` and Fcitx5's `Meta`.
const META_BIT: u32 = 1 << 28;
/// The core mask's `Mod4`, which FLUI reads as Super.
const MOD4: u16 = 1 << 6;

/// The core modifier mask of a forwarded key's state. IBus and Fcitx5 both
/// number its low eight bits as the core protocol does (`Shift` to `Mod5`)
/// and state Super and Meta again above them when the keymap holds them as
/// virtual modifiers; either is read as `Mod4`. The other marks above (a
/// release, a key handled or ignored, a repeat) are the daemon's own.
pub(crate) fn x_modifier_mask(state: u32) -> u16 {
    let core = u16::from(state.to_le_bytes()[0]);
    if state & (SUPER_BIT | META_BIT) != 0 {
        core | MOD4
    } else {
        core
    }
}

/// The key IBus forwards (`ForwardKeyEvent`): its key code is the
/// kernel's, as the key was asked with, and 0 for a key the engine made
/// with no physical key; its state carries the release above the mask.
pub(crate) fn ibus_forwarded(keysym: u32, keycode: u32, state: u32) -> ForwardedKey {
    ForwardedKey {
        keysym,
        keycode: (keycode != 0)
            .then(|| keycode.checked_add(X_KEYCODE_OFFSET))
            .flatten()
            .and_then(|keycode| u8::try_from(keycode).ok()),
        state: x_modifier_mask(state),
        release: state & IBUS_RELEASE != 0,
    }
}

/// The key Fcitx5 forwards (`ForwardKey`): it names no key code.
pub(crate) fn fcitx_forwarded(keysym: u32, state: u32, release: bool) -> ForwardedKey {
    ForwardedKey {
        keysym,
        keycode: None,
        state: x_modifier_mask(state),
        release,
    }
}

/// The text of an `IBusText` (its third field).
pub(crate) fn ibus_text_of(value: &Value<'_>) -> Option<String> {
    match value {
        Value::Variant(inner) => ibus_text_of(inner),
        Value::Structure(structure) => match structure.fields().get(2)? {
            Value::Str(text) => Some(text.as_str().to_owned()),
            _ => None,
        },
        Value::Str(text) => Some(text.as_str().to_owned()),
        _ => None,
    }
}

/// With no input method on the bus: every context is lost as it is opened,
/// and every key asked is answered as not taken, so nothing waits on a
/// daemon that is not there.
async fn refuse(
    commands: &mut mpsc::Receiver<Command>,
    lifecycle: &mut mpsc::UnboundedReceiver<Command>,
    inbox: &Inbox,
) {
    loop {
        let command = tokio::select! {
            biased;
            Some(command) = lifecycle.recv() => Some(command),
            command = commands.recv() => command,
        };
        let Some(command) = command else {
            return;
        };
        match command {
            Command::Open(context, _) => inbox.post(BusEvent::Lost(context)),
            Command::Send(context, request) => {
                if let Some(bus_event) = BusEvent::unanswered(context, &request) {
                    inbox.post(bus_event);
                }
            }
            Command::Close(_) => {}
        }
    }
}
