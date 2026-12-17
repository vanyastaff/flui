//! An application on Linux runs on the native host of its session: the
//! native Wayland host under a Wayland compositor and the native X11 host on
//! an X server (ADR-0151 §11).
//!
//! Each case starts a display server of its own (a headless Weston, an Xvfb,
//! or the scripted Wayland compositor of `flui-native`'s testing kit) and runs
//! the application in a child process of this binary whose session names only
//! that server. The child opens its main window, quits once the window paints
//! its first frame (or, told so, after a span or once its input closes, with a
//! still or an animating window), and reports the host `current_platform`
//! started, which it reads from that function's own diagnostic. The case checks the child exited
//! cleanly on the expected host.
//!
//! A missing Weston or Xvfb skips the case, and fails it where
//! `FLUI_REQUIRE_WAYLAND` is set, as for the native Wayland suites.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use flui_app::{AppConfig, AppHandle, Application};
use flui_foundation::Leaf;
use flui_foundation::geometry::Size;
use flui_rendering::{
    BoxLayoutContext, PaintContext, parent_data::BoxParentData, traits::RenderBox,
};
use flui_view::prelude::*;

/// Set in the child's environment: the child case runs the application only
/// under it.
const CHILD: &str = "FLUI_NATIVE_LINUX_CHILD";

/// The child prints the host after this, on a line libtest may have begun
/// with the case's name.
const HOST_LINE: &str = "native-linux host: ";

/// The child's case, as the harness names it.
const CHILD_CASE: &str = "native_linux_child";

/// How long the child may take to start, paint and quit.
const CHILD_BUDGET: Duration = Duration::from_secs(90);

/// Set in the child's environment to a number of milliseconds: the child's
/// window animates without end, and the application asks to quit that long
/// after it is ready, from another thread.
const QUIT_AFTER: &str = "FLUI_NATIVE_LINUX_QUIT_AFTER_MS";

/// Set in the child's environment beside [`QUIT_AFTER`]: the child's window
/// shows a still color instead of an animation.
const STILL: &str = "FLUI_NATIVE_LINUX_STILL";

/// Every display server variable a session can name; the child's session
/// names only the server its case started.
const SESSION_VARIABLES: [&str; 4] = [
    "WAYLAND_DISPLAY",
    "WAYLAND_SOCKET",
    "DISPLAY",
    "FLUI_HEADLESS",
];

/// The application on a Wayland session runs on the native Wayland host.
pub(crate) fn an_app_runs_on_the_native_wayland_host() {
    let Some(compositor) = Weston::start() else {
        return;
    };
    let child = run_child(
        &[
            ("WAYLAND_DISPLAY", compositor.socket.as_str()),
            ("XDG_RUNTIME_DIR", path_text(compositor.runtime.path())),
        ],
        CHILD_BUDGET,
    );
    assert_host(&child, "Wayland");
}

/// An application whose window its compositor never draws (it answers no
/// frame callback, as for a minimized window or one on a hidden workspace)
/// still turns its owner thread. Its window animates, so the host asks it for
/// a frame once per callback grace, each a present on a swapchain whose last
/// frame was never shown; none of them waits for the compositor, so the quit
/// the application asks for four seconds after it is ready is carried out.
/// The child draws through Vulkan, whose `Fifo` present on Wayland waits for
/// that frame callback.
///
/// The window is drawn on the raster thread, where the Wayland host places
/// its executor (ADR-0305 §10), and presents one frame per frame callback:
/// every buffer the compositor is handed comes with a frame callback of its
/// own. The thread presents after the wake that queued the frame returned, so
/// until then no callback holds the window's next frame back; taken then,
/// that frame is presented right behind the first, with no callback, and the
/// compositor is handed two buffers for each one it would show.
pub(crate) fn an_app_whose_window_is_never_drawn_still_quits() {
    use flui_native::testing::wayland_compositor::{Offer, ScriptedCompositor};

    // The compositor offers `wl_shm` alone, which a software Vulkan driver
    // presents to and a hardware one may not: the child is pinned to Mesa's
    // lavapipe, and a machine without it fails here, naming it.
    let lavapipe = lavapipe();
    let compositor = ScriptedCompositor::start(Offer::default().withhold_frame_callbacks())
        .expect("the compositor starts");
    let child = run_child(
        &[
            ("WAYLAND_DISPLAY", path_text(compositor.socket())),
            (QUIT_AFTER, "4000"),
            ("WGPU_BACKEND", "vulkan"),
            ("VK_DRIVER_FILES", lavapipe),
            ("VK_ICD_FILENAMES", lavapipe),
        ],
        Duration::from_secs(45),
    );
    assert_host(&child, "Wayland");
    let heard = compositor.heard();
    assert!(
        heard.frames >= 3 && heard.withheld >= heard.frames,
        "the window drew frame after frame, none of them shown and each with its frame \
         callback: {heard:?}"
    );
}

/// The most times the idle application's threads may go to sleep and wake in
/// one second of [`an_idle_window_draws_no_frame_and_sleeps`]'s quiet span:
/// its owner thread and every worker blocked on nothing due. gui-bench's idle
/// preset measured Flutter 3.50 on GTK at 0.7 a second; a loop that polls on a 1 ms
/// timeout sleeps a thousand times.
const IDLE_WAKEUPS_PER_SECOND: u64 = 25;

/// The kernel's name for the engine's pipeline warm-up thread:
/// `flui-pipeline-warmup` cut to the 15 bytes a thread name keeps.
const WARMUP_THREAD: &str = "flui-pipeline-w";

/// How long the warm-up thread neither runs nor sleeps before the case counts
/// its work done: longer than one pipeline, each of which it spends CPU time
/// compiling.
const WARMUP_STILL: Duration = Duration::from_secs(1);

/// The longest the case waits for the warm-up thread to go still. Past it the
/// quiet span is measured anyway, and a warm-up that never ends fails it.
const WARMUP_BUDGET: Duration = Duration::from_secs(60);

/// Set in the child's environment: the application quits once its standard
/// input closes, which the child waits for in one blocking read.
const QUIT_AT_EOF: &str = "FLUI_NATIVE_LINUX_QUIT_AT_EOF";

/// An application whose still window the compositor maps, focuses, hovers,
/// suspends and shows again draws its first frame and no other, and once
/// nothing happens its threads sleep. A real compositor tells the surface its
/// output after the first commit, so the window is unseen until then; each
/// return of the window to the screen kept what the compositor showed, and a
/// frame drawn for it would be the same pixels. Fails when a window shown
/// again repaints its tree (a restored presentation re-dirtying its root), or
/// when the idle loop wakes on a timer.
///
/// The window's first frame starts the engine's warm-up of every pipeline its
/// format may draw with (ADR-0420 §2), seconds of compiling on lavapipe that
/// end on their own; the quiet span starts once the warm-up thread has gone
/// still, so it measures the application with nothing left to do.
pub(crate) fn an_idle_window_draws_no_frame_and_sleeps() {
    use flui_native::testing::wayland_compositor::{
        Configure, Offer, ScriptedCompositor, Step, ToplevelState,
    };

    let lavapipe = lavapipe();
    let compositor = ScriptedCompositor::start(Offer::default()).expect("the compositor starts");
    let mut child = spawn_child(&[
        ("WAYLAND_DISPLAY", path_text(compositor.socket())),
        (QUIT_AT_EOF, "1"),
        (STILL, "1"),
        ("WGPU_BACKEND", "vulkan"),
        ("VK_DRIVER_FILES", lavapipe),
        ("VK_ICD_FILENAMES", lavapipe),
    ]);
    let started = Instant::now();
    while compositor.heard().frames == 0 && started.elapsed() < Duration::from_secs(10) {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(
        compositor.heard().frames,
        1,
        "the window draws its first frame"
    );
    let activated = || Configure::default().state(ToplevelState::Activated);
    for step in [
        Step::Enter(0),
        Step::Configure(activated()),
        Step::KeyboardEnter,
        Step::PointerEnter { x: 10.0, y: 10.0 },
        Step::Configure(activated().state(ToplevelState::Suspended)),
        Step::Configure(activated()),
    ] {
        compositor.play(step);
        std::thread::sleep(Duration::from_millis(300));
    }
    std::thread::sleep(Duration::from_secs(1));
    let warmed_in = wait_until_still(child.id(), WARMUP_THREAD);
    let quiet = Duration::from_secs(2);
    let before = ThreadSwitches::of(child.id());
    std::thread::sleep(quiet);
    let woke = ThreadSwitches::of(child.id()).since(&before);
    let wakeups: u64 = woke.iter().map(|sleeps| sleeps.count).sum();
    let by_thread: Vec<String> = woke.iter().map(ThreadSleeps::to_string).collect();
    let heard = compositor.heard();
    // The child quits once its input closes.
    drop(child.stdin.take());
    let output = finish_child(child, CHILD_BUDGET);
    assert_host(&output, "Wayland");
    assert_eq!(
        (heard.frames, heard.frame_callbacks),
        (1, 1),
        "the still window drew its first frame and no other: {heard:?}"
    );
    assert!(
        wakeups <= IDLE_WAKEUPS_PER_SECOND * quiet.as_secs(),
        "the idle application woke {wakeups} times in {quiet:?}, by thread: {by_thread:?} \
         (the warm-up went still {warmed_in:?} after the steps, of {WARMUP_BUDGET:?})\n{}",
        describe(&output)
    );
}

/// Waits until every thread of process `pid` named `name` has neither run nor
/// slept for [`WARMUP_STILL`], bounded by [`WARMUP_BUDGET`], and answers how
/// long that took. A process with no such thread waits the still span alone.
fn wait_until_still(pid: u32, name: &str) -> Duration {
    let started = Instant::now();
    let mut last = ThreadSwitches::of(pid).activity_of(name);
    let mut since = Instant::now();
    while since.elapsed() < WARMUP_STILL && started.elapsed() < WARMUP_BUDGET {
        std::thread::sleep(Duration::from_millis(100));
        let now = ThreadSwitches::of(pid).activity_of(name);
        if now != last {
            last = now;
            since = Instant::now();
        }
    }
    started.elapsed()
}

/// The threads of a process by thread id, each with how many times it gave up
/// the CPU of its own accord: went to sleep, each to be woken later.
struct ThreadSwitches(BTreeMap<u32, ThreadSleeps>);

/// One thread's sleeps, under its name, and the kernel function it sleeps in
/// (`wchan`): `futex_wait_queue`, `do_poll`, `ep_poll`, `hrtimer_nanosleep`.
struct ThreadSleeps {
    name: String,
    count: u64,
    sleeps_in: String,
    /// The CPU time the thread has used, in clock ticks (`utime` and `stime`).
    cpu_ticks: u64,
}

impl std::fmt::Display for ThreadSleeps {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} {} in {}", self.name, self.count, self.sleeps_in)
    }
}

impl ThreadSwitches {
    fn of(pid: u32) -> Self {
        let tasks = std::fs::read_dir(format!("/proc/{pid}/task")).expect("the child's threads");
        Self(
            tasks
                .filter_map(|task| {
                    let path = task.ok()?.path();
                    let id = path.file_name()?.to_str()?.parse::<u32>().ok()?;
                    let read = |file: &str| std::fs::read_to_string(path.join(file)).ok();
                    let count = read("status")?.lines().find_map(|line| {
                        line.strip_prefix("voluntary_ctxt_switches:")
                            .and_then(|count| count.trim().parse::<u64>().ok())
                    })?;
                    // `stat` names the thread in parentheses, and its fields
                    // after them start at the third: `utime` is the 14th and
                    // `stime` the 15th.
                    let stat = read("stat")?;
                    let fields: Vec<&str> = stat.rsplit_once(')')?.1.split_whitespace().collect();
                    let ticks = |field: usize| fields.get(field - 3)?.parse::<u64>().ok();
                    let sleeps = ThreadSleeps {
                        name: read("comm")?.trim_end().to_owned(),
                        count,
                        sleeps_in: read("wchan").unwrap_or_default(),
                        cpu_ticks: ticks(14)?.saturating_add(ticks(15)?),
                    };
                    Some((id, sleeps))
                })
                .collect(),
        )
    }

    /// The sleeps and CPU time of each thread named `name`, by thread id:
    /// equal for two readings when none of those threads ran or slept
    /// between them.
    fn activity_of(&self, name: &str) -> Vec<(u32, u64, u64)> {
        self.0
            .iter()
            .filter(|(_, sleeps)| sleeps.name == name)
            .map(|(id, sleeps)| (*id, sleeps.count, sleeps.cpu_ticks))
            .collect()
    }

    /// The threads that slept since `before`, each with how many times; a
    /// thread started since then counts every sleep it took.
    fn since(self, before: &Self) -> Vec<ThreadSleeps> {
        self.0
            .into_iter()
            .filter_map(|(id, mut sleeps)| {
                let earlier = before.0.get(&id).map_or(0, |earlier| earlier.count);
                sleeps.count = sleeps.count.saturating_sub(earlier);
                (sleeps.count > 0).then_some(sleeps)
            })
            .collect()
    }
}

/// The ICD of Mesa's lavapipe Vulkan driver, which presents to `wl_shm`, the
/// one buffer kind the scripted compositor offers; a machine without it fails
/// here, naming it.
fn lavapipe() -> &'static str {
    [
        "/usr/share/vulkan/icd.d/lvp_icd.json",
        "/usr/share/vulkan/icd.d/lvp_icd.x86_64.json",
    ]
    .into_iter()
    .find(|path| Path::new(path).exists())
    .expect(
        "this case draws through Mesa's lavapipe Vulkan driver (mesa-vulkan-drivers), \
         which is not installed",
    )
}

/// The application on an X11 session runs on the native X11 host.
pub(crate) fn an_app_runs_on_the_native_x11_host() {
    let Some(server) = Xvfb::start() else {
        return;
    };
    let child = run_child(&[("DISPLAY", server.display.as_str())], CHILD_BUDGET);
    assert_host(&child, "X11");
}

/// The child's side: run the application with a window that quits once it
/// paints, or with an animating one that quits after [`QUIT_AFTER`], and
/// print the host `current_platform` started. It does nothing unless
/// [`CHILD`] is set.
pub(crate) fn child() {
    if std::env::var_os(CHILD).is_none() {
        return;
    }
    let quit_after = std::env::var(QUIT_AFTER)
        .ok()
        .and_then(|millis| millis.parse::<u64>().ok())
        .map(Duration::from_millis);
    let quits_at_eof = std::env::var_os(QUIT_AT_EOF).is_some();
    let (result, log) = flui_testing::log_capture::capture(|| {
        let application = Application::new()
            .config(AppConfig::new().title("native linux"))
            .on_ready(move |handle, _| {
                drop(
                    handle
                        .request_show_main_window()
                        .expect("the ready application shows its main window"),
                );
                if let Some(delay) = quit_after {
                    let handle = handle.clone();
                    std::thread::spawn(move || {
                        std::thread::sleep(delay);
                        handle
                            .request_quit()
                            .expect("the application accepts the quit while it runs");
                    });
                }
                if quits_at_eof {
                    let handle = handle.clone();
                    std::thread::spawn(move || {
                        // One read that returns at the end of the input, or
                        // fails once the parent has gone: the quit is due
                        // either way.
                        let _ = std::io::copy(&mut std::io::stdin().lock(), &mut std::io::sink());
                        handle
                            .request_quit()
                            .expect("the application accepts the quit while it runs");
                    });
                }
            });
        if std::env::var_os(STILL).is_some() {
            application.run_resident(|_: &AppHandle| {
                flui_widgets::ColoredBox::new(flui_painting::styling::Color::rgb(200, 40, 40))
            })
        } else if quit_after.is_some() {
            application.run_resident(|_: &AppHandle| flui_widgets::ActivityIndicator::new())
        } else {
            application.run_resident(|handle: &AppHandle| QuitOnPaint {
                handle: handle.clone(),
                asked: Arc::new(AtomicBool::new(false)),
            })
        }
    });
    result.expect("the application runs, paints and quits");
    let host = log
        .records()
        .iter()
        .find_map(|record| record.field("host"))
        .unwrap_or_else(|| panic!("current_platform reported no host:\n{log}"));
    println!("{HOST_LINE}{host}");
}

/// Run this binary's [`CHILD_CASE`] in a session that names only
/// `session`, bounded by `budget`.
fn run_child(session: &[(&str, &str)], budget: Duration) -> Output {
    finish_child(spawn_child(session), budget)
}

/// Start this binary's [`CHILD_CASE`] in a session that names only `session`.
fn spawn_child(session: &[(&str, &str)]) -> Child {
    let mut command = Command::new(std::env::current_exe().expect("the test binary's path"));
    command
        .args([CHILD_CASE, "--exact", "--nocapture", "--test-threads=1"])
        .env(CHILD, "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for variable in SESSION_VARIABLES {
        command.env_remove(variable);
    }
    command.envs(session.iter().copied());
    command.spawn().expect("the test binary runs again")
}

/// Wait, bounded by `budget`, for `child` to exit, and take its output.
fn finish_child(mut child: Child, budget: Duration) -> Output {
    let deadline = Instant::now() + budget;
    while child.try_wait().expect("the child's status").is_none() {
        if Instant::now() > deadline {
            let _ = child.kill();
            let output = child.wait_with_output().expect("the killed child's output");
            panic!(
                "the application did not quit within {budget:?}:\n{}",
                describe(&output)
            );
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    child.wait_with_output().expect("the child's output")
}

/// The child exited cleanly and reported `expected` as its host.
fn assert_host(child: &Output, expected: &str) {
    assert!(
        child.status.success(),
        "the application failed:\n{}",
        describe(child)
    );
    let stdout = String::from_utf8_lossy(&child.stdout);
    let host = stdout
        .lines()
        .find_map(|line| line.split_once(HOST_LINE).map(|(_, host)| host.trim()))
        .unwrap_or_else(|| panic!("the child reported no host:\n{}", describe(child)));
    assert_eq!(host, expected, "the application ran on the {host} host");
}

fn describe(output: &Output) -> String {
    format!(
        "status: {}\nstdout:\n{}\nstderr:\n{}",
        output.status,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

fn path_text(path: &Path) -> &str {
    path.to_str()
        .expect("a temporary directory's path is UTF-8")
}

/// Whether `program` runs; a missing one fails where `FLUI_REQUIRE_WAYLAND`
/// is set.
fn available(program: &str) -> bool {
    let found = Command::new(program)
        .arg("--help")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok();
    assert!(
        found || std::env::var_os("FLUI_REQUIRE_WAYLAND").is_none(),
        "FLUI_REQUIRE_WAYLAND is set and {program} is missing"
    );
    if !found {
        eprintln!("skipped: {program} is missing");
    }
    found
}

/// Wait, bounded at 10 s, until `done` holds or `server` exits.
fn until_up(what: &str, server: &mut Child, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !done() {
        assert!(
            server.try_wait().expect("the server's status").is_none(),
            "{what} exited before it was up"
        );
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// A headless Weston on a socket of its own, in a private runtime directory.
struct Weston {
    server: Child,
    socket: String,
    runtime: tempfile::TempDir,
}

impl Weston {
    fn start() -> Option<Self> {
        if !available("weston") {
            return None;
        }
        let runtime = tempfile::tempdir().expect("a runtime directory");
        std::fs::set_permissions(
            runtime.path(),
            <std::fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o700),
        )
        .expect("the runtime directory is private");
        let socket = "flui-app-native".to_owned();
        let mut server = Command::new("weston")
            .args([
                "--backend=headless",
                "--renderer=pixman",
                "--idle-time=0",
                &format!("--socket={socket}"),
            ])
            .env("XDG_RUNTIME_DIR", runtime.path())
            .env_remove("WAYLAND_DISPLAY")
            .env_remove("DISPLAY")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("weston starts");
        let path: PathBuf = runtime.path().join(&socket);
        until_up("Weston", &mut server, || path.exists());
        Some(Self {
            server,
            socket,
            runtime,
        })
    }
}

impl Drop for Weston {
    fn drop(&mut self) {
        let _ = self.server.kill();
        let _ = self.server.wait();
    }
}

/// An Xvfb on a display number no other server holds.
struct Xvfb {
    server: Child,
    display: String,
}

impl Xvfb {
    fn start() -> Option<Self> {
        if !available("Xvfb") {
            return None;
        }
        let first = 100 + std::process::id() % 800;
        for number in (first..first + 200).map(|number| 100 + number % 900) {
            let socket = PathBuf::from(format!("/tmp/.X11-unix/X{number}"));
            if socket.exists() {
                continue;
            }
            let display = format!(":{number}");
            let mut server = Command::new("Xvfb")
                .args([&display, "-screen", "0", "1024x768x24", "-nolisten", "tcp"])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .expect("Xvfb starts");
            let deadline = Instant::now() + Duration::from_secs(10);
            loop {
                if server.try_wait().expect("Xvfb's status").is_some() {
                    // Another server took the number first.
                    break;
                }
                if socket.exists() {
                    return Some(Self { server, display });
                }
                assert!(Instant::now() < deadline, "timed out waiting for Xvfb");
                std::thread::sleep(Duration::from_millis(10));
            }
        }
        panic!("no free X display number");
    }
}

impl Drop for Xvfb {
    fn drop(&mut self) {
        let _ = self.server.kill();
        let _ = self.server.wait();
    }
}

/// The main window's content: a leaf whose first paint asks the application
/// to quit.
#[derive(Clone)]
struct QuitOnPaint {
    handle: AppHandle,
    asked: Arc<AtomicBool>,
}

#[derive(Debug)]
struct QuitOnPaintBox {
    handle: AppHandle,
    asked: Arc<AtomicBool>,
}

impl flui_foundation::inspect::Inspect for QuitOnPaintBox {
    fn kind(&self) -> &'static str {
        "QuitOnPaintBox"
    }

    fn inspect(&self, _: &mut flui_foundation::inspect::Fields<'_>) {}
}

impl RenderBox for QuitOnPaintBox {
    type Arity = Leaf;
    type ParentData = BoxParentData;

    fn perform_layout(
        &mut self,
        _ctx: &mut BoxLayoutContext<'_, Leaf, BoxParentData>,
    ) -> flui_rendering::RenderResult<Size> {
        Ok(Size::new(40.0, 24.0))
    }

    fn paint(&self, _ctx: &mut PaintContext<'_, Leaf>) {
        if !self.asked.swap(true, Ordering::SeqCst) {
            self.handle
                .request_quit()
                .expect("the application accepts the quit while it runs");
        }
    }
}

impl RenderView for QuitOnPaint {
    type Protocol = flui_rendering::protocol::BoxProtocol;
    type RenderObject = QuitOnPaintBox;

    fn create_render_object(&self, _ctx: &flui_view::RenderObjectContext<'_>) -> QuitOnPaintBox {
        QuitOnPaintBox {
            handle: self.handle.clone(),
            asked: Arc::clone(&self.asked),
        }
    }

    fn update_render_object(
        &self,
        _ctx: &flui_view::RenderObjectContext<'_>,
        _render_object: &mut QuitOnPaintBox,
    ) -> flui_rendering::RenderUpdateImpact {
        flui_rendering::RenderUpdateImpact::NONE
    }
}

impl View for QuitOnPaint {
    fn create_element(self: std::rc::Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::render_variable(self)
    }
}
