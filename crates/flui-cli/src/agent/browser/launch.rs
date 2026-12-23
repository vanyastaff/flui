//! Starting a browser with its remote protocol on, in a profile of its own, and linking to it.
//!
//! A Chromium on Linux and macOS is given two pipes (`--remote-debugging-pipe`), which only this
//! process holds: a debugging port would let whoever finds it on the machine drive the browser.
//! The others are reached over a port of the loopback, a free one the browser picks
//! (`--remote-debugging-port=0`): Firefox has no pipes and takes one session, the link's, and on
//! Windows the pipes would have to be named by handles `std::process` does not tell. Such a browser
//! prints the WebSocket it listens on to its stderr, and Chromium also writes the port to
//! `DevToolsActivePort` in its profile, read as well in case its stderr is not a console's.
//!
//! The browser's stderr is drained to its end, so it never blocks on a full pipe.

use flui_foundation::sync::CrossThreadMutex;
use std::collections::VecDeque;
use std::io::{self, BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use super::bidi::Bidi;
use super::cdp::Cdp;
use super::socket::Socket;
use super::{BrowserLink, Dialect, LinkError};

/// How long the browser has to start: to say where it listens and answer the link's first
/// commands. A cold start in a fresh profile on a busy machine takes tens of seconds, and
/// Firefox answers `session.new` only once its first window is up.
const START_TIMEOUT: Duration = Duration::from_secs(60);

/// How long connecting to the browser's WebSocket may take.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

/// How long removing the profile is tried while the browser's helpers still write into it.
const PROFILE_REMOVAL: Duration = Duration::from_secs(5);

/// What Firefox reads from a fresh profile before it starts. Its remote agent applies its own
/// recommended preferences only once it runs, after the first window's startup work, so the
/// work a first start does in a new profile (the welcome and default-browser pages, the
/// update and telemetry checks, the captive-portal probe) is turned off before it, as a
/// WebDriver client's profile does. The agent logs at `Debug`, which a failed start reports.
const FIREFOX_PREFERENCES: &str = r#"user_pref("remote.log.level", "Debug");
user_pref("browser.shell.checkDefaultBrowser", false);
user_pref("browser.startup.homepage_override.mstone", "ignore");
user_pref("browser.startup.page", 0);
user_pref("browser.aboutwelcome.enabled", false);
user_pref("startup.homepage_welcome_url", "about:blank");
user_pref("startup.homepage_welcome_url.additional", "");
user_pref("datareporting.policy.dataSubmissionEnabled", false);
user_pref("toolkit.telemetry.reportingpolicy.firstRun", false);
user_pref("app.update.disabledForTesting", true);
user_pref("browser.sessionhistory.max_total_viewers", 0);
user_pref("app.normandy.enabled", false);
user_pref("network.captive-portal-service.enabled", false);
user_pref("browser.sessionstore.resume_from_crash", false);
user_pref("toolkit.startup.max_resumed_crashes", -1);
"#;

/// How long a browser that exited has for its stderr to be read to the end.
const STDERR_DRAIN: Duration = Duration::from_secs(1);

/// How many of the browser's last stderr lines a failed start reports.
const STDERR_TAIL: usize = 64;

/// The longest stderr line a failed start reports, in bytes; the rest of a longer one is cut.
const STDERR_LINE: usize = 512;

/// Why a browser could not be started and linked. A failure after the browser started carries
/// the browser's last lines of stderr, which say why it did not get further.
#[derive(Debug)]
pub(crate) enum LaunchError {
    /// The browser could not be started, or its profile not made.
    Start(std::io::Error),
    /// The browser exited, or never said where it listens.
    Silent { why: String, stderr: Vec<String> },
    /// The browser said where it listens but did not answer the link's `command` before the
    /// start's deadline.
    NotReady {
        command: &'static str,
        stderr: Vec<String>,
    },
    /// The browser answered, but is one the link cannot drive. Its stderr says nothing of
    /// that, so it is left out.
    Unsupported(String),
    /// The browser's protocol failed.
    Link {
        error: LinkError,
        stderr: Vec<String>,
    },
}

impl std::fmt::Display for LaunchError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let stderr = match self {
            Self::Start(error) => return write!(f, "could not start the browser: {error}"),
            Self::Unsupported(why) => {
                return write!(f, "the link cannot drive this browser: {why}");
            }
            Self::Silent { why, stderr } => {
                write!(f, "the browser opened no remote protocol: {why}")?;
                stderr
            }
            Self::NotReady { command, stderr } => {
                write!(
                    f,
                    "the browser did not answer `{command}` within {} s of starting",
                    START_TIMEOUT.as_secs()
                )?;
                stderr
            }
            Self::Link { error, stderr } => {
                error.fmt(f)?;
                stderr
            }
        };
        if stderr.is_empty() {
            return write!(f, "; it wrote nothing to stderr");
        }
        write!(f, "; its last lines of stderr:")?;
        for line in stderr {
            write!(f, "\n  {line}")?;
        }
        Ok(())
    }
}

impl LaunchError {
    /// A failure of the link while the browser starts: a command it did not answer in time
    /// ran out the start's deadline, and a browser the link cannot drive is named as one,
    /// without the stderr of a browser that is working.
    fn linking(failure: AttachError, stderr: Vec<String>) -> Self {
        match failure.error {
            LinkError::Timeout => Self::NotReady {
                command: failure.command,
                stderr,
            },
            LinkError::Unsupported(why) => Self::Unsupported(why),
            error => Self::Link { error, stderr },
        }
    }
}

/// A link that failed while the browser started, with the command it failed on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct AttachError {
    pub(super) command: &'static str,
    pub(super) error: LinkError,
}

impl AttachError {
    /// Names `command` as the one `error` came from.
    pub(super) fn at(command: &'static str) -> impl FnOnce(LinkError) -> Self {
        move |error| Self { command, error }
    }
}

/// The browser's last lines of stderr, kept by the thread that drains it.
#[derive(Clone, Default)]
struct StderrTail(Arc<CrossThreadMutex<VecDeque<String>>>);

impl StderrTail {
    /// Keeps `line`, which `cut` says was longer than what was read of it.
    fn push(&self, mut line: String, cut: bool) {
        if cut || line.len() > STDERR_LINE {
            let mut end = line.len().min(STDERR_LINE);
            while !line.is_char_boundary(end) {
                end -= 1;
            }
            line.truncate(end);
            line.push('…');
        }
        // A reader that panicked holding the lock left whole lines; they are still read.
        let mut lines = self.0.lock();
        if lines.len() == STDERR_TAIL {
            lines.pop_front();
        }
        lines.push_back(line);
    }

    fn lines(&self) -> Vec<String> {
        let lines = self.0.lock();
        lines.iter().cloned().collect()
    }
}

/// Reads one line of `reader` into `line`, keeping at most its first `limit` bytes and
/// consuming the rest, so a browser that writes a long line without a break costs no more than
/// `limit`. `None` at the end of the stream, else whether the line was longer than `limit`.
fn read_line_within(
    reader: &mut impl BufRead,
    line: &mut Vec<u8>,
    limit: usize,
) -> io::Result<Option<bool>> {
    line.clear();
    let mut read_any = false;
    let mut cut = false;
    loop {
        let available = match reader.fill_buf() {
            Ok(available) => available,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        };
        if available.is_empty() {
            return Ok(read_any.then_some(cut));
        }
        read_any = true;
        let (text, used, ended) = match available.iter().position(|&byte| byte == b'\n') {
            Some(at) => (&available[..at], at + 1, true),
            None => (available, available.len(), false),
        };
        let room = limit - line.len();
        cut |= text.len() > room;
        line.extend_from_slice(&text[..text.len().min(room)]);
        reader.consume(used);
        if ended {
            return Ok(Some(cut));
        }
    }
}

impl std::error::Error for LaunchError {}

/// A browser this command started, in a profile of its own that goes with it. Dropping it
/// ends the browser.
pub(crate) struct LaunchedBrowser {
    child: Child,
    profile: tempfile::TempDir,
}

impl LaunchedBrowser {
    /// Starts the browser at `executable`, which speaks `dialect`, on a blank tab (without a
    /// window when `headless`), and links to a tab: that one in a Chromium, a tab Firefox
    /// opens for the link in its place (`Bidi::attach` says why).
    pub(crate) fn start(
        executable: &Path,
        dialect: Dialect,
        headless: bool,
    ) -> Result<(Self, Box<dyn BrowserLink>), LaunchError> {
        let profile = tempfile::Builder::new()
            .prefix("flui-browser-")
            .tempdir()
            .map_err(LaunchError::Start)?;
        if dialect == Dialect::Bidi {
            std::fs::write(profile.path().join("user.js"), FIREFOX_PREFERENCES)
                .map_err(LaunchError::Start)?;
        }
        let reach = Reach::of(dialect);
        // The shell a piped browser starts through would name a missing one only on its stderr.
        std::fs::metadata(executable).map_err(LaunchError::Start)?;
        let child = command(
            executable,
            reach,
            &arguments(dialect, reach, profile.path(), headless),
        )
        .spawn()
        .map_err(LaunchError::Start)?;
        let ready_by = Instant::now() + START_TIMEOUT;
        let mut browser = Self { child, profile };
        let stderr = browser.child.stderr.take();
        let (listening, said) = mpsc::channel::<String>();
        let tail = StderrTail::default();
        if let Some(stderr) = stderr {
            let tail = tail.clone();
            thread::Builder::new()
                .name("flui-browser-stderr".into())
                .spawn(move || {
                    // Read to the end, the link's or not, so the browser never blocks on a
                    // full pipe; a line that is not text is kept as far as it is.
                    let mut reader = BufReader::new(stderr);
                    let mut bytes = Vec::with_capacity(STDERR_LINE);
                    while let Ok(Some(cut)) = read_line_within(&mut reader, &mut bytes, STDERR_LINE)
                    {
                        let line = String::from_utf8_lossy(&bytes).trim_end().to_owned();
                        if let Some(url) = listening_url(dialect, &line) {
                            let _ = listening.send(url);
                        }
                        tail.push(line, cut);
                    }
                })
                .map_err(LaunchError::Start)?;
        }
        let socket = browser
            .socket(dialect, reach, &said, ready_by)
            .map_err(|failure| match failure {
                NotReached::Silent(why) => LaunchError::Silent {
                    why,
                    stderr: tail.lines(),
                },
                NotReached::Broken(error) => LaunchError::Link {
                    error,
                    stderr: tail.lines(),
                },
            })?;
        let link = attach(dialect, socket, ready_by).map_err(|failure| {
            // A browser that exits as it starts closes its pipes with nothing said on them.
            let exited = matches!(failure.error, LinkError::Gone(_))
                .then(|| browser.exit(&said, Instant::now() + STDERR_DRAIN))
                .flatten();
            match exited {
                Some(why) => LaunchError::Silent {
                    why,
                    stderr: tail.lines(),
                },
                None => LaunchError::linking(failure, tail.lines()),
            }
        })?;
        Ok((browser, link))
    }

    /// The profile the browser runs in, gone once the browser is dropped.
    #[cfg(test)]
    pub(crate) fn profile(&self) -> &Path {
        self.profile.path()
    }

    /// Whether the browser exited.
    #[cfg(test)]
    pub(crate) fn has_ended(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(Some(_)))
    }

    /// The browser's end of the link, reached as `reach` says.
    fn socket(
        &mut self,
        dialect: Dialect,
        reach: Reach,
        said: &mpsc::Receiver<String>,
        deadline: Instant,
    ) -> Result<Socket, NotReached> {
        match reach {
            #[cfg(unix)]
            Reach::Pipes => {
                let commands = self.child.stdin.take();
                let messages = self.child.stdout.take();
                let (commands, messages) = commands
                    .zip(messages)
                    .expect("BUG: a browser reached over its pipes is started with both");
                Socket::piped(commands, messages).map_err(NotReached::Broken)
            }
            Reach::Port => {
                let url = self
                    .wait_for_url(dialect, said, deadline)
                    .map_err(NotReached::Silent)?;
                Socket::connect(&url, CONNECT_TIMEOUT).map_err(NotReached::Broken)
            }
        }
    }

    /// How the browser exited, waiting no later than `deadline` for it to: `None` while it runs.
    fn exit(&mut self, said: &mpsc::Receiver<String>, deadline: Instant) -> Option<String> {
        let status = loop {
            if let Ok(Some(status)) = self.child.try_wait() {
                break status;
            }
            if Instant::now() >= deadline {
                return None;
            }
            thread::sleep(Duration::from_millis(10));
        };
        // What it wrote before it went is still being read: its reader ends when the pipe closes,
        // which a helper of the browser may hold open a while longer.
        let drained_by = Instant::now() + STDERR_DRAIN;
        while let Err(mpsc::RecvTimeoutError::Timeout) | Ok(_) =
            said.recv_timeout(drained_by.saturating_duration_since(Instant::now()))
        {
            if Instant::now() >= drained_by {
                break;
            }
        }
        Some(format!("it exited ({status})"))
    }

    /// The WebSocket the browser says it listens on.
    fn wait_for_url(
        &mut self,
        dialect: Dialect,
        said: &mpsc::Receiver<String>,
        deadline: Instant,
    ) -> Result<String, String> {
        loop {
            match said.recv_timeout(Duration::from_millis(50)) {
                Ok(url) => return Ok(url),
                Err(mpsc::RecvTimeoutError::Timeout | mpsc::RecvTimeoutError::Disconnected) => {}
            }
            if dialect == Dialect::Cdp
                && let Some(url) = active_port(self.profile.path())
            {
                return Ok(url);
            }
            if let Some(why) = self.exit(said, Instant::now()) {
                return Err(why);
            }
            if Instant::now() >= deadline {
                return Err(format!(
                    "it named no WebSocket within {} s",
                    START_TIMEOUT.as_secs()
                ));
            }
        }
    }
}

impl Drop for LaunchedBrowser {
    fn drop(&mut self) {
        // Ended before its profile goes, which a running browser holds.
        let _ = self.child.kill();
        let _ = self.child.wait();
        // The browser's helper processes outlive it for a moment and write into the profile
        // as they go, which fails a removal that races them: it is tried again until they
        // are gone.
        let deadline = Instant::now() + PROFILE_REMOVAL;
        loop {
            match std::fs::remove_dir_all(self.profile.path()) {
                Ok(()) => break,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => break,
                Err(_) if Instant::now() >= deadline => break,
                Err(_) => thread::sleep(Duration::from_millis(50)),
            }
        }
    }
}

/// How a browser this command starts is reached.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Reach {
    /// Over two pipes it is started with, which nothing but this process holds.
    #[cfg(unix)]
    Pipes,
    /// Over a port of the loopback it picks, at the WebSocket it names.
    Port,
}

impl Reach {
    /// The way to a browser that speaks `dialect`: its pipes, where it can be given any.
    const fn of(dialect: Dialect) -> Self {
        match dialect {
            #[cfg(unix)]
            Dialect::Cdp => Self::Pipes,
            #[cfg(not(unix))]
            Dialect::Cdp => Self::Port,
            Dialect::Bidi => Self::Port,
        }
    }
}

/// Why a browser that started was not reached.
enum NotReached {
    /// It exited, or named no WebSocket in time.
    Silent(String),
    /// Its end of the link broke.
    Broken(LinkError),
}

/// What the shell runs to start a browser on its pipes: a browser reads its commands from
/// descriptor 3 and writes its messages to descriptor 4, which `std::process` hands no child, so
/// the shell moves the stdin and stdout it was given there and becomes the browser.
#[cfg(unix)]
const ONTO_PIPES: &str = r#"exec "$0" "$@" 3<&0 4>&1 </dev/null >/dev/null"#;

/// The command that starts `executable` with `arguments`, its stdio as `reach` has it.
fn command(executable: &Path, reach: Reach, arguments: &[String]) -> Command {
    let mut command = match reach {
        #[cfg(unix)]
        Reach::Pipes => {
            let mut command = Command::new("/bin/sh");
            command
                .args(["-c", ONTO_PIPES])
                .arg(executable)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped());
            command
        }
        Reach::Port => {
            let mut command = Command::new(executable);
            command.stdin(Stdio::null()).stdout(Stdio::null());
            command
        }
    };
    command.args(arguments).stderr(Stdio::piped());
    command
}

/// Links to the browser on `socket`, which speaks `dialect`. The browser is still starting, so
/// each of its answers may take until `ready_by`.
fn attach(
    dialect: Dialect,
    socket: Socket,
    ready_by: Instant,
) -> Result<Box<dyn BrowserLink>, AttachError> {
    Ok(match dialect {
        Dialect::Bidi => Box::new(Bidi::attach(socket, ready_by)?),
        Dialect::Cdp => Box::new(Cdp::attach(socket, ready_by)?),
    })
}

/// The browser's command line: its remote protocol as `reach` has it, a profile of its own
/// and no first-run pages, on a blank tab.
fn arguments(dialect: Dialect, reach: Reach, profile: &Path, headless: bool) -> Vec<String> {
    let mut arguments = vec![
        match reach {
            #[cfg(unix)]
            Reach::Pipes => "--remote-debugging-pipe",
            Reach::Port => "--remote-debugging-port=0",
        }
        .to_owned(),
    ];
    match dialect {
        Dialect::Cdp => {
            arguments.extend([
                format!("--user-data-dir={}", profile.display()),
                "--no-first-run".to_owned(),
                "--no-default-browser-check".to_owned(),
                "--disable-search-engine-choice-screen".to_owned(),
                // A machine with no GPU (a runner, a container) has no WebGPU, and Chrome refuses
                // WebGL there too unless its software rasterizer is asked for: the app would draw
                // nothing and publish no tree. It changes nothing where a GPU answers, and the
                // page it draws is the developer's own.
                "--enable-unsafe-swiftshader".to_owned(),
                // A document brought back from the cache keeps connections the relay ended with it.
                "--disable-back-forward-cache".to_owned(),
            ]);
            if headless {
                arguments.push("--headless=new".to_owned());
            }
            // Chromium refuses to start its sandbox as root (a container's user, often).
            #[cfg(target_os = "linux")]
            if rustix::process::geteuid().is_root() {
                arguments.push("--no-sandbox".to_owned());
            }
        }
        Dialect::Bidi => {
            arguments.extend([
                "--profile".to_owned(),
                profile.display().to_string(),
                "--no-remote".to_owned(),
                "--new-instance".to_owned(),
            ]);
            if headless {
                arguments.push("--headless".to_owned());
            }
        }
    }
    arguments.push("about:blank".to_owned());
    arguments
}

/// The WebSocket a line of the browser's stderr names.
fn listening_url(dialect: Dialect, line: &str) -> Option<String> {
    match dialect {
        Dialect::Cdp => line
            .trim()
            .strip_prefix("DevTools listening on ")
            .map(|url| url.trim().to_owned()),
        // Firefox names its host and port; its BiDi sessions are at `/session`.
        Dialect::Bidi => line
            .trim()
            .strip_prefix("WebDriver BiDi listening on ")
            .map(|url| format!("{}/session", url.trim().trim_end_matches('/'))),
    }
}

/// The WebSocket Chromium wrote to its profile's `DevToolsActivePort`: the port, then the
/// browser's path.
fn active_port(profile: &Path) -> Option<String> {
    let text = std::fs::read_to_string(profile.join("DevToolsActivePort")).ok()?;
    let mut lines = text.lines();
    let port = lines.next()?.trim().parse::<u16>().ok()?;
    let path = lines.next()?.trim();
    path.starts_with('/')
        .then(|| format!("ws://127.0.0.1:{port}{path}"))
}

/// The program a browser `flui devices` found is started as: on macOS the executable inside
/// its `.app` bundle, elsewhere the path itself.
pub(crate) fn executable(launch: &Path) -> std::io::Result<PathBuf> {
    if launch
        .extension()
        .is_some_and(|extension| extension == "app")
    {
        let output = crate::proc::output_with_timeout(
            Command::new("defaults")
                .arg("read")
                .arg(launch.join("Contents/Info"))
                .arg("CFBundleExecutable"),
            Duration::from_secs(5),
        )?;
        let name = String::from_utf8_lossy(&output.stdout).trim().to_owned();
        if name.is_empty() {
            return Err(std::io::Error::other(format!(
                "{} names no executable",
                launch.display()
            )));
        }
        return Ok(launch.join("Contents/MacOS").join(name));
    }
    Ok(launch.to_path_buf())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_browser_is_started_on_pipes_or_on_a_port_it_picks_and_names() {
        let profile = Path::new("/tmp/profile");
        let chromium = arguments(Dialect::Cdp, Reach::Port, profile, true);
        assert_eq!(chromium[0], "--remote-debugging-port=0");
        assert!(chromium.contains(&"--user-data-dir=/tmp/profile".to_owned()));
        assert!(chromium.contains(&"--headless=new".to_owned()));
        assert!(
            chromium.contains(&"--enable-unsafe-swiftshader".to_owned()),
            "an app draws where the machine has no GPU"
        );
        #[cfg(unix)]
        {
            assert_eq!(Reach::of(Dialect::Cdp), Reach::Pipes);
            let piped = arguments(Dialect::Cdp, Reach::Pipes, profile, true);
            assert_eq!(piped[0], "--remote-debugging-pipe");
            assert!(
                !piped.iter().any(|argument| argument.contains("port")),
                "a piped browser opens no port: {piped:?}"
            );
            assert_eq!(piped[1..], chromium[1..]);
        }
        assert_eq!(Reach::of(Dialect::Bidi), Reach::Port);
        let firefox = arguments(Dialect::Bidi, Reach::Port, profile, false);
        assert!(
            firefox
                .windows(2)
                .any(|pair| pair == ["--profile", "/tmp/profile"])
        );
        assert!(!firefox.contains(&"--headless".to_owned()));
        assert_eq!(firefox.last().map(String::as_str), Some("about:blank"));

        assert_eq!(
            listening_url(
                Dialect::Cdp,
                "DevTools listening on ws://127.0.0.1:41234/devtools/browser/0a-1b\r"
            )
            .as_deref(),
            Some("ws://127.0.0.1:41234/devtools/browser/0a-1b")
        );
        assert_eq!(
            listening_url(
                Dialect::Bidi,
                "WebDriver BiDi listening on ws://127.0.0.1:9222"
            )
            .as_deref(),
            Some("ws://127.0.0.1:9222/session")
        );
        assert_eq!(
            listening_url(Dialect::Bidi, "DevTools listening on ws://x"),
            None
        );
    }

    /// A line far longer than the bound is read past without being held: what is kept of it
    /// stays within the bound, and the lines around it are read whole.
    #[test]
    fn a_long_stderr_line_is_read_past_within_its_bound() {
        let long = vec![b'x'; 4 << 20];
        let stream: Vec<u8> = [&b"first\n"[..], &long, b"\nlast"].concat();
        let mut reader = io::BufReader::with_capacity(8 << 10, &stream[..]);
        let mut line = Vec::with_capacity(STDERR_LINE);

        let mut read = Vec::new();
        while let Some(cut) =
            read_line_within(&mut reader, &mut line, STDERR_LINE).expect("a slice reads")
        {
            assert!(line.capacity() <= STDERR_LINE, "{}", line.capacity());
            read.push((String::from_utf8_lossy(&line).into_owned(), cut));
        }

        assert_eq!(
            read,
            [
                ("first".to_owned(), false),
                ("x".repeat(STDERR_LINE), true),
                ("last".to_owned(), false),
            ]
        );
    }

    /// A browser that exits before it names a socket is reported with what it wrote to stderr:
    /// its last lines, each cut to a bounded length.
    #[cfg(unix)]
    #[test]
    fn a_browser_that_does_not_start_is_reported_with_its_stderr() {
        use std::os::unix::fs::PermissionsExt as _;

        let bin = tempfile::tempdir().expect("a temporary directory");
        let browser = bin.path().join("browser");
        let long = "x".repeat(STDERR_LINE * 2);
        let lines = (0..STDERR_TAIL + 8)
            .map(|line| format!("line {line}"))
            .chain([long.clone(), "no profile here".to_owned()]);
        let script: String = std::iter::once("#!/bin/sh\n".to_owned())
            .chain(lines.map(|line| format!("echo '{line}' >&2\n")))
            .chain(["exit 3\n".to_owned()])
            .collect();
        std::fs::write(&browser, script).expect("the stand-in is written");
        std::fs::set_permissions(&browser, std::fs::Permissions::from_mode(0o755))
            .expect("the stand-in is executable");

        let failure = LaunchedBrowser::start(&browser, Dialect::Bidi, true)
            .map(drop)
            .expect_err("a browser that exits does not start");
        let LaunchError::Silent { why, stderr } = &failure else {
            panic!("an exited browser is silent, not {failure:?}");
        };
        assert!(why.contains("exited"), "{why}");
        assert_eq!(
            stderr.len(),
            STDERR_TAIL,
            "the last lines are kept, no more"
        );
        assert_eq!(
            stderr.first().map(String::as_str),
            Some("line 10"),
            "the earliest lines went first"
        );
        assert_eq!(
            stderr[STDERR_TAIL - 2],
            format!("{}…", &long[..STDERR_LINE]),
            "a long line is cut"
        );
        assert_eq!(
            stderr.last().map(String::as_str),
            Some("no profile here"),
            "what it wrote last, before it exited, is read"
        );
        let text = failure.to_string();
        assert!(
            text.contains("its last lines of stderr:\n  line 10\n"),
            "{text}"
        );
    }

    /// A Chromium is spoken to on the two descriptors `--remote-debugging-pipe` names, and one that
    /// exits as it starts is reported with its status and its stderr, as one on a port is.
    #[cfg(unix)]
    #[test]
    fn a_piped_browser_reads_descriptor_3_and_writes_descriptor_4() {
        use std::os::unix::fs::PermissionsExt as _;

        let bin = tempfile::tempdir().expect("a temporary directory");
        let browser = bin.path().join("browser");
        // It answers the link's first command with a tab, names on stderr the two it was asked
        // and what its own stdin and stdout are, and goes.
        std::fs::write(
            &browser,
            r#"#!/bin/sh
printf '{"id":1,"result":{"targetInfos":[{"type":"page","targetId":"tab"}]}}\000' >&4
for part in 1 2 3 4 5 6 7 8; do
    dd bs=4096 count=1 <&3 2>/dev/null >>"$0.asked"
    [ "$(tr -cd '\000' <"$0.asked" | wc -c)" -ge 2 ] && break
done
echo "asked: $(tr '\000' '\n' <"$0.asked")" >&2
echo "stdin: $(cat)" >&2
echo "lost"
exit 3
"#,
        )
        .expect("the stand-in is written");
        std::fs::set_permissions(&browser, std::fs::Permissions::from_mode(0o755))
            .expect("the stand-in is executable");

        let failure = LaunchedBrowser::start(&browser, Dialect::Cdp, true)
            .map(drop)
            .expect_err("a browser that exits does not start");
        let LaunchError::Silent { why, stderr } = &failure else {
            panic!("an exited browser is silent, not {failure:?}");
        };
        assert!(why.contains("exited"), "{why}");
        let stderr = stderr.join("\n");
        for asked in ["Target.getTargets", "Target.attachToTarget", "\"tab\""] {
            assert!(stderr.contains(asked), "{asked} came on 3: {stderr}");
        }
        assert!(
            stderr.contains("stdin: \n") || stderr.ends_with("stdin:"),
            "{stderr}"
        );

        let missing = LaunchedBrowser::start(&bin.path().join("none"), Dialect::Cdp, true)
            .map(drop)
            .expect_err("there is no such browser");
        assert!(matches!(missing, LaunchError::Start(_)), "{missing:?}");
    }

    #[test]
    fn chromium_names_its_socket_in_its_profile_too() {
        let profile = tempfile::tempdir().expect("a temporary directory");
        assert_eq!(active_port(profile.path()), None);
        std::fs::write(
            profile.path().join("DevToolsActivePort"),
            "41234\n/devtools/browser/0a-1b\n",
        )
        .expect("the port file is written");
        assert_eq!(
            active_port(profile.path()).as_deref(),
            Some("ws://127.0.0.1:41234/devtools/browser/0a-1b")
        );
    }

    #[test]
    fn the_profile_goes_with_the_browser_while_its_helpers_still_write_into_it() {
        let profile = tempfile::tempdir().expect("a temporary directory");
        let path = profile.path().to_path_buf();
        // The test's own binary stands in for the browser; a thread for its helpers, which
        // keep writing into the profile after it ended.
        let child = Command::new(std::env::current_exe().expect("the test's own binary"))
            .arg("--list")
            .stdout(Stdio::null())
            .spawn()
            .expect("the stand-in starts");
        let (writing, started) = mpsc::channel::<()>();
        let helpers = {
            let path = path.clone();
            thread::spawn(move || {
                let until = Instant::now() + Duration::from_millis(200);
                let mut written = 0_u32;
                while written < 64 || Instant::now() < until {
                    let _ = std::fs::write(path.join(written.to_string()), b"state");
                    written = written.wrapping_add(1);
                    if written == 64 {
                        let _ = writing.send(());
                    }
                }
            })
        };
        started.recv().expect("the helpers write into the profile");
        drop(LaunchedBrowser { child, profile });
        helpers.join().expect("the helpers end");
        assert!(!path.exists(), "the profile outlived its browser");
    }
}

#[cfg(test)]
mod linking {
    use std::net::TcpListener;

    use serde_json::{Value, json};
    use tungstenite::Message;

    use super::super::bidi::MIN_FIREFOX;
    use super::super::{COMMAND_TIMEOUT, LinkEvent};
    use super::*;

    /// How a browser of [`starting_browser`]'s answers.
    struct Answers {
        /// How long its first command waits for an answer; never answered when `None`.
        first_after: Option<Duration>,
        /// A close is never answered, instead of refused.
        close_hangs: bool,
        /// The `browserVersion` its `session.new` names.
        version: String,
    }

    impl Answers {
        fn after(first_after: Option<Duration>) -> Self {
            Self {
                first_after,
                close_hangs: false,
                version: format!("{MIN_FIREFOX}.0.1"),
            }
        }
    }

    /// A browser's WebSocket on the loopback that answers its first command `first_after` it
    /// came (never when `None`), as Firefox answers `session.new` once its window is up, and
    /// every later one at once. In BiDi it started with the tab `started`, opens `opened` when
    /// asked for a tab and refuses to close one; in the DevTools protocol its tab is `tab`. A
    /// BiDi navigation is followed by the events the link subscribed to of what Firefox sends:
    /// its start, a report from the document it leaves and the new one's commit. Returns its
    /// URL and the commands it answers, each sent before its answer.
    fn starting_browser(answers: Answers) -> (String, mpsc::Receiver<Value>) {
        let listener = TcpListener::bind("127.0.0.1:0").expect("a loopback port");
        let url = format!(
            "ws://{}/session",
            listener.local_addr().expect("the port's address")
        );
        let (answered, commands) = mpsc::channel();
        thread::spawn(move || {
            let Ok((stream, _)) = listener.accept() else {
                return;
            };
            let Ok(mut ws) = tungstenite::accept(stream) else {
                return;
            };
            let mut delay = answers.first_after;
            let mut subscribed = Vec::<Value>::new();
            // Ends once the link goes and its socket with it.
            while let Ok(message) = ws.read() {
                let Message::Text(text) = message else {
                    continue;
                };
                let Some(after) = delay else {
                    continue;
                };
                thread::sleep(after);
                delay = Some(Duration::ZERO);
                let command = serde_json::from_str::<Value>(&text).expect("a command is JSON");
                let method = command["method"].as_str().unwrap_or_default().to_owned();
                let result = match method.as_str() {
                    "browsingContext.getTree" => {
                        json!({ "contexts": [{ "context": "started" }] })
                    }
                    "browsingContext.create" => json!({ "context": "opened" }),
                    "Target.getTargets" => {
                        json!({ "targetInfos": [{ "type": "page", "targetId": "tab" }] })
                    }
                    "Target.attachToTarget" => json!({ "sessionId": "session" }),
                    "Page.getFrameTree" => json!({ "frameTree": { "frame": { "id": "top" } } }),
                    "session.new" => json!({
                        "capabilities": { "browserVersion": answers.version }
                    }),
                    _ => json!({}),
                };
                if method == "browsingContext.close" && answers.close_hangs {
                    continue;
                }
                let events = command["params"]["events"]
                    .as_array()
                    .cloned()
                    .unwrap_or_default();
                let refusal = match method.as_str() {
                    "browsingContext.close" => Some("the tab is still loading"),
                    _ => None,
                };
                let answer = match refusal {
                    Some(message) => json!({ "id": command["id"], "type": "error",
                                             "error": "invalid argument", "message": message }),
                    None => json!({ "id": command["id"], "type": "success", "result": result }),
                };
                if method == "session.subscribe" && refusal.is_none() {
                    subscribed.extend(events);
                }
                let _ = answered.send(command);
                if ws.send(Message::text(answer.to_string())).is_err() {
                    return;
                }
                if method != "browsingContext.navigate" {
                    continue;
                }
                for event in [
                    json!({ "method": "browsingContext.navigationStarted",
                            "params": { "context": "opened" } }),
                    json!({ "method": "script.message",
                            "params": { "channel": "flui-agent",
                                        "data": { "type": "string", "value": "left" } } }),
                    json!({ "method": "browsingContext.navigationCommitted",
                            "params": { "context": "opened" } }),
                ] {
                    if !subscribed.contains(&event["method"]) {
                        continue;
                    }
                    if ws.send(Message::text(event.to_string())).is_err() {
                        return;
                    }
                }
            }
        });
        (url, commands)
    }

    /// `command`'s `params` at `pointer` for each command named `method`, in order.
    fn sent(commands: &[Value], method: &str, pointer: &str) -> Vec<Value> {
        commands
            .iter()
            .filter(|command| command["method"] == method)
            .filter_map(|command| command["params"].pointer(pointer).cloned())
            .collect()
    }

    #[test]
    fn a_bidi_link_loads_the_page_in_a_tab_it_opened_and_closes_the_ones_the_browser_started_with()
    {
        let (url, commands) = starting_browser(Answers::after(Some(Duration::ZERO)));
        let socket = Socket::connect(&url, CONNECT_TIMEOUT).expect("the browser's socket");
        let mut link = Bidi::attach(socket, Instant::now() + COMMAND_TIMEOUT)
            .expect("a refused close leaves the link attached");
        link.open("() => {}", "http://127.0.0.1:1/")
            .expect("the page opens");
        let commands = commands.try_iter().collect::<Vec<Value>>();
        assert_eq!(
            sent(&commands, "browsingContext.navigate", "/context"),
            [json!("opened")],
            "the tab the browser started with may still load its command line's page"
        );
        assert_eq!(
            sent(&commands, "script.addPreloadScript", "/contexts"),
            [json!(["opened"])]
        );
        assert_eq!(
            sent(&commands, "browsingContext.close", "/context"),
            [json!("started")]
        );
        let position = |method: &str| {
            commands
                .iter()
                .position(|command| command["method"] == method)
                .expect("the command was sent")
        };
        assert!(
            position("browsingContext.close") < position("session.subscribe"),
            "the closed tab's events come before the link listens"
        );
    }

    #[test]
    fn a_bidi_navigation_is_reported_once_its_document_replaced_the_one_it_leaves() {
        let (url, _commands) = starting_browser(Answers::after(Some(Duration::ZERO)));
        let socket = Socket::connect(&url, CONNECT_TIMEOUT).expect("the browser's socket");
        let mut link =
            Bidi::attach(socket, Instant::now() + COMMAND_TIMEOUT).expect("the link attaches");
        link.open("() => {}", "http://127.0.0.1:1/")
            .expect("the page opens");
        let deadline = Instant::now() + COMMAND_TIMEOUT;
        let events = [link.next_event(deadline), link.next_event(deadline)];
        assert_eq!(
            events,
            [
                Ok(Some(LinkEvent::Report("left".to_owned()))),
                Ok(Some(LinkEvent::Navigated)),
            ],
            "a navigation is reported once its document replaced the one that still reports"
        );
    }

    #[test]
    fn a_close_the_browser_never_answers_is_named_as_the_step_the_start_hung_on() {
        let (url, _commands) = starting_browser(Answers {
            close_hangs: true,
            ..Answers::after(Some(Duration::ZERO))
        });
        let socket = Socket::connect(&url, CONNECT_TIMEOUT).expect("the browser's socket");
        let hung = Bidi::attach(socket, Instant::now() + Duration::from_millis(300))
            .map(drop)
            .expect_err("a start that ran out of time is no link");
        assert_eq!(
            (hung.command, hung.error),
            ("browsingContext.close", LinkError::Timeout)
        );
    }

    #[test]
    fn a_firefox_that_reports_no_commit_is_refused_naming_the_version_the_link_needs() {
        let before = MIN_FIREFOX - 1;
        for (version, refused) in [
            (format!("{before}.0.1"), true),
            ("128.12.0esr".to_owned(), true),
            (before.to_string(), true),
            (format!("{MIN_FIREFOX}.0"), false),
            (format!("{MIN_FIREFOX}.3.0esr"), false),
            (format!("{}.0a1", MIN_FIREFOX + 7), false),
        ] {
            let (url, _commands) = starting_browser(Answers {
                version: version.clone(),
                ..Answers::after(Some(Duration::ZERO))
            });
            let socket = Socket::connect(&url, CONNECT_TIMEOUT).expect("the browser's socket");
            let linked = Bidi::attach(socket, Instant::now() + COMMAND_TIMEOUT).map(drop);
            if !refused {
                assert_eq!(linked, Ok(()), "Firefox {version} reports the commit");
                continue;
            }
            let failure = linked.expect_err("a link that would miss every reload is no link");
            assert_eq!(failure.command, "session.new", "before anything is opened");
            assert!(
                matches!(&failure.error, LinkError::Unsupported(why)
                    if why.starts_with(&format!("Firefox {version} "))
                        && why.ends_with(&format!("needs Firefox {MIN_FIREFOX} or later"))),
                "{:?}",
                failure.error
            );
            // The browser's log says nothing of its version, and it refused nothing.
            let told = LaunchError::linking(failure, vec!["a line of its log".to_owned()]);
            assert!(
                matches!(told, LaunchError::Unsupported(_)) && !told.to_string().contains("log"),
                "{told}"
            );
        }
    }

    fn link(
        dialect: Dialect,
        first_after: Option<Duration>,
        ready_by: Instant,
    ) -> Result<(), AttachError> {
        let socket = Socket::connect(
            &starting_browser(Answers::after(first_after)).0,
            CONNECT_TIMEOUT,
        )
        .expect("the browser's socket is reached");
        attach(dialect, socket, ready_by).map(drop)
    }

    #[test]
    fn a_browser_still_starting_has_until_the_start_deadline_to_answer() {
        let late = COMMAND_TIMEOUT + Duration::from_millis(500);
        thread::scope(|scope| {
            for dialect in [Dialect::Bidi, Dialect::Cdp] {
                scope.spawn(move || {
                    // Slower than a command may take, within the start's deadline.
                    let linked = link(dialect, Some(late), Instant::now() + late * 2);
                    assert!(linked.is_ok(), "{dialect:?}: {linked:?}");

                    // Silent past the start's deadline, which ends the wait however long a
                    // command may take.
                    let start = Instant::now();
                    let silent = link(dialect, None, start + Duration::from_millis(300))
                        .expect_err("a silent browser is not linked");
                    assert!(
                        start.elapsed() < COMMAND_TIMEOUT / 2,
                        "{dialect:?} waited on"
                    );
                    let first = match dialect {
                        Dialect::Bidi => "session.new",
                        Dialect::Cdp => "Target.getTargets",
                    };
                    let said = vec!["still starting".to_owned()];
                    let failure = LaunchError::linking(silent.clone(), said.clone());
                    assert!(
                        matches!(
                            &failure,
                            LaunchError::NotReady { command, stderr }
                                if *command == first && *stderr == said
                        ),
                        "{dialect:?}: {silent:?}"
                    );
                    let text = failure.to_string();
                    assert!(
                        text.contains(&format!("`{first}`"))
                            && text.ends_with("\n  still starting"),
                        "{dialect:?}: {text}"
                    );
                });
            }
        });
    }
}
