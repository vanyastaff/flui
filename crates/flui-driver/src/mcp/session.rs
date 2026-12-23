//! The adapter's connections to the app: one that reads, opened by the first call an observer may
//! make, and one that acts, opened by the first call an observer may not, so a model that only
//! reads leaves the driver's seat to a person (ADR-0421 §7). Both are to one process: a
//! connection that finds another closes the one beside it.

use std::thread;
use std::time::{Duration, Instant};

use flui_protocol::error::{ErrorCode, ErrorObject, HandleKind, Retry};
use flui_protocol::method::ServedBy;
use flui_protocol::session::{ClientRole, Empty, Holds, WindowHolds};
use serde_json::{Value, json};

use super::process::{Handles, Process, Reached, Read};
use super::{Host, schema};
use crate::rows::Row;
use crate::{Driver, Error, call_repeats};

/// How long a call waits for an app that has not bound its endpoint yet (still building, or
/// restarting), and for the driver's seat.
const CONNECT_WAIT: Duration = Duration::from_secs(10);

/// How long one try to connect takes at most, before the app's address is asked for again.
const TRY: Duration = Duration::from_millis(500);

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
    /// What went before it, said by the first result after.
    pub(super) lost: Option<Lost>,
}

/// What went between two calls, the greater loss last.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Lost {
    /// A connection, with what it held in the app.
    Connection,
    /// The app: another process answers now, or one that cannot be told from another.
    App,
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
    /// What went with a connection, while no result has said so.
    lost: Option<Lost>,
}

impl<H: Host> Session<H> {
    pub(super) fn new(host: H) -> Self {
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
            lost: None,
        }
    }

    /// Calls `row`'s method with `params`, which name `handles`, a window left out being the app's
    /// only one.
    pub(super) fn call(&mut self, row: &Row, params: Value, handles: &Handles) -> Called {
        let asked = Instant::now();
        let (answer, lost) = self.make(row, params, handles);
        self.seats.waited(asked.elapsed());
        let read = self.process.take_read();
        Called { answer, read, lost }
    }

    fn make(&mut self, row: &Row, mut params: Value, handles: &Handles) -> (Outcome, Option<Lost>) {
        if schema::reads_back(row)
            && let Some(params) = params.as_object_mut()
        {
            params.entry("snapshot").or_insert_with(|| json!("delta"));
        }
        if row.method().served_by == ServedBy::Supervisor {
            let answer = self.host.run(row.name, params);
            return (answer.map(|value| Answer { value, image: None }), None);
        }
        if row.name == "session.holds" {
            return (self.holds(), None);
        }
        let role = if ClientRole::Observer.may_call(row.method().effect) {
            ClientRole::Observer
        } else {
            ClientRole::Driver
        };
        let asked = Instant::now();
        let answer = self.call_as(role, row, &params, handles);
        let seat = self.seats.of(role);
        // `call` adds the time since.
        seat.last_call = asked;
        let is_open = seat.connection.is_some();
        (answer, if is_open { self.lost.take() } else { None })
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

    /// When the first of the open connections has had no call for `timeout`.
    pub(super) fn idle_at(&self, timeout: Duration) -> Option<Instant> {
        [&self.seats.observer, &self.seats.driver]
            .into_iter()
            .filter(|seat| seat.connection.is_some())
            .filter_map(|seat| seat.last_call.checked_add(timeout))
            .min()
    }

    /// Closes each connection that has had no call for `timeout` and holds nothing, so the seat
    /// of a model that went silent is a person's to take. One that holds something is asked again
    /// after as long.
    pub(super) fn close_idle(&mut self, timeout: Duration) {
        for role in ROLES {
            let seat = self.seats.of(role);
            if seat.connection.is_none() || seat.last_call.elapsed() < timeout {
                continue;
            }
            let held = self.held(role);
            let seat = self.seats.of(role);
            match held {
                Ok(Some(held)) if !is_empty(&held) => seat.last_call = Instant::now(),
                Ok(_) => seat.connection = None,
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

    /// Lets the connection of `role` go, which broke, and keeps that a result has to say so.
    fn lose(&mut self, role: ClientRole) {
        self.seats.of(role).connection = None;
        self.lost = self.lost.max(Some(Lost::Connection));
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

    /// What the connection of `role` holds, `None` when none is open.
    fn held(&mut self, role: ClientRole) -> crate::Result<Option<Holds>> {
        if !self.is_open(role) {
            return Ok(None);
        }
        let connection = self.seats.of(role).connection.as_mut();
        connection
            .map(|connection| connection.call::<flui_protocol::method::SessionHolds>(Empty {}))
            .transpose()
    }

    /// Connects to the app the host names, asking again until [`CONNECT_WAIT`] ends while the app
    /// does not answer or another client, this adapter's own last conversation perhaps, has the
    /// driver's seat.
    fn dial(&mut self, role: ClientRole) -> Result<(), Box<ErrorObject>> {
        let deadline = Instant::now() + CONNECT_WAIT;
        loop {
            let app = self.host.app()?;
            let connected = if role.is_driver() {
                Driver::attach(&app.endpoint, &app.token, TRY)
            } else {
                Driver::observe(&app.endpoint, &app.token, TRY)
            };
            let error = match connected {
                Ok(connection) => {
                    let pid = connection.app().and_then(|app| app.pid);
                    let beside = beside(role);
                    let is_beside_open = self.is_open(beside);
                    if self.process.meet(Reached { pid, app }, is_beside_open) {
                        // Left open, it would go on answering for the app before.
                        self.seats.of(beside).connection = None;
                        self.lost = Some(Lost::App);
                    }
                    self.seats.of(role).connection = Some(connection);
                    return Ok(());
                }
                Err(error) => error,
            };
            let may_pass = matches!(
                error,
                Error::Io(_) | Error::Protocol { .. } | Error::NotDriver { .. }
            ) || is_gone(&error);
            if !may_pass || Instant::now() >= deadline {
                return Err(unreachable_app(&error));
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
fn unreachable_app(error: &Error) -> Box<ErrorObject> {
    if !matches!(error, Error::Io(_) | Error::Protocol { .. }) && !is_gone(error) {
        return Box::new(error.to_wire());
    }
    let mut object = Box::new(ErrorObject::new(
        ErrorCode::Gone,
        format!("{error}. Is the app running? Start it with `flui run --agent`."),
    ));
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
