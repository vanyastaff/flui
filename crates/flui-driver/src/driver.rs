//! The [`Driver`]: one target, its connection, its session policy, and every method of the table.
//!
//! The agent's methods (`ServedBy::Agent`) go to the app as they are; the driver's own
//! (`ServedBy::Driver`), and a gesture on the `os` path or one the app's agent does not answer,
//! are composed here from them ([`crate::compose`]); a lane's need one attached. [`Driver::call`] reaches all of them by type, [`Driver::call_value`] by wire name, so
//! every front end reaches the same set (ADR-0238 §1).

use std::any::Any;
use std::fmt;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use flui_protocol::app::{AppConfigReading, AppMemoryReading};
use flui_protocol::audit::TextScaleParams;
use flui_protocol::check::CheckParams;
use flui_protocol::error::HandleKind;
use flui_protocol::events::Event;
use flui_protocol::explore::ExploreParams;
use flui_protocol::input::{InputParams, InputPath, InputPolicy, PointerDevice};
use flui_protocol::locator::{DerivedLocator, LocatorParams};
use flui_protocol::method::{self, Authority, ElementLocator, Method, ServedBy};
use flui_protocol::perf::{PerfExplainParams, PerfExplanation};
use flui_protocol::session::{
    AppDescription, AttachReply, Capabilities, ClientRole, CloseReply, Empty, HelloReply, Isolation,
};
use flui_protocol::tree::{ElementRef, WindowId};
use flui_protocol::version::ProtocolVersion;
use flui_protocol::wait::{FramesParams, SettledParams, WaitParams};
use flui_protocol::window::{Pixels, Screenshot, Windows};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

use flui_foundation::panic::{FirstPanic, catch};

use crate::connection::{Call, EVENT_ROOM, Events, OnceQueued, Reply, TRACE_EVENT_ROOM, Transport};
use crate::error::{Error, Result};
use crate::interrupt::Interrupt;
use crate::lane::{Lane, LaneWorker};
use crate::launch::{AppProcess, Launch};
use crate::os_input::OsInputLock;
use crate::scenario::Scenario;
use crate::time_line::{Reach, TimeLine};
use crate::trace::{self, TraceOptions, TraceSummary, TraceWriter};
use crate::window::Window;
use flui_protocol::report::Report;

/// How long past the agent's own reply bound a call over a socket waits before it calls the app
/// unresponsive: the agent answers `timeout` itself after 5 s, so this fires only for a peer that
/// stopped serving.
const SOCKET_MARGIN: Duration = Duration::from_secs(10);

/// The agent's reply bound (`Limits::reply_timeout` of the app's agent).
const AGENT_REPLY: Duration = Duration::from_secs(5);

/// How long the run that started an app may hold a call for a build: that of a workspace
/// whose dependencies changed takes minutes.
const RUN_HOLDS: Duration = Duration::from_mins(10);

/// How long an action may take to find its element actionable, and an expectation to hold, when
/// the call names no timeout.
pub(crate) const DEFAULT_TIMEOUT: Duration = flui_protocol::client::EXPECT_LIMIT;

/// How often an app that shows no window yet, or a lane that does not find one yet, is asked again.
pub(crate) const WINDOW_RETRY: Duration = Duration::from_millis(50);

/// The most windows a trace takes for the app's first as it starts, each closed before it was recorded.
const FIRST_WINDOWS: u32 = 4;

/// How many windows in a row [`Driver::settle`] waits for, where each closes or opens another as it settles.
const TOP_TURNS: u32 = 5;

/// How many windows a session keeps a time line of. That of another is read from the app again.
const TIME_LINES: usize = 4;

/// How often [`Driver::explain_frames`] reads on in a time line that has more: a full one of the smallest
/// frames takes 16.
const READS: u32 = 20;

/// How long it goes on doing so.
const READING: Duration = Duration::from_secs(5);

/// One target driven through one connection: the app's methods go to its agent as they are, the
/// driver's are composed from them, and a lane's need one attached.
///
/// `Send` but not `Sync`: a front end that needs concurrency puts it behind a worker. Its methods
/// are synchronous.
pub struct Driver {
    connection: Box<dyn Transport>,
    /// What the agent introduced itself with when the session connected.
    hello: HelloReply,
    /// The process a launch started, ended with the session.
    process: Option<AppProcess>,
    /// Whether the session launched the page it drives (a web build in a browser of its own),
    /// which ends with it as a launched process does.
    launched_page: bool,
    /// Where the target's own input lands: in process, or the desktop of a launched app.
    target_isolation: Isolation,
    policy: InputPolicy,
    lane: Option<LaneWorker>,
    /// What the person let the front end reach beside the app: every authority until
    /// [`Self::restrict_to`] takes some away.
    authorities: Vec<Authority>,
    /// The OS-input lock's file, when not this user's default.
    os_lock_path: Option<PathBuf>,
    /// Held from the session's first OS event to its end.
    os_lock: Option<OsInputLock>,
    scenario: Option<Scenario>,
    announced: bool,
    announcements: Vec<String>,
    /// How long a call waits past what the app may hold it.
    reply_budget: Duration,
    /// Raised by those who wait for the calls being made, once they stop.
    interrupts: Vec<Interrupt>,
    /// Whether the call being made is answered rather than withdrawn once one is raised.
    outlasts_interrupts: bool,
    /// Whom the next call to the agent tells once the app queued it.
    queued: Option<OnceQueued>,
    pub(crate) timeout: Duration,
    /// The trace being recorded, between `start_trace` and `finish_trace`.
    trace: Option<TraceWriter>,
    /// How deep the call being run is in commands: only the outermost is a trace's command.
    command_depth: u32,
    /// The time lines of the lease's spans as far as they were read, the one asked for last at the end:
    /// `perf.explain` reads on from there. Each goes with its span.
    time_lines: Vec<TimeLine>,
    /// Whether a sink takes the events, so none reaches this session.
    has_sink: bool,
    /// Events a trace took from the connection that are the caller's to take.
    kept_events: Events,
    /// The window the driver drives as a [`flui_protocol::client::Connection`], resolved at the
    /// connection's first call and kept for the session.
    connection_window: Option<WindowId>,
    /// How long the session holds out for the app's first window with content, once: as long as it
    /// waited for the app itself, and not at all in process, where no window opens while the caller
    /// waits, nor after the first look that held out.
    window_wait: Duration,
}

impl Driver {
    /// Start `launch`'s app and connect to its agent.
    ///
    /// # Errors
    ///
    /// [`Error::NotSupported`] naming the lane an artifact needs; the app's failure to start or to
    /// answer at its endpoint in time, with its exit code when it exited first ([`Error::Gone`]); the
    /// agent refusing the hello.
    pub fn launch(launch: Launch) -> Result<Self> {
        match launch.target {
            #[cfg(feature = "headless")]
            crate::launch::Target::Headless(headless) => {
                let budget = headless.reply_timeout + Duration::from_secs(1);
                let (connection, hello) =
                    crate::connection::in_process::InProcess::start(*headless)?;
                Ok(Self::new(
                    Box::new(connection),
                    hello,
                    None,
                    Isolation::InProcess,
                    budget,
                ))
            }
            #[cfg(feature = "chrome")]
            crate::launch::Target::Artifact(crate::launch::Artifact::WasmBundle(ref bundle)) => {
                let token = crate::launch::launch_token()?;
                let (session, lines) =
                    crate::lane::chrome::launch(bundle, launch.viewport_size(), &token)?;
                let mut driver = Self::page(session, lines, &token, launch.connect_timeout())?;
                driver.launched_page = true;
                Ok(driver)
            }
            _ => Self::launch_process(&launch),
        }
    }

    /// The session of a page's agent over `session`, with the Chrome lane on its tab.
    #[cfg(feature = "chrome")]
    pub(crate) fn page(
        session: crate::lane::chrome::devtools::Session,
        lines: crate::lane::chrome::devtools::PageLines,
        token: &str,
        wait: Duration,
    ) -> Result<Self> {
        let lane = crate::lane::chrome::ChromeLane::new(session.clone());
        let (connection, hello) =
            crate::connection::page::PageConnection::connect(session, lines, token, wait)?;
        Self::new(
            Box::new(connection),
            hello,
            None,
            Isolation::HeadlessBrowser,
            AGENT_REPLY + SOCKET_MARGIN,
        )
        .waiting_for_a_window(wait)
        .with_lane(lane)
    }

    #[cfg(any(unix, windows))]
    fn launch_process(launch: &Launch) -> Result<Self> {
        use crate::connection::socket::{Endpoint, SocketConnection};

        let executable = launch.executable_path()?;
        let launched = launch.spawn(&executable)?;
        let mut process = launched.process;
        let endpoint = Endpoint::Local(launched.endpoint.clone());
        let connected = SocketConnection::connect(
            &endpoint,
            &launched.token,
            ClientRole::Driver,
            launch.connect_timeout(),
            launch.interrupt(),
            &mut || process.is_running(),
        );
        match connected {
            Ok((connection, hello)) => Ok(Self::new(
                Box::new(connection),
                hello,
                Some(process),
                Isolation::Shared,
                AGENT_REPLY + SOCKET_MARGIN,
            )
            .waiting_for_a_window(launch.connect_timeout())),
            // The app may start still: nobody waits to hear how it ended.
            Err(error) if launch.interrupt().is_raised() => Err(error),
            Err(error) => match process.exit_code() {
                Some(code) => Err(Error::process_gone(
                    format!(
                        "{} exited before its agent answered: {error}",
                        executable.display()
                    ),
                    Some(code),
                )),
                None => Err(error),
            },
        }
    }

    #[cfg(not(any(unix, windows)))]
    fn launch_process(_launch: &Launch) -> Result<Self> {
        Err(Error::not_supported(
            "local_socket",
            "this host has no local sockets to reach an app with",
        ))
    }

    /// Connect to an app already running with its agent at `endpoint`, presenting `token`, as
    /// the one client that drives it. An attached app is never ended by the session.
    ///
    /// # Errors
    ///
    /// When nobody answers the hello at `endpoint` within `wait`, or the agent refuses it:
    /// [`Error::NotDriver`] while another client drives the app. An endpoint that closes the
    /// connection at the hello is greeted again until then, since a port `adb` forwards does so
    /// until the app has bound its socket; a wrong token reads the same, so it is told once `wait`
    /// is over. The last try may take up to two seconds more.
    #[cfg(any(unix, windows))]
    pub fn attach(
        endpoint: &crate::connection::socket::Endpoint,
        token: &str,
        wait: Duration,
    ) -> Result<Self> {
        Self::connect(endpoint, token, ClientRole::Driver, wait, &Interrupt::new())
    }

    /// Connect to an app already running with its agent at `endpoint`, presenting `token`, as an
    /// observer: beside the client that drives it, so a read never takes the driver's seat. The
    /// app refuses an observer's call that would act ([`ClientRole::may_call`]).
    ///
    /// # Errors
    ///
    /// As [`Self::attach`], but for the driver's seat, which an observer leaves free.
    #[cfg(any(unix, windows))]
    pub fn observe(
        endpoint: &crate::connection::socket::Endpoint,
        token: &str,
        wait: Duration,
    ) -> Result<Self> {
        Self::connect(
            endpoint,
            token,
            ClientRole::Observer,
            wait,
            &Interrupt::new(),
        )
    }

    /// Connect in `role`, as [`Self::attach`] or [`Self::observe`] does, for as long as `interrupt` is
    /// not raised.
    ///
    /// # Errors
    ///
    /// As those two; [`Error::Timeout`] within a moment of `interrupt`, or once a forwarded port that
    /// neither takes nor refuses the connection was given up, two seconds at the most.
    #[cfg(any(unix, windows))]
    pub fn connect(
        endpoint: &crate::connection::socket::Endpoint,
        token: &str,
        role: ClientRole,
        wait: Duration,
        interrupt: &Interrupt,
    ) -> Result<Self> {
        Self::over_socket(endpoint, token, role, wait, interrupt, None)
    }

    /// As [`Self::observe`], handing each event the app sends to `sink` as it comes, on the
    /// connection's own thread: none waits for the caller, so none is dropped for want of room, and
    /// an answer that reaches the caller finds every event the app sent before it with `sink`.
    ///
    /// A sink that blocks stops the reading, and the app then holds what it may leave unread. A call
    /// of this session, and the end of the session, wait for the event the sink holds: it must wait
    /// for neither. One that panics loses the event it held, which [`Self::take_events`] counts, and
    /// is handed the next. A line it cannot read ends the conversation, since it may have been an
    /// event. The sink is dropped once the conversation ended, after the last event.
    ///
    /// # Errors
    ///
    /// As [`Self::observe`].
    #[cfg(any(unix, windows))]
    pub fn observe_events(
        endpoint: &crate::connection::socket::Endpoint,
        token: &str,
        wait: Duration,
        sink: impl FnMut(Event) + Send + 'static,
    ) -> Result<Self> {
        let mut session = Self::over_socket(
            endpoint,
            token,
            ClientRole::Observer,
            wait,
            &Interrupt::new(),
            Some(Box::new(sink)),
        )?;
        session.has_sink = true;
        Ok(session)
    }

    #[cfg(any(unix, windows))]
    fn over_socket(
        endpoint: &crate::connection::socket::Endpoint,
        token: &str,
        role: ClientRole,
        wait: Duration,
        interrupt: &Interrupt,
        sink: Option<crate::connection::EventSink>,
    ) -> Result<Self> {
        let (mut connection, hello) = crate::connection::socket::SocketConnection::connect(
            endpoint,
            token,
            role,
            wait,
            interrupt,
            &mut || true,
        )?;
        if let Some(sink) = sink {
            connection.hand_events_to(sink);
        }
        Ok(Self::new(
            Box::new(connection),
            hello,
            None,
            Isolation::Shared,
            AGENT_REPLY + SOCKET_MARGIN,
        )
        .waiting_for_a_window(wait))
    }

    fn new(
        connection: Box<dyn Transport>,
        hello: HelloReply,
        process: Option<AppProcess>,
        target_isolation: Isolation,
        reply_budget: Duration,
    ) -> Self {
        Self {
            connection,
            hello,
            process,
            launched_page: false,
            target_isolation,
            policy: InputPolicy::default(),
            lane: None,
            authorities: Authority::ALL.to_vec(),
            os_lock_path: None,
            os_lock: None,
            scenario: None,
            announced: false,
            announcements: Vec::new(),
            reply_budget,
            interrupts: Vec::new(),
            outlasts_interrupts: false,
            queued: None,
            timeout: DEFAULT_TIMEOUT,
            trace: None,
            command_depth: 0,
            time_lines: Vec::new(),
            has_sink: false,
            kept_events: Events::default(),
            connection_window: None,
            window_wait: Duration::ZERO,
        }
    }

    /// This session, whose first look for the app's window holds out for it at most `wait`.
    fn waiting_for_a_window(mut self, wait: Duration) -> Self {
        self.window_wait = wait;
        self
    }

    /// Has the next look for the app's window hold out for it at most `wait`.
    #[cfg(all(feature = "mcp", any(unix, windows)))]
    pub(crate) const fn hold_out_for_a_window(&mut self, wait: Duration) {
        self.window_wait = wait;
    }

    /// The session's input policy: synthetic unless asked otherwise (ADR-0238 §5).
    #[must_use]
    pub fn input_policy(&self) -> InputPolicy {
        self.policy
    }

    /// Take `policy` as the session's: the path an action that names none takes.
    pub fn set_input_policy(&mut self, policy: InputPolicy) {
        self.policy = policy;
    }

    /// With `policy` as the session's input policy.
    #[must_use]
    pub fn with_input_policy(mut self, policy: InputPolicy) -> Self {
        self.policy = policy;
        self
    }

    /// How long an action may take to find its element (actionable, for a gesture) when the call names no timeout, and an
    /// expectation of a tester over the driver to hold; 5 s when not set.
    pub fn set_timeout(&mut self, timeout: Duration) {
        self.timeout = timeout;
    }

    /// How long an answer may take past what its call holds before the app is called
    /// unresponsive: 15 s over a socket when not set. The other end of `flui drive session` makes
    /// its calls one at a time, so an answer there waits for the calls before it too.
    pub fn set_reply_budget(&mut self, budget: Duration) {
        self.reply_budget = budget;
    }

    /// Deliver OS input through `lane`, moved onto a worker thread of its own.
    ///
    /// # Errors
    ///
    /// When the lane's thread cannot be started.
    pub fn with_lane(mut self, lane: impl Lane + 'static) -> Result<Self> {
        if self.allows(Authority::Os) {
            self.lane = Some(LaneWorker::start(lane)?);
        }
        Ok(self)
    }

    /// Leave this session only those of its authorities that `granted` holds, for a front end that
    /// makes the calls of somebody the person did not let do everything: a model. A session starts with
    /// all of them, since a person wrote the program or typed the command, and none comes back.
    ///
    /// From here on a method that needs one of the others is refused before anything is asked for it
    /// ([`Error::NotSupported`], capability `authority.<name>`), and [`Self::capabilities`] names it no
    /// more. Without [`Authority::Os`] the session lets its lane and the desktop's input lock go, and a
    /// lane attached after is dropped.
    pub fn restrict_to(&mut self, granted: &[Authority]) {
        self.authorities.retain(|held| granted.contains(held));
        if !self.allows(Authority::Os) {
            self.lane = None;
            self.os_lock = None;
        }
    }

    /// Refuses a call of `row` where it needs an authority the session does not have.
    fn admit(&self, row: &method::MethodRow) -> Result<()> {
        match row.needs.filter(|needed| !self.allows(*needed)) {
            None => Ok(()),
            Some(needed) => {
                let (needed, name) = (needed.name(), row.name);
                Err(Error::not_supported(
                    format!("authority.{needed}"),
                    format!("`{name}` needs the authority `{needed}`, which was not granted"),
                ))
            }
        }
    }

    /// Whether [`Self::restrict_to`] left this session `authority`.
    pub(crate) fn allows(&self, authority: Authority) -> bool {
        self.authorities.contains(&authority)
    }

    /// Take the desktop's OS-input lock at `path` instead of this user's default.
    #[must_use]
    pub fn with_os_input_lock(mut self, path: impl Into<PathBuf>) -> Self {
        self.os_lock_path = Some(path.into());
        self
    }

    /// Run as `scenario`: its window is checked against the app's main window, its devices and
    /// duration are what an OS-input run announces, and a certification run takes the OS path.
    ///
    /// # Errors
    ///
    /// [`Error::InvalidArgument`] naming the expected and the actual window when the app's main
    /// window is not the one the scenario is written for; the reading's failure.
    pub fn declare(&mut self, scenario: Scenario) -> Result<()> {
        if let Some(spec) = scenario.window_spec() {
            let mut window = self.main_window()?;
            let placement = window.placement()?;
            spec.check(&placement)?;
        }
        if scenario.is_certification() {
            self.policy = InputPolicy::require(InputPath::Os);
        }
        self.scenario = Some(scenario);
        Ok(())
    }

    /// Where OS input lands: the lane's isolation when one is attached, else the target's.
    #[must_use]
    pub fn isolation(&self) -> Isolation {
        self.lane()
            .map_or(self.target_isolation, |lane| lane.capabilities().isolation)
    }

    /// What the app answered the hello with.
    #[must_use]
    pub fn hello(&self) -> &HelloReply {
        &self.hello
    }

    /// The app, as it introduced itself.
    #[must_use]
    pub fn app(&self) -> Option<&AppDescription> {
        self.hello().app.as_ref()
    }

    /// The schema the app speaks on this connection.
    #[must_use]
    pub fn protocol(&self) -> ProtocolVersion {
        self.hello().protocol
    }

    /// Whether the conversation with the app still goes on, as far as is known without asking the
    /// app: false once the app closed it or went, and a call then fails before anything is sent.
    pub fn is_connected(&mut self) -> bool {
        self.look().is_none()
    }

    /// Why the conversation with the app ended, once [`Self::is_connected`] is false.
    ///
    /// Either look also hands a trace what the app sent meanwhile: the connection keeps a bounded number
    /// of events, so a session that waits for its next command with a trace open looks now and then.
    pub fn ended(&mut self) -> Option<Error> {
        let why = self.look()?;
        Some(self.with_exit(Error::process_gone(why, None)))
    }

    /// What `error` came of: why the conversation ended, once it did. An app that says it is shutting down has
    /// as long to be gone as it has to answer a call, so that how it went is told and not only that it was
    /// going; where nobody can say how, as of an app that was attached to or still runs then, what it said
    /// stands.
    pub(crate) fn came_of(&mut self, error: Error) -> Error {
        if !matches!(error, Error::ShuttingDown { .. }) {
            return self.ended().unwrap_or(error);
        }
        let told = Instant::now();
        while (self.is_connected() || self.is_running()) && told.elapsed() < self.reply_budget {
            #[expect(
                clippy::disallowed_methods,
                reason = "ADR-0634: a process that was attached to is no child, so nothing tells of its end"
            )]
            std::thread::sleep(WINDOW_RETRY);
            // A connection may learn of its end only as it waits for an answer.
            let _ = self.windows();
        }
        let can_say = self.process.is_some() && !self.is_running();
        match self.ended() {
            Some(Error::Gone { exit: None, .. }) if !can_say => error,
            ended => ended.unwrap_or(error),
        }
    }

    /// Whether the driver started the app and its process still runs.
    fn is_running(&mut self) -> bool {
        self.process.as_mut().is_some_and(AppProcess::is_running)
    }

    /// Why the conversation ended, once it did; what the app sent until now goes to the trace.
    fn look(&mut self) -> Option<String> {
        let ended = self.connection.ended();
        self.drain_into_trace();
        ended
    }

    /// The process id of a launched app.
    #[must_use]
    pub fn app_pid(&self) -> Option<u32> {
        self.process.as_ref().map(AppProcess::id)
    }

    /// What the target can do: the app's answer to the hello with the paths, devices and isolation
    /// the driver adds.
    #[must_use]
    pub fn capabilities(&self) -> Capabilities {
        let mut capabilities = self.hello().capabilities.clone().unwrap_or_default();
        let listed = std::mem::take(&mut capabilities.pointers);
        let serves = |name: &str| capabilities.methods.iter().any(|method| method == name);
        let mut paths = Vec::new();
        if serves(method::ElementPerformAction::NAME) {
            paths.push(InputPath::Semantic);
        }
        if serves(method::InputInject::NAME) {
            paths.push(InputPath::Synthetic);
        }
        // The devices the agent's hello says its injection delivers; an agent older than 0.32
        // lists none and delivers a mouse, a touch contact and a pen.
        let mut pointers = if !listed.is_empty() {
            listed
        } else if serves(method::InputInject::NAME) {
            vec![
                PointerDevice::Mouse,
                PointerDevice::Touch,
                PointerDevice::Pen,
            ]
        } else {
            Vec::new()
        };
        if let Some(lane) = self.lane() {
            paths.push(InputPath::Os);
            for device in &lane.capabilities().pointers {
                if !pointers.contains(device) {
                    pointers.push(*device);
                }
            }
        }
        capabilities.paths = paths;
        capabilities.pointers = pointers;
        capabilities.isolation = Some(self.isolation());
        // What the driver composes: its own methods, and the gestures an app's agent does not
        // answer.
        for row in method::METHODS {
            if crate::compose::composes(row.name) && !self.serves(row.name) {
                capabilities.methods.push(row.name.to_owned());
            }
        }
        let withheld =
            |name: &String| method::find(name).is_some_and(|row| self.admit(row).is_err());
        capabilities.methods.retain(|name| !withheld(name));
        capabilities
    }

    /// Whether the app's agent serves `name`.
    pub(crate) fn serves(&self, name: &str) -> bool {
        self.hello()
            .capabilities
            .as_ref()
            .is_some_and(|capabilities| capabilities.methods.iter().any(|method| method == name))
    }

    /// Call `M` with `params`. A capture answers with its pixels, which came behind the answer
    /// ([`Screenshot::pixels`]).
    ///
    /// # Errors
    ///
    /// What the method fails with; [`Error::NotSupported`] naming the method when neither the
    /// app's agent nor this driver serves it.
    pub fn call<M: Method>(&mut self, params: M::Params) -> Result<M::Output>
    where
        M::Params: Serialize,
        M::Output: DeserializeOwned,
    {
        let params = serde_json::to_value(params).map_err(|error| {
            Error::invalid_argument(format!(
                "the parameters of `{}` did not serialize: {error}",
                M::NAME
            ))
        })?;
        let reply = self.call_reply(M::NAME, params, None)?;
        received_reply::<M>(reply)
    }

    /// Call the method named `method` on the wire with `params` as JSON: what `flui drive call`
    /// and the MCP adapter reach every method through.
    ///
    /// # Errors
    ///
    /// As [`Self::call`]; [`Error::InvalidArgument`] for a name the table does not have, or
    /// parameters that do not read as the method's.
    pub fn call_value(&mut self, method: &str, params: Value) -> Result<Value> {
        self.call_with_payload(method, params)
            .map(|(output, _)| output)
    }

    /// As [`Self::call_value`], with the bytes that followed the answer for a method that
    /// announces some: the pixels of `window.screenshot` ([`Image::of_screenshot`](crate::pixels::Image::of_screenshot)).
    ///
    /// # Errors
    ///
    /// As [`Self::call_value`]; [`Error::Protocol`] when what follows the answer is not what it
    /// announced.
    pub fn call_with_payload(
        &mut self,
        method: &str,
        params: Value,
    ) -> Result<(Value, Option<Vec<u8>>)> {
        self.call_queued(method, params, None)
    }

    /// As [`Self::call_with_payload`] of a method the app answers by one call, and `tell` runs once the app
    /// queued that call for its window. Where the app answers without queueing it, and where the call is
    /// refused unsent, `tell` is dropped.
    #[cfg(feature = "mcp")]
    pub(crate) fn call_telling_queued(
        &mut self,
        method: &str,
        params: Value,
        tell: impl FnOnce() + Send + 'static,
    ) -> Result<(Value, Option<Vec<u8>>)> {
        self.call_queued(method, params, Some(OnceQueued::new(tell)))
    }

    fn call_queued(
        &mut self,
        method: &str,
        params: Value,
        queued: Option<OnceQueued>,
    ) -> Result<(Value, Option<Vec<u8>>)> {
        let reply = self.call_reply(method, params, queued)?;
        Ok((reply.result.into_value(method)?, reply.payload))
    }

    fn call_reply(
        &mut self,
        method: &str,
        params: Value,
        queued: Option<OnceQueued>,
    ) -> Result<Reply> {
        let row = method::find(method)
            .ok_or_else(|| Error::invalid_argument(format!("no method is named `{method}`")))?;
        let mut payload = None;
        let result = self.command(row.name, params, |driver, params| {
            // Set here, past what a trace asks of the app before the command.
            driver.queued = queued;
            let reply = driver.dispatch_value(row, params);
            driver.queued = None;
            let reply = reply?;
            if let Some(pixels) = &reply.payload {
                driver.trace_payload(&reply.result, pixels);
            }
            payload = reply.payload;
            Ok(reply.result)
        })?;
        Ok(Reply { result, payload })
    }

    /// Run `run`, whose calls another thread may stop waiting for by raising `interrupt`. The one
    /// under way is withdrawn: it does not run where the app had not begun it, and its error says
    /// whether it may have. Every later one in `run` is refused unsent, as [`Error::Timeout`]
    /// without an effect; only what the driver itself must do to leave the app as it was, a release of
    /// held input and the stop of a trace's recording, is still asked for, with a moment to be answered in.
    /// Once `run` returned, the session goes on as before.
    ///
    /// A lane's own work, the events it sends the OS among it, is not cut short: it ends by its
    /// own rules, and the next call to the app is the one refused.
    ///
    /// # Panics
    ///
    /// With what `run` panicked with.
    pub fn interruptible<T>(
        &mut self,
        interrupt: &Interrupt,
        run: impl FnOnce(&mut Self) -> T,
    ) -> T {
        self.interrupts.push(interrupt.clone());
        self.run_then(run, |driver| {
            driver.interrupts.pop();
        })
    }

    /// Withdraw every call from here on once `interrupt` is raised, as [`Self::interruptible`] does for a
    /// piece of work.
    pub(crate) fn cancel_on(&mut self, interrupt: Interrupt) {
        self.interrupts.push(interrupt);
    }

    /// Whether whoever waits for the calls being made has stopped.
    pub(crate) fn is_interrupted(&self) -> bool {
        self.interrupts.iter().any(Interrupt::is_raised)
    }

    /// Run `run`, whose calls are made though nobody waits for the driver's any more: each has a
    /// moment to be answered in. It is for what puts the app back as it was, and for what the driver
    /// must know the end of to do so later.
    pub(crate) fn outlasting_interrupts<T>(&mut self, run: impl FnOnce(&mut Self) -> T) -> T {
        let outer = std::mem::replace(&mut self.outlasts_interrupts, true);
        self.run_then(run, |driver| driver.outlasts_interrupts = outer)
    }

    /// Send `row`'s method to whoever serves it.
    fn dispatch_value(&mut self, row: &'static method::MethodRow, params: Value) -> Result<Reply> {
        self.admit(row)?;
        match row.served_by {
            // A gesture's path is the driver's to choose: it hands the gesture to the agent with
            // that path as its `via`, or composes it from the agent's methods and its lane.
            ServedBy::Agent if crate::compose::decides_path(row.name) => {
                crate::compose::call(self, row.name, params).map(Reply::from)
            }
            ServedBy::Agent => {
                if !self.serves(row.name) {
                    return Err(Error::not_supported(
                        row.name,
                        format!("the app's agent does not serve `{}`", row.name),
                    ));
                }
                let params = if row.name == method::ElementPerformAction::NAME {
                    crate::compose::semantics_params(self, params)?
                } else {
                    params
                };
                let holds = holds_for(row.name, &params);
                let repeats = crate::connection::call_repeats(row.name, &params);
                self.agent_reply(row.name, repeats, params, holds)
            }
            // A drive session introduces what its own driver composes with the app: a session of it is
            // closed there, and a call made of several is made there in one turn. What this session can do
            // is its own to say.
            ServedBy::Driver
                if self.serves(row.name) && row.name != method::SessionCapabilities::NAME =>
            {
                let holds = holds_for(row.name, &params);
                let repeats = crate::connection::call_repeats(row.name, &params);
                self.agent_reply(row.name, repeats, params, holds)
            }
            ServedBy::Driver => crate::compose::call(self, row.name, params).map(Reply::from),
            // The run that started the app speaks the same conversation at an endpoint of its own, and
            // introduces no app there. What it does not serve it refuses itself, with the reason.
            ServedBy::Supervisor if self.serves(row.name) || self.hello.app.is_none() => {
                let holds = RUN_HOLDS + holds_for(row.name, &params);
                let repeats = crate::connection::call_repeats(row.name, &params);
                self.agent_reply(row.name, repeats, params, holds)
            }
            ServedBy::Supervisor => Err(Error::not_supported(
                row.name,
                format!(
                    "`{}` is served by the `flui run` that started the app, at the run \
                     endpoint its session file names, not by the app",
                    row.name
                ),
            )),
            _ => Err(Error::not_supported(
                row.name,
                format!("`{}` needs an OS lane that serves it", row.name),
            )),
        }
    }

    /// Send `method` to the app's agent. A call whose answer does not arrive is reported
    /// `may_have_run` unless it `repeats` ([`Method::repeats`]). A process that went answers with
    /// its exit code.
    pub(crate) fn agent_value(
        &mut self,
        method: &'static str,
        repeats: bool,
        params: Value,
        holds: Duration,
    ) -> Result<Value> {
        self.agent_reply(method, repeats, params, holds)
            .and_then(|reply| reply.result.into_value(method))
    }

    /// As [`Self::agent_value`], with the payload the answer announced.
    fn agent_reply(
        &mut self,
        method: &'static str,
        repeats: bool,
        params: Value,
        holds: Duration,
    ) -> Result<Reply> {
        let budget = self.reply_budget.saturating_add(holds);
        self.agent_reply_within(method, repeats, params, budget)
    }

    /// As [`Self::agent_reply`], waited for at most `budget` altogether.
    pub(crate) fn agent_reply_within(
        &mut self,
        method: &'static str,
        repeats: bool,
        params: Value,
        budget: Duration,
    ) -> Result<Reply> {
        if let Some(row) = method::find(method) {
            self.admit(row)?;
        }
        let interrupts = self.interrupts.clone();
        if !self.outlasts_interrupts && interrupts.iter().any(Interrupt::is_raised) {
            return Err(crate::connection::not_sent(method));
        }
        let window = params.get("window").cloned().unwrap_or_default();
        let call = Call {
            method,
            repeats,
            params,
            budget,
            interrupts,
            outlasts_interrupts: self.outlasts_interrupts,
            queued: self.queued.take(),
        };
        let answered = self
            .connection
            .call(call)
            .map_err(|error| self.with_exit(error));
        self.forget_a_span(method, &window, &answered);
        answered
    }

    /// Lets the time line of `window` go where a call of `method` that came to `answered` ended its span, or
    /// began another.
    fn forget_a_span(&mut self, method: &str, window: &Value, answered: &Result<Reply>) {
        let may_be_another = match method {
            // A refused one ends no span that runs.
            method::PerfStart::NAME => !matches!(answered, Err(Error::InvalidArgument { .. })),
            method::PerfStop::NAME => true,
            _ => false,
        };
        if may_be_another {
            let is_of_it = |line: &TimeLine| *window == line.window().to_string().as_str();
            self.time_lines.retain(|line| !is_of_it(line));
        }
    }

    /// `perf.explain`: the time line of the window's span, read as far as it goes and summed up. What was read
    /// is kept for the next one, so a long span is not read again.
    pub(crate) fn explain_frames(&mut self, asked: &PerfExplainParams) -> Result<PerfExplanation> {
        let known = self
            .time_lines
            .iter()
            .position(|line| line.window() == asked.window);
        let mut line = match known {
            Some(at) => self.time_lines.remove(at),
            None => TimeLine::of(asked.window),
        };
        let explained = match self.read_to_the_end(&mut line) {
            Ok(()) => {
                let app = self.hello.app.as_ref();
                line.explain(asked, app.and_then(|app| app.debug_assertions))
            }
            Err(Error::InvalidArgument { message, .. }) => {
                return Err(Error::invalid_argument(format!(
                    "no time line to explain: call `perf.start` with `timeline: true` first, do what is slow, \
                     then ask again ({message})"
                )));
            }
            Err(error) => Err(error),
        };
        if self.time_lines.len() == TIME_LINES {
            self.time_lines.remove(0);
        }
        self.time_lines.push(line);
        explained
    }

    /// Reads `line` until nothing is left, or for as long as a caller is left to wait: an app may record
    /// faster than it is read. The line knows which it was.
    fn read_to_the_end(&mut self, line: &mut TimeLine) -> Result<()> {
        let since = Instant::now();
        for _ in 0..READS {
            if line.read(self)? == Reach::End || since.elapsed() > READING {
                break;
            }
        }
        Ok(())
    }

    /// Call the agent's `M`, which holds the request at most `holds` past serving it.
    pub(crate) fn agent<M: Method>(
        &mut self,
        params: M::Params,
        holds: Duration,
    ) -> Result<M::Output>
    where
        M::Params: Serialize,
        M::Output: DeserializeOwned,
    {
        let repeats = M::repeats(&params);
        let params = serde_json::to_value(params).map_err(|error| {
            Error::invalid_argument(format!(
                "the parameters of `{}` did not serialize: {error}",
                M::NAME
            ))
        })?;
        let mut payload = None;
        let output = self.command(M::NAME, params, |driver, params| {
            if !driver.serves(M::NAME) {
                return Err(Error::not_supported(
                    M::NAME,
                    format!("the app's agent does not serve `{}`", M::NAME),
                ));
            }
            let reply = driver.agent_reply(M::NAME, repeats, params, holds)?;
            payload = reply.payload;
            Ok(reply.result)
        })?;
        received_reply::<M>(Reply {
            result: output,
            payload,
        })
    }

    /// Run `run` with `params` as the command `method`: when a trace is being recorded and no
    /// command is running already, the trace gets the command as written, then its result, the
    /// events the app sent meanwhile and the evidence it left. A command run inside another (the
    /// reads and waits an `element.tap` is made of) is the outer command's work, not a row.
    ///
    /// A panic out of `run` is resumed after the depth is restored, its result never written, so
    /// the trace ends incomplete if nothing else is written, and the next command is traced.
    pub(crate) fn command<P: Serialize, O: Serialize>(
        &mut self,
        method: &'static str,
        params: P,
        run: impl FnOnce(&mut Self, P) -> Result<O>,
    ) -> Result<O> {
        let Some(trace) = self.trace.as_ref().filter(|_| self.command_depth == 0) else {
            return run(self, params);
        };
        let written = serde_json::to_value(&params)
            .unwrap_or_else(|error| serde_json::json!({ "unserializable": error.to_string() }));
        let named = trace.elements_aimed_at(method, &written);
        let window = trace.window_named_by(method, &written);
        let (locators, shown) = self.inside_a_command(|driver| {
            let shown = trace::acts(method).then(|| driver.look_before(window));
            (driver.locators_of(named), shown.flatten())
        });
        let now = self.clock();
        let seq = self.trace.as_mut().map_or(0, |trace| {
            trace.command(method, written, locators, shown, now)
        });
        let result = self.inside_a_command(|driver| run(driver, params));
        self.drain_into_trace();
        let now = self.clock();
        let outcome = match &result {
            Ok(output) => Ok(serde_json::to_value(output).unwrap_or(Value::Null)),
            Err(error) => Err(error),
        };
        let shown = self.inside_a_command(|driver| {
            driver.look_after(window, method, outcome.as_ref().map_err(|error| *error))
        });
        if let Some(trace) = self.trace.as_mut() {
            trace.result(seq, method, outcome, shown, now);
        }
        result
    }

    /// Run `run` as the work of the command being traced: what it calls is no row of its own.
    fn inside_a_command<T>(&mut self, run: impl FnOnce(&mut Self) -> T) -> T {
        self.command_depth += 1;
        self.run_then(run, |driver| driver.command_depth -= 1)
    }

    /// Run `run`, then `after`, which also follows a panic out of `run` before it is resumed.
    fn run_then<T>(
        &mut self,
        run: impl FnOnce(&mut Self) -> T,
        after: impl FnOnce(&mut Self),
    ) -> T {
        let ran = catch(|| run(&mut *self));
        after(self);
        ran.unwrap_or_else(|caught| caught.raise())
    }

    /// The trace being recorded.
    pub(crate) fn tracing(&mut self) -> Option<&mut TraceWriter> {
        self.trace.as_mut()
    }

    /// The locators the app derives for the elements `named`, for a trace to hold beside their
    /// handles (ADR-0497 §3). An element the app has none for is left out: the act that names it
    /// says why, as its own refusal.
    fn locators_of(&mut self, named: Vec<(String, ElementRef)>) -> Vec<(String, DerivedLocator)> {
        if named.is_empty() || !self.serves(ElementLocator::NAME) {
            return Vec::new();
        }
        let derive = |(place, element)| {
            let params = LocatorParams::new(element);
            let derived = self.agent::<ElementLocator>(params, Duration::ZERO);
            derived.ok().map(|derived| (place, derived))
        };
        named.into_iter().filter_map(derive).collect()
    }

    /// Hand the events the app sent to the trace, keeping for the caller every one that is not
    /// the trace's own recording's.
    fn drain_into_trace(&mut self) {
        let Some(mut trace) = self.trace.take() else {
            return;
        };
        self.drain_events(&mut trace);
        self.trace = Some(trace);
    }

    /// Hand the events the app sent to `trace`, keeping for the caller every one that is not
    /// its recording's.
    fn drain_events(&mut self, trace: &mut TraceWriter) {
        let (events, dropped) = self.connection.take_events();
        let now = self.connection.clock();
        let taken = trace.events(&events, dropped, now);
        // The trace marks the loss with its gaps, and the caller's count has it too: the lost
        // events may have been the caller's.
        self.kept_events.count_dropped(dropped);
        for (event, taken) in events.into_iter().zip(taken) {
            if !taken {
                self.kept_events.push(event);
            }
        }
    }

    /// Keep the `pixels` that followed the answer `shot` to a call by its method's name as evidence of the
    /// command being traced, as [`Window::capture`] keeps its own.
    fn trace_payload(&mut self, shot: &crate::connection::ReplyResult, pixels: &[u8]) {
        if let Some(trace) = self.trace.as_mut() {
            let shot = received_reply_ref::<method::WindowScreenshot>(shot, Some(pixels.to_vec()));
            match shot.and_then(crate::pixels::Image::of_screenshot) {
                Ok(image) => trace.evidence_png(&image),
                Err(_) => trace.lose_evidence(),
            }
        }
    }

    /// Keep `image` as evidence of the command being traced.
    pub(crate) fn trace_evidence(&mut self, image: &crate::pixels::Image) {
        if self.command_depth > 0
            && let Some(trace) = self.trace.as_mut()
        {
            trace.evidence_png(image);
        }
    }

    /// Begin recording a trace as `options` describe (ADR-0241): every command from here on is
    /// written with its result, and beside them the input and native recordings of the UI runtime that
    /// hosts the app's first window, where it has one and serves them.
    ///
    /// # Errors
    ///
    /// [`Error::InvalidArgument`] when a trace is being recorded already, a sink takes the session's
    /// events ([`Self::observe_events`]), or the directory holds
    /// one; [`Error::Io`] when it cannot be written; when the app cannot say which windows it has; its
    /// refusal of its recording.
    pub fn start_trace(&mut self, options: TraceOptions) -> Result<()> {
        if self.trace.is_some() {
            return Err(Error::invalid_argument(
                "a trace is being recorded already: finish it first",
            ));
        }
        if self.has_sink {
            return Err(Error::invalid_argument(
                "this session's events go to the sink it was made with, and a trace's rows are \
                 events: record it on a session of its own",
            ));
        }
        self.connection.keep_events_at_most(TRACE_EVENT_ROOM);
        self.run_then(
            |driver| driver.start_trace_of_the_first_window(&options),
            |driver| {
                if driver.trace.is_none() {
                    driver.connection.keep_events_at_most(EVENT_ROOM);
                }
            },
        )
    }

    fn start_trace_of_the_first_window(&mut self, options: &TraceOptions) -> Result<()> {
        for _ in 1..FIRST_WINDOWS {
            match self.start_trace_beside_a_window(options) {
                // It closed before its recording started: another is the app's first now, or none.
                Err(Error::Gone {
                    kind: Some(HandleKind::Window),
                    ..
                }) => {}
                started => return started,
            }
        }
        self.start_trace_beside_a_window(options)
    }

    fn start_trace_beside_a_window(&mut self, options: &TraceOptions) -> Result<()> {
        use flui_protocol::record::{RecordLayer, RecordParams};

        let main = match self.main_window() {
            Ok(mut window) => {
                let placement = match window.placement() {
                    Ok(placement) => Some(placement),
                    // The window is not known to be there, so neither is what the trace is of.
                    Err(error @ (Error::Timeout { .. } | Error::Gone { .. })) => return Err(error),
                    Err(_) => None,
                };
                Some((window.id(), placement))
            }
            // Nothing to record: no window, or an app that lists none.
            Err(Error::NotFound { .. } | Error::NotSupported { .. }) => None,
            Err(error) => return Err(error),
        };
        let (window, placement) = main.unzip();
        let placement = placement.flatten();
        let record = window
            .filter(|_| options.record_layers && self.serves(method::RecordingStart::NAME))
            .map(|window| {
                let native = self
                    .hello()
                    .capabilities
                    .as_ref()
                    .is_some_and(|capabilities| capabilities.record.contains(&RecordLayer::Native));
                let mut params = RecordParams::input(Some(window))
                    .keep_text(options.keep_text)
                    .beside_calls();
                if native {
                    params.layers.push(RecordLayer::Native);
                }
                (params, native)
            });
        let layers = record
            .as_ref()
            .map_or_default(|(params, _)| params.layers.clone());
        let header = self.trace_header(options, placement, layers);
        // The trace's files come first: once the app records, every way out of here stops it.
        let mut writer = TraceWriter::create(options, &header, self.clock())?;
        let Some((params, native)) = record else {
            self.trace = Some(writer);
            return Ok(());
        };
        // Its answer is waited out: a recording nobody has the number of is one nobody stops.
        let started = self.outlasting_interrupts(|driver| {
            driver.agent::<method::RecordingStart>(params, Duration::ZERO)
        });
        let started = match started {
            Ok(started) => started,
            Err(error) => {
                writer.abandon();
                return Err(error);
            }
        };
        let mut first = FirstPanic::new();
        let held = first.contain(|| {
            writer.hold_recording(started.window, started.recording, &started.header, native)
        });
        match held {
            Some(Ok(())) => {
                self.trace = Some(writer);
                Ok(())
            }
            held => {
                // The recording the trace cannot hold is stopped, its answer of no use now; a
                // panic in the stop is held behind the first failure, never in its place.
                first.contain(|| self.stop_recording(started.window, started.recording));
                writer.abandon();
                match held {
                    Some(Err(error)) => {
                        // The failure to hold the recording is the first; a panic of the stop
                        // after it is destroyed under containment as the collector drops.
                        drop(first);
                        Err(error)
                    }
                    _ => first
                        .into_caught()
                        .expect("BUG: a hold that returned nothing held its panic")
                        .raise(),
                }
            }
        }
    }

    /// Whether a trace is being recorded.
    #[cfg(all(feature = "mcp", any(unix, windows)))]
    pub(crate) const fn is_tracing(&self) -> bool {
        self.trace.is_some()
    }

    /// Whether the trace being recorded stopped at a write that failed, which
    /// [`Self::finish_trace`] answers with.
    #[cfg(all(feature = "mcp", any(unix, windows)))]
    pub(crate) fn has_lost_its_trace(&self) -> bool {
        self.trace.as_ref().is_some_and(TraceWriter::has_failed)
    }

    /// The app's recording the trace under way holds: its window and its number there.
    #[cfg(all(feature = "mcp", any(unix, windows)))]
    pub(crate) fn traced_recording(
        &self,
    ) -> Option<(
        flui_protocol::tree::WindowId,
        flui_protocol::record::RecordingNumber,
    )> {
        self.trace.as_ref()?.recording()
    }

    /// Stop the app's recording `number` of `window`; called with no trace held, so it is no row
    /// of one.
    fn stop_recording(
        &mut self,
        window: flui_protocol::tree::WindowId,
        number: flui_protocol::record::RecordingNumber,
    ) -> Option<flui_protocol::record::RecordSummary> {
        debug_assert!(
            self.trace.is_none(),
            "a trace's own stop is no command of it"
        );
        let stop = flui_protocol::record::RecordStopParams::new(window, number);
        self.outlasting_interrupts(|driver| {
            driver.agent::<method::RecordingStop>(stop, Duration::ZERO)
        })
        .ok()
    }

    fn trace_header(
        &self,
        options: &TraceOptions,
        placement: Option<flui_protocol::session::Placement>,
        layers: Vec<flui_protocol::record::RecordLayer>,
    ) -> trace::Header {
        let kind = if self.target_isolation == Isolation::InProcess {
            "headless"
        } else if self.process.is_some() || self.launched_page {
            "launched"
        } else {
            "attached"
        };
        let positions = match self.lane_capabilities().map(|lane| lane.fidelity) {
            Some(crate::lane::PositionFidelity::OrderOnly) => trace::Positions::Order,
            _ => trace::Positions::Exact,
        };
        let started_unix_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |since| {
                u64::try_from(since.as_millis()).unwrap_or(u64::MAX)
            });
        trace::Header {
            flui_trace: trace::FORMAT_VERSION,
            protocol: self.protocol().to_string(),
            target: trace::TraceTarget {
                kind: kind.to_owned(),
                os: std::env::consts::OS.to_owned(),
                app: self.app().map(|app| app.name.clone()),
                lane: self.lane_name().map(str::to_owned),
            },
            window: placement.map(|placement| trace::TraceWindow {
                id: Some(placement.window),
                width: placement.size.width,
                height: placement.size.height,
                scale: placement.scale,
            }),
            isolation: self.isolation(),
            fidelity: trace::Fidelity { positions },
            started_unix_ms,
            privacy: if options.keep_text {
                trace::Privacy::KeepText
            } else {
                trace::Privacy::Redact
            },
            layers,
        }
    }

    /// End the trace being recorded: the app's recording is stopped and its rows written, the
    /// trace ends with its `end` row, and `report` names it, unless the trace is kept only on
    /// failure and `report` passed, which removes it.
    ///
    /// # Errors
    ///
    /// [`Error::InvalidArgument`] when no trace is being recorded; the trace's first failed write,
    /// the trace then left without its `end`. A recording the app could not stop leaves its
    /// input file without its `end` row, which the summary's missing recording says.
    pub fn finish_trace(&mut self, report: &mut Report) -> Result<TraceSummary> {
        let Some(mut writer) = self.trace.take() else {
            return Err(Error::invalid_argument("no trace is being recorded"));
        };
        // The stop is the trace's own, not a command of the session (the trace is out of the
        // session already, so it is no row): its rows, and the `end` row the app sends before it
        // answers, are taken from the events after it.
        let stopped = writer
            .recording()
            .and_then(|(window, number)| self.stop_recording(window, number));
        self.drain_events(&mut writer);
        self.connection.keep_events_at_most(EVENT_ROOM);
        let dir = writer.dir().to_owned();
        let summary = writer.finish(stopped, report.verdict())?;
        if summary.dir.is_some() {
            report.set_trace(dir);
        }
        Ok(summary)
    }

    /// A process that went, with the exit code its OS reported.
    fn with_exit(&mut self, error: Error) -> Error {
        match error {
            Error::Gone {
                kind: Some(HandleKind::Process),
                handle,
                exit: None,
                effect,
                message,
                retry,
            } => {
                let process = self.process.as_mut();
                let exit = process
                    .and_then(AppProcess::exit_code)
                    .or_else(|| self.connection.exit_code());
                Error::Gone {
                    kind: Some(HandleKind::Process),
                    handle,
                    exit,
                    effect,
                    message,
                    retry,
                }
            }
            other => other,
        }
    }

    /// The app's build as it stands now: a development restart composes another application in the
    /// same process, which [`app`](Self::app), read at the hello, does not follow.
    ///
    /// # Errors
    ///
    /// When the app cannot answer.
    pub fn app_build(&mut self) -> Result<AppDescription> {
        self.agent::<method::AppBuild>(Empty {}, Duration::ZERO)
    }

    /// What the app that runs was configured with.
    ///
    /// # Errors
    ///
    /// `not_supported` when the app's host composed no configuration, as the testing kit's; as a
    /// call fails otherwise.
    pub fn app_config(&mut self) -> Result<AppConfigReading> {
        self.agent::<method::AppConfig>(Empty {}, Duration::ZERO)
    }

    /// What the app's process holds on its heap now, or why its host does not count it.
    ///
    /// # Errors
    ///
    /// When the app cannot answer.
    pub fn app_memory(&mut self) -> Result<AppMemoryReading> {
        self.agent::<method::AppMemory>(Empty {}, Duration::ZERO)
    }

    /// The app's windows with content, in the order they opened.
    ///
    /// # Errors
    ///
    /// When the app cannot answer.
    pub fn windows(&mut self) -> Result<Vec<WindowId>> {
        self.listed().map(|Windows { windows, .. }| windows)
    }

    fn listed(&mut self) -> Result<Windows> {
        self.agent::<method::WindowList>(Empty {}, Duration::ZERO)
    }

    /// The app's first window. An app that was just launched or attached to may still be starting, so the
    /// first look holds out for its window, as long as the session may for the app itself.
    ///
    /// # Errors
    ///
    /// [`Error::NotFound`] when the app has no window with content; when the app cannot answer.
    pub fn main_window(&mut self) -> Result<Window<'_>> {
        let first = self.windows_once_shown()?.into_iter().next();
        first
            .map(|first| Window::new(self, first))
            .ok_or_else(|| Error::not_found("the app has no window with content"))
    }

    /// The window the app opened last, which stands on its others: the [main one](Self::main_window),
    /// and waited for as that is, where the app has no other.
    ///
    /// # Errors
    ///
    /// As [`Self::main_window`].
    pub fn top_window(&mut self) -> Result<Window<'_>> {
        let last = self.windows_once_shown()?.into_iter().next_back();
        last.map(|last| Window::new(self, last))
            .ok_or_else(|| Error::not_found("the app has no window with content"))
    }

    /// Hold out until the [window on top](Self::top_window) has settled, as [`Window::settle`] does, at most
    /// `timeout` of the app's clock; where one opened or closed by then, as long again for the one on top
    /// now. A window that never settles, as one with a spinner does not, has had its time, and an app with
    /// no window left has nothing to wait for: neither is an error.
    ///
    /// # Errors
    ///
    /// When the app cannot answer. One that ended says how, as [`Error::Gone`] with its exit code, and one that is
    /// going is waited for until it has.
    pub fn settle(&mut self, timeout: Duration) -> Result<()> {
        let settled = self.windows_once_shown().and_then(|windows| {
            let top = windows.last().copied();
            top.map_or(Ok(()), |top| self.settle_from(top, timeout).map(drop))
        });
        settled.map_err(|error| self.came_of(error))
    }

    /// [`Self::settle`] from the window `top`, which may have closed since: the app's windows once all is
    /// done, the one on top last.
    pub(crate) fn settle_from(
        &mut self,
        mut top: WindowId,
        timeout: Duration,
    ) -> Result<Vec<WindowId>> {
        let mut turns = 1;
        loop {
            match self.window(top).settle(timeout) {
                Ok(_) => {}
                // It closed: another is on top now, or none.
                Err(Error::Gone { .. }) if self.is_connected() => {}
                Err(error) => return Err(error),
            }
            let windows = self.windows()?;
            let Some(now) = windows.last().copied() else {
                return Ok(windows);
            };
            if std::mem::replace(&mut top, now) == now || turns == TOP_TURNS {
                return Ok(windows);
            }
            turns += 1;
        }
    }

    /// The app's windows, as [`Self::windows`] lists them, for a caller that goes on with one: the
    /// first look of a session holds out for an app that has yet to show its first, as
    /// [`Self::main_window`] does. One whose windows are closed has none at once.
    ///
    /// # Errors
    ///
    /// When the app cannot answer.
    pub fn windows_once_shown(&mut self) -> Result<Vec<WindowId>> {
        let asked = Instant::now();
        let shown = loop {
            let Windows {
                windows, starting, ..
            } = self.listed()?;
            if !starting || asked.elapsed() >= self.window_wait {
                break windows;
            }
            #[expect(
                clippy::disallowed_methods,
                reason = "ADR-0634: the app is asked for its windows, and may be too early in its start to send events"
            )]
            std::thread::sleep(WINDOW_RETRY);
        };
        self.window_wait = Duration::ZERO;
        Ok(shown)
    }

    /// The window `id`.
    pub fn window(&mut self, id: WindowId) -> Window<'_> {
        Window::new(self, id)
    }

    /// The events the app sent since the last take, and how many were dropped unread. While a
    /// trace is recorded, the rows of its own recording are the trace's.
    pub fn take_events(&mut self) -> (Vec<Event>, u64) {
        self.drain_into_trace();
        let (mut events, dropped) = self.kept_events.take();
        if self.trace.is_some() {
            // What arrived after the drain is read at the next one, which hands the trace the rows
            // of its recording first.
            return (events, dropped);
        }
        let (more, more_dropped) = self.connection.take_events();
        events.extend(more);
        (events, dropped.saturating_add(more_dropped))
    }

    /// The OS-input announcements made since the last take.
    pub fn take_announcements(&mut self) -> Vec<String> {
        std::mem::take(&mut self.announcements)
    }

    /// Run `scenario` against this session as `report`'s check `name` ([`Report::run`]); the
    /// session's OS-input announcements, isolation and lane join the report.
    pub fn run_scenario(
        &mut self,
        report: &mut Report,
        name: impl Into<String>,
        scenario: impl FnOnce(&mut Self, &mut Report) -> Result<()>,
    ) {
        report.run(name, |report| scenario(self, report));
        report.set_isolation(self.isolation());
        report.set_lane(self.lane_name().map(str::to_owned));
        for line in self.take_announcements() {
            report.announce(line);
        }
    }

    /// The session as `app.launch` answers it: the app this one reached, its windows once it shows
    /// one, and what it can do.
    ///
    /// # Errors
    ///
    /// When the app cannot list its windows, or did not say what it is.
    pub fn attached(&mut self) -> Result<AttachReply> {
        let windows = self.windows_once_shown()?;
        let app = self.app().cloned().ok_or_else(|| Error::Protocol {
            message: "the app did not say what it is".to_owned(),
        })?;
        Ok(AttachReply::new(
            self.hello().protocol,
            app,
            windows,
            self.capabilities(),
        ))
    }

    /// End the session: the connection closes, a launched app exits on its driver's disconnect
    /// and is ended if it has not, and its exit code is answered. An attached app is never ended.
    #[must_use]
    pub fn close(mut self) -> CloseReply {
        let mut close_reply = CloseReply::default();
        let process = self.process.take();
        drop(self);
        if let Some(mut process) = process {
            close_reply.exit = process.exit_code();
            process.end();
        }
        close_reply
    }

    /// Whether the session launched its app, which therefore ends with it.
    #[must_use]
    pub fn launched_app(&self) -> bool {
        self.process.is_some()
            || self.launched_page
            || self.target_isolation == Isolation::InProcess
    }

    /// How long the session has run on the clock its waits are counted in.
    pub(crate) fn clock(&self) -> Duration {
        self.connection.clock()
    }

    /// Whether that clock is virtual: the in-process target's is the app's own, which only its
    /// frames move; every other target's is the wall.
    pub(crate) fn virtual_clock(&self) -> bool {
        self.target_isolation == Isolation::InProcess
    }

    /// The window the connection drives: the first window with content when the connection is
    /// first used, kept afterwards, so a window the app opens later never takes its place.
    pub(crate) fn connection_window(&mut self) -> Result<WindowId> {
        if let Some(window) = self.connection_window {
            return Ok(window);
        }
        let window = self.main_window()?.id();
        self.connection_window = Some(window);
        Ok(window)
    }

    /// Run `run` with `window` as the one the driver, as a connection, drives: a composed method
    /// that names its window is run over the connection, whose own window stands again after it.
    pub(crate) fn connected_to<T>(
        &mut self,
        window: WindowId,
        run: impl FnOnce(&mut Self) -> T,
    ) -> T {
        let own = self.connection_window.replace(window);
        self.run_then(run, |driver| driver.connection_window = own)
    }

    /// The OS lane the session's OS input goes through, when it has one.
    #[must_use]
    pub fn lane_name(&self) -> Option<&str> {
        self.lane().map(LaneWorker::name)
    }

    /// What the session's OS lane can do, when it has one.
    #[must_use]
    pub fn lane_capabilities(&self) -> Option<&crate::lane::LaneCapabilities> {
        self.lane().map(LaneWorker::capabilities)
    }

    pub(crate) fn lane(&self) -> Option<&LaneWorker> {
        self.lane.as_ref().filter(|_| self.allows(Authority::Os))
    }

    pub(crate) fn scenario(&self) -> Option<&Scenario> {
        self.scenario.as_ref()
    }

    /// Take the desktop's OS-input lock, once per session.
    pub(crate) fn lock_os_input(&mut self) -> Result<()> {
        if self.os_lock.is_none() {
            self.os_lock = Some(match &self.os_lock_path {
                Some(path) => OsInputLock::acquire(path)?,
                None => OsInputLock::acquire_default()?,
            });
        }
        Ok(())
    }

    /// Announce `line` before the session's first OS event: on stderr, and into the report.
    pub(crate) fn announce_once(&mut self, line: impl FnOnce() -> String) {
        if self.announced {
            return;
        }
        self.announced = true;
        let line = line();
        eprintln!("{line}");
        self.announcements.push(line);
    }
}

impl fmt::Debug for Driver {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Driver")
            .field("app", &self.app())
            .field("isolation", &self.isolation())
            .field("policy", &self.policy)
            .field("lane", &self.lane)
            .finish_non_exhaustive()
    }
}

/// `output` read as `method`'s output.
pub(crate) fn decode<T: DeserializeOwned>(method: &str, output: Value) -> Result<T> {
    serde_json::from_value(output).map_err(|error| Error::Protocol {
        message: format!("the answer to `{method}` does not read as its output: {error}"),
    })
}

/// `result` read directly as `method`'s output without materializing a `serde_json::Value` DOM
/// when `result` came off the wire as a `RawValue`.
pub(crate) fn decode_reply<T: DeserializeOwned>(
    method: &str,
    result: crate::connection::ReplyResult,
) -> Result<T> {
    match result {
        crate::connection::ReplyResult::Raw(raw) => {
            serde_json::from_str(raw.get()).map_err(|error| Error::Protocol {
                message: format!("the answer to `{method}` does not read as its output: {error}"),
            })
        }
        crate::connection::ReplyResult::Parsed(output) => decode(method, output),
    }
}

/// `M`'s answer as its output, holding the payload that came behind it where the output has a
/// place for one.
pub(crate) fn received_reply<M: Method>(reply: Reply) -> Result<M::Output>
where
    M::Output: DeserializeOwned,
{
    let mut output = decode_reply::<M::Output>(M::NAME, reply.result)?;
    attach_payload(&mut output, reply.payload);
    Ok(output)
}

/// As [`received_reply`], borrowing `result` without consuming it.
fn received_reply_ref<M: Method>(
    result: &crate::connection::ReplyResult,
    payload: Option<Vec<u8>>,
) -> Result<M::Output>
where
    M::Output: DeserializeOwned,
{
    let mut output: M::Output = match result {
        crate::connection::ReplyResult::Raw(raw) => {
            serde_json::from_str(raw.get()).map_err(|error| Error::Protocol {
                message: format!(
                    "the answer to `{}` does not read as its output: {error}",
                    M::NAME
                ),
            })?
        }
        crate::connection::ReplyResult::Parsed(value) => decode(M::NAME, value.clone())?,
    };
    attach_payload(&mut output, payload);
    Ok(output)
}

fn attach_payload<T: 'static>(output: &mut T, payload: Option<Vec<u8>>) {
    if let Some(rows) = payload
        && let Some(shot) = (output as &mut dyn Any).downcast_mut::<Screenshot>()
    {
        shot.pixels = Pixels::rgba8(rows);
    }
}

/// How long the app may hold a request for `method` with `params` past serving it: a wait's
/// timeout, an input sequence's span, a gesture's act timeout, an exploration or a check. A window method's own parameters
/// say it ([`TargetsWindow::holds_for`](flui_protocol::method::TargetsWindow::holds_for)); a frame
/// or settle wait holds for its timeout.
fn holds_for(method: &str, params: &Value) -> Duration {
    fn held<P: DeserializeOwned + flui_protocol::method::TargetsWindow>(
        params: &Value,
    ) -> Duration {
        serde_json::from_value::<P>(params.clone())
            .map_or(Duration::ZERO, |params| params.holds_for())
    }
    let timeout =
        |ms: Option<u64>| Duration::from_millis(ms.unwrap_or(WaitParams::DEFAULT_TIMEOUT_MS));
    match method {
        "wait.frames" => {
            return serde_json::from_value::<FramesParams>(params.clone())
                .map_or(Duration::ZERO, |p| timeout(p.timeout_ms));
        }
        "wait.settled" => {
            return serde_json::from_value::<SettledParams>(params.clone())
                .map_or(Duration::ZERO, |p| timeout(p.timeout_ms));
        }
        method::InputPerformActions::NAME => return held::<InputParams>(params),
        method::AuditTextScale::NAME => {
            return serde_json::from_value::<TextScaleParams>(params.clone())
                .map_or(Duration::ZERO, |params| params.holds_for());
        }
        method::AppCheck::NAME => {
            // None at all are the defaults, as the run reads them.
            return serde_json::from_value::<Option<CheckParams>>(params.clone())
                .map_or(Duration::ZERO, |p| p.unwrap_or_default().holds_for());
        }
        method::AppExplore::NAME => {
            // None at all are the defaults, as the run reads them.
            return serde_json::from_value::<Option<ExploreParams>>(params.clone())
                .map_or(Duration::ZERO, |p| p.unwrap_or_default().holds_for());
        }
        _ => {}
    }
    macro_rules! window_methods {
        ($($ty:ident = $name:literal, $effect:ident, $($leaves:ident)+, $tier:ident, $params:ty => $output:ty;)+) => {
            match method {
                $($name => held::<$params>(params),)+
                _ => Duration::ZERO,
            }
        };
    }
    flui_protocol::for_each_window_method!(window_methods)
}

#[cfg(test)]
mod tests;
