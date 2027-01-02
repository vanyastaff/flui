//! The adapter's connections to the app: one that reads, opened by the first call an observer may
//! make, and one that acts, opened by the first call an observer may not, so a model that only
//! reads leaves the driver's seat to a person (ADR-0421 §7). Each [wait](super::waits) gets one more,
//! which closes with it. All are to one run of the app: a connection that finds another closes the
//! ones kept from before. A server that keeps traces makes every call over one of the two, so that
//! a trace holds them all in the order they were made.

use std::path::PathBuf;
use std::thread;
use std::time::{Duration, Instant};

use flui_protocol::error::{ErrorCode, ErrorObject, HandleKind, Retry};
use flui_protocol::method::{
    self, AppLaunch, AppProcess, AppReload, Authority, Method as _, ServedBy, SessionClose,
    WindowLayoutShifts,
};
use flui_protocol::process::ProcessState;
use flui_protocol::report::Report;
use flui_protocol::session::{
    ClientRole, CloseReply, Empty, Epoch, Holds, LaunchParams, QualifiedHandle, RunMark,
    WindowHolds,
};
use serde_json::{Value, json};

use super::budget::Budget;
use super::calls::Call;
use super::layouts::Layouts;
use super::traces::Traces;
use super::{App, Grant, Host};
use crate::references;
use crate::rows::{Arguments, Row, qualify_refusal};
use crate::trace::TraceSummary;
use crate::{Driver, Error, Interrupt};

/// How long a call waits for an app that has not bound its endpoint yet (still building, or
/// restarting), and for the driver's seat.
const CONNECT_WAIT: Duration = Duration::from_secs(10);

/// How long an app that was launched, and whose process did not end, has to serve its first connection.
const STARTING: Duration = Duration::from_secs(120);

/// How often a launch asks meanwhile whether the process ended.
const LAUNCH_LOOK: Duration = Duration::from_secs(1);

/// How long one try to connect takes at most, before the app's address is asked for again.
const TRY: Duration = Duration::from_millis(500);

/// How often a connection with a trace is looked after between two calls. What a person does in the app
/// meanwhile are rows for the trace, some hundreds a second while a pointer moves, and one look takes the
/// few that wait for the driver; past a bounded number behind them the app drops the rest.
const LOOK: Duration = Duration::from_millis(20);

/// How long to wait between two tries.
const PAUSE: Duration = Duration::from_millis(100);

/// The answer to a call, or the refusal of it, its handles as the model reads them.
pub(super) type Outcome = Result<Answer, ErrorObject>;

/// What happened to the connections that the model has to hear.
#[derive(Debug, Default)]
pub(super) struct News {
    pub(super) session_loss: Option<SessionLoss>,
    /// The directory of the trace a new connection has.
    pub(super) kept_in: Option<PathBuf>,
    /// Why a trace ended before the calls it was of.
    pub(super) trace_failed: Option<String>,
    /// The model let the app go: a connection that broke before took nothing it still counts on.
    pub(super) let_go: bool,
}

impl News {
    /// Adds what happened `later`, a loss never made smaller.
    pub(super) fn add(&mut self, later: Self) {
        if later.let_go {
            self.session_loss
                .take_if(|session_loss| *session_loss == SessionLoss::Connection);
        }
        self.session_loss = self.session_loss.max(later.session_loss);
        if later.trace_failed.is_some() {
            // The directory told of before is of that trace.
            self.kept_in = None;
        }
        self.kept_in = later.kept_in.or_else(|| self.kept_in.take());
        self.trace_failed = later.trace_failed.or_else(|| self.trace_failed.take());
    }
}

/// What went between two calls, the greater loss last.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum SessionLoss {
    /// A connection, with what it held in the app.
    Connection,
    /// The app: another run of it answers now.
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
    /// Whether another try may open one: the app is starting or was replaced, or another client leaves
    /// its seat.
    fn may_pass(&self) -> bool {
        match self {
            Self::App(error) => {
                matches!(
                    error,
                    Error::Io(_) | Error::Protocol { .. } | Error::NotDriver { .. }
                ) || is_gone(error)
            }
            Self::Trace(error) => is_gone(error) || error.is_of_another_run(),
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
                if error.is_of_another_run() {
                    // `stale` alone would say that a handle of the call's is old.
                    object.code = ErrorCode::Gone;
                    object.kind = Some(HandleKind::Process);
                }
                if matches!(object.code, ErrorCode::Timeout | ErrorCode::Gone) {
                    object.retry = Retry::Soon;
                }
                object
            }
            Self::App(error) | Self::Trace(error) => unreachable_app(&error),
        }
    }
}

/// A picture that goes with an answer.
#[derive(Debug)]
pub(super) enum Picture {
    /// The rows of pixels of the screenshot the answer describes, to be made to fit.
    Screenshot(Vec<u8>),
    /// A PNG file that was made to fit, as the answer says it is.
    Png(Vec<u8>),
}

/// What the app answered with.
#[derive(Debug)]
pub(super) struct Answer {
    pub(super) value: Value,
    /// The picture that goes with it.
    pub(super) image: Option<Picture>,
    /// The run of the app its handles are of; `None` where no run gave it.
    pub(super) run: Option<RunMark>,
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

    /// Starts the idle clock of both anew where a wait beside them lasted `until` a later time than
    /// their calls.
    fn were_waited_beside(&mut self, until: Option<Instant>) {
        for role in ROLES {
            let seat = self.of(role);
            seat.last_call = until.map_or(seat.last_call, |until| seat.last_call.max(until));
        }
    }
}

/// The roles of the two connections, the one that reads first.
const ROLES: [ClientRole; 2] = [ClientRole::Observer, ClientRole::Driver];

/// The adapter's connections.
pub(super) struct Session<H> {
    host: H,
    seats: Seats,
    /// The run of the app the last connection reached; `None` before the first.
    app: Option<Epoch>,
    /// What happened to the connections, while no result has said so.
    news: News,
    /// What each connection may reach beside the app.
    authorities: Vec<Authority>,
    /// How long a connection that had no call and holds nothing is kept, where it has no trace.
    idle_timeout: Option<Duration>,
    /// Raised once nobody waits for what it does: the client, for the call it makes, and the server,
    /// for what it does between two.
    interrupt: Interrupt,
    /// The traces it keeps of its calls.
    traces: Option<Traces>,
    /// The layouts it keeps, where the model has the tool that compares them.
    layouts: Option<Layouts>,
}

impl<H: Host> Session<H> {
    /// One that gives up what it does between two calls once `left` is raised.
    pub(super) fn new(host: H, grant: &Grant, left: Interrupt) -> Self {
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
            app: None,
            news: News::default(),
            authorities: grant.authorities.clone(),
            idle_timeout: grant.idle_timeout,
            interrupt: left,
            traces: Traces::of(grant),
            layouts: method::find(WindowLayoutShifts::NAME)
                .is_some_and(|row| grant.lists(row))
                .then(Layouts::default),
        }
    }

    /// A connection for a wait alone, beside the two: it holds nothing, so nothing is lost where it is
    /// closed. `None` where the app takes no more of them: the wait is then a call like the others.
    /// It is given up once the call's interrupt is raised. Answers also with what went before it, for
    /// the first result after to say.
    pub(super) fn connect_a_wait(
        &mut self,
        wait: &Call,
    ) -> (Result<Option<Driver>, ErrorObject>, News) {
        let between_calls = std::mem::replace(&mut self.interrupt, wait.interrupt.clone());
        // An app that is there is not waited for: one that takes no other has no room.
        let is_there = ROLES.into_iter().any(|role| self.is_open(role));
        let within = if is_there {
            Duration::ZERO
        } else {
            CONNECT_WAIT
        };
        let reached = self.reach(ClientRole::Observer, wait.row.name, within);
        self.interrupt = between_calls;
        let connection = match reached {
            // It has no trace: a server that keeps traces makes every call over one connection.
            Ok((connection, _)) => Ok(Some(connection)),
            Err(_) if is_there => Ok(None),
            Err(why) => Err(why),
        };
        let news = News {
            session_loss: self
                .news
                .session_loss
                .take_if(|_| matches!(connection, Ok(Some(_)))),
            kept_in: None,
            trace_failed: None,
            let_go: false,
        };
        (connection, news)
    }

    /// Calls `row`'s method with `arguments`, a window left out being the app's only one. It is given
    /// up once `interrupt` is raised. Answers also with what went before the call, for the first
    /// result after to say.
    pub(super) fn call(
        &mut self,
        row: &Row,
        arguments: &Arguments,
        budget: Budget,
        interrupt: Interrupt,
    ) -> (Outcome, News) {
        let between_calls = std::mem::replace(&mut self.interrupt, interrupt);
        let asked = Instant::now();
        let made = self.make(row, arguments, budget);
        self.interrupt = between_calls;
        self.seats.waited(asked.elapsed());
        made
    }

    fn make(&mut self, row: &Row, arguments: &Arguments, budget: Budget) -> (Outcome, News) {
        if references::answers(row.name) {
            return (
                self.of_the_references(row, arguments, budget),
                News::default(),
            );
        }
        if row.method().served_by == ServedBy::Supervisor {
            let answer = arguments.for_run(None).and_then(|params| {
                if row.name == AppReload::NAME
                    && let Some(layouts) = &mut self.layouts
                {
                    layouts.keep_before_a_reload(self.host.app().ok(), &self.interrupt);
                }
                let value = self.host.run(row.name, params, &self.interrupt)?;
                Ok(Answer {
                    value,
                    image: None,
                    run: None,
                })
            });
            return (answer, News::default());
        }
        if row.name == SessionClose::NAME {
            return self.let_the_app_go();
        }
        if row.name == AppLaunch::NAME {
            return self.launch(arguments);
        }
        if row.name == "session.holds" {
            return (self.holds(), News::default());
        }
        let role = if row.only_waits() && self.seats.observer.connection.is_none() {
            // The app had no room for one more, so the wait goes over the one it has.
            self.seats
                .driver
                .connection
                .as_ref()
                .map(|_| ClientRole::Driver)
        } else {
            None
        };
        let mut role = role.unwrap_or_else(|| self.role(row));
        let asked = Instant::now();
        let answer = self.call_as(&mut role, row, arguments);
        self.give_up_a_lost_trace(role);
        let seat = self.seats.of(role);
        // `call` adds the time since.
        seat.last_call = asked;
        let is_open = seat.connection.is_some();
        // Another connection says what went with this one. What became of its trace is the model's to
        // hear either way: a call that ended the app is the last in it.
        let news = News {
            session_loss: self.news.session_loss.take_if(|_| is_open),
            kept_in: self.news.kept_in.take(),
            trace_failed: self.news.trace_failed.take(),
            let_go: false,
        };
        (answer, news)
    }

    /// The answer to `row`, one of what the project's tests would change: from the files of the project,
    /// with no app asked, dialed or waited for.
    fn of_the_references(&mut self, row: &Row, arguments: &Arguments, budget: Budget) -> Outcome {
        // A row whose authority was not granted is no tool of this server: none comes here.
        let params = arguments.for_run(None)?;
        let pending = self.host.references()?;
        let within = references::Within {
            image: &|width, height| budget.image(width, height),
            text: Some(budget.bytes()),
            is_given_up: &|| self.interrupt.is_raised(),
        };
        let (value, png) = references::answer_within(&pending, row.name, params, &within)?;
        Ok(Answer {
            value,
            image: png.map(Picture::Png),
            run: None,
        })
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

    /// Has the host start the app, once none answers, and connects to it: what `app.launch` asks.
    /// A person's own run is never replaced, and an app launched before ends by `session.close`.
    fn launch(&mut self, arguments: &Arguments) -> (Outcome, News) {
        let asked = Instant::now();
        let params = self.launchable(arguments);
        let let_go = params.is_ok();
        let launched = params.and_then(|params| self.start_the_app(&params));
        for role in ROLES {
            // `call` adds the time since.
            self.seats.of(role).last_call = asked;
        }
        if let_go {
            // The handles of a run before went with it, and the model asked for the new one.
            self.news.session_loss = None;
        }
        let news = News {
            session_loss: self.news.session_loss.take(),
            kept_in: self.news.kept_in.take(),
            trace_failed: self.news.trace_failed.take(),
            let_go,
        };
        (launched, news)
    }

    /// What to launch, where no app answers.
    fn launchable(&mut self, arguments: &Arguments) -> Result<LaunchParams, ErrorObject> {
        let params = serde_json::from_value(arguments.for_run(None)?).map_err(|why| {
            let why = format!("the parameters of `app.launch` were not read: {why}");
            ErrorObject::new(ErrorCode::InvalidArgument, why)
        })?;
        let answers = self.answers();
        if self.interrupt.is_raised() {
            // A try that was given up says nothing of the app.
            return Err(crate::connection::not_sent(AppLaunch::NAME).to_wire());
        }
        if answers {
            let why = "an app of this project runs already, and the other tools reach it: \
                       `session_close` ends one that `app_launch` started, and one that a person \
                       started is theirs to end";
            return Err(ErrorObject::new(ErrorCode::Busy, why).retry(Retry::Never));
        }
        Ok(params)
    }

    fn start_the_app(&mut self, params: &LaunchParams) -> Outcome {
        for role in ROLES {
            self.close(role);
        }
        self.host.launch(params, &self.interrupt)?;
        if let Some(layouts) = &mut self.layouts {
            layouts.forget();
        }
        let role = self
            .traces
            .as_ref()
            .map_or(ClientRole::Observer, Traces::role);
        let attached = self
            .dial_the_launched(role)
            .and_then(|()| self.attached(role));
        attached.map_err(|error| {
            self.close(role);
            let ended = self.last_words(&error);
            // Nobody would end an app its caller was told did not start.
            self.host.end_launched();
            ended.unwrap_or(error)
        })
    }

    /// Why the app just launched is `gone`, once its host heard of its end, which may be a moment after
    /// the connection's.
    fn last_words(&mut self, error: &ErrorObject) -> Option<ErrorObject> {
        let deadline = Instant::now() + LAUNCH_LOOK;
        while error.code == ErrorCode::Gone && !self.interrupt.is_raised() {
            let ended = self.why_it_ended();
            if ended.is_some() || Instant::now() >= deadline {
                return ended;
            }
            #[expect(
                clippy::disallowed_methods,
                reason = "ADR-0634: the host that hears of the app's end is only asked"
            )]
            thread::sleep(PAUSE);
        }
        None
    }

    /// Opens the connection of `role` to the app just started, which may take its time to serve one: a
    /// page has yet to load. One whose process ended says so in its last words.
    fn dial_the_launched(&mut self, role: ClientRole) -> Result<(), ErrorObject> {
        let deadline = Instant::now() + STARTING;
        loop {
            let Err(error) = self.dial(role, AppLaunch::NAME, LAUNCH_LOOK) else {
                return Ok(());
            };
            if self.interrupt.is_raised() || error.retry == Retry::Never {
                return Err(error);
            }
            if let Some(ended) = self.why_it_ended() {
                return Err(ended);
            }
            if Instant::now() >= deadline {
                return Err(error);
            }
            #[expect(
                clippy::disallowed_methods,
                reason = "ADR-0634: another process begins to listen and tells nobody"
            )]
            thread::sleep(PAUSE);
        }
    }

    /// Why the app just launched is no longer there, in its own last words; `None` where it runs, or
    /// the host does not know.
    fn why_it_ended(&mut self) -> Option<ErrorObject> {
        let state = self
            .host
            .run(AppProcess::NAME, json!({}), &self.interrupt)
            .ok()?;
        let state: ProcessState = serde_json::from_value(state).ok()?;
        if state.running {
            return None;
        }
        let how = match (state.code, state.signal) {
            (Some(code), _) => format!(" with code {code}"),
            (None, Some(signal)) => format!(" by signal {signal}"),
            (None, None) => String::new(),
        };
        let mut message = format!("the application was built, and its process ended{how}");
        for line in &state.stderr {
            message.push('\n');
            message.push_str(line);
        }
        Some(ErrorObject::new(ErrorCode::Platform, message))
    }

    /// Whether an app answers where the host names one: any answer is one, a refusal too.
    fn answers(&mut self) -> bool {
        if ROLES.into_iter().any(|role| self.is_open(role)) {
            return true;
        }
        let Ok(app) = self.host.app() else {
            return false;
        };
        let role = ClientRole::Observer;
        match Driver::connect(&app.endpoint, &app.token, role, TRY, &self.interrupt) {
            Ok(_) => true,
            Err(error) => {
                !matches!(error, Error::Io(_) | Error::Protocol { .. }) && !is_gone(&error)
            }
        }
    }

    /// What the connection of `role`, just opened, is to.
    fn attached(&mut self, role: ClientRole) -> Outcome {
        let connection = self.seats.of(role).connection.as_mut();
        let connection = connection.expect("BUG: it was dialed");
        let run = connection.hello().epoch.mark();
        let attached = connection
            .interruptible(&self.interrupt, Driver::attached)
            .map_err(|error| refusal(&error, run))?;
        serde_json::to_value(attached)
            .map(|value| Answer {
                value,
                image: None,
                run: Some(run),
            })
            .map_err(|error| ErrorObject::new(ErrorCode::Platform, error.to_string()))
    }

    /// Closes the two connections, as `session.close` asks, and ends an app this server started. One
    /// that ran already releases what the calls left in it and runs on, and the next call connects anew. A
    /// wait under way has a connection of its own, and
    /// goes on.
    fn let_the_app_go(&mut self) -> (Outcome, News) {
        for role in ROLES {
            self.close(role);
        }
        self.news
            .session_loss
            .take_if(|session_loss| *session_loss == SessionLoss::Connection);
        self.host.end_launched();
        let answer = serde_json::to_value(CloseReply::default())
            .map(|value| Answer {
                value,
                image: None,
                run: None,
            })
            .map_err(|error| ErrorObject::new(ErrorCode::Platform, error.to_string()));
        let news = News {
            session_loss: None,
            kept_in: self.news.kept_in.take(),
            trace_failed: self.news.trace_failed.take(),
            let_go: true,
        };
        (answer, news)
    }

    /// What the two connections hold, as one lease: a model asks what its calls left, whichever
    /// connection made them.
    fn holds(&mut self) -> Outcome {
        let mut windows: Vec<WindowHolds> = Vec::new();
        let mut app_subscriptions = Vec::new();
        for role in ROLES {
            // A connection that is not open holds nothing.
            let held = self.held(role).map_err(|error| error.to_wire())?;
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
        let run = self.app.map(Epoch::mark);
        serde_json::to_value(Holds::new(windows, app_subscriptions))
            .map(|value| Answer {
                value,
                image: None,
                run,
            })
            .map_err(|error| ErrorObject::new(ErrorCode::Platform, error.to_string()))
    }

    /// When the connections are to be tended, with no call to make: never while none is open. The last
    /// wait beside them lasted `until` then.
    pub(super) fn next_tending(&mut self, until: Option<Instant>) -> Option<Instant> {
        self.seats.were_waited_beside(until);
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
    /// to its last. The last wait beside them lasted `until` then.
    pub(super) fn tend(&mut self, until: Option<Instant>) {
        self.seats.were_waited_beside(until);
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
            self.tell_of(kept);
        }
    }

    /// Tells the host what came of a trace, and the model of one that failed.
    fn tell_of(&mut self, kept: crate::Result<TraceSummary>) {
        if let Err(why) = &kept {
            self.news.trace_failed = Some(why.to_string());
            self.news.kept_in = None;
        }
        self.host.kept(kept);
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
    /// that broke is replaced, and the call goes again when it repeats, or when the app that
    /// answered was another run and did not look at it. A call meant for another run than the one
    /// that answers is not sent. `role` is that of the one that answered in the end: a wait goes over
    /// the one that acts only while it is open, and takes no seat of a person's in the next run.
    fn call_as(&mut self, role: &mut ClientRole, row: &Row, arguments: &Arguments) -> Outcome {
        let mut again = true;
        loop {
            // Asked first, so that a call never goes to a connection already gone: one that acts
            // could not go again.
            if !self.is_open(*role) {
                *role = self.role(row);
                self.dial(*role, row.name, CONNECT_WAIT)?;
            }
            let connection = self.seats.of(*role).connection.as_mut();
            let connection = connection.expect("BUG: it is open or was dialed above");
            let run = connection.hello().epoch.mark();
            let params = arguments.for_run(Some(run))?;
            let answered = connection.interruptible(&self.interrupt, |connection| {
                let params = with_a_window(connection, run, row, params)?;
                match &mut self.layouts {
                    Some(layouts) if row.name == WindowLayoutShifts::NAME => layouts
                        .answer(connection, params)
                        .map(|value| (value, None)),
                    _ => connection.call_with_payload(row.name, params),
                }
            });
            let error = match answered {
                Ok((value, image)) => {
                    let run = Some(run);
                    let image = image.map(Picture::Screenshot);
                    return Ok(Answer { value, image, run });
                }
                Err(error) => error,
            };
            let has_lost_it = has_lost_the_app(&error);
            if has_lost_it {
                self.lose(*role);
            }
            // A run that refused the call because it is another did not look at it.
            let may_go_again = has_lost_it && (arguments.repeats() || error.is_of_another_run());
            if !(may_go_again && std::mem::take(&mut again)) {
                return Err(refusal(&error, run));
            }
        }
    }

    /// Closes the connection of `role`, which ends the trace of it: a write of it that fails then is the
    /// model's to hear as any is.
    fn close(&mut self, role: ClientRole) {
        let connection = self.seats.of(role).connection.take();
        if let Some(mut connection) = connection
            && connection.is_tracing()
        {
            let kept = connection.interruptible(&self.interrupt, |connection| {
                connection.finish_trace(&mut Report::new())
            });
            self.tell_of(kept);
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
        self.news.session_loss = self.news.session_loss.max(Some(SessionLoss::Connection));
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

    /// What the connection of `role` holds, `None` when none is open or its app is gone. The
    /// recording a trace started is not something a call left.
    fn held(&mut self, role: ClientRole) -> crate::Result<Option<Holds>> {
        if !self.is_open(role) {
            return Ok(None);
        }
        let connection = self.seats.of(role).connection.as_mut();
        let connection = connection.expect("BUG: it was found open");
        let interrupt = &self.interrupt;
        let called = connection.interruptible(interrupt, |connection| {
            connection.call::<flui_protocol::method::SessionHolds>(Empty {})
        });
        let mut held = match called {
            Ok(held) => held,
            Err(error) if has_lost_the_app(&error) => {
                self.lose(role);
                return Ok(None);
            }
            Err(error) => return Err(error),
        };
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
        let mut connection = Driver::connect(&app.endpoint, &app.token, role, TRY, &self.interrupt)
            .map_err(NotOpen::App)?;
        connection.restrict_to(&self.authorities);
        connection.hold_out_for_a_window(CONNECT_WAIT);
        let trace = match &self.traces {
            Some(traces) => Some(
                connection
                    .interruptible(&self.interrupt, |connection| traces.start(connection))
                    .map_err(NotOpen::Trace)?,
            ),
            None => None,
        };
        Ok((connection, trace))
    }

    /// Opens the connection of `role` for a call of `method`.
    fn dial(
        &mut self,
        role: ClientRole,
        method: &str,
        within: Duration,
    ) -> Result<(), ErrorObject> {
        let (connection, trace) = self.reach(role, method, within)?;
        self.seats.of(role).connection = Some(connection);
        self.news.kept_in = trace;
        Ok(())
    }

    /// A new connection to the app the host names, and the directory of its trace. It is tried once,
    /// and again `within` that time while the app does not answer or another client, this adapter's own
    /// last conversation perhaps, has the driver's seat. It gives up once nobody waits for the call of
    /// `method` it is for.
    fn reach(
        &mut self,
        role: ClientRole,
        method: &str,
        within: Duration,
    ) -> Result<(Driver, Option<PathBuf>), ErrorObject> {
        let deadline = Instant::now() + within;
        loop {
            if self.interrupt.is_raised() {
                return Err(crate::connection::not_sent(method).to_wire());
            }
            let app = self.host.app()?;
            let error = match self.connect(&app, role) {
                Ok((connection, trace)) => {
                    let app = connection.hello().epoch;
                    let before = self.app.replace(app);
                    if before.is_some_and(|before| before != app) {
                        // Left open, they would go on answering for the run before.
                        for role in ROLES {
                            self.close(role);
                        }
                        self.news.session_loss = Some(SessionLoss::App);
                    }
                    return Ok((connection, trace));
                }
                Err(error) => error,
            };
            if self.interrupt.is_raised() {
                continue;
            }
            if !error.may_pass() || Instant::now() >= deadline {
                return Err(error.into_answer());
            }
            #[expect(
                clippy::disallowed_methods,
                reason = "ADR-0634: another process begins to listen and tells nobody"
            )]
            thread::sleep(PAUSE);
        }
    }
}

/// `params` for a call of `row`'s method to the app, which is `run`: with its only window named where
/// they name none.
pub(super) fn with_a_window(
    connection: &mut Driver,
    run: RunMark,
    row: &Row,
    mut params: Value,
) -> crate::Result<Value> {
    if row.name_window(&mut params, None) {
        let windows = connection.windows_once_shown()?;
        let [only] = windows.as_slice() else {
            return Err(which_window(&windows, run));
        };
        let only = only.to_string();
        row.name_window(&mut params, Some(&only));
    }
    Ok(params)
}

fn which_window(windows: &[flui_protocol::tree::WindowId], run: RunMark) -> Error {
    if windows.is_empty() {
        return Error::NotFound {
            message: "the app shows no window".to_owned(),
            candidates: Vec::new(),
            effect: None,
            retry: Retry::Soon,
        };
    }
    let named = windows
        .iter()
        .map(|window| QualifiedHandle::new(window, run));
    let named: Vec<String> = named.map(|window| window.to_string()).collect();
    let element = QualifiedHandle::new(format!("{}/e12", windows[0]), run);
    Error::invalid_argument(format!(
        "the app has {} windows ({}): name one in `window`, or in the element (`{element}`)",
        named.len(),
        named.join(", "),
    ))
}

/// Whether the connection a call failed on reaches the app no more: it broke, or another run is
/// behind it.
pub(super) fn has_lost_the_app(error: &Error) -> bool {
    is_gone(error) || error.is_of_another_run()
}

/// The answer to a call that `run` of the app failed with `error`.
pub(super) fn refusal(error: &Error, run: RunMark) -> ErrorObject {
    let mut refusal = error.to_wire();
    qualify_refusal(&mut refusal, run);
    refusal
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
    known.dialogs |= held.dialogs;
}

fn is_empty(held: &Holds) -> bool {
    held.app_subscriptions.is_empty()
        && held
            .windows
            .iter()
            .all(|holds| *holds == WindowHolds::new(holds.window))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What no result has said yet is said with what came after it: a trace that failed is not hidden
    /// by the next one, and hides the directory it was in itself.
    #[test]
    fn a_trace_that_failed_is_told_beside_the_next_one() {
        let kept_in = |dir: &str| News {
            kept_in: Some(dir.into()),
            ..News::default()
        };
        let mut news = kept_in("mcp-1");
        news.add(News {
            trace_failed: Some("the disk is full".to_owned()),
            ..News::default()
        });
        assert_eq!(news.kept_in, None);
        news.add(kept_in("mcp-2"));
        assert_eq!(news.kept_in, Some("mcp-2".into()));
        assert_eq!(news.trace_failed.as_deref(), Some("the disk is full"));
    }

    /// A relay that hands out the hello of a run that is gone lets no trace start for as long as the
    /// call waits, ten seconds: a test through the server would wait them too.
    #[test]
    fn a_call_whose_app_goes_on_being_replaced_is_not_told_that_a_handle_is_old() {
        let mut refusal = ErrorObject::new(ErrorCode::Stale, "it is meant for run 0000001");
        refusal.kind = Some(HandleKind::Process);
        let refusal = NotOpen::Trace(Error::from_wire(refusal));
        assert!(refusal.may_pass(), "the next hello may be the run's own");
        let answer = refusal.into_answer();
        assert_eq!(
            (answer.code, answer.kind, answer.retry),
            (ErrorCode::Gone, Some(HandleKind::Process), Retry::Soon)
        );
    }
}
