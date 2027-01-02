//! What every conversation of one agent shares, and how a transport opens one.

use flui_foundation::panic::catch;
use std::fmt;
use std::num::NonZeroU32;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::time::Duration;

use flui_foundation::AtomicIdMint;
use flui_foundation::sync::CrossThreadMutex;
use flui_protocol::app::{AppConfigReading, HeapReading};
use flui_protocol::events::{Event, ReloadEvent};
use flui_protocol::session::{AppDescription, Epoch};
use flui_view::dev_agent::AgentWindow;
use web_time::Instant;

use super::description::ApplicationDescription;
use super::process_events::ProcessEvents;
use super::registry::{self, Registry};
use super::session::Session;

/// The bounds one agent serves within.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// How long a request waits for the window's answer before it answers `timeout`. A wait
    /// adds its own timeout to it. [`Duration::MAX`] waits without a deadline.
    pub reply_timeout: Duration,
    /// How long a new conversation has to present its hello.
    pub handshake_timeout: Duration,
    /// How many conversations are served at once; [`Service::accept`] refuses one beyond it.
    /// The default leaves room for what one development session opens: `flui run` holds two,
    /// each `flui mcp` two and at most three more for its waits, and `flui drive` and `flui perf`
    /// one each.
    pub max_connections: usize,
    /// How many requests one conversation holds: waiting, running, and answered but not yet
    /// transmitted. One beyond it is answered `busy`. At least one is always held.
    pub queue: usize,
    /// How many subscriptions to the app's events one conversation holds; a window bounds the
    /// subscriptions to its own.
    pub subscriptions: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            reply_timeout: Duration::from_secs(5),
            handshake_timeout: Duration::from_secs(5),
            max_connections: 16,
            queue: 32,
            subscriptions: 16,
        }
    }
}

/// What a [`Service`] is made with.
pub struct ServiceConfig {
    /// The token a driver presents in its hello. Where the launch is read, it is refused
    /// shorter than [`MIN_TOKEN_LEN`](flui_protocol::launch::MIN_TOKEN_LEN) bytes.
    pub token: String,
    /// The run of the app this service is, drawn as the host starts it.
    pub epoch: Epoch,
    /// What the hello's answer and `app.build` say of the app. The service cuts its texts to
    /// [`AppDescription::MAX_TEXT`] bytes and names the FLUI it was built with.
    pub app: AppDescription,
    /// What the app was configured with, which `app.config` answers. `None` where the host
    /// composed no configuration: the method is refused `not_supported` then, and no hello lists
    /// it.
    pub config: Option<AppConfigReading>,
    /// The bounds the service serves within.
    pub limits: Limits,
    /// Runs once when the app's driver goes: the conversation admitted as its driver ends while
    /// the service is not stopped, and no other driver is admitted after it (ADR-0288 §8).
    /// `None`: the driver's going frees the seat for the next. It runs on the transport's thread,
    /// with no lock of the service held, and a panic in it is contained.
    pub on_driver_gone: Option<Box<dyn Fn() + Send + Sync>>,
    /// Whether the app's windows journal their backend, so a recording may hold the `native`
    /// layer: the hello lists it in `capabilities.record` then (ADR-0288 §11).
    pub records_native: bool,
    /// Whether the host draws pixels and serves `window.screenshot` (ADR-0472 §4).
    /// Headless hosts set this to `false` so `window.screenshot` is neither
    /// advertised in `capabilities.methods` nor dispatched.
    pub serves_window_screenshot: bool,
    /// Reads the heap of the process, which `app.memory` answers. `None` where the host has nothing
    /// to read it with: the answer then says that it is not measured. It runs on the transport's
    /// thread, with no lock of the service held.
    pub read_heap: Option<fn() -> HeapReading>,
}

impl fmt::Debug for ServiceConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ServiceConfig")
            .field("token", &"<redacted>")
            .field("epoch", &self.epoch)
            .field("app", &self.app)
            .field("config", &self.config.is_some())
            .field("limits", &self.limits)
            .field("on_driver_gone", &self.on_driver_gone.is_some())
            .field("records_native", &self.records_native)
            .field("serves_window_screenshot", &self.serves_window_screenshot)
            .field("read_heap", &self.read_heap.is_some())
            .finish()
    }
}

/// Why [`Service::accept`] took no conversation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum AcceptRefusal {
    /// [`Limits::max_connections`] conversations are being served.
    Full,
    /// The service has stopped.
    Stopped,
}

impl fmt::Display for AcceptRefusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Full => "the agent serves as many conversations as it takes",
            Self::Stopped => "the agent has stopped",
        })
    }
}

impl std::error::Error for AcceptRefusal {}

/// One development agent: the windows it serves, and the conversations it holds about them.
/// See the [module docs](super).
///
/// `Clone` shares the one service: a transport keeps a clone to [accept](Self::accept)
/// conversations while the host hands it windows through another.
#[derive(Clone)]
pub struct Service {
    pub(super) shared: Arc<Shared>,
}

/// The app's driver seat (ADR-0288 §8): one conversation drives the app at a time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Seat {
    /// No conversation drives the app; the next driver's hello takes the seat.
    Free,
    /// A conversation drives the app.
    Held,
    /// The driver went and its obligation ran: the app is ending, and admits no other driver.
    Ended,
}

/// Why a driver's hello found the seat taken.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SeatConflict {
    /// Another conversation drives the app.
    Held,
    /// The driver went and the app is ending.
    Ended,
}

/// What the conversations of one service share.
pub(super) struct Shared {
    pub(super) registry: Registry,
    /// The application's events, which no window streams.
    pub(super) process_events: ProcessEvents,
    pub(super) token: String,
    pub(super) epoch: Epoch,
    /// The numbers of the subscriptions to the app's events, across the conversations: a number
    /// one conversation printed never names another's.
    pub(super) app_subscriptions: AtomicIdMint<NonZeroU32>,
    pub(super) limits: Limits,
    pub(super) description: ApplicationDescription,
    on_driver_gone: Option<Box<dyn Fn() + Send + Sync>>,
    pub(super) records_native: bool,
    pub(super) serves_window_screenshot: bool,
    /// Reads the heap of the process.
    pub(super) read_heap: Option<fn() -> HeapReading>,
    /// Taken by the conversation admitted as the driver, and given back when it ends. Locked
    /// only to read or swap the state, never across user code.
    driver: CrossThreadMutex<Seat>,
    stopped: AtomicBool,
    /// Conversations accepted and not yet dropped.
    live: AtomicUsize,
    next_conversation: AtomicU64,
}

impl Shared {
    pub(super) fn is_stopped(&self) -> bool {
        self.stopped.load(Ordering::SeqCst)
    }

    /// Takes the driver's seat for a conversation whose hello asks to drive.
    ///
    /// # Errors
    ///
    /// [`SeatConflict::Held`] while another conversation drives the app, and
    /// [`SeatConflict::Ended`] once the driver went and the app is ending.
    pub(super) fn claim_driver(&self) -> Result<(), SeatConflict> {
        let mut seat = self.driver.lock();
        match *seat {
            Seat::Free => {
                *seat = Seat::Held;
                Ok(())
            }
            Seat::Held => Err(SeatConflict::Held),
            Seat::Ended => Err(SeatConflict::Ended),
        }
    }

    /// The driver's conversation ended. Unless the service stopped, its obligation runs,
    /// contained, and the seat stays ended; with no obligation, the seat is free again.
    pub(super) fn driver_gone(&self) {
        let gone = self.on_driver_gone.as_ref().filter(|_| !self.is_stopped());
        *self.driver.lock() = if gone.is_some() {
            Seat::Ended
        } else {
            Seat::Free
        };
        if let Some(gone) = gone {
            let ran = catch(gone);
            if let Err(payload) = ran {
                let text = payload.text();
                super::trace(|| {
                    tracing::error!(panic = text, "the driver's disconnect obligation panicked");
                });
                drop(payload);
            }
        }
    }

    /// A conversation was dropped.
    pub(super) fn release(&self, conversation: u64) {
        self.registry.unwatch(conversation);
        self.live.fetch_sub(1, Ordering::SeqCst);
    }
}

impl Service {
    /// A service with `config`, serving no window yet.
    #[must_use]
    pub fn new(config: ServiceConfig) -> Self {
        let ServiceConfig {
            token,
            epoch,
            app,
            config,
            limits,
            on_driver_gone,
            records_native,
            serves_window_screenshot,
            read_heap,
        } = config;
        Self {
            shared: Arc::new(Shared {
                registry: Registry::default(),
                process_events: ProcessEvents::default(),
                token,
                epoch,
                app_subscriptions: AtomicIdMint::new(),
                limits,
                description: ApplicationDescription::new(app, config),
                on_driver_gone,
                records_native,
                serves_window_screenshot,
                read_heap,
                driver: CrossThreadMutex::new(Seat::Free),
                stopped: AtomicBool::new(false),
                live: AtomicUsize::new(0),
                next_conversation: AtomicU64::new(0),
            }),
        }
    }

    /// Replace what `app.build` and `app.config` answer, whole: a host calls it when another
    /// application takes over.
    ///
    /// A conversation's hello keeps what stood when it was admitted, the methods it listed too. A client
    /// that hears `app.reloaded` asks `app.build` and `app.config` again, and each answers what stands
    /// then.
    pub fn describe(&self, app: AppDescription, config: Option<AppConfigReading>) {
        self.shared.description.replace(app, config);
    }

    /// Serve `window` to the conversations, those already open included. A stopped service
    /// lets it go.
    pub fn window_opened(&self, window: AgentWindow) {
        if self.shared.is_stopped() {
            return;
        }
        registry::wake_all(self.shared.registry.insert(window));
    }

    /// Stream `event`, what the application's process did with a version of the code (ADR-0393 §5),
    /// to every subscription that selects `app.reloaded` and was made before now, and wake the
    /// conversations. It names no window. A stopped service lets it go.
    pub fn code_reloaded(&self, event: ReloadEvent) {
        if self.shared.is_stopped() {
            return;
        }
        self.shared.process_events.push(Event::AppReloaded(event));
        registry::wake_all(self.shared.registry.watchers());
    }

    /// A conversation for a connection the transport accepted at `now`: its hello is due
    /// within [`Limits::handshake_timeout`].
    ///
    /// # Errors
    ///
    /// [`AcceptRefusal::Full`] while [`Limits::max_connections`] conversations live, and
    /// [`AcceptRefusal::Stopped`] once the service has stopped. The transport closes the connection
    /// unread.
    pub fn accept(&self, now: Instant) -> Result<Session, AcceptRefusal> {
        if self.shared.is_stopped() {
            return Err(AcceptRefusal::Stopped);
        }
        let max = self.shared.limits.max_connections;
        self.shared
            .live
            .try_update(Ordering::SeqCst, Ordering::SeqCst, |live| {
                (live < max).then_some(live + 1)
            })
            .map_err(|_| AcceptRefusal::Full)?;
        let conversation = self.shared.next_conversation.fetch_add(1, Ordering::SeqCst);
        Ok(Session::new(Arc::clone(&self.shared), conversation, now))
    }

    /// Stop serving: every window is let go, and every conversation closes at its next poll,
    /// which this wakes. No driver's going runs from here on. Stopping twice does nothing more.
    pub fn stop(&self) {
        self.shared.stopped.store(true, Ordering::SeqCst);
        registry::wake_all(self.shared.registry.clear());
    }

    /// Whether [`Self::stop`] was called.
    #[must_use]
    pub fn is_stopped(&self) -> bool {
        self.shared.is_stopped()
    }
}

impl fmt::Debug for Service {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Service")
            .field("app", &self.shared.description.app())
            .field("limits", &self.shared.limits)
            .field("live", &self.shared.live.load(Ordering::SeqCst))
            .field("stopped", &self.shared.is_stopped())
            .finish_non_exhaustive()
    }
}
