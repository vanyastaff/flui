//! The adapter's connections to the app: one that reads, opened by the first call an observer may
//! make, and one that acts, opened by the first call an observer may not, so a model that only
//! reads leaves the driver's seat to a person (ADR-0421 §7). Both are to one process: a
//! connection that finds another closes the one beside it. A server that keeps traces makes every
//! call over one of them, so that a trace holds them all in the order they were made.

use std::path::PathBuf;
use std::thread;
use std::time::{Duration, Instant};

use flui_protocol::error::{ErrorCode, ErrorObject, HandleKind, Retry};
use flui_protocol::method::ServedBy;
use flui_protocol::report::Report;
use flui_protocol::session::{ClientRole, Empty, Holds, WindowHolds};
use serde_json::{Value, json};

use super::process::{Handles, Process, Reached, Read};
use super::traces::Traces;
use super::{App, Grant, Host, schema};
use crate::rows::Row;
use crate::{Driver, Error, call_repeats};

/// How long a call waits for an app that has not bound its endpoint yet (still building, or
/// restarting), and for the driver's seat.
const CONNECT_WAIT: Duration = Duration::from_secs(10);

/// How long one try to connect takes at most, before the app's address is asked for again.
const TRY: Duration = Duration::from_millis(500);

/// How often a connection with a trace is looked after between two calls. What a person does in the app
/// meanwhile are rows for the trace, some hundreds a second while a pointer moves, and one look takes the
/// few that wait for the driver; past a bounded number behind them the app drops the rest.
const LOOK: Duration = Duration::from_millis(20);

/// The window written where a call leaves its window out, for the questions whose answer does not
/// depend on which it is.
pub(super) const ANY_WINDOW: &str = "w1";

/// How long to wait between two tries.
const PAUSE: Duration = Duration::from_millis(100);

/// The answer to a call, or the refusal of it.
pub(super) type Outcome = Result<Answer, Box<ErrorObject>>;

/// What a call came to.
#[derive(Debug)]
pub(super) struct Called {
    pub(super) answer: Outcome,
    /// The handles it names.
    pub(super) read: Read,
    /// What happened to the connections before it, said by the first result after.
    pub(super) news: News,
}

/// What happened to the connections that the model has to hear.
#[derive(Debug, Default)]
pub(super) struct News {
    pub(super) lost: Option<Lost>,
    /// What became of the trace of the connection.
    pub(super) trace: Option<Traced>,
}

impl News {
    /// Adds what happened `later`, a loss never made smaller.
    pub(super) fn add(&mut self, later: Self) {
        self.lost = self.lost.max(later.lost);
        self.trace = later.trace.or_else(|| self.trace.take());
    }
}

/// What a model hears of the trace of its calls.
#[derive(Debug)]
pub(super) enum Traced {
    /// A new connection has one, in this directory.
    In(PathBuf),
    /// It could no longer be written, for this reason: no call after it is in it.
    Ended(String),
}

/// What went between two calls, the greater loss last.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Lost {
    /// A connection, with what it held in the app.
    Connection,
    /// The app: another process answers now, or one that cannot be told from another.
    App,
}

/// Why no connection was opened.
#[derive(Debug)]
enum NotOpen {
    /// The app was not reached, or refused it.
    App(Error),
    /// Its trace could not start.
    Trace(Error),
}

impl NotOpen {
    /// Whether another try may open one: the app is starting, or another client leaves its seat.
    fn may_pass(&self) -> bool {
        match self {
            Self::App(error) => {
                matches!(
                    error,
                    Error::Io(_) | Error::Protocol { .. } | Error::NotDriver { .. }
                ) || is_gone(error)
            }
            Self::Trace(error) => is_gone(error),
        }
    }

    /// The answer to the call it was to be opened for, which was not sent.
    fn into_answer(self) -> ErrorObject {
        match self {
            Self::Trace(error) if !is_gone(&error) => {
                let mut object = error.to_wire();
                object.message = format!(
                    "not sent, since its trace could not start: {}",
                    object.message
                );
                // What it says of the trace's own calls is not said of this one, which may be sent.
                object.effect = None;
                object.kind = None;
                object.handle = None;
                if matches!(object.code, ErrorCode::Timeout | ErrorCode::Gone) {
                    object.retry = Retry::Soon;
                }
                object
            }
            Self::App(error) | Self::Trace(error) => unreachable_app(&error),
        }
    }
}

/// Why a call was not answered.
enum Unmade {
    /// It names a handle of an app that was replaced, and was not sent.
    Stale(Box<ErrorObject>),
    Failed(Error),
}

impl From<Error> for Unmade {
    fn from(error: Error) -> Self {
        Self::Failed(error)
    }
}

/// What the app answered with.
#[derive(Debug)]
pub(super) struct Answer {
    pub(super) value: Value,
    /// The pixels that followed it.
    pub(super) image: Option<Vec<u8>>,
}

/// One connection.
#[derive(Debug)]
struct Seat {
    connection: Option<Driver>,
    /// When its last call was answered, later by as long as calls on the other took since.
    last_call: Instant,
}

/// The two connections, by the role each has in the app.
#[derive(Debug)]
struct Seats {
    observer: Seat,
    driver: Seat,
}

impl Seats {
    fn of(&mut self, role: ClientRole) -> &mut Seat {
        if role.is_driver() {
            &mut self.driver
        } else {
            &mut self.observer
        }
    }

    /// Stops the idle clock of both for a call that `took` this long.
    fn waited(&mut self, took: Duration) {
        for role in ROLES {
            self.of(role).last_call += took;
        }
    }
}

/// The roles of the two connections, the one that reads first.
const ROLES: [ClientRole; 2] = [ClientRole::Observer, ClientRole::Driver];

/// The connection beside the one of `role`.
fn beside(role: ClientRole) -> ClientRole {
    if role.is_driver() {
        ClientRole::Observer
    } else {
        ClientRole::Driver
    }
}

/// The adapter's connections.
pub(super) struct Session<H> {
    host: H,
    seats: Seats,
    process: Process,
    /// What happened to the connections, while no result has said so.
    news: News,
    /// How long a connection that had no call and holds nothing is kept, where it has no trace.
    idle_timeout: Option<Duration>,
    /// The traces it keeps of its calls.
    traces: Option<Traces>,
}

impl<H: Host> Session<H> {
    pub(super) fn new(host: H, grant: &Grant) -> Self {
        let seat = || Seat {
            connection: None,
            last_call: Instant::now(),
        };
        Self {
            host,
            seats: Seats {
                observer: seat(),
                driver: seat(),
            },
            process: Process::default(),
            news: News::default(),
            idle_timeout: grant.idle_timeout,
            traces: Traces::of(grant),
        }
    }

    /// Calls `row`'s method with `params`, which name `handles`, a window left out being the app's
    /// only one.
    pub(super) fn call(&mut self, row: &Row, params: Value, handles: &Handles) -> Called {
        let asked = Instant::now();
        let (answer, news) = self.make(row, params, handles);
        self.seats.waited(asked.elapsed());
        let read = self.process.take_read();
        Called { answer, read, news }
    }

    fn make(&mut self, row: &Row, mut params: Value, handles: &Handles) -> (Outcome, News) {
        if schema::reads_back(row)
            && let Some(params) = params.as_object_mut()
        {
            params.entry("snapshot").or_insert_with(|| json!("delta"));
        }
        if row.method().served_by == ServedBy::Supervisor {
            let answer = self.host.run(row.name, params);
            return (
                answer.map(|value| Answer { value, image: None }),
                News::default(),
            );
        }
        if row.name == "session.holds" {
            return (self.holds(), News::default());
        }
        let role = self.role(row);
        let asked = Instant::now();
        let answer = self.call_as(role, row, &params, handles);
        self.give_up_a_lost_trace(role);
        let seat = self.seats.of(role);
        // `call` adds the time since.
        seat.last_call = asked;
        let is_open = seat.connection.is_some();
        // Another connection says what went with this one. What became of its trace is the model's to
        // hear either way: a call that ended the app is the last in it.
        let news = News {
            lost: self.news.lost.take_if(|_| is_open),
            trace: self.news.trace.take(),
        };
        (answer, news)
    }

    /// The connection `row` is called over.
    fn role(&self, row: &Row) -> ClientRole {
        if let Some(traces) = &self.traces {
            traces.role()
        } else if ClientRole::Observer.may_call(row.method().effect) {
            ClientRole::Observer
        } else {
            ClientRole::Driver
        }
    }

    /// What the two connections hold, as one lease: a model asks what its calls left, whichever
    /// connection made them.
    fn holds(&mut self) -> Outcome {
        let mut windows: Vec<WindowHolds> = Vec::new();
        let mut app_subscriptions = Vec::new();
        for role in ROLES {
            // A connection that is not open holds nothing.
            let held = self.held(role).map_err(|error| Box::new(error.to_wire()))?;
            let Some(held) = held else { continue };
            app_subscriptions.extend(held.app_subscriptions);
            for held in held.windows {
                match windows.iter_mut().find(|known| known.window == held.window) {
                    Some(known) => join(known, held),
                    None => windows.push(held),
                }
            }
        }
        windows.sort_by_key(|held| held.window);
        serde_json::to_value(Holds::new(windows, app_subscriptions))
            .map(|value| Answer { value, image: None })
            .map_err(|error| Box::new(ErrorObject::new(ErrorCode::Platform, error.to_string())))
    }

    /// When the connections are to be tended, with no call to make: never while none is open.
    pub(super) fn to_be_tended_at(&self) -> Option<Instant> {
        let mut open = [&self.seats.observer, &self.seats.driver]
            .into_iter()
            .filter(|seat| seat.connection.is_some());
        if self.traces.is_some() {
            open.next().map(|_| Instant::now() + LOOK)
        } else {
            let timeout = self.idle_timeout?;
            open.filter_map(|seat| seat.last_call.checked_add(timeout))
                .min()
        }
    }

    /// Tends the connections, with no call to make: takes what the app sent for a trace, or closes
    /// what went idle. One with a trace is never idle, since the trace is of it from its first call
    /// to its last.
    pub(super) fn tend(&mut self) {
        if self.traces.is_some() {
            for role in ROLES {
                // The look hands the trace what came, and lets a connection that broke go.
                self.is_open(role);
                self.give_up_a_lost_trace(role);
            }
        } else if let Some(timeout) = self.idle_timeout {
            self.close_idle(timeout);
        }
    }

    /// Tells the host of a trace that can no longer be written, once. The calls go on without it:
    /// what the model is at is worth more than the rest of its trace.
    fn give_up_a_lost_trace(&mut self, role: ClientRole) {
        if let Some(connection) = &mut self.seats.of(role).connection
            && connection.has_lost_its_trace()
        {
            let kept = connection.finish_trace(&mut Report::new());
            if let Err(why) = &kept {
                self.news.trace = Some(Traced::Ended(why.to_string()));
            }
            self.host.kept(kept);
        }
    }

    /// Closes each connection that has had no call for `timeout` and holds nothing, so the seat
    /// of a model that went silent is a person's to take. One that holds something is asked again
    /// after as long.
    fn close_idle(&mut self, timeout: Duration) {
        for role in ROLES {
            let seat = self.seats.of(role);
            if seat.connection.is_none() || seat.last_call.elapsed() < timeout {
                continue;
            }
            let held = self.held(role);
            let seat = self.seats.of(role);
            match held {
                Ok(Some(held)) if !is_empty(&held) => seat.last_call = Instant::now(),
                Ok(_) => self.close(role),
                Err(_) => seat.last_call = Instant::now(),
            }
        }
    }

    /// Makes the call over the connection of `role`, opening it first where it is not open. One
    /// that broke is replaced, and the call goes again when it repeats.
    fn call_as(
        &mut self,
        role: ClientRole,
        row: &Row,
        params: &Value,
        handles: &Handles,
    ) -> Outcome {
        let repeats = {
            let mut named = params.clone();
            row.name_window(&mut named, Some(ANY_WINDOW));
            call_repeats(row.name, &named)
        };
        let mut again = true;
        loop {
            // Asked first, so that a call never goes to a connection already gone: one that acts
            // could not go again.
            if !self.is_open(role) {
                self.dial(role)?;
            }
            let connection = self.seats.of(role).connection.as_mut();
            let connection = connection.expect("BUG: it is open or was dialed above");
            let error = match attempt(connection, &mut self.process, row, params.clone(), handles) {
                Ok(answer) => return Ok(answer),
                Err(Unmade::Stale(error)) => return Err(error),
                Err(Unmade::Failed(error)) => error,
            };
            let is_gone = is_gone(&error);
            if is_gone {
                self.lose(role);
            }
            if !(is_gone && std::mem::take(&mut again) && repeats) {
                return Err(Box::new(error.to_wire()));
            }
        }
    }

    /// Closes the connection of `role`, which ends the trace of it.
    fn close(&mut self, role: ClientRole) {
        let connection = self.seats.of(role).connection.take();
        if let Some(mut connection) = connection
            && connection.is_tracing()
        {
            self.host.kept(connection.finish_trace(&mut Report::new()));
        }
    }

    /// Closes the connections: no call is to come.
    pub(super) fn end(mut self) {
        for role in ROLES {
            self.close(role);
        }
    }

    /// Lets the connection of `role` go, which broke, and keeps that a result has to say so.
    fn lose(&mut self, role: ClientRole) {
        self.close(role);
        self.news.lost = self.news.lost.max(Some(Lost::Connection));
    }

    /// Whether the connection of `role` is open, letting one that broke go.
    fn is_open(&mut self, role: ClientRole) -> bool {
        let Some(connection) = &mut self.seats.of(role).connection else {
            return false;
        };
        let is_open = connection.is_connected();
        if !is_open {
            self.lose(role);
        }
        is_open
    }

    /// What the connection of `role` holds, `None` when none is open. The recording a trace started is
    /// not something a call left.
    fn held(&mut self, role: ClientRole) -> crate::Result<Option<Holds>> {
        if !self.is_open(role) {
            return Ok(None);
        }
        let connection = self.seats.of(role).connection.as_mut();
        let Some(connection) = connection else {
            return Ok(None);
        };
        let mut held = connection.call::<flui_protocol::method::SessionHolds>(Empty {})?;
        if let Some((window, recording)) = connection.traced_recording() {
            for held in held.windows.iter_mut().filter(|held| held.window == window) {
                held.recordings.retain(|held| *held != recording);
            }
            held.windows
                .retain(|held| *held != WindowHolds::new(held.window));
        }
        Ok(Some(held))
    }

    /// Connects to `app` in `role`, and starts the trace of the connection where one is kept, whose
    /// directory is the second.
    fn connect(&self, app: &App, role: ClientRole) -> Result<(Driver, Option<PathBuf>), NotOpen> {
        let connected = if role.is_driver() {
            Driver::attach(&app.endpoint, &app.token, TRY)
        } else {
            Driver::observe(&app.endpoint, &app.token, TRY)
        };
        let mut connection = connected.map_err(NotOpen::App)?;
        let trace = match &self.traces {
            Some(traces) => Some(traces.start(&mut connection).map_err(NotOpen::Trace)?),
            None => None,
        };
        Ok((connection, trace))
    }

    /// Connects to the app the host names, asking again until [`CONNECT_WAIT`] ends while the app
    /// does not answer or another client, this adapter's own last conversation perhaps, has the
    /// driver's seat.
    fn dial(&mut self, role: ClientRole) -> Result<(), Box<ErrorObject>> {
        let deadline = Instant::now() + CONNECT_WAIT;
        loop {
            let app = self.host.app()?;
            let error = match self.connect(&app, role) {
                Ok((connection, trace)) => {
                    let pid = connection.app().and_then(|app| app.pid);
                    let beside = beside(role);
                    let is_beside_open = self.is_open(beside);
                    if self.process.meet(Reached { pid, app }, is_beside_open) {
                        // Left open, it would go on answering for the app before.
                        self.close(beside);
                        self.news.lost = Some(Lost::App);
                    }
                    self.seats.of(role).connection = Some(connection);
                    self.news.trace = trace.map(Traced::In);
                    return Ok(());
                }
                Err(error) => error,
            };
            if !error.may_pass() || Instant::now() >= deadline {
                return Err(Box::new(error.into_answer()));
            }
            thread::sleep(PAUSE);
        }
    }
}

/// Makes the call, naming the app's only window where `params` name none.
fn attempt(
    connection: &mut Driver,
    process: &mut Process,
    row: &Row,
    mut params: Value,
    handles: &Handles,
) -> Result<Answer, Unmade> {
    process.check(handles).map_err(Unmade::Stale)?;
    if row.name_window(&mut params, None) {
        let windows = connection.windows()?;
        let [only] = windows.as_slice() else {
            return Err(which_window(&windows).into());
        };
        let only = only.to_string();
        row.name_window(&mut params, Some(&only));
    }
    let (value, image) = connection
        .call_with_payload(row.name, params.clone())
        .inspect_err(|error| process.keep_refused(row, &params, &error.to_wire()))?;
    process.keep(row, &params, &value);
    Ok(Answer { value, image })
}

fn which_window(windows: &[flui_protocol::tree::WindowId]) -> Error {
    if windows.is_empty() {
        return Error::NotFound {
            message: "the app has no window with content yet".to_owned(),
            candidates: Vec::new(),
            effect: None,
            retry: Retry::Soon,
        };
    }
    let named: Vec<String> = windows.iter().map(ToString::to_string).collect();
    Error::invalid_argument(format!(
        "the app has {} windows ({}): name one in `window`, or in the element (`{}/e12`)",
        named.len(),
        named.join(", "),
        named[0]
    ))
}

fn is_gone(error: &Error) -> bool {
    matches!(
        error,
        Error::Gone {
            kind: Some(HandleKind::Process),
            ..
        }
    )
}

/// The answer to a call that found no app to make it to.
fn unreachable_app(error: &Error) -> ErrorObject {
    if !matches!(error, Error::Io(_) | Error::Protocol { .. }) && !is_gone(error) {
        return error.to_wire();
    }
    let mut object = ErrorObject::new(
        ErrorCode::Gone,
        format!("{error}. Is the app running? Start it with `flui run --agent`."),
    );
    object.kind = Some(HandleKind::Process);
    object.retry = Retry::WhenAppears;
    object
}

/// Joins what one connection holds in a window with what the other does.
fn join(known: &mut WindowHolds, held: WindowHolds) {
    known.pointers.extend(held.pointers);
    known.keys.extend(held.keys);
    known.gesture |= held.gesture;
    known.input_queued |= held.input_queued;
    known.clock_rate = known.clock_rate.or(held.clock_rate);
    known.span |= held.span;
    known.recordings.extend(held.recordings);
    known.subscriptions.extend(held.subscriptions);
    known.build_status |= held.build_status;
}

fn is_empty(held: &Holds) -> bool {
    held.app_subscriptions.is_empty()
        && held
            .windows
            .iter()
            .all(|holds| *holds == WindowHolds::new(holds.window))
}
