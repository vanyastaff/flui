//! A drive session (ADR-0421 §7): one process that keeps a driver's connection to the app, so what
//! a `flui drive` command leaves in a window (a clock's rate, a span, a key held down) is there for
//! the next command.
//!
//! The session serves an endpoint of its own ([`super::serving`]) and names it in [`FILE`], beside
//! the app's session file. A command that finds the file makes its call through that endpoint, and
//! the session makes it over its connection, one call at a time, in the order they came.
//!
//! Whoever holds the lock on [`LOCK`] is the one writer and remover of the file. A session holds it
//! for as long as it lives, and the operating system lets it go with the process, so a command that
//! gets the lock knows that the session which wrote the file is dead ([`find`]).

use std::fs::{self, File, TryLockError};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, SyncSender, TrySendError};
use std::thread;
use std::time::{Duration, Instant};

use flui_driver::Driver;
use flui_protocol::error::{ErrorCode, ErrorObject};
use flui_protocol::method::{self, Hold, Method as _, MethodRow, SessionClose};
use flui_protocol::session::{ClientRole, Closed, Epoch, HelloReply};
use serde_json::Value;

use super::serving::{
    Answer, Answering, Answers, Awaited, Call, GREETING_WAIT, MAX_CLIENTS, Served, Taken, busy,
    handed_on, refused,
};
use super::{Credentials, Endpoint, launch_token, write_private};
use crate::error::{CliError, CliResult, ResultExt as _};

/// The file that names a session's endpoint, beside the app's session file.
const FILE: &str = "flui-drive.json";

/// The file a session holds a lock on for as long as it lives. It is left behind.
const LOCK: &str = "flui-drive.lock";

/// How long a session waits for the lock: one that is ending, or a command that looks whether the
/// last session lives, holds it for a moment.
const LOCK_WAIT: Duration = Duration::from_secs(1);

/// How long a command waits for a session to accept it. One that lives accepts at its next turn.
const ACCEPT_WAIT: Duration = Duration::from_secs(2);

/// How long a command waits for the answer to its call: for the calls before it, and its own. The
/// session bounds each by the app's own answer, and one that goes ends the wait.
const TURN_WAIT: Duration = Duration::from_hours(24);

/// How often a session with no call to make looks whether its app went, or whether to stop.
const LOOK: Duration = Duration::from_millis(50);

/// Where a session over the app `session`, or discovery, names keeps its files.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Place {
    file: PathBuf,
    lock: PathBuf,
}

impl Place {
    /// `None` when no file names the app: the environment does, or nothing.
    fn of(session: Option<&Path>) -> Option<Self> {
        let beside = Credentials::file(session)?;
        Some(Self {
            file: beside.with_file_name(FILE),
            lock: beside.with_file_name(LOCK),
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

    /// Removes the file of a session, whose lock `_held` is.
    fn remove(&self, _held: &File) -> io::Result<()> {
        match fs::remove_file(&self.file) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
            _ => Ok(()),
        }
    }
}

/// A session that lives, as a command reaches it.
#[derive(Debug)]
pub(crate) struct Live(Credentials);

/// The session over the app `session`, or discovery, names, when one lives. The file of one that
/// died is removed.
///
/// # Errors
///
/// The files beside the app's session file could not be read, or locked.
pub(crate) fn find(session: Option<&Path>) -> CliResult<Option<Live>> {
    let Some(place) = Place::of(session) else {
        return Ok(None);
    };
    if !place.file.exists() {
        return Ok(None);
    }
    let held = place
        .try_lock()
        .context("could not look whether a drive session lives")?;
    if let Some(held) = held {
        place
            .remove(&held)
            .context("could not remove the file of a drive session that ended")?;
        return Ok(None);
    }
    match fs::read(&place.file) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .map(|credentials| Some(Live(credentials)))
            .with_context(|| format!("{} is not a drive session", place.file.display())),
        // It ended since.
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error).context("could not read the drive session"),
    }
}

impl Live {
    /// A driver whose calls the session makes, in `role`.
    ///
    /// # Errors
    ///
    /// `busy` when the session does not accept it: it is starting, or ending.
    pub(crate) fn connect(&self, role: ClientRole) -> Result<Driver, Box<ErrorObject>> {
        let mut driver = self.0.connect(role, ACCEPT_WAIT).map_err(|error| {
            busy(&format!(
                "the drive session is starting, ending or full: {error}"
            ))
        })?;
        driver.set_timeout(TURN_WAIT);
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
}

/// A session, from its start to its end.
pub(crate) struct Session {
    app: Option<String>,
    ends: Receiver<End>,
    calls: thread::JoinHandle<()>,
    // Before the file: until the lock goes, nobody else begins a session.
    served: Served,
    file: Named,
}

/// The session's file and the lock that makes it the session's. Dropping it removes the file and
/// lets the lock go.
struct Named {
    place: Place,
    lock: File,
}

impl Named {
    fn remove(&self) {
        if let Err(error) = self.place.remove(&self.lock) {
            crate::ui::debug(format!(
                "could not remove the drive session's file: {error}"
            ));
        }
    }
}

impl Drop for Named {
    fn drop(&mut self) {
        self.remove();
    }
}

impl Session {
    /// Serves the app `session`, or discovery, names over the driver `connect` makes, until
    /// [`Self::run`] ends.
    ///
    /// # Errors
    ///
    /// No file names the app; another session drives it; `connect` failed; or the session's own
    /// endpoint or file could not be made.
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
        let file = Named {
            lock: locked(&place)?,
            place,
        };
        file.remove();
        let driver = connect(&app)?;
        let app = driver.app().map(|app| app.name.clone());
        let mut hello = driver.hello().clone();
        let mut capabilities = driver.capabilities();
        capabilities.methods.push(SessionClose::NAME.to_owned());
        hello.capabilities = Some(capabilities);
        let (asks, asked) = mpsc::sync_channel(MAX_CLIENTS);
        let (ended, ends) = mpsc::channel();
        let calls = thread::Builder::new()
            .name("flui-drive-calls".into())
            .spawn(move || make_calls(driver, &asked, &ended))
            .context("could not start the drive session's thread")?;
        let token = launch_token()?;
        let served = Served::start(
            "drive",
            token.clone(),
            GREETING_WAIT,
            Turnstile { hello, asks },
        )?;
        let own = Credentials {
            endpoint: Endpoint::Local(served.address().to_owned()),
            token,
            pid: std::process::id(),
            run: None,
        };
        write_private(&file.place.file, &own)
            .context("could not write the drive session's file")?;
        Ok(Self {
            app,
            ends,
            calls,
            served,
            file,
        })
    }

    /// The app it drives, by its name.
    pub(crate) fn app(&self) -> Option<&str> {
        self.app.as_deref()
    }

    /// Serves until a command closes the session, the app goes, or `stop` is set.
    pub(crate) fn run(self, stop: &AtomicBool) -> Ended {
        let Self {
            ends,
            calls,
            served,
            file,
            ..
        } = self;
        let end = loop {
            if stop.load(Ordering::SeqCst) {
                break None;
            }
            match ends.recv_timeout(LOOK) {
                Ok(end) => break Some(end),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => match calls.join() {
                    Ok(()) => break None,
                    Err(payload) => std::panic::resume_unwind(payload),
                },
            }
        };
        // A command that reads the answer to its `session.close` finds no session after it.
        file.remove();
        let ended = match end {
            None => Ended::Interrupted,
            Some(End::AppWent(why)) => Ended::AppWent(why),
            Some(End::Closed { asked, closed }) => {
                asked.with(Answer::of(&closed));
                Ended::Closed
            }
        };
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
            .context("could not lock the drive session's file")?;
        if let Some(lock) = lock {
            return Ok(lock);
        }
        if Instant::now() >= until {
            return Err(CliError::Refused(
                "a drive session of this app runs already: `flui drive session close` ends it"
                    .into(),
            ));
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

/// What ended the calls.
#[derive(Debug)]
enum End {
    Closed { asked: Answering, closed: Closed },
    AppWent(String),
}

/// Makes each call of `asked` over `driver`, one after another, until one closes the session or
/// the app goes. A call whose client went before its turn is not made.
fn make_calls(mut driver: Driver, asked: &Receiver<Asked>, ended: &Sender<End>) {
    loop {
        match asked.recv_timeout(LOOK) {
            Ok(Asked { answer, .. }) if !answer.is_awaited() => {}
            Ok(Asked { row, answer, .. }) if row.name == SessionClose::NAME => {
                // What the session held is let go before anybody is told.
                let closed = driver.close();
                let _ = ended.send(End::Closed {
                    asked: answer,
                    closed,
                });
                return;
            }
            Ok(Asked {
                row,
                params,
                answer,
            }) => {
                answer.with(match driver.call_with_payload(row.name, params) {
                    Ok((result, payload)) => Answer {
                        result: Ok(result),
                        payload,
                    },
                    Err(error) => error.to_wire().into(),
                });
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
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
    asks: SyncSender<Asked>,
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
        let (answer, awaited) = handed_on("the drive session ended before the call was made");
        let asked = Asked {
            row,
            params,
            answer,
        };
        self.asks.try_send(asked).map_err(|error| match error {
            TrySendError::Full(_) => {
                busy("the drive session has as many calls waiting as it takes")
            }
            TrySendError::Disconnected(_) => {
                refused(ErrorCode::ShuttingDown, "the drive session is ending")
            }
        })?;
        Ok(awaited)
    }
}
