//! The driver agent from the CLI's side (ADR-0239).
//!
//! Every debug FLUI app, and a release build with the `driver` feature,
//! serves its windows over a local endpoint when its launch names one. The
//! commands meet at that endpoint and share nothing but the protocol and the
//! credentials in this module:
//!
//! - `flui run --agent` creates a [`Session`]: a fresh endpoint address, a
//!   launch token, and a file naming the token and where a client reaches the
//!   app. It starts a desktop app with the endpoint and the token in its
//!   environment, and an Android app with them as the launching intent's
//!   extras, its endpoint an abstract socket that [`forward::AdbForward`]
//!   carries a loopback port to.
//! - `flui mcp` and `flui drive` find the app by that file and call it through `flui_driver`;
//!   what the run itself answers they ask of it ([`run`]).
//! - `flui record` ([`record`]) connects as an observer and writes a recording
//!   of the app's input to a file.
//! - `flui run` without `--agent` creates an unlisted [`Session`] (no file) for a desktop app
//!   and reports each rebuild to its windows as an observer ([`build_report`], ADR-0395).
//!
//! The launch contract (the variable and extra names, the shortest token) and
//! the wire types are `flui-protocol`'s, the contract crate the app's server
//! reads too.

pub(crate) mod app_process;
pub(crate) mod browser;
pub(crate) mod build_report;
pub(crate) mod drive_session;
pub(crate) mod forward;
pub(crate) mod listener;
pub(crate) mod record;
pub(crate) mod reload_outcome;
pub(crate) mod run;
mod serving;
pub(crate) mod supervisor;
pub(crate) mod unwritten;

use std::cell::Cell;
use std::fmt;
use std::fs;
use std::io::{self, Write as _};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use flui_driver::Driver;
use flui_protocol::events::Event;
pub(crate) use flui_protocol::launch::{ENDPOINT_ENV, TOKEN_ENV};
use flui_protocol::launch::{ENDPOINT_EXTRA, RUN_TAG_ENV, RUN_TAG_EXTRA, TOKEN_EXTRA};
use flui_protocol::session::{ClientRole, RunTag};

use self::app_process::AppProcesses;
use self::forward::AdbForward;

use crate::error::{CliError, CliResult, ResultExt};

/// The feature, on the `flui` facade and on `flui-app`, that keeps the agent
/// in a build without debug assertions; a debug build carries it without one.
pub(crate) const DRIVER_FEATURE: &str = "driver";

/// The file `flui run --agent` writes beside the build output so
/// `flui mcp` finds the running app without arguments.
const SESSION_FILE: &str = "flui-agent.json";

/// The longest Unix socket path every supported OS accepts (`sun_path` is 104
/// bytes on macOS, 108 on Linux, one of them the terminating NUL).
#[cfg(unix)]
const MAX_SOCKET_PATH: usize = 100;

/// Where a client reaches an app's agent.
#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Endpoint {
    /// The endpoint the app binds on this host: a pipe name on Windows, a
    /// socket path elsewhere.
    Local(String),
    /// A loopback port that `adb forward` carries to an Android app's
    /// abstract socket.
    Forwarded(SocketAddr),
}

impl fmt::Display for Endpoint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Local(address) => f.write_str(address),
            Self::Forwarded(address) => write!(f, "{address} (adb forward)"),
        }
    }
}

impl From<Endpoint> for flui_driver::Endpoint {
    fn from(endpoint: Endpoint) -> Self {
        match endpoint {
            Endpoint::Local(address) => Self::Local(address),
            Endpoint::Forwarded(address) => Self::Forwarded(address),
        }
    }
}

/// How long a command waits for the app to accept it: it may still be building.
const CONNECT_WAIT: Duration = Duration::from_secs(10);

/// How long a command that drives asks again for a seat it was refused. An app hears that a driver
/// left at a later turn of that connection, so the command before this one may still hold it.
const SEAT_WAIT: Duration = Duration::from_millis(500);

/// The app `session`, or discovery, names, watched beside the client that drives it.
///
/// # Errors
///
/// No session names an app, or the app does not accept the command in time.
pub(crate) fn observe_app(session: Option<&Path>) -> CliResult<Driver> {
    reach(session, |endpoint, token| {
        Driver::observe(endpoint, token, CONNECT_WAIT)
    })
}

/// As [`observe_app`], each event the app sends handed to `sink` as it comes.
///
/// # Errors
///
/// As [`observe_app`].
pub(crate) fn observe_app_events(
    session: Option<&Path>,
    sink: impl FnMut(Event) + Send + 'static,
) -> CliResult<Driver> {
    reach(session, |endpoint, token| {
        Driver::observe_events(endpoint, token, CONNECT_WAIT, sink)
    })
}

fn reach(
    session: Option<&Path>,
    connect: impl FnOnce(&flui_driver::Endpoint, &str) -> Result<Driver, flui_driver::Error>,
) -> CliResult<Driver> {
    let credentials = Credentials::find(session).map_err(CliError::Missing)?;
    connect(&credentials.endpoint.into(), &credentials.token).map_err(|error| {
        CliError::Missing(format!(
            "{error}. Is the app running? Start it with `flui run --agent`."
        ))
    })
}

/// Where a client reaches the app and the token that admits it. Written to
/// the session file, so it is what `flui mcp` reads.
#[derive(serde::Serialize, serde::Deserialize, Clone, PartialEq, Eq)]
pub(crate) struct Credentials {
    pub(crate) endpoint: Endpoint,
    /// At least 32 bytes, hex.
    pub(crate) token: String,
    /// The `flui run` process that owns the session.
    pub(crate) pid: u32,
    /// Where that `flui run` serves `app.reload`, on this host, admitting the same token
    /// ([`supervisor`], ADR-0401); absent when the run does not rebuild the app on saves
    /// (`--no-hot-reload`, `--release`, an iOS Simulator), and in the credentials the
    /// environment names.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) run: Option<String>,
}

impl fmt::Debug for Credentials {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Credentials")
            .field("endpoint", &self.endpoint)
            .field("token", &"<redacted>")
            .field("pid", &self.pid)
            .field("run", &self.run)
            .finish()
    }
}

impl Credentials {
    /// The credentials in [`ENDPOINT_ENV`] and [`TOKEN_ENV`], when both are
    /// set and non-empty.
    pub(crate) fn from_env() -> Option<Self> {
        let endpoint = std::env::var(ENDPOINT_ENV).ok().filter(|v| !v.is_empty())?;
        let token = std::env::var(TOKEN_ENV).ok().filter(|v| !v.is_empty())?;
        Some(Self {
            endpoint: Endpoint::Local(endpoint),
            token,
            pid: 0,
            run: None,
        })
    }

    /// A driver over the app these reach, once it accepts one within `wait`: in the one seat that
    /// drives it, or beside it for an observer. A seat that is taken is asked for again for
    /// [`SEAT_WAIT`].
    pub(crate) fn connect(
        &self,
        role: ClientRole,
        wait: Duration,
    ) -> Result<Driver, flui_driver::Error> {
        let endpoint = self.endpoint.clone().into();
        if role == ClientRole::Observer {
            return Driver::observe(&endpoint, &self.token, wait);
        }
        let mut refused = None;
        loop {
            match Driver::attach(&endpoint, &self.token, wait) {
                Err(flui_driver::Error::NotDriver { .. })
                    if refused.get_or_insert_with(Instant::now).elapsed() < SEAT_WAIT =>
                {
                    std::thread::sleep(SEAT_WAIT / 10);
                }
                attached => return attached,
            }
        }
    }

    /// The credentials a client uses now: the session file named on its command line, else
    /// the environment, else the nearest `target/flui-agent.json`.
    pub(crate) fn find(session: Option<&Path>) -> Result<Self, String> {
        if let Some(path) = Self::file(session) {
            return Self::read(&path);
        }
        Self::from_env().ok_or_else(|| {
            let from = std::env::current_dir()
                .map_or_else(|error| error.to_string(), |cwd| cwd.display().to_string());
            format!(
                "no running FLUI app found from {from}. Start one with `flui run --agent`, \
                 or pass --session <file>, or set {ENDPOINT_ENV} and {TOKEN_ENV}"
            )
        })
    }

    /// The session file [`Self::find`] reads; `None` where the environment names the app, or
    /// nothing does.
    fn file(session: Option<&Path>) -> Option<PathBuf> {
        if let Some(path) = session {
            return Some(path.to_owned());
        }
        if Self::from_env().is_some() {
            return None;
        }
        let cwd = std::env::current_dir().ok()?;
        find_session_file(&cwd, target_dir_override().as_deref())
    }

    /// Reads a session file, which must be the current user's own: the search for one goes up from
    /// the working directory, where another user could have left a file that names an endpoint of
    /// theirs.
    ///
    /// Who answers at a [`Endpoint::Local`] is asked as a client connects
    /// (`flui_driver`'s `connection::socket`). A forwarded port names nobody, and any user may take one
    /// that its run let go of, so the session of a run that ended is refused.
    pub(crate) fn read(path: &Path) -> Result<Self, String> {
        let bytes =
            read_own(path).map_err(|e| format!("could not read {}: {e}", path.display()))?;
        let credentials: Self = serde_json::from_slice(&bytes)
            .map_err(|e| format!("{} is not a flui agent session: {e}", path.display()))?;
        #[cfg(unix)]
        if matches!(credentials.endpoint, Endpoint::Forwarded(_)) && !is_running(credentials.pid) {
            return Err(format!(
                "the `flui run` that wrote {} (process {}) has ended: start it again with \
                 `flui run --agent`",
                path.display(),
                credentials.pid
            ));
        }
        Ok(credentials)
    }

    /// Whether the file at `path` is the session of process `pid`, whoever a mount says owns it.
    fn is_of(path: &Path, pid: u32) -> bool {
        fs::read(path)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Self>(&bytes).ok())
            .is_some_and(|credentials| credentials.pid == pid)
    }
}

/// Whether `pid` names a process this user may signal: one of another user has taken the number.
#[cfg(unix)]
fn is_running(pid: u32) -> bool {
    i32::try_from(pid)
        .ok()
        .and_then(rustix::process::Pid::from_raw)
        .is_some_and(|pid| rustix::process::test_kill_process(pid).is_ok())
}

/// The bytes of the file at `path`, refused when another user put it there. On Windows nothing asks
/// who did (`docs/gaps.md`).
#[cfg(windows)]
fn read_own(path: &Path) -> io::Result<Vec<u8>> {
    fs::read(path)
}

#[cfg(unix)]
fn read_own(path: &Path) -> io::Result<Vec<u8>> {
    read_as(path, rustix::process::geteuid().as_raw())
}

/// The bytes of the regular file at `path`, which `user` or the superuser owns, as `sshd` asks of
/// its files. The mode is not asked about: `flui` writes for its user alone, and a mount that keeps
/// no modes (a Windows drive under WSL) answers one for every file, whatever was asked for.
#[cfg(unix)]
fn read_as(path: &Path, user: u32) -> io::Result<Vec<u8>> {
    use std::io::Read as _;
    use std::os::unix::fs::{MetadataExt as _, OpenOptionsExt as _};

    // Asked of the open file, so what is read is what was checked; a pipe put in its place does not
    // hold the open.
    let mut file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(rustix::fs::OFlags::NONBLOCK.bits().cast_signed())
        .open(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "it is not a regular file",
        ));
    }
    let owner = metadata.uid();
    if !is_trusted(owner, user) {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!(
                "it belongs to user {owner}, and this command runs as user {user}; on a mount that \
                 gives every file one owner, build into a directory elsewhere (CARGO_TARGET_DIR)"
            ),
        ));
    }
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)?;
    Ok(bytes)
}

/// Whether the user `current` takes a file of `owner` for its own.
#[cfg(unix)]
const fn is_trusted(owner: u32, current: u32) -> bool {
    owner == current || owner == 0
}

/// Where `start` or a directory above it keeps its session file.
///
/// `target_dir` (the command's [`target_dir_override`]) wins; otherwise the
/// nearest ancestor's `target/` that holds one is the answer for a reader, and
/// `start`'s own workspace root for a writer ([`session_file_for_writing`]).
pub(crate) fn find_session_file(start: &Path, target_dir: Option<&Path>) -> Option<PathBuf> {
    if let Some(dir) = target_dir {
        let file = dir.join(SESSION_FILE);
        return file.is_file().then_some(file);
    }
    start
        .ancestors()
        .map(|dir| dir.join("target").join(SESSION_FILE))
        .find(|file| file.is_file())
}

/// Where a session started in `start` writes its file: beside the build
/// output of the workspace `start` belongs to, or in `target_dir` when the
/// command builds into one.
fn session_file_for_writing(
    start: &Path,
    workspace_root: Option<&Path>,
    target_dir: Option<&Path>,
) -> PathBuf {
    let target = target_dir.map_or_else(
        || workspace_root.unwrap_or(start).join("target"),
        Path::to_path_buf,
    );
    target.join(SESSION_FILE)
}

/// The target directory `CARGO_TARGET_DIR` names, which every project builds
/// into and keeps its session file in. Each command reads it once and passes
/// it on, so nothing above reads the environment.
pub(crate) fn target_dir_override() -> Option<PathBuf> {
    std::env::var_os("CARGO_TARGET_DIR")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

/// An agent session owned by one `flui run`: the credentials, what keeps the endpoint (the
/// private directory holding a desktop app's socket, or an Android app's `adb forward`), and the
/// session file `flui mcp` finds, which an [unlisted](Self::create_unlisted) session has none
/// of. Dropping it removes all of them, so a session never outlives the command.
pub(crate) struct Session {
    credentials: Credentials,
    /// The address the app binds: the endpoint of [`Self::credentials`] on
    /// the desktop, `@name` for an Android app's abstract socket, the global
    /// a page's app defines its export as.
    app_endpoint: String,
    /// What keeps the endpoint; removed on drop.
    _held: Held,
    /// The session file `flui mcp` reads; none for an [unlisted](Self::create_unlisted) one.
    file: Option<PathBuf>,
    /// The feature a build without debug assertions needs to keep the agent.
    driver_feature: Option<String>,
    /// The run's processes, which `app.process` reads at the run endpoint; none when the run
    /// starts no process of its own to watch.
    processes: Option<AppProcesses>,
    /// The count of the last run started.
    last_run: Cell<Option<RunTag>>,
}

/// What a session holds its endpoint with.
enum Held {
    /// The private directory holding a desktop app's socket (Unix).
    Directory { _dir: tempfile::TempDir },
    /// The loopback port `adb` carries to an Android app's abstract socket.
    Forward { _forward: AdbForward },
}

impl Session {
    /// A new session for the project at `start` (`workspace_root` is the
    /// workspace it belongs to, when it has one; `target_dir` the
    /// command's [`target_dir_override`]), written to its session file so
    /// `flui mcp` finds it.
    pub(crate) fn create(
        start: &Path,
        workspace_root: Option<&Path>,
        target_dir: Option<&Path>,
    ) -> CliResult<Self> {
        let mut session = Self::create_unlisted()?;
        let file = session_file_for_writing(start, workspace_root, target_dir);
        write_private(&file, &session.credentials)
            .context("could not write the agent session file")?;
        session.file = Some(file);
        Ok(session)
    }

    /// A new session for an app on this desktop that writes no session file: only the command
    /// holding it knows the credentials, so no other client finds the app through it and a
    /// session file another `flui run --agent` wrote is left as it is.
    pub(crate) fn create_unlisted() -> CliResult<Self> {
        let (dir, endpoint) = private_endpoint("agent")?;
        let credentials = Credentials {
            endpoint: Endpoint::Local(endpoint.clone()),
            token: launch_token()?,
            pid: std::process::id(),
            run: None,
        };
        Ok(Self {
            credentials,
            app_endpoint: endpoint,
            _held: Held::Directory { _dir: dir },
            file: None,
            driver_feature: None,
            processes: None,
            last_run: Cell::new(None),
        })
    }

    /// A new session for an Android app on the device `serial`, which `adb`
    /// reaches: the app binds a fresh abstract socket, and a loopback port of
    /// this host is forwarded to it. The rest is [`Self::create`]'s.
    pub(crate) fn create_forwarded(
        start: &Path,
        workspace_root: Option<&Path>,
        target_dir: Option<&Path>,
        adb: &Path,
        serial: &str,
    ) -> CliResult<Self> {
        let socket = format!("flui-agent-{}", random_hex(8)?);
        let forward = AdbForward::open(adb, serial, &socket)?;
        let credentials = Credentials {
            endpoint: Endpoint::Forwarded(forward.address()),
            token: launch_token()?,
            pid: std::process::id(),
            run: None,
        };
        let file = session_file_for_writing(start, workspace_root, target_dir);
        write_private(&file, &credentials).context("could not write the agent session file")?;
        Ok(Self {
            credentials,
            app_endpoint: format!("@{socket}"),
            _held: Held::Forward { _forward: forward },
            file: Some(file),
            driver_feature: None,
            processes: None,
            last_run: Cell::new(None),
        })
    }

    /// A new session for an app in a page this command's browser loads: the app defines its
    /// export as the global `export`, and this command serves a fresh local endpoint that
    /// carries each connection there ([`browser::relay`]). The rest is [`Self::create`]'s.
    pub(crate) fn create_relayed(
        start: &Path,
        workspace_root: Option<&Path>,
        target_dir: Option<&Path>,
        export: &str,
    ) -> CliResult<Self> {
        let mut session = Self::create(start, workspace_root, target_dir)?;
        export.clone_into(&mut session.app_endpoint);
        Ok(session)
    }

    /// Building with `feature` (`<key>/`[`DRIVER_FEATURE`], by the key the
    /// application names the crate under), for a profile without debug assertions.
    pub(crate) fn with_driver_feature(mut self, feature: String) -> Self {
        self.driver_feature = Some(feature);
        self
    }

    pub(crate) fn credentials(&self) -> &Credentials {
        &self.credentials
    }

    /// The address the app binds: a pipe name or a socket path on the
    /// desktop, `@name` for an Android app's abstract socket, a global
    /// in a page.
    pub(crate) fn app_endpoint(&self) -> &str {
        &self.app_endpoint
    }

    /// The session file `flui mcp` reads, unless the session is
    /// [unlisted](Self::create_unlisted).
    pub(crate) fn file(&self) -> Option<&Path> {
        self.file.as_deref()
    }

    /// Names `address` as where the run serves `app.reload` and `app.process`
    /// ([`supervisor::RunEndpoint`]), rewriting the session file, so `flui mcp` finds it with the
    /// app, and keeps `processes`, which that endpoint reads, for the run to record the app's
    /// processes in. Called once the endpoint is bound: the file never names one nobody serves.
    ///
    /// # Errors
    ///
    /// The session is unlisted, or its file could not be written.
    pub(crate) fn name_run(
        &mut self,
        address: &str,
        processes: Option<AppProcesses>,
    ) -> CliResult<()> {
        let Some(file) = &self.file else {
            return Err(CliError::Unsupported {
                what: "a run endpoint for an unlisted session".into(),
                reason: "no client finds an unlisted session".into(),
            });
        };
        self.credentials.run = Some(address.to_owned());
        write_private(file, &self.credentials).context("could not write the agent session file")?;
        self.processes = processes;
        Ok(())
    }

    /// Where the run records the app's processes for `app.process`; none when it serves no run
    /// endpoint or watches no process of its own.
    pub(crate) fn processes(&self) -> Option<&AppProcesses> {
        self.processes.as_ref()
    }

    /// The `--features` value a build without debug assertions needs to keep
    /// the agent, when the profile needs one.
    pub(crate) fn driver_feature(&self) -> Option<&str> {
        self.driver_feature.as_deref()
    }

    /// The launch of the app's next run, counted. What the run before it left at the endpoint is
    /// cleared: a socket file a killed app could not remove would fail the next bind.
    ///
    /// This is the only way to the values an app is launched with, so no process starts
    /// uncounted: a tag two runs share would let a handle of the first name an element of the
    /// second (ADR-0421 §5).
    ///
    /// # Errors
    ///
    /// The session has started as many runs as it can count.
    pub(crate) fn next_run(&self) -> CliResult<AppLaunch<'_>> {
        let tag = match self.last_run.get() {
            None => RunTag::FIRST,
            Some(last) => last.next().map_err(|exhausted| CliError::Unsupported {
                what: "another run in this session".into(),
                reason: format!("{exhausted}; stop `flui run` and start it again"),
            })?,
        };
        self.last_run.set(Some(tag));
        self.clear_endpoint();
        Ok(AppLaunch {
            endpoint: &self.app_endpoint,
            token: &self.credentials.token,
            run_tag: tag.to_string(),
        })
    }

    /// Clears what a run of the app left at the endpoint. An abstract socket and a named pipe
    /// leave nothing behind.
    #[cfg_attr(
        windows,
        expect(clippy::unused_self, reason = "a named pipe leaves no file behind")
    )]
    fn clear_endpoint(&self) {
        #[cfg(unix)]
        if let Endpoint::Local(address) = &self.credentials.endpoint {
            let _ = fs::remove_file(address);
        }
    }
}

/// The values one run of the app is launched with ([`Session::next_run`]), in each platform's
/// spelling of them.
pub(crate) struct AppLaunch<'a> {
    /// The address the app binds.
    endpoint: &'a str,
    token: &'a str,
    /// The run's count in the session.
    run_tag: String,
}

impl AppLaunch<'_> {
    /// Gives `cmd`, which runs the app or the cargo that builds and runs it, the values as
    /// environment variables. The driver feature is the build's: `flui run` adds it with
    /// the other features the run builds with.
    pub(crate) fn apply(&self, cmd: &mut Command) {
        cmd.env(ENDPOINT_ENV, self.endpoint)
            .env(TOKEN_ENV, self.token)
            .env(RUN_TAG_ENV, &self.run_tag);
    }

    /// Gives `cmd` (the `simctl launch` that starts the app on an iOS Simulator) the values as the
    /// app's own environment: `simctl` hands the app each `SIMCTL_CHILD_` variable without the
    /// prefix.
    pub(crate) fn apply_to_simulator(&self, cmd: &mut Command) {
        cmd.env(format!("SIMCTL_CHILD_{ENDPOINT_ENV}"), self.endpoint)
            .env(format!("SIMCTL_CHILD_{TOKEN_ENV}"), self.token)
            .env(format!("SIMCTL_CHILD_{RUN_TAG_ENV}"), &self.run_tag);
    }

    /// The `am start` arguments that hand an Android app the values as the launching intent's
    /// string extras.
    pub(crate) fn intent_extras(&self) -> impl Iterator<Item = &str> {
        self.values()
            .into_iter()
            .flat_map(|(key, value)| ["--es", key, value])
    }

    /// The values a page's app is given in its launch object, by key. A page keeps the ones it
    /// was opened with, its tag with them, however often it is loaded again: each load is a run
    /// of the app that names an epoch of its own.
    pub(crate) fn values(&self) -> [(&str, &str); 3] {
        [
            (ENDPOINT_EXTRA, self.endpoint),
            (TOKEN_EXTRA, self.token),
            (RUN_TAG_EXTRA, &self.run_tag),
        ]
    }
}

/// A fresh launch token: twice the shortest the app takes, as hex.
fn launch_token() -> CliResult<String> {
    random_hex(flui_protocol::launch::MIN_TOKEN_LEN)
}

impl Drop for Session {
    fn drop(&mut self) {
        self.clear_endpoint();
        // Only our own file: a newer session in the same project replaced it.
        if let Some(file) = &self.file
            && Credentials::is_of(file, self.credentials.pid)
        {
            let _ = fs::remove_file(file);
        }
    }
}

impl fmt::Debug for Session {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Session")
            .field("credentials", &self.credentials)
            .field("file", &self.file)
            .finish_non_exhaustive()
    }
}

/// A fresh endpoint address only the current user reaches, named for `stem` (`agent`, `run`),
/// and the private directory that keeps it, removed when dropped: a socket in a `0700`
/// directory, or a pipe of a unique name, whose DACL the binding side sets.
pub(crate) fn private_endpoint(stem: &str) -> CliResult<(tempfile::TempDir, String)> {
    let dir = tempfile::Builder::new()
        .prefix(&format!("flui-{stem}-"))
        .tempdir()
        .context("could not create the agent session directory")?;
    // The server refuses a socket in a directory anyone else can enter,
    // and the temp directory's mode follows the umask.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700))
            .context("could not make the agent session directory private")?;
    }
    let endpoint = endpoint_in(dir.path(), stem, &random_hex(4)?)?;
    Ok((dir, endpoint))
}

#[cfg(unix)]
fn endpoint_in(dir: &Path, stem: &str, _unique: &str) -> CliResult<String> {
    let path = dir.join(format!("{stem}.sock"));
    let path = path.to_str().ok_or_else(|| CliError::Unsupported {
        what: "an agent endpoint".into(),
        reason: "the temporary directory's path is not UTF-8".into(),
    })?;
    if path.len() > MAX_SOCKET_PATH {
        return Err(CliError::Unsupported {
            what: "an agent endpoint".into(),
            reason: format!(
                "the socket path {path} is longer than {MAX_SOCKET_PATH} bytes; set TMPDIR to a shorter directory"
            ),
        });
    }
    Ok(path.to_owned())
}

#[cfg(windows)]
#[expect(
    clippy::unnecessary_wraps,
    reason = "same signature as the Unix endpoint, which can fail on a long path"
)]
fn endpoint_in(_dir: &Path, stem: &str, unique: &str) -> CliResult<String> {
    Ok(format!("flui-{stem}-{}-{unique}", std::process::id()))
}

/// `bytes` random bytes from the OS, as lowercase hex.
fn random_hex(bytes: usize) -> CliResult<String> {
    let mut buf = vec![0_u8; bytes];
    getrandom::fill(&mut buf).map_err(|e| CliError::Unsupported {
        what: "an agent launch token".into(),
        reason: format!("the OS random source failed: {e}"),
    })?;
    Ok(buf
        .iter()
        .fold(String::with_capacity(bytes * 2), |mut hex, b| {
            use std::fmt::Write as _;
            write!(hex, "{b:02x}").expect("BUG: writing to a String cannot fail");
            hex
        }))
}

/// Removes a staged temporary file on drop unless disarmed after `fs::rename`.
struct StagedFile<'a> {
    path: &'a Path,
    armed: bool,
}

impl Drop for StagedFile<'_> {
    fn drop(&mut self) {
        if self.armed {
            let _ = fs::remove_file(self.path);
        }
    }
}

/// Writes `content` to `path` for the current user alone, staging in a
/// freshly created private sibling file and replacing `path` in one step.
fn write_private(path: &Path, content: &impl serde::Serialize) -> io::Result<()> {
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)?;
    let nonce = random_hex(8).map_err(io::Error::other)?;
    let stem = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("agent-session.json");
    let temp = parent.join(format!(".{stem}.{nonce}.tmp"));
    let payload = serde_json::to_vec_pretty(content).map_err(io::Error::other)?;
    let file = open_new_private_file(&temp)?;
    // Declared before `file` is rebound into `mut file` below so `file` closes before `Drop`
    // unlinks `temp` on any early return or unwind.
    let mut staged = StagedFile {
        path: &temp,
        armed: true,
    };
    let mut file = file;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        file.set_permissions(fs::Permissions::from_mode(0o600))?;
    }
    file.write_all(&payload)?;
    file.sync_all()?;
    drop(file);
    fs::rename(&temp, path)?;
    staged.armed = false;
    Ok(())
}

#[cfg(unix)]
fn open_new_private_file(path: &Path) -> io::Result<fs::File> {
    use std::os::unix::fs::OpenOptionsExt as _;

    fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
}

#[cfg(windows)]
fn open_new_private_file(path: &Path) -> io::Result<fs::File> {
    use std::os::windows::ffi::OsStrExt as _;
    use std::os::windows::io::FromRawHandle as _;

    use interprocess::os::windows::security_descriptor::AsSecurityDescriptor as _;
    use windows::Win32::Security::SECURITY_ATTRIBUTES;
    use windows::Win32::Storage::FileSystem::{
        CREATE_NEW, CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_GENERIC_WRITE, FILE_SHARE_NONE,
    };
    use windows::core::PCWSTR;

    let descriptor = listener::current_user_security_descriptor()?;
    let wide: Vec<u16> = path
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let attributes = SECURITY_ATTRIBUTES {
        nLength: u32::try_from(std::mem::size_of::<SECURITY_ATTRIBUTES>())
            .expect("BUG: SECURITY_ATTRIBUTES fits u32"),
        lpSecurityDescriptor: descriptor.as_sd().cast_mut(),
        bInheritHandle: false.into(),
    };
    #[expect(
        unsafe_code,
        reason = "std::fs::OpenOptions cannot attach a SECURITY_ATTRIBUTES DACL on file creation"
    )]
    // SAFETY: `wide` is NUL-terminated and `descriptor` outlives `CreateFileW`; on success the
    // returned `HANDLE` is a fresh owned file handle transferred to `std::fs::File`.
    let handle = unsafe {
        CreateFileW(
            PCWSTR(wide.as_ptr()),
            FILE_GENERIC_WRITE.0,
            FILE_SHARE_NONE,
            Some(&raw const attributes),
            CREATE_NEW,
            FILE_ATTRIBUTE_NORMAL,
            None,
        )
    };
    drop(descriptor);
    let handle = handle.map_err(io::Error::from)?;
    #[expect(
        unsafe_code,
        reason = "transfers ownership of the freshly created Win32 file handle to std::fs::File"
    )]
    // SAFETY: `CreateFileW` succeeded, returning an open, unshared handle owned solely here.
    Ok(unsafe { fs::File::from_raw_handle(handle.0) })
}

#[cfg(test)]
mod tests {
    //! Each test's project keeps its session file in its own `target/`: no
    //! target-dir override goes in, so a `CARGO_TARGET_DIR` the test runner
    //! inherited cannot put every test's file in one place.

    use super::*;

    #[test]
    fn a_session_names_a_fresh_endpoint_and_a_token_the_app_accepts() {
        let project = tempfile::tempdir().unwrap();
        let session = Session::create(project.path(), None, None).unwrap();
        let credentials = session.credentials();
        // The app refuses a token shorter than this.
        assert!(credentials.token.len() >= flui_protocol::launch::MIN_TOKEN_LEN);
        assert!(credentials.token.chars().all(|c| c.is_ascii_hexdigit()));
        assert_eq!(credentials.pid, std::process::id());

        let other = Session::create(project.path(), None, None).unwrap();
        assert_ne!(credentials.token, other.credentials().token);
        assert_ne!(credentials.endpoint, other.credentials().endpoint);
    }

    /// The values an app is launched with come from one count, so two runs never share a tag,
    /// and each finds its endpoint free of what the run before left there.
    #[test]
    fn each_run_of_a_session_has_a_tag_of_its_own_and_a_clear_endpoint() {
        let project = tempfile::tempdir().expect("a project directory");
        let session = Session::create(project.path(), None, None).expect("a session");
        let tag = |launch: &super::AppLaunch<'_>| {
            let mut command = Command::new("app");
            launch.apply(&mut command);
            let given = |key: &str| {
                command
                    .get_envs()
                    .find(|(name, _)| *name == key)
                    .and_then(|(_, value)| value?.to_str().map(str::to_owned))
            };
            assert_eq!(given(ENDPOINT_ENV).as_deref(), Some(session.app_endpoint()));
            assert_eq!(given(TOKEN_ENV), Some(session.credentials().token.clone()));
            given(RUN_TAG_ENV)
        };
        for expected in ["1", "2", "3"] {
            let launch = session.next_run().expect("a run");
            assert_eq!(tag(&launch).as_deref(), Some(expected));
            assert_eq!(
                launch.values()[2],
                (RUN_TAG_EXTRA, expected),
                "a page and an Android app are given the same tag"
            );
            #[cfg(unix)]
            {
                assert!(!Path::new(session.app_endpoint()).exists());
                fs::write(session.app_endpoint(), "what a killed app left").expect("a file");
            }
        }

        session
            .last_run
            .set(Some("zzz".parse().expect("the last tag")));
        let refused = session
            .next_run()
            .err()
            .expect("no tag is left")
            .to_string();
        assert!(refused.contains("start it again"), "{refused}");
    }

    #[test]
    fn the_session_file_is_what_flui_mcp_discovers_and_goes_with_the_session() {
        let project = tempfile::tempdir().unwrap();
        let nested = project.path().join("src").join("deep");
        fs::create_dir_all(&nested).unwrap();
        let session = Session::create(project.path(), None, None).unwrap();

        let found = find_session_file(&nested, None).expect("found from a nested directory");
        assert_eq!(found, session.file().expect("a listed session"));
        assert_eq!(Credentials::read(&found).unwrap(), *session.credentials());

        let file = session.file().expect("a listed session").to_owned();
        drop(session);
        assert!(!file.exists(), "the file goes with the session");
    }

    #[cfg(unix)]
    #[test]
    fn the_session_file_and_its_socket_directory_are_private() {
        use std::os::unix::fs::PermissionsExt as _;
        let project = tempfile::tempdir().unwrap();
        let session = Session::create(project.path(), None, None).unwrap();
        let mode = |p: &Path| fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(session.file().expect("a listed session")), 0o600);
        let socket_dir = Path::new(session.app_endpoint()).parent().unwrap();
        assert_eq!(mode(socket_dir), 0o700, "the app refuses anything wider");
    }

    /// A session file another user made is no session of this user's, whatever mode its mount
    /// answers; the session removes its file whoever its mount says owns it.
    #[cfg(unix)]
    #[test]
    fn a_session_file_another_user_made_is_refused() {
        use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};
        assert!(is_trusted(1000, 1000), "its own");
        assert!(is_trusted(0, 1000), "the superuser's");
        assert!(!is_trusted(1001, 1000), "another user's");
        assert!(!is_trusted(1000, 0), "a user's, to the superuser");

        let project = tempfile::tempdir().expect("a project directory");
        let session = Session::create(project.path(), None, None).expect("a session");
        let file = session.file().expect("a listed session").to_owned();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o777)).expect("the file is ours");
        Credentials::read(&file).expect("a mount without modes still holds a session");

        // The superuser owns nothing another user would refuse, so it gives the file away.
        if fs::metadata(&file).expect("the file").uid() == 0 {
            std::os::unix::fs::chown(&file, Some(1001), None).expect("the superuser may");
        }
        let owner = fs::metadata(&file).expect("the file").uid();
        let refused = read_as(&file, owner + 1).expect_err("another user's file");
        assert_eq!(refused.kind(), io::ErrorKind::PermissionDenied);
        assert!(
            refused
                .to_string()
                .contains(&format!("belongs to user {owner}")),
            "{refused}"
        );
        drop(session);
        assert!(!file.exists(), "the session removes its file");
    }

    /// A pipe in the file's place neither holds the reader nor is read.
    #[cfg(unix)]
    #[test]
    fn a_session_file_is_a_regular_file() {
        let dir = tempfile::tempdir().expect("a directory");
        let path = dir.path().join(SESSION_FILE);
        let made = Command::new("mkfifo").arg(&path).status().expect("mkfifo");
        assert!(made.success(), "{made}");
        let refused = Credentials::read(&path).expect_err("a pipe");
        assert!(refused.contains("not a regular file"), "{refused}");
    }

    /// Whoever took the port of a run that was killed is not told its token.
    #[cfg(unix)]
    #[test]
    fn a_forwarded_session_ends_with_its_run() {
        let dir = tempfile::tempdir().expect("a directory");
        let path = dir.path().join(SESSION_FILE);
        let write = |pid| {
            let credentials = Credentials {
                endpoint: Endpoint::Forwarded(([127, 0, 0, 1], 9).into()),
                token: "t".repeat(32),
                pid,
                run: None,
            };
            let bytes = serde_json::to_vec(&credentials).expect("credentials are JSON");
            fs::write(&path, bytes).expect("a file");
        };
        write(std::process::id());
        Credentials::read(&path).expect("its run goes on");
        let mut run = Command::new("true").spawn().expect("a process");
        run.wait().expect("it ends");
        write(run.id());
        let refused = Credentials::read(&path).expect_err("its run ended");
        assert!(refused.contains("has ended"), "{refused}");
    }

    /// A run that opens a session only to report its builds leaves the session `flui mcp` finds
    /// to the `flui run --agent` that wrote it, while it runs and once it ends.
    #[test]
    fn an_unlisted_session_writes_no_file_and_leaves_the_listed_one() {
        let project = tempfile::tempdir().unwrap();
        let listed = Session::create(project.path(), None, None).unwrap();
        let file = listed.file().expect("a listed session").to_owned();
        let unlisted = Session::create_unlisted().unwrap();
        assert_eq!(unlisted.file(), None);
        assert_ne!(
            unlisted.credentials().endpoint,
            listed.credentials().endpoint
        );
        assert_eq!(Credentials::read(&file).unwrap(), *listed.credentials());
        drop(unlisted);
        assert_eq!(Credentials::read(&file).unwrap(), *listed.credentials());
    }

    #[test]
    fn a_newer_session_keeps_its_file_when_an_older_one_ends() {
        let project = tempfile::tempdir().unwrap();
        let older = Session::create(project.path(), None, None).unwrap();
        let file = older.file().expect("a listed session").to_owned();
        // A planted directory at the old fixed staging name cannot block or hijack staging.
        fs::create_dir_all(file.with_extension("json.tmp")).unwrap();
        // Another `flui run` in the same project replaced the file.
        let replacement = Credentials {
            endpoint: Endpoint::Local("elsewhere".into()),
            token: "t".repeat(32),
            pid: std::process::id() + 1,
            run: None,
        };
        write_private(&file, &replacement).unwrap();
        drop(older);
        assert_eq!(Credentials::read(&file).unwrap(), replacement);

        // When replacing the target fails (here because the target is a directory),
        // the temporary staging file is cleaned up rather than left behind.
        let blocked_dir = tempfile::tempdir().unwrap();
        let directory_target = blocked_dir.path().join("agent-session.json");
        fs::create_dir(&directory_target).unwrap();
        assert!(write_private(&directory_target, &replacement).is_err());
        let remaining: Vec<_> = fs::read_dir(blocked_dir.path())
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(remaining, [std::ffi::OsString::from("agent-session.json")]);
    }

    #[cfg(windows)]
    #[test]
    fn the_session_file_dacl_grants_the_current_user_alone() {
        use std::os::windows::ffi::OsStrExt as _;
        use windows::Win32::Foundation::{ERROR_SUCCESS, HLOCAL, LocalFree};
        use windows::Win32::Security::Authorization::{
            ConvertSecurityDescriptorToStringSecurityDescriptorW, GetNamedSecurityInfoW,
            SDDL_REVISION_1, SE_FILE_OBJECT,
        };
        use windows::Win32::Security::{DACL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR};
        use windows::core::{PCWSTR, PWSTR};

        struct LocalGuard(*mut std::ffi::c_void);
        impl Drop for LocalGuard {
            fn drop(&mut self) {
                #[expect(unsafe_code, reason = "frees LocalAlloc'd security buffers on drop")]
                // SAFETY: `self.0` was allocated by Win32 security APIs and is freed once here.
                let _: HLOCAL = unsafe { LocalFree(Some(HLOCAL(self.0))) };
            }
        }

        let project = tempfile::tempdir().unwrap();
        let session = Session::create(project.path(), None, None).unwrap();
        let file = session.file().expect("a listed session");
        let wide: Vec<u16> = file
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let mut descriptor = PSECURITY_DESCRIPTOR::default();
        let mut sddl = PWSTR::null();
        #[expect(
            unsafe_code,
            reason = "Win32 DACL readback verifies the session file's security descriptor"
        )]
        // SAFETY: `wide` is NUL-terminated and outlives `GetNamedSecurityInfoW`; each `LocalAlloc`'d
        // output buffer is wrapped immediately in `LocalGuard` so unwinding frees it once.
        let text = unsafe {
            let status = GetNamedSecurityInfoW(
                PCWSTR(wide.as_ptr()),
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION,
                None,
                None,
                None,
                None,
                &raw mut descriptor,
            );
            assert_eq!(status, ERROR_SUCCESS, "GetNamedSecurityInfoW");
            let _descriptor_guard = LocalGuard(descriptor.0);
            ConvertSecurityDescriptorToStringSecurityDescriptorW(
                descriptor,
                SDDL_REVISION_1,
                DACL_SECURITY_INFORMATION,
                &raw mut sddl,
                None,
            )
            .expect("SDDL string");
            let _sddl_guard = LocalGuard(sddl.0.cast());
            sddl.to_string().expect("UTF-16 SDDL")
        };
        let sid = listener::current_user_sid().expect("current user SID");
        assert!(
            text.starts_with("D:P(") && text == format!("D:P(A;;FA;;;{sid})"),
            "session file must have a protected DACL for {sid} alone, got {text}"
        );
    }

    #[test]
    fn credentials_never_print_their_token() {
        let credentials = Credentials {
            endpoint: Endpoint::Local("e".into()),
            token: "super-secret-token".into(),
            pid: 1,
            run: None,
        };
        assert!(!format!("{credentials:?}").contains("super-secret"));
    }

    /// An `adb` that logs its arguments to `log` and allocates port 43123.
    #[cfg(unix)]
    fn logging_adb(dir: &Path, log: &Path) -> PathBuf {
        use std::os::unix::fs::PermissionsExt as _;
        let adb = dir.join("adb");
        fs::write(
            &adb,
            format!(
                "#!/bin/sh\necho \"$*\" >> '{}'\n[ \"$3 $4\" = 'forward tcp:0' ] && echo 43123\nexit 0\n",
                log.display()
            ),
        )
        .unwrap();
        fs::set_permissions(&adb, fs::Permissions::from_mode(0o755)).unwrap();
        adb
    }

    #[cfg(unix)]
    #[test]
    fn an_android_session_forwards_a_port_to_a_fresh_abstract_socket_and_removes_it() {
        let project = tempfile::tempdir().unwrap();
        let tools = tempfile::tempdir().unwrap();
        let log = tools.path().join("adb.log");
        let adb = logging_adb(tools.path(), &log);

        let session =
            Session::create_forwarded(project.path(), None, None, &adb, "emulator-5554").unwrap();
        let socket = session
            .app_endpoint()
            .strip_prefix('@')
            .expect("the app binds an abstract socket")
            .to_owned();
        assert!(socket.starts_with("flui-agent-"), "{socket}");
        assert_eq!(
            session.credentials().endpoint,
            Endpoint::Forwarded(SocketAddr::from(([127, 0, 0, 1], 43123))),
            "a client connects to the forwarded port"
        );
        assert_eq!(
            session
                .next_run()
                .expect("a first run")
                .intent_extras()
                .collect::<Vec<&str>>(),
            [
                "--es",
                "flui.agent.endpoint",
                session.app_endpoint(),
                "--es",
                "flui.agent.token",
                session.credentials().token.as_str(),
                "--es",
                "flui.agent.run_tag",
                "1",
            ]
        );
        assert_eq!(
            Credentials::read(session.file().expect("a listed session")).unwrap(),
            *session.credentials()
        );
        let other =
            Session::create_forwarded(project.path(), None, None, &adb, "emulator-5554").unwrap();
        assert_ne!(other.app_endpoint(), session.app_endpoint());

        let calls = || fs::read_to_string(&log).unwrap();
        assert_eq!(
            calls().lines().next(),
            Some(format!("-s emulator-5554 forward tcp:0 localabstract:{socket}").as_str())
        );
        let removed = || {
            calls()
                .lines()
                .filter(|call| *call == "-s emulator-5554 forward --remove tcp:43123")
                .count()
        };
        assert_eq!(removed(), 0, "a live session keeps its forward");
        drop(other);
        assert_eq!(removed(), 1);
        let file = session.file().expect("a listed session").to_owned();
        drop(session);
        assert_eq!(removed(), 2, "the forward goes with the session");
        assert!(!file.exists(), "the file goes with the session");
    }

    #[cfg(unix)]
    #[test]
    fn a_failed_forward_starts_no_session() {
        use std::os::unix::fs::PermissionsExt as _;
        let project = tempfile::tempdir().unwrap();
        let tools = tempfile::tempdir().unwrap();
        let adb = tools.path().join("adb");
        fs::write(
            &adb,
            "#!/bin/sh\necho 'error: device offline' >&2\nexit 1\n",
        )
        .unwrap();
        fs::set_permissions(&adb, fs::Permissions::from_mode(0o755)).unwrap();

        let refused = Session::create_forwarded(project.path(), None, None, &adb, "emulator-5554");
        assert!(
            matches!(refused, Err(CliError::CommandFailed { .. })),
            "{refused:?}"
        );
        assert!(
            find_session_file(project.path(), None).is_none(),
            "no session file names a port nobody forwards"
        );
    }
}
