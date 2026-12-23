//! What a driver starts (ADR-0239 §3): an app built for this host, an artifact a lane installs, or
//! a view hosted in process, and the process ownership that ends a launched app with its session.
//!
//! A launched process gets a fresh endpoint, a token of [`MIN_TOKEN_LEN`] random bytes written as
//! hex (twice the shortest an app takes) and [`EXIT_ON_DISCONNECT_ENV`], so it exits when the
//! driver's connection closes, however the driver went. The driver also owns the child: dropping the session kills a process that is still
//! running, on Windows with everything in its kill-on-close job and on Linux with its process
//! group, where it also dies with the driver (`linux`). Building is not the driver's business,
//! except [`Launch::cargo_example`], which builds one example of this workspace for host-desktop
//! tests.

#[cfg(target_os = "linux")]
mod linux;

use std::ffi::OsString;
use std::fmt;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use flui_protocol::launch::{
    ENDPOINT_ENV, EXIT_ON_DISCONNECT_ENV, MIN_TOKEN_LEN, RUN_TAG_ENV, TOKEN_ENV,
};
use flui_protocol::session::RunTag;

use crate::error::{Error, Result};

/// How long a launched app may take to bind its endpoint.
const CONNECT_WAIT: Duration = Duration::from_secs(30);

/// How long [`Launch::cargo_example`]'s build may take: a cold build of the workspace on a loaded
/// host fits, and a build stuck behind another cargo's lock does not wait forever.
const BUILD_WAIT: Duration = Duration::from_mins(20);

/// The most bytes of `cargo build`'s JSON messages read: one example's build reports every crate
/// it compiles in a line or two each.
const MAX_BUILD_MESSAGES: usize = 64 << 20;

/// How long a process whose connection broke is given to report its exit code.
const EXIT_WAIT: Duration = Duration::from_secs(2);

/// What a launch starts, by the form it comes in.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Artifact {
    /// An executable for this host.
    Executable(PathBuf),
    /// A macOS or iOS Simulator `.app` bundle.
    AppBundle(PathBuf),
    /// An Android `.apk`.
    Apk(PathBuf),
    /// A web build: the directory holding its page and wasm module.
    WasmBundle(PathBuf),
}

/// What to start and how: an app built for this host, an artifact a lane installs, or a view
/// hosted in process, with the arguments, environment and connect wait it starts with.
#[must_use]
pub struct Launch {
    pub(crate) target: Target,
    args: Vec<OsString>,
    env: Vec<(OsString, OsString)>,
    connect_wait: Duration,
    #[cfg(feature = "chrome")]
    viewport: (u32, u32),
    #[cfg(feature = "chrome")]
    chromedriver: crate::lane::chrome::ChromeDriverSource,
}

pub(crate) enum Target {
    Artifact(Artifact),
    CargoExample {
        example: String,
        package: Option<String>,
        build_wait: Duration,
    },
    #[cfg(feature = "headless")]
    Headless(Box<HeadlessLaunch>),
}

impl Launch {
    /// Start `artifact`.
    pub fn artifact(artifact: Artifact) -> Self {
        Self {
            target: Target::Artifact(artifact),
            args: Vec::new(),
            env: Vec::new(),
            connect_wait: CONNECT_WAIT,
            #[cfg(feature = "chrome")]
            viewport: (800, 600),
            #[cfg(feature = "chrome")]
            chromedriver: crate::lane::chrome::ChromeDriverSource::default(),
        }
    }

    /// Start the executable at `path`.
    pub fn executable(path: impl Into<PathBuf>) -> Self {
        Self::artifact(Artifact::Executable(path.into()))
    }

    /// Build the example `example` of the workspace the current directory belongs to with
    /// `cargo build` for this host, in its debug profile, which carries the agent (ADR-0239), and start
    /// what it built. The build is bounded by [`build_wait`](Self::build_wait).
    pub fn cargo_example(example: impl Into<String>) -> Self {
        Self {
            target: Target::CargoExample {
                example: example.into(),
                package: None,
                build_wait: BUILD_WAIT,
            },
            ..Self::artifact(Artifact::Executable(PathBuf::new()))
        }
    }

    /// The example is `package`'s.
    pub fn package(mut self, package: impl Into<String>) -> Self {
        if let Target::CargoExample { package: named, .. } = &mut self.target {
            *named = Some(package.into());
        }
        self
    }

    /// Give an example's `cargo build` `wait` to finish; 20 minutes when not named. A build still
    /// running then is ended, and the launch fails with [`Error::Timeout`] awaiting
    /// [`Awaited::Host`](crate::Awaited::Host). Only an example is built.
    pub fn build_wait(mut self, wait: Duration) -> Self {
        if let Target::CargoExample { build_wait, .. } = &mut self.target {
            *build_wait = wait;
        }
        self
    }

    /// Pass `arg` to the app.
    pub fn arg(mut self, arg: impl Into<OsString>) -> Self {
        self.args.push(arg.into());
        self
    }

    /// Set `key` to `value` in the app's environment.
    pub fn env(mut self, key: impl Into<OsString>, value: impl Into<OsString>) -> Self {
        self.env.push((key.into(), value.into()));
        self
    }

    /// Give the app `wait` to bind its endpoint; 30 s when not named.
    pub fn connect_wait(mut self, wait: Duration) -> Self {
        self.connect_wait = wait;
        self
    }

    pub(crate) fn connect_timeout(&self) -> Duration {
        self.connect_wait
    }

    /// The executable this launch starts on this host, built first for an example.
    ///
    /// # Errors
    ///
    /// [`Error::NotSupported`] naming the lane an artifact of another kind needs, and the build's
    /// failure for an example.
    pub(crate) fn executable_path(&self) -> Result<PathBuf> {
        match &self.target {
            Target::Artifact(Artifact::Executable(path)) => Ok(path.clone()),
            // An APK needs its package and activity, which the path does not name.
            Target::Artifact(Artifact::Apk(apk)) => Err(Error::not_supported(
                "android_launch",
                format!(
                    "{} is started by `lane::android::launch`, which names its package and \
                     activity",
                    apk.display()
                ),
            )),
            // A simulator's app needs the simulator and its bundle identifier, which the path
            // does not name; a macOS app is its executable.
            Target::Artifact(Artifact::AppBundle(app)) => Err(Error::not_supported(
                "app_bundle_launch",
                format!(
                    "{} is started on an iOS Simulator by `lane::ios_simulator::launch`, which \
                     names the simulator and the bundle identifier, and on macOS by its \
                     executable (`Launch::executable`)",
                    app.display()
                ),
            )),
            // With the `chrome` feature, `Driver::launch` serves a web build before it asks for an
            // executable.
            Target::Artifact(Artifact::WasmBundle(bundle)) => Err(Error::not_supported(
                "chrome_lane",
                format!(
                    "{} is served by the Chrome lane, which this build of the driver has not \
                     (feature `chrome`)",
                    bundle.display()
                ),
            )),
            Target::CargoExample {
                example,
                package,
                build_wait,
            } => build_example(example, package.as_deref(), *build_wait),
            #[cfg(feature = "headless")]
            Target::Headless(_) => Err(Error::invalid_argument(
                "a headless launch starts no executable",
            )),
        }
    }

    /// Start the app at `executable` with a fresh endpoint and token.
    pub(crate) fn spawn(&self, executable: &Path) -> Result<Launched> {
        let place = EndpointPlace::new()?;
        let token = launch_token()?;
        let mut command = Command::new(executable);
        command
            .args(&self.args)
            .envs(self.env.iter().map(|(key, value)| (key, value)))
            .env(ENDPOINT_ENV, &place.address)
            .env(TOKEN_ENV, &token)
            // The app is the first run of this launch, whatever run of `flui run` the driver is in.
            .env(RUN_TAG_ENV, RunTag::FIRST.to_string())
            .env(EXIT_ON_DISCONNECT_ENV, "1")
            .stdin(Stdio::null());
        let endpoint = place.address.clone();
        Ok(Launched {
            endpoint,
            token,
            process: AppProcess::spawn(command, Some(place))?,
        })
    }

    /// The browser's viewport a web build is launched into, in CSS pixels.
    #[cfg(feature = "chrome")]
    pub(crate) fn viewport_size(&self) -> (u32, u32) {
        self.viewport
    }

    /// Where a web build's ChromeDriver comes from.
    #[cfg(feature = "chrome")]
    pub(crate) fn chromedriver_source(&self) -> &crate::lane::chrome::ChromeDriverSource {
        &self.chromedriver
    }

    /// Launch a web build into a `width` by `height` CSS-pixel viewport at a device pixel ratio of
    /// one; 800 by 600, the scenarios' window, when not named. Only a web build has a viewport.
    #[cfg(feature = "chrome")]
    pub fn viewport(mut self, width: u32, height: u32) -> Self {
        self.viewport = (width, height);
        self
    }

    /// Take a web build's ChromeDriver from `source`. The default,
    /// [`ChromeDriverSource::Installed`](crate::lane::chrome::ChromeDriverSource::Installed),
    /// reaches no network; only [`ChromeDriverSource::FetchAllowed`](crate::lane::chrome::ChromeDriverSource::FetchAllowed)
    /// downloads one.
    #[cfg(feature = "chrome")]
    pub fn chromedriver(mut self, source: crate::lane::chrome::ChromeDriverSource) -> Self {
        self.chromedriver = source;
        self
    }
}

impl fmt::Debug for Launch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let target = match &self.target {
            Target::Artifact(artifact) => format!("{artifact:?}"),
            Target::CargoExample {
                example,
                package,
                build_wait,
            } => {
                format!("cargo example {example} of {package:?}, built within {build_wait:?}")
            }
            #[cfg(feature = "headless")]
            Target::Headless(headless) => format!("headless {}", headless.name),
        };
        f.debug_struct("Launch")
            .field("target", &target)
            .field("args", &self.args)
            .field("connect_wait", &self.connect_wait)
            .finish_non_exhaustive()
    }
}

/// A started app: its process, and where its agent listens.
pub(crate) struct Launched {
    pub(crate) process: AppProcess,
    pub(crate) endpoint: String,
    pub(crate) token: String,
}

/// A process the session owns: killed when the session ends while it still runs. On Windows it
/// runs in a kill-on-close job, so whatever it started ends with it, and so does the app when the
/// driver's process ends without dropping the session. On Unix it leads a process group, which
/// ends with it.
pub(crate) struct AppProcess {
    child: Child,
    #[cfg(windows)]
    _job: crate::lane::windows::job::KillOnCloseJob,
    /// The thread it was started from, whose end kills it: dropped after the process ended.
    #[cfg(target_os = "linux")]
    _starter: linux::Starter,
    /// Where its agent listens: the private directory its socket lives in (Unix), removed with the
    /// session, after the process ended; none for a process that serves no agent (ChromeDriver).
    _place: Option<EndpointPlace>,
}

impl AppProcess {
    /// Start `command` as a process the session owns (see [`AppProcess`]), keeping `place` until
    /// it ended.
    pub(crate) fn spawn(command: Command, place: Option<EndpointPlace>) -> Result<Self> {
        // Linux's starter takes the command whole; the other hosts configure it in place.
        #[cfg(not(target_os = "linux"))]
        let mut command = command;
        let program = command.get_program().to_owned();
        let started = |error: io::Error| {
            Error::Io(io::Error::new(
                error.kind(),
                format!("could not start {}: {error}", Path::new(&program).display()),
            ))
        };
        // The job comes first, and the app joins it before its first instruction: nothing it
        // starts escapes the job.
        #[cfg(windows)]
        let job = crate::lane::windows::job::KillOnCloseJob::try_new()?;
        #[cfg(windows)]
        let child = job
            .spawn_suspended(&mut command)
            .map_err(|error| match error {
                Error::Io(error) => started(error),
                other => other,
            })?
            .resume()?;
        // On Unix the app leads a process group of its own, which the session ends whole
        // (`AppProcess::end`); on Linux it also dies with the session's starter thread.
        #[cfg(target_os = "linux")]
        let (child, starter) = linux::spawn(command).map_err(started)?;
        #[cfg(all(unix, not(target_os = "linux")))]
        std::os::unix::process::CommandExt::process_group(&mut command, 0);
        #[cfg(not(any(windows, target_os = "linux")))]
        let child = command.spawn().map_err(started)?;
        Ok(Self {
            child,
            #[cfg(windows)]
            _job: job,
            #[cfg(target_os = "linux")]
            _starter: starter,
            _place: place,
        })
    }

    /// The process's standard output, when it was piped and not taken yet.
    #[cfg(feature = "chrome")]
    pub(crate) fn take_stdout(&mut self) -> Option<std::process::ChildStdout> {
        self.child.stdout.take()
    }

    /// The process id.
    pub(crate) fn id(&self) -> u32 {
        self.child.id()
    }

    /// How the process is. On Linux it is left unreaped until [`Self::end`], so its id names its
    /// group until the group is killed.
    fn state(&mut self) -> ProcessState {
        #[cfg(target_os = "linux")]
        {
            linux::state(&self.child)
        }
        #[cfg(not(target_os = "linux"))]
        match self.child.try_wait() {
            Ok(Some(status)) => ProcessState::Ended(status.code()),
            Ok(None) => ProcessState::Running,
            Err(_) => ProcessState::Ended(None),
        }
    }

    /// Whether the process still runs.
    pub(crate) fn is_running(&mut self) -> bool {
        self.state() == ProcessState::Running
    }

    /// The exit code, waiting a little for a process whose connection just broke to finish
    /// exiting; `None` while it runs, or when it ended without one (a signal).
    pub(crate) fn exit_code(&mut self) -> Option<i32> {
        let deadline = Instant::now() + EXIT_WAIT;
        loop {
            match self.state() {
                ProcessState::Ended(code) => return code,
                ProcessState::Running if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(10));
                }
                ProcessState::Running => return None,
            }
        }
    }

    /// End the process if it still runs, and reap it, with the process group it leads on Unix.
    /// On Linux the group ends whether or not the app itself still runs, while `waitid` answers
    /// for the unreaped app (`linux::kill_group`). On other Unix hosts it ends while the leader
    /// runs unreaped, when the group's id is still its own, so the signal reaches nothing else; a
    /// leader that already exited leaves its group to [`EXIT_ON_DISCONNECT_ENV`].
    pub(crate) fn end(&mut self) {
        // Before the app is reaped, while its id still names its group.
        #[cfg(target_os = "linux")]
        linux::kill_group(&self.child);
        if self.state() == ProcessState::Running {
            #[cfg(all(unix, not(target_os = "linux")))]
            {
                let group = rustix::process::Pid::from_child(&self.child);
                let _ = rustix::process::kill_process_group(group, rustix::process::Signal::KILL);
            }
            let _ = self.child.kill();
        }
        let _ = self.child.wait();
    }
}

/// How a launched process is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ProcessState {
    /// It runs.
    Running,
    /// It ended, with its exit code, or none when a signal ended it.
    Ended(Option<i32>),
}

impl Drop for AppProcess {
    fn drop(&mut self) {
        self.end();
    }
}

/// Where a launched app binds its endpoint: a fresh pipe name on Windows, a socket in a private
/// directory elsewhere.
pub(crate) struct EndpointPlace {
    pub(crate) address: String,
    #[cfg(unix)]
    _dir: tempfile::TempDir,
}

impl EndpointPlace {
    #[cfg(unix)]
    pub(crate) fn new() -> Result<Self> {
        use std::os::unix::fs::PermissionsExt as _;
        // The app refuses a socket whose directory another user can enter.
        let dir = tempfile::Builder::new()
            .prefix("flui-driver-")
            .permissions(std::fs::Permissions::from_mode(0o700))
            .tempdir()?;
        let address = dir
            .path()
            .join("agent.sock")
            .into_os_string()
            .into_string()
            .map_err(|_| {
                Error::invalid_argument("the temporary directory's path is not UTF-8; set TMPDIR")
            })?;
        Ok(Self { address, _dir: dir })
    }

    #[cfg(windows)]
    pub(crate) fn new() -> Result<Self> {
        Ok(Self {
            address: format!("flui-driver-{}-{}", std::process::id(), random_hex(8)?),
        })
    }

    #[cfg(not(any(unix, windows)))]
    pub(crate) fn new() -> Result<Self> {
        Err(Error::not_supported(
            "local_socket",
            "this host has no local sockets to launch an app with",
        ))
    }
}

/// A fresh launch token: twice the shortest an app takes, as hex.
pub(crate) fn launch_token() -> Result<String> {
    random_hex(MIN_TOKEN_LEN)
}

/// `bytes` random bytes from the OS, as lowercase hex.
pub(crate) fn random_hex(bytes: usize) -> Result<String> {
    let mut buffer = vec![0_u8; bytes];
    getrandom::fill(&mut buffer).map_err(|error| {
        Error::Io(io::Error::other(format!(
            "the OS random source failed: {error}"
        )))
    })?;
    Ok(buffer
        .iter()
        .fold(String::with_capacity(bytes * 2), |mut hex, byte| {
            use std::fmt::Write as _;
            write!(hex, "{byte:02x}").expect("BUG: writing to a String cannot fail");
            hex
        }))
}

/// Builds `example` with cargo within `wait` and answers the executable it built. A build still
/// running at `wait` (one queued behind another cargo's lock on the package cache or the build
/// directory among them) is ended and answers [`Error::Timeout`] awaiting the host.
fn build_example(example: &str, package: Option<&str>, wait: Duration) -> Result<PathBuf> {
    use crate::lane::tool::{self, Failure};

    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let mut command = Command::new(cargo);
    command.args([
        "build",
        "--example",
        example,
        "--message-format=json-render-diagnostics",
    ]);
    if let Some(package) = package {
        command.args(["--package", package]);
    }
    let what = format!("`cargo build --example {example}`");
    let finished =
        tool::run(command, MAX_BUILD_MESSAGES, wait, "cargo").map_err(|failure| match failure {
            Failure::Start(error) | Failure::Io(error) => Error::Io(error),
            Failure::Timeout => Error::Timeout {
                awaited: crate::Awaited::Host,
                effect: None,
                message: format!(
                    "{what} did not finish within {} s and was ended",
                    wait.as_secs()
                ),
                retry: flui_protocol::error::Retry::Soon,
            },
            Failure::OverLimit => Error::Io(io::Error::other(format!(
                "{what} printed more than {MAX_BUILD_MESSAGES} bytes of messages and was ended"
            ))),
            Failure::OutputLeftOpen => Error::Io(io::Error::other(format!(
                "{what} ended and left its output open"
            ))),
        })?;
    if finished.exit != Some(0) {
        return Err(Error::Io(io::Error::other(format!(
            "{what} failed (exit {:?}): {}",
            finished.exit,
            finished.stderr.trim()
        ))));
    }
    String::from_utf8_lossy(&finished.stdout)
        .lines()
        .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
        .filter(|message| {
            message["reason"] == "compiler-artifact" && message["target"]["name"] == example
        })
        .find_map(|message| message["executable"].as_str().map(PathBuf::from))
        .ok_or_else(|| {
            Error::Io(io::Error::other(format!(
                "`cargo build --example {example}` built no executable"
            )))
        })
}

/// A view hosted in process ([`Launch::headless`]).
#[cfg(feature = "headless")]
pub(crate) struct HeadlessLaunch {
    pub(crate) name: String,
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) insets: flui_platform::WindowInsets,
    pub(crate) reply_timeout: Duration,
    /// How far each frame moves the app's virtual clock.
    pub(crate) frame: Duration,
    pub(crate) attach: HeadlessAttach,
}

/// Attaches the launch's root view to the host on the app's thread.
#[cfg(feature = "headless")]
pub(crate) type HeadlessAttach =
    Box<dyn FnOnce(&flui_testing::host::HeadlessHost) -> std::result::Result<(), String> + Send>;

#[cfg(feature = "headless")]
impl Launch {
    /// Host the view `root` makes in process, in an 800 by 600 window, on a virtual clock
    /// (ADR-0238 §8). `root` runs on the app's own thread, the view never crossing to the
    /// driver's.
    pub fn headless<V, F>(root: F) -> Self
    where
        F: FnOnce() -> V + Send + 'static,
        V: flui_view::View + Clone + 'static,
    {
        Self {
            target: Target::Headless(Box::new(HeadlessLaunch {
                name: "headless".to_owned(),
                width: 800,
                height: 600,
                insets: flui_platform::WindowInsets::ZERO,
                reply_timeout: Duration::from_secs(5),
                frame: crate::connection::in_process::FRAME,
                attach: Box::new(move |host| {
                    host.attach(&root())
                        .map_err(|error| format!("the root did not attach: {error}"))
                }),
            })),
            ..Self::artifact(Artifact::Executable(PathBuf::new()))
        }
    }

    /// The name the app introduces itself with.
    pub fn name(mut self, name: impl Into<String>) -> Self {
        if let Target::Headless(headless) = &mut self.target {
            headless.name = name.into();
        }
        self
    }

    /// Open the headless window at `width` by `height` logical pixels.
    pub fn window_size(mut self, width: u32, height: u32) -> Self {
        if let Target::Headless(headless) = &mut self.target {
            headless.width = width;
            headless.height = height;
        }
        self
    }

    /// Open the headless window with `insets` covering it (a safe area, a keyboard), as a native
    /// host reports them: they reach the window's `MediaQuery` as they do on a device. None when
    /// not named.
    ///
    /// # Errors
    ///
    /// [`Error::InvalidArgument`] for a launch of anything but a headless view, whose window's
    /// insets are its OS's, not the driver's to set.
    pub fn window_insets(mut self, insets: flui_platform::WindowInsets) -> Result<Self> {
        let Target::Headless(headless) = &mut self.target else {
            return Err(Error::invalid_argument(
                "only a headless window takes its insets from the launch; a native window's come \
                 from its OS",
            ));
        };
        headless.insets = insets;
        Ok(self)
    }

    /// How long the headless app's agent waits for its window's answer, in virtual time, before
    /// it answers `timeout`: an acting request then stays queued and runs at the window's next
    /// drain. 5 s when not named.
    pub fn reply_timeout(mut self, timeout: Duration) -> Self {
        if let Target::Headless(headless) = &mut self.target {
            headless.reply_timeout = timeout;
        }
        self
    }

    /// How far each frame of the headless app moves its virtual clock: 16 ms, a window at 60 Hz,
    /// when not named. A longer frame stands for a window that presents more slowly, which plays
    /// input a tick a frame past the 60 Hz bound its agent answers within. A zero period is
    /// refused, since no frame would move the clock.
    ///
    /// # Errors
    ///
    /// [`Error::InvalidArgument`] for a zero period or a launch that is not headless.
    pub fn frame_period(mut self, period: Duration) -> Result<Self> {
        let Target::Headless(headless) = &mut self.target else {
            return Err(Error::invalid_argument(
                "only a headless app's clock moves by the frames the driver asks for",
            ));
        };
        if period.is_zero() {
            return Err(Error::invalid_argument(
                "a frame moves the clock by more than nothing",
            ));
        }
        headless.frame = period;
        Ok(self)
    }
}
