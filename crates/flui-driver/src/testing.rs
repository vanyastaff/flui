//! Test support for the driver and for front ends built on it (ADR-0243), behind the `testing`
//! feature:
//!
//! - [`ScriptedLane`]: an OS lane that sends nothing anywhere and records what it was asked to
//!   send, with a [`ScriptedGuard`] that reports foreign input after a set number of events, so
//!   the user-activity rule runs without a desktop.
//! - [`ScriptedAgent`]: a stand-in for an app's agent on a real local socket, answering each
//!   request by a script, so the socket transport's cases (an app that closes mid-call or answers
//!   slowly, a driver that leaves) run without a FLUI app. It refuses an observer the calls an app
//!   refuses one, before the script sees them.
//! - [`ScriptedAdb`]: a device scripted for the Android lane.
//! - [`ScriptedXcrun`]: a Simulator scripted for the iOS Simulator lane; [`host_xcrun_with`], the
//!   host's `xcrun` door in an environment a test names, and [`simulator_lock_in`], a hold on a
//!   simulator whose lock file is in a test's own directory; [`ScriptedSimulatorScreen`], the
//!   Simulator's window as the Mac's accessibility API shows it, for the lane's tree read;
//!   [`SimulatorRecording`], the Simulator's windows as a Mac served them, recorded, and
//!   [`RecordedWindows`], a recording served again to the lane's screen search and walk; and
//!   [`wait_for_committed_window`], the wait for an app's first window and semantics tree.
//! - `ScriptedBrowser` (with the `chrome` feature): a stand-in for Chrome behind a pair of
//!   pipes, playing a page whose agent a [`Script`] answers, so the Chrome lane and
//!   the page's connection run without a browser, and `chrome`, the page's
//!   server.
//! - `references` (with the `references` feature): a workspace whose tests left changed references, for
//!   what reads them.

#[cfg(feature = "chrome")]
mod browser;
#[cfg(feature = "chrome")]
pub mod chrome;

#[cfg(feature = "chrome")]
pub use browser::{BrowserLog, BrowserReply, BrowserScript, ScriptedBrowser};

#[cfg(feature = "references")]
pub mod references;

mod adb;
mod simulator_recording;
mod simulator_screen;
mod xcrun;

pub use adb::{Responder, ScriptedAdb};
#[cfg(target_os = "macos")]
pub use simulator_recording::record_simulator_windows;
pub use simulator_recording::{
    RECORD_MAX_DEPTH, RECORD_MAX_NODES, RecordSource, RecordedDevice, RecordedElement,
    RecordedWindows, SimulatorRecording, record_tree, wait_for_committed_window,
    wait_for_committed_window_on,
};
pub use simulator_screen::ScriptedSimulatorScreen;
pub use xcrun::{ScriptedXcrun, host_xcrun_with, simulator_lock_in};

use flui_foundation::sync::CrossThreadMutex;
use std::convert::Infallible;
use std::io::{self, Read, Write};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use flui_protocol::act::{Effect, EffectKind};
use flui_protocol::envelope::{ClientLine, Greeting, Request, RequestId, ServerLine};
use flui_protocol::error::{ErrorCode, ErrorObject, Retry};
use flui_protocol::framing::{BlobId, Frame, LineReader};
use flui_protocol::input::PointerDevice;
use flui_protocol::method;
use flui_protocol::session::{
    AppDescription, Capabilities, ClientRole, Epoch, HelloReply, Isolation, Placement,
};
use flui_protocol::tree::Tree;
use flui_protocol::version::PROTOCOL_VERSION;
use flui_protocol::window::Screenshot;
use serde_json::Value;

use crate::coordinates::WindowGeometry;
use crate::error::{Error, Result};
use crate::lane::{
    AccessibilityApi, ActingInput, ActivityGuard, DeliveryCount, ForeignInput, Lane,
    LaneCapabilities, PositionFidelity,
};
use crate::pixels::Image;
use crate::steps::OsEvent;

/// What a [`ScriptedLane`] was asked to do, read from the test's side.
#[derive(Debug, Clone, Default)]
pub struct LaneLog {
    sent: Arc<CrossThreadMutex<Vec<OsEvent>>>,
    releases: Arc<AtomicUsize>,
    armed: Arc<AtomicUsize>,
}

impl LaneLog {
    /// The events the lane sent, in order.
    #[must_use]
    pub fn sent(&self) -> Vec<OsEvent> {
        self.sent.lock().clone()
    }

    /// How many times the lane released everything it held.
    #[must_use]
    pub fn releases(&self) -> usize {
        self.releases.load(Ordering::SeqCst)
    }

    /// How many times its guard was armed.
    #[must_use]
    pub fn arms(&self) -> usize {
        self.armed.load(Ordering::SeqCst)
    }
}

/// A user-activity guard that reports foreign input once its lane has sent a set number of
/// events.
#[derive(Debug)]
pub struct ScriptedGuard {
    after: Option<(usize, String)>,
    sent: Arc<CrossThreadMutex<Vec<OsEvent>>>,
    armed: Arc<AtomicUsize>,
    watching: bool,
    reported: bool,
}

impl ActivityGuard for ScriptedGuard {
    fn arm(&mut self) -> Result<()> {
        self.armed.fetch_add(1, Ordering::SeqCst);
        self.watching = true;
        Ok(())
    }

    fn foreign_input(&mut self) -> Option<ForeignInput> {
        let (after, description) = self.after.as_ref()?;
        let sent = self.sent.lock().len();
        if !self.watching || sent < *after || self.reported {
            return None;
        }
        self.reported = true;
        Some(ForeignInput::new(description.clone()))
    }

    fn disarm(&mut self) {
        self.watching = false;
    }
}

/// What a [`ScriptedLane`]'s OS shows of a window when it is captured: an image for each
/// capture, made from the window's placement.
pub type Screen = Box<dyn FnMut(&Placement) -> Result<Image> + Send>;

/// An OS lane that sends nothing anywhere: see the [module docs](self).
pub struct ScriptedLane {
    isolation: Isolation,
    guard: Option<ScriptedGuard>,
    log: LaneLog,
    /// The capability its check names when it refuses every sequence.
    refuses: Option<String>,
    /// How many of its next releases fail, as an OS that refuses them does.
    failing_releases: usize,
    /// Whether its sends time out, as a tool on the host that stops answering does.
    hanging_sends: bool,
    /// How many keystrokes of text it types before the window loses the focus, typing text one
    /// keystroke per character; it types text as one input without one.
    keystrokes_before_focus_lost: Option<usize>,
    /// The person's input that takes the focus then, for its guard to report.
    focus_taken_by: Option<String>,
    /// Whether its releases panic, as a lane's code or a log subscriber can.
    panicking_releases: bool,
    /// Whether it panics as it is dropped, with a payload whose own destructor panics too.
    panicking_drop: bool,
    /// What its captures show; it captures nothing without one.
    screen: Option<Screen>,
    /// The API it reads the OS tree through, and how it answers each read; it reads none
    /// without one.
    tree: Option<(AccessibilityApi, TreeRead)>,
    /// How often it still finds no window when it looks for one.
    misses: usize,
}

/// How a [`ScriptedLane`] answers a read of the OS tree, from the app's tree it is handed.
pub type TreeRead = Box<dyn FnMut(&Tree) -> Result<Tree> + Send>;

impl Drop for ScriptedLane {
    fn drop(&mut self) {
        if self.panicking_drop {
            std::panic::panic_any(UnwindingPayload);
        }
    }
}

/// The payload a [`ScriptedLane`] that panics as it is dropped unwinds with: its own destructor
/// panics too, as a payload the driver does not own may.
struct UnwindingPayload;

impl Drop for UnwindingPayload {
    fn drop(&mut self) {
        std::panic::resume_unwind(Box::new(
            "the scripted lane's panic payload panics as it drops",
        ));
    }
}

impl std::fmt::Debug for ScriptedLane {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ScriptedLane")
            .field("isolation", &self.isolation)
            .field("guard", &self.guard)
            .field("log", &self.log)
            .field("refuses", &self.refuses)
            .field("captures", &self.screen.is_some())
            .finish_non_exhaustive()
    }
}

impl ScriptedLane {
    /// A lane whose input lands in `isolation`, with no guard, and the log of what it is asked.
    #[must_use]
    pub fn new(isolation: Isolation) -> (Self, LaneLog) {
        let log = LaneLog::default();
        (
            Self {
                isolation,
                guard: None,
                log: log.clone(),
                refuses: None,
                failing_releases: 0,
                panicking_releases: false,
                panicking_drop: false,
                hanging_sends: false,
                keystrokes_before_focus_lost: None,
                focus_taken_by: None,
                screen: None,
                tree: None,
                misses: 0,
            },
            log,
        )
    }

    /// Whose captures of a window are what `screen` makes of its placement, each time.
    #[must_use]
    pub fn screen(
        mut self,
        screen: impl FnMut(&Placement) -> Result<Image> + Send + 'static,
    ) -> Self {
        self.screen = Some(Box::new(screen));
        self
    }

    /// Whose releases panic, each still counted in the log.
    #[must_use]
    pub fn panicking_releases(mut self) -> Self {
        self.panicking_releases = true;
        self
    }

    /// Which panics as it is dropped, as a lane's code can, with a payload whose own destructor
    /// panics too: what a lane's owner must destroy under containment.
    #[must_use]
    pub fn panicking_on_drop(mut self) -> Self {
        self.panicking_drop = true;
        self
    }

    /// Whose next `count` releases fail, each still counted in the log.
    #[must_use]
    pub fn failing_releases(mut self, count: usize) -> Self {
        self.failing_releases = count;
        self
    }

    /// Whose every send times out, as a tool on the host that stops answering does: the event
    /// may have reached the OS.
    #[must_use]
    pub fn hanging_sends(mut self) -> Self {
        self.hanging_sends = true;
        self
    }

    /// Typing text one keystroke per character, as a desktop lane types it, and losing the
    /// window's focus after `keystrokes` of them: text cut part way, each keystroke typed said to
    /// the run ([`Lane::send_counted`]). A text cut part way is not logged as sent, since it did
    /// not go out whole; a hanging send answers before any keystroke.
    #[must_use]
    pub fn losing_focus_after_keystrokes(mut self, keystrokes: usize) -> Self {
        self.keystrokes_before_focus_lost = Some(keystrokes);
        self
    }

    /// With a guard that reports `description`, a person's input, once the focus is lost
    /// ([`Self::losing_focus_after_keystrokes`]): the person took it while the text was typed.
    #[must_use]
    pub fn focus_taken_by(mut self, description: impl Into<String>) -> Self {
        self.focus_taken_by = Some(description.into());
        self.guarded()
    }

    /// Whose check refuses every sequence as not supported, naming `capability`, as a lane
    /// refuses a key it has no code for.
    #[must_use]
    pub fn refusing(mut self, capability: impl Into<String>) -> Self {
        self.refuses = Some(capability.into());
        self
    }

    /// Reading the OS tree through `api`, each read answered by `read` from the app's tree the
    /// driver hands it ([`Lane::read_tree`]).
    #[must_use]
    pub fn reading_tree(mut self, api: AccessibilityApi, read: TreeRead) -> Self {
        self.tree = Some((api, read));
        self
    }

    /// Which finds no window the first `looks` times it is asked where the window is
    /// ([`Lane::locate_window`]), nor reads or captures one until then: an app that answers before
    /// its first frame puts the window on the screen.
    #[must_use]
    pub fn finding_no_window_for(mut self, looks: usize) -> Self {
        self.misses = looks;
        self
    }

    /// With a guard that reports no foreign input.
    #[must_use]
    pub fn guarded(mut self) -> Self {
        self.guard = Some(self.make_guard(None));
        self
    }

    /// With a guard that reports `description` once the lane has sent `events` events.
    #[must_use]
    pub fn foreign_input_after(mut self, events: usize, description: impl Into<String>) -> Self {
        self.guard = Some(self.make_guard(Some((events, description.into()))));
        self
    }

    /// Whether the scripted OS answers a send of `event` at all: a composition is refused, as
    /// `capabilities` says, and every send times out with `hanging_sends`.
    fn answers(&self, event: &OsEvent) -> Result<()> {
        if matches!(event, OsEvent::Composition(_)) {
            return Err(crate::lane::no_composition(self.name()));
        }
        if self.hanging_sends {
            return Err(Error::Timeout {
                awaited: crate::error::AwaitedCondition::Host,
                effect: Some(Effect::new(EffectKind::MayHaveRun)),
                message: "the scripted OS did not answer the send".into(),
                retry: Retry::Never,
            });
        }
        Ok(())
    }

    /// Refuses while the window is not on the scripted screen.
    fn shows_window(&self) -> Result<()> {
        if self.misses == 0 {
            return Ok(());
        }
        Err(Error::NotFound {
            message: "the scripted screen shows no window".into(),
            candidates: Vec::new(),
            effect: None,
            retry: Retry::WhenAppears,
        })
    }

    /// Log `event` as sent whole.
    fn log_sent(&self, event: &OsEvent) {
        self.log.sent.lock().push(event.clone());
    }

    fn make_guard(&self, after: Option<(usize, String)>) -> ScriptedGuard {
        ScriptedGuard {
            after,
            sent: Arc::clone(&self.log.sent),
            armed: Arc::clone(&self.log.armed),
            watching: false,
            reported: false,
        }
    }
}

impl Lane for ScriptedLane {
    fn name(&self) -> &'static str {
        "scripted"
    }

    fn capabilities(&self) -> LaneCapabilities {
        let capabilities = LaneCapabilities::new(
            vec![PointerDevice::Mouse, PointerDevice::Touch],
            true,
            self.isolation,
            PositionFidelity::Exact,
        );
        match &self.tree {
            Some((api, _)) => capabilities.accessibility(*api),
            None => capabilities,
        }
    }

    fn read_tree(&mut self, placement: &Placement, app: &Tree) -> Result<Tree> {
        let _ = placement;
        self.shows_window()?;
        match self.tree.as_mut() {
            Some((_, read)) => read(app),
            None => Err(Error::not_supported(
                "os_accessibility_tree",
                "the scripted lane was given no tree to read",
            )),
        }
    }

    fn guard(&mut self) -> Option<&mut dyn ActivityGuard> {
        self.guard
            .as_mut()
            .map(|guard| guard as &mut dyn ActivityGuard)
    }

    /// The window at the screen's origin: the scripted screen is the window.
    fn locate_window(&mut self, placement: &Placement) -> Result<WindowGeometry> {
        let shown = self.shows_window();
        self.misses = self.misses.saturating_sub(1);
        shown?;
        Ok(WindowGeometry::new(
            flui_protocol::geometry::LogicalPoint::new(0.0, 0.0),
            placement.size,
            placement.scale,
        ))
    }

    fn check(&mut self, events: &[OsEvent]) -> Result<()> {
        match &self.refuses {
            Some(capability) => Err(Error::not_supported(
                capability.clone(),
                format!("the scripted lane refuses all {} events", events.len()),
            )),
            None => Ok(()),
        }
    }

    fn send(&mut self, event: &OsEvent) -> Result<()> {
        self.answers(event)?;
        self.log_sent(event);
        Ok(())
    }

    fn send_counted(&mut self, event: &OsEvent, delivery_count: &mut DeliveryCount) -> Result<()> {
        // Typed one keystroke per character: the OS answers before any keystroke, and one budget
        // across the lane's events is spent where it is held.
        if matches!(event, OsEvent::Text(_)) && self.keystrokes_before_focus_lost.is_some() {
            self.answers(event)?;
        }
        if let (OsEvent::Text(text), Some(left)) =
            (event, self.keystrokes_before_focus_lost.as_mut())
        {
            for _ in text.chars() {
                let typed = delivery_count.send(&ActingInput, || {
                    if *left == 0 {
                        return Err(Error::NotForeground {
                            message: "the scripted window lost the focus: the input is not sent \
                                      there"
                                .into(),
                            retry: flui_protocol::error::ErrorCode::NotForeground.default_retry(),
                        });
                    }
                    *left -= 1;
                    Ok(())
                });
                if typed.is_err()
                    && let Some(who) = self.focus_taken_by.take()
                    && let Some(guard) = self.guard.as_mut()
                {
                    guard.after = Some((0, who));
                }
                typed?;
            }
            self.log_sent(event);
            return Ok(());
        }
        delivery_count
            .send(event, || self.send(event))
            .map_err(Error::from)
    }

    fn capture_window(&mut self, placement: &Placement) -> Result<Image> {
        self.shows_window()?;
        match self.screen.as_mut() {
            Some(screen) => screen(placement),
            None => Err(Error::not_supported(
                "os_capture",
                "the scripted lane was given no screen to capture",
            )),
        }
    }

    fn release_all(&mut self) -> Result<()> {
        self.log.releases.fetch_add(1, Ordering::SeqCst);
        assert!(
            !self.panicking_releases,
            "the scripted lane's release panics"
        );
        if self.failing_releases > 0 {
            self.failing_releases -= 1;
            return Err(Error::ReleaseFailed {
                lane: self.name().to_owned(),
                held: vec!["Control".to_owned()],
                message: "the scripted OS refused the release".into(),
                first: None,
            });
        }
        Ok(())
    }
}

/// End an armed Windows guard's watching thread from outside, as a watcher that dies under the
/// guard does; whether there was one to end.
#[cfg(windows)]
pub fn end_guard_watcher(guard: &crate::lane::windows::WindowsGuard) -> bool {
    guard.end_watcher()
}

/// How a [`ScriptedAgent`] answers one request.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub enum Reply {
    /// With this result.
    Result(Value),
    /// With this error.
    Error(ErrorObject),
    /// With this result, then closing the connection.
    ResultThenClose(Value),
    /// With `result`, then sending each of `lines` (event lines, say), then doing what `then`
    /// says.
    ResultThenLines {
        /// The answer.
        result: Value,
        /// The lines sent after it, in order.
        lines: Vec<Value>,
        /// What the stand-in does once they are sent.
        then: AfterLines,
    },
    /// With `result`, then writing `bytes` as they are (an unfinished line, say), then closing
    /// the connection.
    ResultThenBytes {
        /// The answer.
        result: Value,
        /// What is written after it, with no newline added.
        bytes: Vec<u8>,
    },
    /// With this capture, as an app's agent answers one: its pixels follow, numbered on the
    /// connection.
    Screenshot(Screenshot),
    /// By sending each of `lines` (event lines, say), then `result`: the driver reads every one
    /// of them while it waits for its answer.
    LinesThenResult {
        /// The lines sent before the answer, in order.
        lines: Vec<Value>,
        /// The answer.
        result: Value,
    },
    /// With this error once its client withdraws it, and not before (ADR-0421 §4): a wait that
    /// never holds, say.
    ErrorOnceWithdrawn(ErrorObject),
    /// By closing the connection, unanswered.
    Close,
}

/// What a [`ScriptedAgent`] does once it has sent the lines of a [`Reply::ResultThenLines`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum AfterLines {
    /// Serves the next request.
    Serve,
    /// Closes the connection.
    Close,
    /// Reads nothing for this long, then closes the connection: an app that stopped reading.
    StopReading(Duration),
}

/// The script of a [`ScriptedAgent`]: the answer to each request, by its method and parameters.
pub type Script = Box<dyn FnMut(&str, &Value) -> Reply + Send>;

/// A stand-in for an app's agent on a local socket: see the [module docs](self).
pub struct ScriptedAgent {
    endpoint: String,
    token: String,
    thread: Option<JoinHandle<io::Result<()>>>,
    /// Lines written whole, shared with the serving thread.
    written: Arc<AtomicUsize>,
    /// The role its client said hello in, shared with the serving thread.
    role: Arc<CrossThreadMutex<Option<ClientRole>>>,
    /// Whether a request that asks is told that it is queued, shared with the serving thread.
    tells_queued: Arc<AtomicBool>,
}

impl ScriptedAgent {
    /// Serve one connection at a fresh endpoint on a thread of its own, introducing itself as
    /// serving `methods`.
    ///
    /// # Errors
    ///
    /// When the endpoint cannot be bound.
    pub fn start(methods: &[&str], script: Script) -> Result<Self> {
        let mut capabilities = Capabilities::default();
        capabilities.methods = methods.iter().map(|method| (*method).to_owned()).collect();
        Self::start_with(capabilities, script)
    }

    /// As [`Self::start`], introducing itself with `capabilities`: the recording layers it
    /// serves among them.
    ///
    /// # Errors
    ///
    /// When the endpoint cannot be bound.
    pub fn start_with(capabilities: Capabilities, script: Script) -> Result<Self> {
        Self::start_run(only_run(), 1, capabilities, script)
    }

    /// Serve one connection whose hello is answered with `refusal`: an app whose driver's seat
    /// another client has, say.
    ///
    /// # Errors
    ///
    /// When the endpoint cannot be bound.
    pub fn start_refusing(refusal: ErrorObject) -> Result<Self> {
        Self::start_greeting(
            1,
            ServerLine::refusal(refusal),
            Box::new(|_, _| Reply::Close),
        )
    }

    /// As [`Self::start_with`], introducing itself as run `epoch` of the app and serving this many
    /// connections beside one another, as an app does
    /// for a client that reads on one and acts on another. One script answers them all.
    ///
    /// # Errors
    ///
    /// When the endpoint cannot be bound.
    pub fn start_run(
        epoch: Epoch,
        connections: usize,
        capabilities: Capabilities,
        script: Script,
    ) -> Result<Self> {
        let hello = scripted_hello(epoch, capabilities);
        Self::start_greeting(connections, hello, script)
    }

    /// Answers the hello of each connection with `hello`.
    fn start_greeting(
        connections: usize,
        hello: ServerLine<Value>,
        script: Script,
    ) -> Result<Self> {
        let place = crate::launch::EndpointPlace::new()?;
        let token = crate::launch::launch_token()?;
        let listener = listen(&place.address)?;
        let endpoint = place.address.clone();
        let served_token = token.clone();
        let written = Arc::new(AtomicUsize::new(0));
        let counted = Arc::clone(&written);
        let role = Arc::new(CrossThreadMutex::new(None));
        let admitted = Arc::clone(&role);
        let tells_queued = Arc::new(AtomicBool::new(true));
        let tells = Arc::clone(&tells_queued);
        let thread = thread::Builder::new()
            .name("flui-driver-scripted-agent".into())
            .spawn(move || {
                let script = CrossThreadMutex::new(script);
                let served = thread::scope(|scope| {
                    let mut serving = Vec::new();
                    for _ in 0..connections {
                        let stream = accept(&listener)?;
                        serving.push(scope.spawn(|| {
                            let said = Said {
                                hello: &hello,
                                tells_queued: &tells,
                                written: &counted,
                            };
                            serve(stream, &served_token, said, &script, &admitted)
                        }));
                    }
                    serving.into_iter().try_for_each(|one| {
                        one.join()
                            .unwrap_or_else(|payload| std::panic::resume_unwind(payload))
                    })
                });
                // The socket's directory (Unix) is removed once the connections were served.
                drop(place);
                served
            })?;
        Ok(Self {
            endpoint,
            token,
            thread: Some(thread),
            written,
            role,
            tells_queued,
        })
    }

    /// From here on no request is told that it is queued, though it asks: an app whose window has yet to
    /// take the client in. One that tells says so before its script is asked for the answer.
    pub fn queue_nothing(&self) {
        self.tells_queued.store(false, Ordering::SeqCst);
    }

    /// How many lines it has written whole so far, the hello's answer included.
    #[must_use]
    pub fn lines_written(&self) -> usize {
        self.written.load(Ordering::SeqCst)
    }

    /// The role its client said hello in, `None` while none has.
    #[must_use]
    pub fn role(&self) -> Option<ClientRole> {
        *self.role.lock()
    }

    /// The endpoint, as a driver attaches to it.
    #[must_use]
    pub fn endpoint(&self) -> crate::connection::socket::Endpoint {
        crate::connection::socket::Endpoint::Local(self.endpoint.clone())
    }

    /// The token it admits.
    #[must_use]
    pub fn token(&self) -> &str {
        &self.token
    }

    /// Wait at most `within` for the connection it served to end: the driver closed it, or the
    /// script did.
    ///
    /// # Errors
    ///
    /// [`Error::Protocol`] when the connection is still open after `within`; the serving thread's
    /// failure.
    ///
    /// # Panics
    ///
    /// Resumes the serving thread's panic.
    pub fn join(mut self, within: Duration) -> Result<()> {
        let Some(thread) = self.thread.take() else {
            return Ok(());
        };
        let deadline = Instant::now() + within;
        while !thread.is_finished() {
            if Instant::now() >= deadline {
                return Err(Error::Protocol {
                    message: format!(
                        "the stand-in still holds its connection after {} ms",
                        within.as_millis()
                    ),
                });
            }
            #[expect(
                clippy::disallowed_methods,
                reason = "ADR-0634: std joins a thread without a limit or not at all"
            )]
            thread::sleep(Duration::from_millis(5));
        }
        match thread.join() {
            Ok(served) => Ok(served?),
            Err(payload) => std::panic::resume_unwind(payload),
        }
    }
}

impl std::fmt::Debug for ScriptedAgent {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ScriptedAgent")
            .field("endpoint", &self.endpoint)
            .finish_non_exhaustive()
    }
}

fn listen(address: &str) -> io::Result<interprocess::local_socket::Listener> {
    use interprocess::local_socket::ListenerOptions;
    ListenerOptions::new()
        .name(crate::connection::socket::local_name(address)?)
        .create_sync()
}

/// The next connection to `listener`.
fn accept(
    listener: &interprocess::local_socket::Listener,
) -> io::Result<interprocess::local_socket::Stream> {
    use interprocess::local_socket::traits::ListenerExt as _;
    listener
        .incoming()
        .next()
        .ok_or_else(|| io::Error::other("the listener ended"))?
}

/// What a stand-in says of itself, whatever its script answers.
#[derive(Clone, Copy)]
struct Said<'a> {
    hello: &'a ServerLine<Value>,
    tells_queued: &'a AtomicBool,
    /// How many lines it wrote whole.
    written: &'a AtomicUsize,
}

/// Serves `stream` until it closes or the script closes it.
#[expect(
    clippy::needless_pass_by_value,
    reason = "the connection closes when it was served"
)]
fn serve(
    stream: interprocess::local_socket::Stream,
    token: &str,
    said: Said<'_>,
    script: &CrossThreadMutex<Script>,
    presented_role: &CrossThreadMutex<Option<ClientRole>>,
) -> io::Result<()> {
    let Said {
        hello,
        tells_queued,
        written,
    } = said;
    // `&Stream` reads and writes, so the loop reads and writes through two shared borrows.
    let (mut reading, mut writing) = (&stream, &stream);
    let mut lines = LineReader::new(crate::connection::MAX_REPLY);
    let mut chunk = vec![0_u8; 8192];
    let mut admitted: Option<ClientRole> = None;
    let mut withheld_reply = WithheldReply::default();
    let greeted = match hello {
        ServerLine::Hello { hello } => Some(hello.epoch),
        _ => None,
    };
    let mut payloads = 0;
    loop {
        let line = loop {
            match lines.next_line() {
                Ok(Some(line)) => break line,
                Ok(None) => {}
                Err(_) => return Ok(()),
            }
            let read = match reading.read(&mut chunk) {
                Ok(read) => read,
                // The driver went: a pipe reports it as broken rather than ended.
                Err(error)
                    if matches!(
                        error.kind(),
                        io::ErrorKind::BrokenPipe
                            | io::ErrorKind::ConnectionReset
                            | io::ErrorKind::ConnectionAborted
                    ) =>
                {
                    0
                }
                Err(error) => return Err(error),
            };
            if read == 0 {
                return Ok(());
            }
            lines.push(&chunk[..read]);
        };
        let mut after = AfterLines::Serve;
        let mut before: Vec<Value> = Vec::new();
        let mut then: Vec<Value> = Vec::new();
        let mut raw: Vec<u8> = Vec::new();
        let answer = if let Some(role) = admitted {
            let request = match serde_json::from_slice::<ClientLine<Value>>(&line) {
                Ok(ClientLine::Request(request)) => request,
                Ok(ClientLine::Cancel(withdrawn)) => {
                    if let Some(answer) = withheld_reply.withdrawn(&withdrawn.cancel) {
                        write_line(writing, &answer, written)?;
                    }
                    continue;
                }
                Ok(_) | Err(_) => return Ok(()),
            };
            let refused = greeted
                .and_then(|epoch| not_meant_for(epoch, &request))
                .or_else(|| {
                    method::find(&request.method)
                        .is_some_and(|row| !role.may_call(row.effect))
                        .then(|| ErrorObject::new(ErrorCode::NotDriver, "an observer only reads"))
                });
            let is_queued = refused.is_none() && tells_queued.load(Ordering::SeqCst);
            if request.tells_queued && is_queued {
                write_line(writing, &queued(&request.id), written)?;
            }
            let reply = match refused {
                Some(refused) => Reply::Error(refused),
                None => script.lock()(&request.method, &request.params),
            };
            match reply {
                Reply::Result(result) => ServerLine::answer(request.id, Ok(result)),
                Reply::Error(error) => ServerLine::answer(request.id, Err(error)),
                Reply::ResultThenClose(result) => {
                    after = AfterLines::Close;
                    ServerLine::answer(request.id, Ok(result))
                }
                Reply::ResultThenLines {
                    result,
                    lines,
                    then: next,
                } => {
                    after = next;
                    then = lines;
                    ServerLine::answer(request.id, Ok(result))
                }
                Reply::ResultThenBytes { result, bytes } => {
                    after = AfterLines::Close;
                    raw = bytes;
                    ServerLine::answer(request.id, Ok(result))
                }
                Reply::Screenshot(shot) => {
                    let (result, payload) = announced(shot, &mut payloads)?;
                    raw = payload.into_runs().concat();
                    ServerLine::answer(request.id, Ok(result))
                }
                Reply::LinesThenResult { lines, result } => {
                    before = lines;
                    ServerLine::answer(request.id, Ok(result))
                }
                Reply::ErrorOnceWithdrawn(error) => {
                    withheld_reply.hold(request.id, error);
                    continue;
                }
                Reply::Close => return Ok(()),
            }
        } else {
            let presented = serde_json::from_slice::<Greeting>(&line)
                .ok()
                .filter(|greeting| greeting.hello.token == token);
            let Some(greeting) = presented else {
                return Ok(());
            };
            admitted = Some(greeting.hello.role);
            *presented_role.lock() = admitted;
            hello.clone()
        };
        let answer = serde_json::to_value(&answer).map_err(io::Error::other)?;
        // Handed to the OS, never flushed: flushing a Windows pipe waits until the driver has read
        // everything, and a driver that stops reading would hold the stand-in.
        for line in before
            .into_iter()
            .chain(std::iter::once(answer))
            .chain(then)
        {
            write_line(writing, &line, written)?;
        }
        writing.write_all(&raw)?;
        match after {
            AfterLines::Serve => {}
            AfterLines::Close => return Ok(()),
            AfterLines::StopReading(hold) => {
                #[expect(
                    clippy::disallowed_methods,
                    reason = "ADR-0634: the stand-in stops reading for as long as the test says"
                )]
                thread::sleep(hold);
                return Ok(());
            }
        }
    }
}

/// The word of a stand-in that request `id` is queued, said before its script is asked what comes of it.
fn queued(id: &RequestId) -> ServerLine<Value> {
    ServerLine::Queued { queued: id.clone() }
}

/// The request a stand-in holds until its client withdraws it, and the error it then answers.
#[derive(Default)]
struct WithheldReply(Option<(RequestId, ErrorObject)>);

impl WithheldReply {
    fn hold(&mut self, id: RequestId, error: ErrorObject) {
        self.0 = Some((id, error));
    }

    /// The answer to request `id`, which its client withdrew, when it is the one held.
    fn withdrawn(&mut self, id: &RequestId) -> Option<ServerLine<Value>> {
        self.0
            .take_if(|(held, _)| held == id)
            .map(|(id, error)| ServerLine::answer(id, Err(error)))
    }
}

/// Writes `line` whole, one more of those `written`.
fn write_line(
    mut writing: impl io::Write,
    line: &impl serde::Serialize,
    written: &AtomicUsize,
) -> io::Result<()> {
    let mut bytes = serde_json::to_vec(line).map_err(io::Error::other)?;
    bytes.push(b'\n');
    writing.write_all(&bytes)?;
    written.fetch_add(1, Ordering::SeqCst);
    Ok(())
}

/// The answer to a capture of `shot` and the payload behind it, one more than the `sent` before.
fn announced(shot: Screenshot, sent: &mut u64) -> io::Result<(Value, Frame)> {
    *sent += 1;
    let id = BlobId::new(*sent);
    let (shot, bytes) = shot.announced(id);
    let answer = serde_json::to_value(shot).map_err(io::Error::other)?;
    Ok((answer, Frame::Payload { id, bytes }))
}

/// The hello a stand-in agent answers with, introducing itself as run `epoch` of the app this
/// process is, with `capabilities`.
fn scripted_hello(epoch: Epoch, capabilities: Capabilities) -> ServerLine<Value> {
    let app = AppDescription::new("scripted", "scripted").with_pid(std::process::id());
    ServerLine::hello(
        HelloReply::new(PROTOCOL_VERSION, epoch)
            .app(app)
            .capabilities(capabilities),
    )
}

/// The run of a stand-in that nothing replaces.
fn only_run() -> Epoch {
    Epoch::try_new(|| Ok::<_, Infallible>(1)).expect("BUG: one is not zero")
}

/// Why a stand-in that is run `epoch` does not answer `request`: the driver means each of its
/// requests for the run it greeted.
fn not_meant_for(epoch: Epoch, request: &Request<Value>) -> Option<ErrorObject> {
    let unmeant = || ErrorObject::new(ErrorCode::Stale, "the request names no run");
    request
        .check_run(epoch)
        .err()
        .or_else(|| request.epoch.is_none().then(unmeant))
}
