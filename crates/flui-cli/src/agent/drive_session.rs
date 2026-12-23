//! A drive session (ADR-0421 §7): one process that keeps a driver's connection to the app, so what
//! a `flui drive` command leaves in a window (a clock's rate, a span, a key held down) is there for
//! the next command.
//!
//! The session serves an endpoint of its own ([`super::serving`]) and names it in a file beside the
//! app's session file: `flui-agent.drive.json` for `flui-agent.json`. A command that finds a session
//! over its app makes its call through that endpoint, and the session makes it over its
//! connection, one call at a time, in the order they came.
//!
//! A session holds the lock on `flui-agent.drive.lock` from before it connects until its file is
//! gone, and the operating system lets it go with the process. So whoever finds the lock held knows
//! that a session lives, or starts, or ends ([`find`]), and a file beside a free lock is one that a
//! killed session left: nobody reads it, and the next session removes it.

use std::collections::VecDeque;
use std::fs::{self, File, TryLockError};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread;
use std::time::{Duration, Instant};

use flui_driver::{Driver, Error};
use flui_foundation::sync::{CrossThreadCondvar, CrossThreadMutex};
use flui_protocol::error::{ErrorCode, ErrorObject};
use flui_protocol::method::{self, Hold, Method as _, MethodRow, SessionClose};
use flui_protocol::session::{ClientRole, Closed, Epoch, HelloReply};
use serde_json::Value;

use super::serving::{
    Answer, Answering, Answers, Awaited, Call, FLUSH_WAIT, GREETING_WAIT, Served, Taken, busy,
    handed_on, refused,
};
use super::{Credentials, Endpoint, launch_token, write_private};
use crate::error::{CliError, CliResult, ResultExt as _};

/// How long a session waits for the lock: one that is ending holds it while it answers its clients,
/// and so, for a moment, does a command that looks whether a session lives.
const LOCK_WAIT: Duration = Duration::from_secs(2);
const _: () = assert!(LOCK_WAIT.as_millis() > FLUSH_WAIT.as_millis());

/// How long a command waits for a session that starts to name itself, or for one that ends to be
/// gone.
const NAMED_WAIT: Duration = Duration::from_secs(2);

/// How long a command waits for a session to accept it. One that lives accepts at its next turn.
const ACCEPT_WAIT: Duration = Duration::from_secs(2);

/// How long a command waits for the answer to its call past what the call itself holds: for the
/// calls before it. The session bounds each by the app's own answer, and one that goes ends the
/// wait.
const TURN_WAIT: Duration = Duration::from_hours(24);

/// How often what waits looks again: a session with no call to make, whether its app went or it is to
/// stop; a command, whether the session that starts named itself.
const LOOK: Duration = Duration::from_millis(50);

/// Where a session over the app `session`, or discovery, names keeps its files.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Place {
    file: PathBuf,
    /// Left behind: a lock file that is removed would be locked by one and made anew by another.
    lock: PathBuf,
}

impl Place {
    /// `None` when no file names the app: the environment does, or nothing.
    fn of(session: Option<&Path>) -> Option<Self> {
        let beside = Credentials::file(session)?;
        let name = if beside
            .extension()
            .is_some_and(|extension| extension == "json")
        {
            beside.file_stem()
        } else {
            beside.file_name()
        }?;
        let named = |extension: &str| {
            let mut name = name.to_owned();
            name.push(extension);
            beside.with_file_name(name)
        };
        Some(Self {
            file: named(".drive.json"),
            lock: named(".drive.lock"),
        })
    }

    /// The lock, held until the file this answers is dropped; `None` while another holds it.
    fn try_lock(&self) -> io::Result<Option<File>> {
        let lock = File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(&self.lock)?;
        match lock.try_lock() {
            Ok(()) => Ok(Some(lock)),
            Err(TryLockError::WouldBlock) => Ok(None),
            Err(TryLockError::Error(error)) => Err(error),
        }
    }

    /// Whether a session holds the lock. Commands share it among themselves, so none is taken for a
    /// session by another.
    fn is_held(&self) -> io::Result<bool> {
        let lock = match File::open(&self.lock) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
            lock => lock?,
        };
        match lock.try_lock_shared() {
            Ok(()) => Ok(false),
            Err(TryLockError::WouldBlock) => Ok(true),
            Err(TryLockError::Error(error)) => Err(error),
        }
    }

    /// What the session that holds the lock wrote; `None` before it did, and once it is ending.
    fn read(&self) -> io::Result<Option<Named>> {
        match fs::read(&self.file) {
            Ok(bytes) => Ok(Some(serde_json::from_slice(&bytes)?)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }
}

/// What a session's file says.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
struct Named {
    /// Where its app is reached. A newer `flui run` in the project writes its own app into the
    /// session file beside this one, and the session goes on with the app it began with.
    app: Endpoint,
    /// Where it is reached itself.
    session: Credentials,
}

/// A session that lives, as a command reaches it.
#[derive(Debug)]
pub(crate) struct Live {
    credentials: Credentials,
    drives_the_app: bool,
}

/// The session that keeps its file beside the session file `session`, or discovery, names, when one
/// lives.
///
/// # Errors
///
/// `busy` when one is starting or ending and is still at it after [`NAMED_WAIT`], and `platform`
/// when its files could not be read.
pub(crate) fn find(session: Option<&Path>) -> Result<Option<Live>, Box<ErrorObject>> {
    let Some(place) = Place::of(session) else {
        return Ok(None);
    };
    let failed = |error: &dyn std::fmt::Display| {
        refused(
            ErrorCode::Platform,
            format!(
                "could not look whether a drive session lives, by {}: {error}",
                place.lock.display()
            ),
        )
    };
    let until = Instant::now() + NAMED_WAIT;
    while place.is_held().map_err(|error| failed(&error))? {
        if let Some(named) = place.read().map_err(|error| failed(&error))? {
            let app = Credentials::find(session);
            return Ok(Some(Live {
                credentials: named.session,
                drives_the_app: app.is_ok_and(|app| app.endpoint == named.app),
            }));
        }
        if Instant::now() >= until {
            return Err(busy("the drive session is starting or ending"));
        }
        thread::sleep(LOOK);
    }
    Ok(None)
}

impl Live {
    /// Whether it drives the app the session file names now, and not one a run before it started.
    pub(crate) const fn drives_the_app(&self) -> bool {
        self.drives_the_app
    }

    /// A driver whose calls the session makes, in `role`.
    ///
    /// # Errors
    ///
    /// `busy` when the session does not accept it: it is ending, or full. What it refuses, such as
    /// a protocol it does not speak, is answered as it refused it.
    pub(crate) fn connect(&self, role: ClientRole) -> Result<Driver, Box<ErrorObject>> {
        let mut driver =
            self.credentials
                .connect(role, ACCEPT_WAIT)
                .map_err(|error| match error {
                    Error::Io(_) | Error::Protocol { .. } => {
                        busy(&format!("the drive session is ending, or full: {error}"))
                    }
                    refused => Box::new(refused.to_wire()),
                })?;
        driver.set_reply_budget(TURN_WAIT);
        Ok(driver)
    }
}

/// Why no command calls `row`, in a session or outside one: what it leaves is a stream of events to
/// the connection that asked, and nobody would read them.
pub(crate) fn unread(row: &MethodRow) -> Option<&'static str> {
    match row.leaves.hold()? {
        Hold::Recording => Some(
            "a recording's rows go to the connection that asked for them, and nobody would read \
             them here: `flui record` writes them to a file",
        ),
        Hold::Subscription => Some(
            "an event goes to the connection that asked for it, and nobody would read it here: \
             `flui drive wait until` waits for a change, and `flui drive window log`, `window \
             announcements` and `input journal` say what happened",
        ),
        _ => None,
    }
}

/// Why a session ended.
#[derive(Debug)]
pub(crate) enum Ended {
    /// A command closed it.
    Closed,
    /// The person interrupted it.
    Interrupted,
    /// The app went, as this says, and with it what the session held.
    AppWent(String),
    /// Its own endpoint failed, so no command reached it any more.
    Failed,
}

/// A session, from its start to its end.
pub(crate) struct Session {
    app: Option<String>,
    ends: Receiver<End>,
    calls: thread::JoinHandle<()>,
    // Before the claim: until the lock goes, nobody else begins a session.
    served: Served,
    claim: Claim,
}

/// The session's file and the lock that makes it the session's. Dropping it removes the file and
/// lets the lock go.
struct Claim {
    place: Place,
    _lock: File,
}

impl Claim {
    fn remove_file(&self) {
        match fs::remove_file(&self.place.file) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => {
                crate::ui::debug(format!(
                    "could not remove the drive session's file: {error}"
                ));
            }
            _ => {}
        }
    }
}

impl Drop for Claim {
    fn drop(&mut self) {
        self.remove_file();
    }
}

impl Session {
    /// Serves the app `session`, or discovery, names over the driver `connect` makes, until
    /// [`Self::run`] ends.
    ///
    /// # Errors
    ///
    /// No file names the app; another session keeps its file there; `connect` failed; or the
    /// session's own endpoint or file could not be made.
    pub(crate) fn start(
        session: Option<&Path>,
        connect: impl FnOnce(&Credentials) -> CliResult<Driver>,
    ) -> CliResult<Self> {
        let app = Credentials::find(session).map_err(CliError::Missing)?;
        let Some(place) = Place::of(session) else {
            return Err(CliError::Unsupported {
                what: "a drive session of an app the environment names".into(),
                reason:
                    "it keeps its file beside the app's session file: name one with `--session`"
                        .into(),
            });
        };
        let claim = Claim {
            _lock: locked(&place)?,
            place,
        };
        // What a session that was killed left.
        claim.remove_file();
        let driver = connect(&app)?;
        let name = driver.app().map(|app| app.name.clone());
        let mut hello = driver.hello().clone();
        let mut capabilities = driver.capabilities();
        capabilities.methods.push(SessionClose::NAME.to_owned());
        hello.capabilities = Some(capabilities);
        let queue = Arc::new(Queue::default());
        let (ended, ends) = mpsc::channel();
        let calls = thread::Builder::new()
            .name("flui-drive-calls".into())
            .spawn({
                let queue = Arc::clone(&queue);
                move || make_calls(driver, &queue, &ended)
            })
            .context("could not start the drive session's thread")?;
        let token = launch_token()?;
        let served = Served::start(
            "drive",
            token.clone(),
            GREETING_WAIT,
            Turnstile { hello, queue },
        )?;
        let named = Named {
            app: app.endpoint,
            session: Credentials {
                endpoint: Endpoint::Local(served.address().to_owned()),
                token,
                pid: std::process::id(),
                run: None,
            },
        };
        write_private(&claim.place.file, &named)
            .context("could not write the drive session's file")?;
        Ok(Self {
            app: name,
            ends,
            calls,
            served,
            claim,
        })
    }

    /// The app it drives, by its name.
    pub(crate) fn app(&self) -> Option<&str> {
        self.app.as_deref()
    }

    /// Serves until a command closes the session, the app goes, or `stop` is set. A call that waits
    /// for its turn then is not made, and its command is told so.
    pub(crate) fn run(self, stop: &AtomicBool) -> Ended {
        let Self {
            ends,
            calls,
            served,
            claim,
            ..
        } = self;
        let ended = loop {
            match ends.recv_timeout(LOOK) {
                Ok(End::AppWent(why)) => break Ended::AppWent(why),
                Ok(End::Closed { asked, closed }) => {
                    // A command that reads the answer to its `session.close` finds no session after
                    // it.
                    claim.remove_file();
                    asked.with(Answer::of(&closed));
                    break Ended::Closed;
                }
                Err(RecvTimeoutError::Timeout) if served.has_failed() => break Ended::Failed,
                Err(RecvTimeoutError::Timeout) if stop.load(Ordering::SeqCst) => {
                    break Ended::Interrupted;
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => match calls.join() {
                    // It makes calls for as long as the endpoint is there to ask for them.
                    Ok(()) => break Ended::Failed,
                    Err(payload) => std::panic::resume_unwind(payload),
                },
            }
        };
        claim.remove_file();
        // Before the endpoint: a `session.close` that comes to its turn only now is let go, not left
        // for its client to wait on.
        drop(ends);
        drop(served);
        ended
    }
}

/// The lock of a session at `place`, waited for as long as [`LOCK_WAIT`].
fn locked(place: &Place) -> CliResult<File> {
    let until = Instant::now() + LOCK_WAIT;
    loop {
        let lock = place
            .try_lock()
            .with_context(|| format!("could not lock {}", place.lock.display()))?;
        if let Some(lock) = lock {
            return Ok(lock);
        }
        if Instant::now() >= until {
            return Err(CliError::Refused(format!(
                "a drive session runs already, and keeps {}: `flui drive session stop` ends it",
                place.file.display()
            )));
        }
        thread::sleep(LOOK);
    }
}

/// A call a client made, waiting for its turn.
#[derive(Debug)]
struct Asked {
    row: &'static MethodRow,
    params: Value,
    answer: Answering,
}

/// The calls that wait for their turn, in the order they came. The endpoint adds to them, and the
/// thread that holds the driver takes them.
#[derive(Debug, Default)]
struct Queue {
    asked: CrossThreadMutex<VecDeque<Asked>>,
    came: CrossThreadCondvar,
}

impl Queue {
    /// Adds a call, and lets go of those whose clients went: a client waits for one call at a time, so
    /// no more wait than the endpoint has clients.
    fn add(&self, call: Asked) {
        let mut asked = self.asked.lock();
        asked.retain(|asked| asked.answer.is_awaited());
        asked.push_back(call);
        drop(asked);
        self.came.notify_all();
    }

    /// The call whose turn it is, waited for as long as [`LOOK`].
    fn next(&self) -> Option<Asked> {
        let mut asked = self.asked.lock();
        let _ =
            self.came
                .wait_while_until(&mut asked, |asked| asked.is_empty(), Instant::now() + LOOK);
        asked.pop_front()
    }
}

/// What ended the calls.
#[derive(Debug)]
enum End {
    Closed { asked: Answering, closed: Closed },
    AppWent(String),
}

/// Makes each call of `queue` over `driver`, one after another, until one closes the session, the
/// app goes, or the endpoint that asks for them does. A call nobody waits for at its turn is not
/// made.
fn make_calls(mut driver: Driver, queue: &Arc<Queue>, ended: &Sender<End>) {
    // The endpoint holds the queue's other end.
    while Arc::strong_count(queue) > 1 {
        if let Some(Asked {
            row,
            params,
            answer,
        }) = queue.next()
            && answer.begin()
        {
            if row.name == SessionClose::NAME {
                let closed = driver.close();
                let _ = ended.send(End::Closed {
                    asked: answer,
                    closed,
                });
                return;
            }
            answer.with(match driver.call_with_payload(row.name, params) {
                Ok((result, payload)) => Answer {
                    result: Ok(result),
                    payload,
                },
                Err(error) => error.to_wire().into(),
            });
        }
        if let Some(why) = driver.ended() {
            let _ = ended.send(End::AppWent(why.to_string()));
            return;
        }
    }
}

/// What the session's endpoint answers itself, and where the calls wait for their turn.
struct Turnstile {
    /// The app's hello, with what the session's driver adds.
    hello: HelloReply,
    queue: Arc<Queue>,
}

impl Answers for Turnstile {
    /// The longest answer, and the pixels behind it.
    const MOST_UNWRITTEN: usize = (64 + 17) << 20;

    fn epoch(&self) -> Epoch {
        self.hello.epoch
    }

    fn hello(&self, role: ClientRole) -> HelloReply {
        let mut hello = self.hello.clone();
        if let Some(capabilities) = &mut hello.capabilities {
            capabilities
                .methods
                .retain(|name| method::find(name).is_some_and(|row| role.may_call(row.effect)));
        }
        hello
    }

    fn take(&mut self, call: Call, role: ClientRole, is_waiting: bool) -> Taken {
        self.ask(call, role, is_waiting)
            .map_or_else(Taken::from, Taken::HandedOn)
    }
}

const _: () = assert!(
    Turnstile::MOST_UNWRITTEN as u64 > flui_protocol::framing::MAX_PAYLOAD + (16 << 20),
    "a screenshot reaches its client whole"
);

impl Turnstile {
    fn ask(
        &self,
        Call { method, params }: Call,
        role: ClientRole,
        is_waiting: bool,
    ) -> Result<Awaited, Box<ErrorObject>> {
        if is_waiting {
            return Err(busy("this connection waits for an answer already"));
        }
        let row = method::find(&method).ok_or_else(|| {
            refused(
                ErrorCode::InvalidArgument,
                format!("no method is named `{method}`"),
            )
        })?;
        if !role.may_call(row.effect) {
            return Err(refused(
                ErrorCode::NotDriver,
                format!("`{method}` changes the app; connect as a driver"),
            ));
        }
        if let Some(why) = unread(row) {
            return Err(refused(ErrorCode::NotSupported, why));
        }
        let (answer, awaited) = handed_on("the drive session ended before it answered this call");
        self.queue.add(Asked {
            row,
            params,
            answer,
        });
        Ok(awaited)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A command that is stopped while another's long wait goes on leaves nothing behind, however
    /// many do: a queue that kept them would grow for as long as the wait lasts.
    #[test]
    fn a_call_whose_client_went_leaves_the_queue() {
        let queue = Queue::default();
        let row = method::find(SessionClose::NAME).expect("a method of the table");
        let ask = || {
            let (answer, awaited) = handed_on("ended");
            queue.add(Asked {
                row,
                params: Value::Null,
                answer,
            });
            awaited
        };
        let stays = ask();
        for _ in 0..100 {
            drop(ask());
        }
        let last = ask();
        assert_eq!(queue.asked.lock().len(), 2);
        drop((stays, last));
    }

    /// Answers no hello.
    struct Panics;

    impl Answers for Panics {
        const MOST_UNWRITTEN: usize = 1 << 20;

        fn epoch(&self) -> Epoch {
            unreachable!("no request comes")
        }

        fn hello(&self, _role: ClientRole) -> HelloReply {
            panic!("the endpoint fails")
        }

        fn take(&mut self, _call: Call, _role: ClientRole, _is_waiting: bool) -> Taken {
            unreachable!("no request comes")
        }
    }

    /// A session whose endpoint failed reaches nobody any more: it ends, and says that, rather than
    /// holding the app for commands that cannot come.
    #[test]
    fn a_session_whose_endpoint_failed_ends_as_failed() {
        let dir = tempfile::tempdir().expect("a directory");
        let place = Place::of(Some(&dir.path().join("app.json"))).expect("a place");
        let served = Served::start("failing", "token".into(), GREETING_WAIT, Panics)
            .expect("the endpoint is served");
        let credentials = Credentials {
            endpoint: Endpoint::Local(served.address().to_owned()),
            token: "token".into(),
            pid: 1,
            run: None,
        };
        let (ended, ends) = mpsc::channel();
        let (_idle, waits) = mpsc::channel::<()>();
        let session = Session {
            app: None,
            ends,
            calls: thread::spawn(move || {
                let _ = waits.recv();
                drop(ended);
            }),
            served,
            claim: Claim {
                _lock: locked(&place).expect("the lock"),
                place,
            },
        };
        let client = credentials.connect(ClientRole::Observer, Duration::ZERO);
        assert!(client.is_err(), "nobody greets it");
        let ended = session.run(&AtomicBool::new(false));
        assert!(matches!(ended, Ended::Failed), "{ended:?}");
    }

    /// Each session file has a drive session of its own, whatever `--session` is given.
    #[test]
    fn session_files_beside_one_another_have_a_session_each() {
        let named = |file: &str| {
            let place = Place::of(Some(&Path::new("dir").join(file))).expect("a place");
            (place.file, place.lock)
        };
        let beside = |file: &str| Path::new("dir").join(file);
        assert_eq!(
            named("flui-agent.json"),
            (
                beside("flui-agent.drive.json"),
                beside("flui-agent.drive.lock")
            )
        );
        assert_eq!(named("app.1").0, beside("app.1.drive.json"));
        assert_eq!(named("app.2").0, beside("app.2.drive.json"));
    }
}
