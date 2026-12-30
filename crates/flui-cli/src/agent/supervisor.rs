//! The run endpoint: `flui run --agent` serving the methods the protocol's table marks
//! `ServedBy::Supervisor` (`app.reload`, ADR-0401, `app.process`, `app.explore` and `app.check`) at an endpoint of its own
//! ([`super::serving`]), beside the app's.
//!
//! The app cannot rebuild itself, and a reload may replace its process, which ends every
//! connection to it; so a client asks the run, at the endpoint the session file names as `run`,
//! whose hello names no app. A call that changes the app is refused to an observer, as the app
//! refuses it ([`ClientRole::may_call`]).
//!
//! Each reload goes to the run's loop as a [`ReloadRequest`] ([`RunEndpoint::next_request`]). It is
//! answered with the report the loop writes for it, or `shutting_down` when it was dropped
//! unanswered: the run ended before the loop took it, or the step that took it failed, which says
//! `may_have_run`. A reload whose client withdrew it, or went, before the loop took it is not made;
//! one that runs goes on, and only the answer is lost.
//!
//! `app.process` is answered at once, to any client, from the [`AppProcesses`] the run's loop,
//! the thread that watches the app exit and the app's forwarders keep; an endpoint started without
//! them refuses it `not_supported`.
//!
//! `app.explore` and `app.check` start processes of their own, so they go to an [`Explorer`] and not to the loop, which
//! reloads the app meanwhile; an endpoint of a run whose app is not on this desktop has none.

use std::sync::mpsc::{self, Receiver, SyncSender, TrySendError};
use std::time::Duration;

use flui_protocol::error::{ErrorCode, ErrorObject, Retry};
use flui_protocol::method::{AppCheck, AppExplore, AppProcess, AppReload, Method};
use flui_protocol::reload::{ReloadParams, ReloadReport, ReloadTier};
use flui_protocol::session::{Capabilities, ClientRole, Epoch, HelloReply};
use flui_protocol::version::PROTOCOL_VERSION;
use serde::de::DeserializeOwned;
use serde_json::Value;

use super::app_process::AppProcesses;
use super::explorer::{Explorer, Searches};
use super::serving::{
    Answer, Answering, Answers, Call, GREETING_WAIT, MAX_CLIENTS, Served, Taken, busy, handed_on,
    refused,
};
use crate::error::{CliResult, ResultExt as _};

/// Why a client that waits for an answer is given no second one.
const WAITS_ALREADY: &str =
    "this connection waits for an answer of the run already; one call runs at a time";

/// A reload a client asked for, which the run's loop applies and answers.
#[derive(Debug)]
pub(crate) struct ReloadRequest {
    at_least: Option<ReloadTier>,
    answer: Answering,
}

impl ReloadRequest {
    /// The cheapest tier the reload may apply; `None` when the run places it itself.
    pub(crate) const fn at_least(&self) -> Option<ReloadTier> {
        self.at_least
    }

    /// Answers the client with `report`. A request dropped without one is answered
    /// `shutting_down`.
    pub(crate) fn answer(self, report: &ReloadReport) {
        self.answer.with(Answer::of(report));
    }
}

/// The run endpoint and the reloads its clients asked for. Dropping it answers every request it
/// still owes `shutting_down`.
pub(crate) struct RunEndpoint {
    /// Dropped before the endpoint, whose last turns answer the requests not taken.
    requests: Receiver<ReloadRequest>,
    served: Served,
}

impl RunEndpoint {
    /// Serves a fresh private endpoint, admitting the clients that present `token`, and answering
    /// `app.process` from `processes` and `app.explore` and `app.check` by `searches`, or refusing them without.
    ///
    /// # Errors
    ///
    /// The endpoint could not be made or bound, or the thread not started.
    pub(crate) fn start(
        token: String,
        processes: Option<AppProcesses>,
        searches: Option<Searches>,
    ) -> CliResult<Self> {
        Self::serve(token, processes, searches, GREETING_WAIT)
    }

    /// [`Self::start`], closing a client that sends no hello within `greeting_wait`.
    fn serve(
        token: String,
        processes: Option<AppProcesses>,
        searches: Option<Searches>,
        greeting_wait: Duration,
    ) -> CliResult<Self> {
        let epoch = Epoch::try_new(getrandom::u32).context("could not name this run")?;
        // One reload waits for each client, and the loop holds at most this many untaken: one that its
        // client withdrew counts until the loop looks, and one past them is refused `busy`.
        let (handed, requests) = mpsc::sync_channel(MAX_CLIENTS);
        let run = Run {
            epoch,
            handed,
            processes,
            explorer: searches.map(Explorer::new),
        };
        let served = Served::start("run", token, greeting_wait, run)?;
        Ok(Self { requests, served })
    }

    /// Where the endpoint is served.
    pub(crate) fn address(&self) -> &str {
        self.served.address()
    }

    /// The next reload a client asked for, without waiting, past those whose clients withdrew them or
    /// went. Once taken it is made whether or not its client still waits for the report.
    pub(crate) fn next_request(&self) -> Option<ReloadRequest> {
        loop {
            let request = self.requests.try_recv().ok()?;
            if request.answer.begin() {
                return Some(request);
            }
        }
    }
}

/// What the endpoint answers of the run.
struct Run {
    /// This `flui run`'s own run, not the app's: the endpoint outlives the processes it starts.
    epoch: Epoch,
    /// Where the reloads go.
    handed: SyncSender<ReloadRequest>,
    /// The app's processes `app.process` reads; none when the run keeps none.
    processes: Option<AppProcesses>,
    /// What makes the explorations and the checks; none when the app is not started on this desktop.
    explorer: Option<Explorer>,
}

impl Answers for Run {
    const MOST_UNWRITTEN: usize = 1 << 20;

    fn epoch(&self) -> Epoch {
        self.epoch
    }

    fn hello(&self, role: ClientRole) -> HelloReply {
        let mut capabilities = Capabilities::default();
        capabilities.methods = self.methods(role).into_iter().map(str::to_owned).collect();
        HelloReply::new(PROTOCOL_VERSION, self.epoch).capabilities(capabilities)
    }

    fn take(&mut self, call: Call, role: ClientRole, is_waiting: bool) -> Taken {
        let taken = match call.method.as_str() {
            AppProcess::NAME => return self.process_state(&call.params).into(),
            AppCheck::NAME => {
                self.search::<AppCheck>(&call.params, role, is_waiting, Explorer::check)
            }
            AppExplore::NAME => {
                self.search::<AppExplore>(&call.params, role, is_waiting, Explorer::explore)
            }
            AppReload::NAME => self.reload(call.params, role, is_waiting),
            other => Err(self.not_here(other, role)),
        };
        taken.unwrap_or_else(Taken::from)
    }
}

impl Run {
    /// The methods `role` may call here, by wire name, as the table lists them.
    fn methods(&self, role: ClientRole) -> Vec<&'static str> {
        let mut methods = Vec::new();
        if self.processes.is_some() {
            methods.push(AppProcess::NAME);
        }
        if self.explorer.is_some() && role.may_call(AppCheck::EFFECT) {
            methods.push(AppCheck::NAME);
        }
        if self.explorer.is_some() && role.may_call(AppExplore::EFFECT) {
            methods.push(AppExplore::NAME);
        }
        if role.may_call(AppReload::EFFECT) {
            methods.push(AppReload::NAME);
        }
        methods
    }

    fn not_here(&self, method: &str, role: ClientRole) -> ErrorObject {
        let serves = self
            .methods(role)
            .iter()
            .map(|method| format!("`{method}`"))
            .collect::<Vec<String>>()
            .join(" and ");
        let serves = if serves.is_empty() {
            "nothing this connection may call".to_owned()
        } else {
            format!("{serves} alone")
        };
        refused(
            ErrorCode::NotSupported,
            format!(
                "the run endpoint serves {serves}; any other method, `{method}` included, goes to \
                 the app's endpoint"
            ),
        )
    }

    /// Has the [`Explorer`] `begin` a search; the refusal when it may not.
    fn search<M: Method<Params: Default + DeserializeOwned>>(
        &mut self,
        params: &Value,
        role: ClientRole,
        is_waiting: bool,
        begin: impl FnOnce(&mut Explorer, M::Params) -> Result<Taken, ErrorObject>,
    ) -> Result<Taken, ErrorObject> {
        if !role.may_call(M::EFFECT) {
            return Err(refused(
                ErrorCode::NotDriver,
                format!(
                    "`{}` does what the app's buttons do; connect as a driver",
                    M::NAME
                ),
            ));
        }
        if is_waiting {
            return Err(busy(WAITS_ALREADY));
        }
        let params = if params.is_null() {
            M::Params::default()
        } else {
            read::<M>(params.clone())?
        };
        let Some(explorer) = &mut self.explorer else {
            return Err(refused(
                ErrorCode::NotSupported,
                "an app is explored and checked where the run starts it itself, on this desktop, and \
                 not on a device, in a simulator or in a page",
            ));
        };
        begin(explorer, params)
    }

    /// Hands a reload to the loop; the refusal when it may not go.
    fn reload(
        &self,
        params: Value,
        role: ClientRole,
        is_waiting: bool,
    ) -> Result<Taken, ErrorObject> {
        if !role.may_call(AppReload::EFFECT) {
            return Err(refused(
                ErrorCode::NotDriver,
                "a reload replaces the app; connect as a driver",
            ));
        }
        if is_waiting {
            return Err(busy(WAITS_ALREADY));
        }
        let params = if params.is_null() {
            ReloadParams::default()
        } else {
            read::<AppReload>(params)?
        };
        let (answer, awaited) = handed_on("the run ended before the reload did", false);
        let handing = ReloadRequest {
            at_least: params.at_least,
            answer,
        };
        match self.handed.try_send(handing) {
            Ok(()) => Ok(Taken::HandedOn(awaited)),
            Err(TrySendError::Full(_)) => {
                Err(busy("the run has as many reloads waiting as it takes"))
            }
            Err(TrySendError::Disconnected(_)) => {
                Err(refused(ErrorCode::ShuttingDown, "the run is ending"))
            }
        }
    }

    /// The current process's state, or why there is none.
    fn process_state(&self, params: &Value) -> Answer {
        if !params.is_null()
            && let Err(refusal) = read::<AppProcess>(params.clone())
        {
            return refusal.into();
        }
        let Some(processes) = &self.processes else {
            return ErrorObject::new(
                ErrorCode::NotSupported,
                "this run starts no process of its own to watch: the app runs on a device, in a \
                 simulator or in a page",
            )
            .into();
        };
        match processes.current() {
            Some(state) => Answer::of(&state),
            None => ErrorObject::new(
                ErrorCode::NotFound,
                "the run has not started the app yet: its first build runs or failed",
            )
            .retry(Retry::WhenAppears)
            .into(),
        }
    }
}

/// `params` as `M`'s.
fn read<M: Method>(params: Value) -> Result<M::Params, ErrorObject>
where
    M::Params: DeserializeOwned,
{
    serde_json::from_value(params)
        .map_err(|error| refused(ErrorCode::InvalidArgument, format!("{}: {error}", M::NAME)))
}

#[cfg(test)]
mod tests {
    use std::io::{BufRead as _, BufReader, Write as _};
    use std::sync::Arc;
    use std::time::Duration;

    use flui_driver::{Interrupt, local_name};
    use flui_protocol::act::EffectKind;
    use flui_protocol::check::{CheckParams, CheckReport};
    use flui_protocol::endpoint::PolledStream;
    use flui_protocol::error::ErrorCode;
    use flui_protocol::explore::{ExploreParams, ExploreReport, FoundFailure};
    use flui_protocol::overlay::Diagnostics;
    use flui_protocol::reload::{ReloadReport, ReloadTier, Reloaded};
    use flui_protocol::session::ClientRole;
    use interprocess::local_socket::Stream;
    use interprocess::local_socket::traits::Stream as _;
    use serde_json::{Value, json};

    use super::{RunEndpoint, Searches};
    use crate::agent::app_process::{AppProcesses, exited_with};
    use crate::agent::explorer::{Checks, Explores};

    use crate::agent::listener::polled;
    use crate::agent::{Credentials, Endpoint};
    use crate::testing::ready_within;

    const TOKEN: &str = "5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a";
    const WAIT: Duration = Duration::from_secs(10);

    fn serving() -> (RunEndpoint, Credentials) {
        let endpoint =
            RunEndpoint::start(TOKEN.to_owned(), None, None).expect("the endpoint starts");
        let credentials = Credentials {
            endpoint: Endpoint::Local(endpoint.address().to_owned()),
            token: TOKEN.to_owned(),
            pid: 0,
            run: None,
        };
        (endpoint, credentials)
    }

    /// The request the loop takes next, waiting for it.
    fn taken(endpoint: &RunEndpoint) -> super::ReloadRequest {
        let deadline = std::time::Instant::now() + WAIT;
        loop {
            if let Some(request) = endpoint.next_request() {
                return request;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "no request reached the loop"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// A client that sends whatever line it is given: a driver keeps back a call the endpoint's
    /// hello does not name.
    struct Client(Stream);

    impl Client {
        fn greeting(endpoint: &RunEndpoint, role: &str) -> Self {
            let stream = Stream::connect(local_name(endpoint.address()).unwrap()).expect("connect");
            let client = Self(stream);
            let protocol = flui_protocol::version::PROTOCOL_VERSION;
            let hello = client.ask(&json!({
                "hello": { "token": TOKEN, "protocol": protocol, "role": role }
            }));
            assert!(hello["hello"].is_object(), "{hello}");
            client
        }

        /// The error `method` is answered with.
        fn refused(&self, method: &str, params: &Value) -> Value {
            let mut answer = self.ask(&json!({ "id": 1, "method": method, "params": params }));
            answer["error"].take()
        }

        /// The line that answers `line`.
        fn ask(&self, line: &Value) -> Value {
            writeln!(&self.0, "{line}").expect("the line is sent");
            self.next_line()
        }

        /// The next line it is sent.
        fn next_line(&self) -> Value {
            let mut answer = String::new();
            BufReader::new(&self.0)
                .read_line(&mut answer)
                .expect("an answer");
            serde_json::from_str(&answer).expect("a line of JSON")
        }
    }

    /// A reload reaches the loop with the tier it asked for, and its client reads the report
    /// the loop answers with.
    #[test]
    fn a_reload_reaches_the_loop_and_its_client_reads_the_report() {
        let (endpoint, credentials) = serving();
        let client = std::thread::spawn(move || {
            let mut run = credentials
                .connect(ClientRole::Driver, WAIT)
                .expect("the hello is answered");
            run.call_value("app.reload", json!({ "at_least": "restart" }))
        });
        let request = taken(&endpoint);
        assert_eq!(request.at_least(), Some(ReloadTier::Restart));
        let report = ReloadReport::new(Reloaded::applied(ReloadTier::ProcessRestart), 12);
        request.answer(&report);
        let answered = client.join().expect("the client").expect("answered");
        assert_eq!(answered, serde_json::to_value(&report).unwrap());
    }

    /// Every way a reload ends without its report answers `shutting_down`: the loop dropped the
    /// request it took, which may have run, or the endpoint went with the request waiting.
    #[test]
    fn a_reload_the_run_drops_is_answered_shutting_down() {
        let (endpoint, asked) = serving();
        let client = std::thread::spawn(move || {
            let mut run = asked.connect(ClientRole::Driver, WAIT).expect("hello");
            run.call_value("app.reload", json!({}))
        });
        drop(taken(&endpoint));
        let refused = client.join().expect("the client").expect_err("no report");
        let error = refused.to_wire();
        assert_eq!(error.code, ErrorCode::ShuttingDown, "{error:?}");
        assert_eq!(
            error.effect.as_ref().map(|effect| effect.kind),
            Some(EffectKind::MayHaveRun),
            "the loop had taken it"
        );

        // The run ends with a request the loop never took: the endpoint's last turns read it
        // and answer it `shutting_down`. The client has sent it before the run ends.
        let stream = Stream::connect(local_name(endpoint.address()).unwrap()).expect("connect");
        let mut writer = &stream;
        let protocol = flui_protocol::version::PROTOCOL_VERSION;
        writeln!(
            writer,
            r#"{{"hello":{{"token":"{TOKEN}","protocol":"{protocol}"}}}}"#
        )
        .unwrap();
        writeln!(writer, r#"{{"id":1,"method":"app.reload"}}"#).unwrap();
        drop(endpoint);
        let mut lines = BufReader::new(&stream).lines();
        let hello: Value = serde_json::from_str(&lines.next().unwrap().unwrap()).unwrap();
        assert!(hello["hello"].is_object(), "{hello}");
        let answered: Value = serde_json::from_str(&lines.next().unwrap().unwrap()).unwrap();
        assert_eq!(answered["id"], 1, "{answered}");
        assert_eq!(answered["error"]["code"], "shutting_down", "{answered}");
    }

    /// What the endpoint refuses, and how: an observer's reload (`not_driver`), a method it does
    /// not serve (`not_supported`), parameters that do not read (`invalid_argument`), a hello
    /// with another token (closed unanswered). None reaches the loop.
    #[test]
    fn the_endpoint_refuses_what_it_may_not_run_before_the_loop_sees_it() {
        let (endpoint, credentials) = serving();
        let observer = Client::greeting(&endpoint, "observer");
        let error = observer.refused("app.reload", &json!({}));
        assert_eq!(error["code"], "not_driver", "{error}");

        let driver = Client::greeting(&endpoint, "driver");
        for (client, says) in [
            (&driver, "serves `app.reload` alone"),
            (&observer, "serves nothing this connection may call"),
        ] {
            let error = client.refused("window.list", &json!({}));
            assert_eq!(error["code"], "not_supported", "{error}");
            let message = error["message"].as_str().unwrap_or_default();
            assert!(message.contains(says), "{error}");
        }
        let error = driver.refused("app.reload", &json!({ "at_least": "hot" }));
        assert_eq!(error["code"], "invalid_argument", "{error}");

        let mut stranger = credentials;
        stranger.token = "a5".repeat(32);
        assert!(
            stranger
                .connect(ClientRole::Driver, Duration::ZERO)
                .is_err()
        );
        assert!(
            endpoint.next_request().is_none(),
            "nothing reached the loop"
        );
    }

    /// The searches of a run nobody asks for a check.
    fn exploring(explores: Arc<Explores>) -> Searches {
        Searches {
            explores,
            checks: Arc::new(|_: &CheckParams, _: &Interrupt| unreachable!("nobody asks for one")),
        }
    }

    /// A check is made as an exploration is, and never beside one: both would take the desktop. It is
    /// refused for the same parameters, and a failure it found is told though the run ends.
    #[test]
    fn a_check_takes_its_turn_with_the_explorations() {
        let (began, beginnings) = std::sync::mpsc::channel();
        let explores: Arc<Explores> = Arc::new({
            let began = began.clone();
            move |_: &ExploreParams, stop: &Interrupt| {
                began.send(0).expect("the test listens");
                stop.wait();
                Ok(ExploreReport::default())
            }
        });
        let checks: Arc<Checks> = Arc::new(move |params: &CheckParams, stop: &Interrupt| {
            began.send(params.seed).expect("the test listens");
            let mut report = CheckReport::default();
            report.steps = 9;
            if params.seed == 8 {
                stop.wait();
                report.found = vec![FoundFailure::default()];
            }
            Ok(report)
        });
        let searches = Searches { explores, checks };
        let endpoint =
            RunEndpoint::start(TOKEN.to_owned(), None, Some(searches)).expect("it starts");
        let observer = Client::greeting(&endpoint, "observer");
        assert_eq!(
            observer.refused("app.check", &json!({}))["code"],
            "not_driver"
        );
        let driver = Client::greeting(&endpoint, "driver");
        for params in [
            json!({ "seconds": 0 }),
            json!({ "seconds": 601 }),
            json!({ "avoid": [{ "role": "button", "pick": "first" }] }),
        ] {
            let error = driver.refused("app.check", &params);
            assert_eq!(error["code"], "invalid_argument", "{params}: {error}");
        }
        let answer = driver.ask(&json!({ "id": 2, "method": "app.check" }));
        assert_eq!(answer["result"]["steps"], 9, "{answer}");
        assert_eq!(beginnings.recv_timeout(WAIT), Ok(0));

        let asks = |method: &str, seed: u64| {
            writeln!(
                &driver.0,
                r#"{{"id":3,"method":"{method}","params":{{"seed":{seed}}}}}"#
            )
            .unwrap();
            assert_eq!(beginnings.recv_timeout(WAIT), Ok(seed), "{method} begins");
        };
        asks("app.check", 8);
        let other = Client::greeting(&endpoint, "driver");
        for method in ["app.explore", "app.check"] {
            let error = other.refused(method, &json!({}));
            assert_eq!(error["code"], "busy", "{method}: {error}");
        }
        drop(endpoint);
        let answer = driver.next_line();
        assert!(answer["result"]["found"].is_array(), "{answer}");
    }

    /// An exploration is made beside the loop, one at a time, and answered with its report. A client that
    /// goes ends the one it asked for, and the next client is given its own.
    #[test]
    fn an_exploration_is_made_beside_the_loop_for_as_long_as_its_client_waits() {
        let (began, beginnings) = std::sync::mpsc::channel();
        let explores: Arc<Explores> = Arc::new(move |params: &ExploreParams, stop: &Interrupt| {
            began.send(params.clone()).expect("the test listens");
            if params.seed == 7 {
                stop.wait();
            }
            let mut report = ExploreReport::default();
            report.seed = params.seed;
            Ok(report)
        });
        let endpoint = RunEndpoint::start(TOKEN.to_owned(), None, Some(exploring(explores)))
            .expect("it starts");
        let gone = Client::greeting(&endpoint, "driver");
        writeln!(
            &gone.0,
            r#"{{"id":1,"method":"app.explore","params":{{"seed":7}}}}"#
        )
        .unwrap();
        let first = beginnings.recv_timeout(WAIT).expect("it begins");
        assert_eq!(first.seed, 7);

        let driver = Client::greeting(&endpoint, "driver");
        let error = driver.refused("app.explore", &json!({}));
        assert_eq!(error["code"], "busy", "one at a time: {error}");
        assert_eq!(error["retry"], "soon", "{error}");
        assert!(
            endpoint.next_request().is_none(),
            "the loop has nothing to do with it"
        );

        drop(gone);
        let deadline = std::time::Instant::now() + WAIT;
        let answer = loop {
            let answer = driver.ask(&json!({ "id": 2, "method": "app.explore" }));
            if answer["error"]["code"] != "busy" {
                break answer;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "the first one goes on"
            );
            std::thread::sleep(Duration::from_millis(5));
        };
        assert_eq!(answer["result"]["seed"], 0, "{answer}");
    }

    /// An exploration that panics is answered as one that failed, by a run that goes on, and the next one is
    /// taken as soon as the answer is read. The end of the run ends the one under way and waits for it, whether
    /// or not its client is still there: a client that is reads so, or the failure found by then.
    #[test]
    fn an_exploration_that_fails_or_is_ended_is_told_as_what_it_is() {
        let (began, beginnings) = std::sync::mpsc::channel();
        let over = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let is_over = Arc::clone(&over);
        let explores: Arc<Explores> = Arc::new(move |params: &ExploreParams, stop: &Interrupt| {
            assert!(params.seed != 1, "the search lost its way");
            let mut report = ExploreReport::default();
            if params.seed >= 2 {
                began.send(()).expect("the test listens");
                stop.wait();
                std::thread::sleep(Duration::from_millis(50));
                is_over.store(true, std::sync::atomic::Ordering::SeqCst);
            }
            if params.seed == 3 {
                report.found = Some(FoundFailure::default());
            }
            Ok(report)
        });
        for seed in [2, 3, 4] {
            over.store(false, std::sync::atomic::Ordering::SeqCst);
            let endpoint = RunEndpoint::start(
                TOKEN.to_owned(),
                None,
                Some(exploring(Arc::clone(&explores))),
            )
            .expect("it starts");
            let client = Client::greeting(&endpoint, "driver");
            let failed = client.refused("app.explore", &json!({ "seed": 1 }));
            assert_eq!(failed["code"], "platform", "{failed}");
            assert_eq!(failed["retry"], "never", "{failed}");
            let why = failed["message"].as_str().unwrap_or_default();
            assert!(why.contains("the search lost its way"), "{failed}");

            writeln!(
                &client.0,
                r#"{{"id":9,"method":"app.explore","params":{{"seed":{seed}}}}}"#
            )
            .unwrap();
            beginnings.recv_timeout(WAIT).expect("it begins at once");
            // Nobody waits for the last one any more: its end alone does.
            let client = (seed != 4).then_some(client);
            drop(endpoint);
            assert!(
                over.load(std::sync::atomic::Ordering::SeqCst),
                "the run went on to its end before the exploration was over"
            );
            let Some(client) = client else { continue };
            let answer = client.next_line();
            if seed == 3 {
                assert!(answer["result"]["found"].is_object(), "{answer}");
            } else {
                assert_eq!(answer["error"]["code"], "shutting_down", "{answer}");
                assert_eq!(
                    answer["error"]["effect"]["kind"], "may_have_run",
                    "{answer}"
                );
            }
        }
    }

    /// What no exploration takes is refused before one begins.
    #[test]
    fn an_exploration_nobody_can_make_is_refused() {
        let explores: Arc<Explores> =
            Arc::new(|_: &ExploreParams, _: &Interrupt| unreachable!("nothing begins"));
        let endpoint = RunEndpoint::start(TOKEN.to_owned(), None, Some(exploring(explores)))
            .expect("it starts");
        let elsewhere = RunEndpoint::start(TOKEN.to_owned(), None, None).expect("it starts");
        let too_many = vec![json!({ "role": "button" }); 33];
        for (endpoint, role, params, code) in [
            (&endpoint, "observer", json!({}), "not_driver"),
            (
                &endpoint,
                "driver",
                json!({ "seconds": 0 }),
                "invalid_argument",
            ),
            (
                &endpoint,
                "driver",
                json!({ "seconds": 601 }),
                "invalid_argument",
            ),
            (
                &endpoint,
                "driver",
                json!({ "avoid": [{ "role": "button", "pick": "first" }] }),
                "invalid_argument",
            ),
            (
                &endpoint,
                "driver",
                json!({ "avoid": too_many }),
                "invalid_argument",
            ),
            (&elsewhere, "driver", json!({}), "not_supported"),
        ] {
            let error = Client::greeting(endpoint, role).refused("app.explore", &params);
            assert_eq!(error["code"], code, "{role} {params}: {error}");
        }
    }

    /// Whether the endpoint ends `stream` (it reads the end of the stream) within `within`. A
    /// named pipe takes no read timeout, so the stream is polled.
    fn closed_within(stream: &PolledStream<Stream>, within: Duration) -> bool {
        use std::io::Read as _;

        let mut byte = [0_u8; 1];
        matches!(
            ready_within(within, || (&*stream).read(&mut byte)),
            Some(Ok(0))
        )
    }

    /// What bounds a client: a hello in a schema the run does not serve is refused `version`;
    /// a client that sends no hello in time is closed; and one past the most clients the
    /// endpoint holds is closed as it connects.
    #[test]
    fn the_endpoint_bounds_its_clients() {
        // The refusal is read under the run's own greeting wait: under the short one below a
        // test thread descheduled between its connect and its hello is closed as silent.
        let endpoint =
            RunEndpoint::start(TOKEN.to_owned(), None, None).expect("the endpoint starts");
        let newer = Stream::connect(local_name(endpoint.address()).unwrap()).expect("connect");
        let mut writer = &newer;
        writeln!(
            writer,
            r#"{{"hello":{{"token":"{TOKEN}","protocol":"999.0"}}}}"#
        )
        .unwrap();
        let refused: Value =
            serde_json::from_str(&BufReader::new(&newer).lines().next().unwrap().unwrap()).unwrap();
        assert_eq!(refused["error"]["code"], "version", "{refused}");

        let endpoint = RunEndpoint::serve(TOKEN.to_owned(), None, None, Duration::from_millis(200))
            .expect("the endpoint starts");
        let silent =
            polled(Stream::connect(local_name(endpoint.address()).unwrap()).expect("connect"))
                .expect("non-blocking");
        assert!(
            closed_within(&silent, Duration::from_secs(5)),
            "a client that sends no hello is closed"
        );

        let endpoint =
            RunEndpoint::start(TOKEN.to_owned(), None, None).expect("the endpoint starts");
        let connect = || {
            polled(Stream::connect(local_name(endpoint.address()).unwrap()).expect("connect"))
                .expect("non-blocking")
        };
        let held = (0..super::MAX_CLIENTS)
            .map(|_| connect())
            .collect::<Vec<PolledStream<Stream>>>();
        let past = connect();
        assert!(
            closed_within(&past, Duration::from_secs(5)),
            "one past the most clients is closed"
        );
        assert!(
            !closed_within(&held[0], Duration::from_millis(100)),
            "the clients it holds stay open"
        );
    }

    /// A connection waits for one reload at a time: a second request while the first runs is
    /// refused `busy`, and the first is still answered.
    #[test]
    fn a_second_reload_on_one_connection_is_busy_until_the_first_is_answered() {
        let (endpoint, _) = serving();
        let stream = Stream::connect(local_name(endpoint.address()).unwrap()).expect("connect");
        let mut writer = &stream;
        let mut lines = BufReader::new(&stream).lines();
        let protocol = flui_protocol::version::PROTOCOL_VERSION;
        writeln!(
            writer,
            r#"{{"hello":{{"token":"{TOKEN}","protocol":"{protocol}"}}}}"#
        )
        .unwrap();
        let hello: Value = serde_json::from_str(&lines.next().unwrap().unwrap()).unwrap();
        assert_eq!(
            hello["hello"]["capabilities"]["methods"],
            json!(["app.reload"])
        );
        writeln!(writer, r#"{{"id":1,"method":"app.reload"}}"#).unwrap();
        let first = taken(&endpoint);
        writeln!(writer, r#"{{"id":2,"method":"app.reload"}}"#).unwrap();
        let busy: Value = serde_json::from_str(&lines.next().unwrap().unwrap()).unwrap();
        assert_eq!(busy["id"], 2);
        assert_eq!(busy["error"]["code"], "busy", "{busy}");
        assert_eq!(busy["error"]["retry"], "soon", "{busy}");
        assert!(
            endpoint.next_request().is_none(),
            "the second never reached the loop"
        );

        first.answer(&ReloadReport::new(Reloaded::Failed(Diagnostics::new()), 3));
        let answered: Value = serde_json::from_str(&lines.next().unwrap().unwrap()).unwrap();
        assert_eq!(answered["id"], 1);
        assert!(
            answered["result"]["outcome"]["failed"].is_object(),
            "{answered}"
        );
    }

    /// A raw connection whose hello `role` was answered with a hello, and that answer; a hello
    /// refused is sent again until `WAIT` has passed.
    fn greeted(endpoint: &RunEndpoint, role: &str) -> (Stream, Value) {
        let protocol = flui_protocol::version::PROTOCOL_VERSION;
        let deadline = std::time::Instant::now() + WAIT;
        loop {
            let stream = Stream::connect(local_name(endpoint.address()).unwrap()).expect("connect");
            let mut writer = &stream;
            writeln!(
                writer,
                r#"{{"hello":{{"token":"{TOKEN}","protocol":"{protocol}","role":"{role}"}}}}"#
            )
            .unwrap();
            let mut answer = String::new();
            BufReader::new(&stream).read_line(&mut answer).unwrap();
            let answer: Value = serde_json::from_str(&answer).unwrap();
            if answer["hello"].is_object() {
                return (stream, answer);
            }
            assert!(
                std::time::Instant::now() < deadline,
                "never greeted: {answer}"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// The next line the endpoint sent on `stream`.
    fn read_line(stream: &Stream) -> Value {
        let mut line = String::new();
        BufReader::new(stream).read_line(&mut line).unwrap();
        serde_json::from_str(&line).unwrap_or_else(|_| panic!("a line: {line:?}"))
    }

    /// A driver's hello lists the reload; an observer's lists no method. Every client that
    /// presents the token is admitted: who drives is the app's seat (ADR-0288 §8), and the run
    /// holds no second one.
    #[test]
    fn the_hello_lists_the_reload_to_a_driver_alone() {
        let (endpoint, _) = serving();
        let (_driver, hello) = greeted(&endpoint, "driver");
        assert_eq!(
            hello["hello"]["capabilities"]["methods"],
            json!(["app.reload"])
        );
        let (_second, hello) = greeted(&endpoint, "driver");
        assert_eq!(
            hello["hello"]["capabilities"]["methods"],
            json!(["app.reload"])
        );
        let (_observer, hello) = greeted(&endpoint, "observer");
        assert!(
            hello["hello"]["capabilities"]["methods"]
                .as_array()
                .is_none_or(Vec::is_empty),
            "an observer may call nothing here: {hello}"
        );
    }

    /// `app.process` is answered at once to any client: `not_found` until the run starts a
    /// process, then the current one's state, its exit and its lines; an endpoint that keeps no
    /// processes refuses it.
    #[test]
    fn the_process_state_is_answered_to_any_client() {
        let processes = AppProcesses::default();
        let endpoint = RunEndpoint::start(TOKEN.to_owned(), Some(processes.clone()), None)
            .expect("the endpoint starts");
        let (stream, hello) = greeted(&endpoint, "observer");
        assert_eq!(
            hello["hello"]["capabilities"]["methods"],
            json!(["app.process"])
        );
        let mut writer = &stream;
        writeln!(writer, r#"{{"id":1,"method":"app.process"}}"#).unwrap();
        let unstarted = read_line(&stream);
        assert_eq!(unstarted["error"]["code"], "not_found", "{unstarted}");
        assert_eq!(unstarted["error"]["retry"], "when_appears", "{unstarted}");
        assert!(
            unstarted["error"]["message"]
                .as_str()
                .is_some_and(|message| message.contains("has not started the app")),
            "the refusal says why: {unstarted}"
        );
        writeln!(writer, r#"{{"id":9,"method":"app.process","params":5}}"#).unwrap();
        let malformed = read_line(&stream);
        assert_eq!(
            malformed["error"]["code"], "invalid_argument",
            "{malformed}"
        );

        let record = processes.started();
        record.line(
            "thread 'main' panicked at src/main.rs:4:5:",
            std::time::Instant::now(),
        );
        record.line("count overflowed", std::time::Instant::now());
        writeln!(writer, r#"{{"id":2,"method":"app.process","params":{{}}}}"#).unwrap();
        let running = read_line(&stream);
        assert_eq!(running["result"]["running"], true, "{running}");

        record.exited(exited_with(101), std::time::Instant::now());
        record.output_closed();
        writeln!(writer, r#"{{"id":3,"method":"app.process"}}"#).unwrap();
        let ended = read_line(&stream);
        assert_eq!(
            ended["result"],
            json!({
                "running": false,
                "code": 101,
                "stderr": ["thread 'main' panicked at src/main.rs:4:5:", "count overflowed"],
            }),
            "{ended}"
        );

        let (stream, hello) = greeted(&endpoint, "driver");
        assert_eq!(
            hello["hello"]["capabilities"]["methods"],
            json!(["app.process", "app.reload"])
        );
        let mut writer = &stream;
        writeln!(writer, r#"{{"id":5,"method":"window.list"}}"#).unwrap();
        let elsewhere = read_line(&stream);
        assert!(
            elsewhere["error"]["message"].as_str().is_some_and(
                |message| message.contains("serves `app.process` and `app.reload` alone")
            ),
            "{elsewhere}"
        );

        let (endpoint, _) = serving();
        let (stream, hello) = greeted(&endpoint, "driver");
        assert_eq!(
            hello["hello"]["capabilities"]["methods"],
            json!(["app.reload"])
        );
        let mut writer = &stream;
        writeln!(writer, r#"{{"id":4,"method":"app.process"}}"#).unwrap();
        let refused = read_line(&stream);
        assert_eq!(refused["error"]["code"], "not_supported", "{refused}");
        assert!(
            refused["error"]["message"]
                .as_str()
                .is_some_and(|message| message.contains("starts no process of its own")),
            "the refusal says why: {refused}"
        );
    }

    /// Each `flui run` is a run of its own: a request that names another, as one a client kept
    /// from before does, is refused before its method is looked at and reloads nothing.
    #[test]
    fn a_request_meant_for_another_flui_run_reaches_nothing() {
        let (before, _) = serving();
        let (_, earlier) = greeted(&before, "driver");
        let (endpoint, _) = serving();
        let (stream, hello) = greeted(&endpoint, "driver");
        let run = |hello: &Value| {
            hello["hello"]["epoch"]
                .as_str()
                .expect("the hello names the run")
                .to_owned()
        };
        let (gone, live) = (run(&earlier), run(&hello));
        assert_ne!(gone, live, "two runs share no epoch");

        let mut writer = &stream;
        for method in ["app.reload", "no.such.method"] {
            writeln!(
                writer,
                r#"{{"id":1,"epoch":"{gone}","method":"{method}","params":{{"unknown":1}}}}"#
            )
            .expect("a line");
            let refused = read_line(&stream);
            assert_eq!(refused["id"], 1, "{refused}");
            assert_eq!(refused["error"]["code"], "stale", "{refused}");
            assert_eq!(refused["error"]["retry"], "never", "{refused}");
            assert_eq!(refused["error"]["handle"], gone.as_str(), "{refused}");
        }
        assert!(
            endpoint.next_request().is_none(),
            "nothing reached the loop"
        );
        writeln!(
            writer,
            r#"{{"id":2,"epoch":"{live}","method":"app.reload"}}"#
        )
        .expect("a line");
        drop(taken(&endpoint));
    }

    /// A line that is not a request is answered by the id it carries, so its client is not left
    /// waiting, and refused with no id when it carries none.
    #[test]
    fn a_broken_request_is_answered_by_its_id() {
        let (endpoint, _) = serving();
        let (stream, _) = greeted(&endpoint, "driver");
        let mut writer = &stream;
        writeln!(writer, r#"{{"id":7,"method":42}}"#).unwrap();
        let answered = read_line(&stream);
        assert_eq!(answered["id"], 7, "{answered}");
        assert_eq!(answered["error"]["code"], "invalid_argument", "{answered}");
        writeln!(writer, r#"{{"method":"app.reload"}}"#).unwrap();
        let refused = read_line(&stream);
        assert!(refused["id"].is_null(), "{refused}");
        assert_eq!(refused["error"]["code"], "invalid_argument", "{refused}");
        assert!(
            endpoint.next_request().is_none(),
            "nothing reached the loop"
        );
    }

    /// A reload whose client withdrew it, or went, before the loop took it is not made. One the loop had
    /// taken goes on, and its client is told within a moment that it may have run.
    #[test]
    fn a_reload_nobody_waits_for_is_made_only_when_the_loop_had_taken_it() {
        let (endpoint, _) = serving();
        let (gone, _) = greeted(&endpoint, "driver");
        let (stream, _) = greeted(&endpoint, "driver");
        writeln!(&gone, r#"{{"id":1,"method":"app.reload"}}"#).unwrap();
        drop(gone);
        let mut writer = &stream;
        writeln!(writer, r#"{{"id":2,"method":"app.reload"}}"#).unwrap();
        writeln!(writer, r#"{{"cancel":2}}"#).unwrap();
        let told = read_line(&stream);
        assert_eq!(
            (&told["id"], &told["error"]["code"]),
            (&json!(2), &json!("timeout"))
        );
        assert!(told["error"]["effect"].is_null(), "it is not made: {told}");
        // Answered in a turn of the endpoint that read the end of the first client before.
        writeln!(writer, r#"{{"id":"later","method":"app.process"}}"#).unwrap();
        assert_eq!(read_line(&stream)["id"], "later");

        writeln!(
            writer,
            r#"{{"id":3,"method":"app.reload","params":{{"at_least":"restart"}}}}"#
        )
        .unwrap();
        let taken = taken(&endpoint);
        assert_eq!(
            taken.at_least(),
            Some(ReloadTier::Restart),
            "the third alone"
        );
        writeln!(writer, r#"{{"cancel":3}}"#).unwrap();
        let told = read_line(&stream);
        assert_eq!(told["error"]["effect"]["kind"], "may_have_run", "{told}");
        assert!(endpoint.next_request().is_none());
    }

    /// A reload whose client went counts until the loop looks: once the loop holds as many as it takes,
    /// the next is refused `busy` without reaching it.
    #[test]
    fn the_loop_holds_a_bounded_number_of_reloads() {
        let (endpoint, _) = serving();
        for id in 0..super::MAX_CLIENTS {
            let (stream, _) = greeted(&endpoint, "driver");
            let mut writer = &stream;
            writeln!(writer, r#"{{"id":{id},"method":"app.reload"}}"#).unwrap();
        }
        let (stream, _) = greeted(&endpoint, "driver");
        let mut writer = &stream;
        writeln!(writer, r#"{{"id":"past","method":"app.reload"}}"#).unwrap();
        let busy = read_line(&stream);
        assert_eq!(busy["id"], "past", "{busy}");
        assert_eq!(busy["error"]["code"], "busy", "{busy}");
        assert_eq!(busy["error"]["retry"], "soon", "{busy}");
        assert!(
            endpoint.next_request().is_none(),
            "nobody waits for the others, and the refused one never reached the loop"
        );
    }
}
