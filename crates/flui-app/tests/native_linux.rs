//! An application on Linux runs on the native host of its session: the
//! native Wayland host under a Wayland compositor and the native X11 host on
//! an X server (ADR-0151 §11).
//!
//! Each case starts a display server of its own (a headless Weston, an Xvfb,
//! or the scripted Wayland compositor of `flui-native`'s testing kit) and runs
//! the application in a child process of this binary whose session names only
//! that server. The child opens its main window, which quits once it paints
//! its first frame unless the case asks for a still or an animating window;
//! such a window stays until the case closes the child's input ([`child`] has
//! the combinations). The child reports the host
//! `current_platform` started, which it reads from that function's own
//! diagnostic, and the case checks the child exited cleanly on the expected
//! host.
//!
//! A missing Weston, Xvfb or dbus-daemon skips the case, and fails it where
//! `FLUI_REQUIRE_WAYLAND` is set, as for the native Wayland suites.

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use flui_app::{AppConfig, AppHandle, Application};
use flui_foundation::Leaf;
use flui_foundation::geometry::Size;
use flui_protocol::launch::{ENDPOINT_ENV, EXIT_ON_DISCONNECT_ENV, TOKEN_ENV};
use flui_rendering::{
    BoxLayoutContext, PaintContext, parent_data::BoxParentData, traits::RenderBox,
};
use flui_view::navigation::OpenDeclarations;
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

/// Set in the child's environment: the application asks to quit once its
/// standard input closes, which a thread of the child waits for in one
/// blocking read. It chooses no window: without [`STILL`] or [`ANIMATE`] the
/// window quits on its first paint.
const QUIT_AT_EOF: &str = "FLUI_NATIVE_LINUX_QUIT_AT_EOF";

/// Set in the child's environment beside [`QUIT_AT_EOF`]: the child's window
/// shows a still color.
const STILL: &str = "FLUI_NATIVE_LINUX_STILL";

/// Set in the child's environment beside [`QUIT_AT_EOF`]: the child's window
/// animates without end.
const ANIMATE: &str = "FLUI_NATIVE_LINUX_ANIMATE";

/// Set in the child's environment to have a timer of its window print
/// [`TICK_LINE`] over and over.
const TICK: &str = "FLUI_NATIVE_LINUX_TICK";

/// Set in the child's environment beside [`TICK`]: the child hides its window
/// at its tenth tick, says [`HIDDEN_LINE`] ten ticks later and shows the window
/// again after ten more.
const HIDE: &str = "FLUI_NATIVE_LINUX_HIDE";

/// The line [`HIDE`] prints while the window is hidden.
const HIDDEN_LINE: &str = "hidden for ten ticks";

/// The line [`TICK`] prints.
const TICK_LINE: &str = "native-linux tick";

/// Set in the child's environment: the child prints [`WARMED_LINE`] each time
/// the engine's pipeline warm-up reports it has built every order it was
/// given.
const REPORT_WARMUP: &str = "FLUI_NATIVE_LINUX_REPORT_WARMUP";

/// The line the child prints for each report of the pipeline warm-up.
const WARMED_LINE: &str = "native-linux pipeline warm-up idle";

/// Set in the child's environment to keep one instance of the application.
const ONE_INSTANCE: &str = "FLUI_NATIVE_LINUX_ONE_INSTANCE";

/// The line the child prints when it ends without a host: another instance took its launch.
const HANDED_ON_LINE: &str = "native-linux handed on";

/// The child application declares its own scheme.
const DECLARES: OpenDeclarations = OpenDeclarations::new().url_schemes(&["notes"]);

/// The target of the engine's report that its pipeline warm-up has built every
/// order, which the last of its threads sends as it ends.
const WARMUP_TARGET: &str = "flui_engine::gpu_context::pipeline_warmup";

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
/// frame was never shown; none of them waits for the compositor, so the
/// compositor is handed frame after frame, and the quit the application is
/// asked for after the third is carried out. The child draws through Vulkan,
/// whose `Fifo` present on Wayland waits for that frame callback.
///
/// The graces double from one second, so the third frame comes three seconds
/// after the first at the earliest, and the first waits for the pipelines the
/// engine's warm-up builds on lavapipe: the case waits for the frames rather
/// than a span counted from the application's start.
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
    let mut child = spawn_child(&[
        ("WAYLAND_DISPLAY", path_text(compositor.socket())),
        (QUIT_AT_EOF, "1"),
        (ANIMATE, "1"),
        ("WGPU_BACKEND", "vulkan"),
        ("VK_DRIVER_FILES", lavapipe),
        ("VK_ICD_FILENAMES", lavapipe),
    ]);
    let started = Instant::now();
    while compositor.heard().frames < 3 && started.elapsed() < CHILD_BUDGET {
        std::thread::sleep(Duration::from_millis(20));
    }
    // The child quits once its input closes.
    drop(child.stdin.take());
    let output = finish_child(child, Duration::from_secs(45));
    assert_host(&output, "Wayland");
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

/// The longest [`an_idle_window_draws_no_frame_and_sleeps`] waits for the
/// pipeline warm-up to report it has built every order; lavapipe on a loaded
/// runner takes seconds.
const WARMUP_BUDGET: Duration = Duration::from_secs(90);

/// An application whose still window the compositor maps, focuses, hovers,
/// suspends and shows again draws its first frame and no other, and once
/// nothing happens its threads sleep. A real compositor tells the surface its
/// output after the first commit, so the window is unseen until then; each
/// return of the window to the screen kept what the compositor showed, and a
/// frame drawn for it would be the same pixels. Fails when a window shown
/// again repaints its tree (a restored presentation re-dirtying its root), or
/// when the idle loop wakes on a timer.
///
/// The window's slot orders the engine's warm-up of every pipeline its format
/// may draw with (ADR-0513 §4), the one it orders in this application:
/// seconds of compiling on lavapipe that end on their own. The quiet span
/// starts once the warm-up reports it has built that order and its threads
/// end, so it measures the application with nothing left to do; a warm-up
/// that never reports fails the case.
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
        (REPORT_WARMUP, "1"),
        ("WGPU_BACKEND", "vulkan"),
        ("VK_DRIVER_FILES", lavapipe),
        ("VK_ICD_FILENAMES", lavapipe),
    ]);
    let mut lines = OutputLines::follow(&mut child);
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
    assert!(
        lines.wait_for(WARMED_LINE, WARMUP_BUDGET),
        "the pipeline warm-up did not report within {WARMUP_BUDGET:?} that it had built every \
         order: it never finishes, or its report left {WARMUP_TARGET}; the child wrote {:?}",
        lines.read
    );
    let quiet = Duration::from_secs(2);
    let before = ThreadSwitches::of(child.id());
    std::thread::sleep(quiet);
    let woke = ThreadSwitches::of(child.id()).since(&before);
    let wakeups: u64 = woke.iter().map(|sleeps| sleeps.count).sum();
    let by_thread: Vec<String> = woke.iter().map(ThreadSleeps::to_string).collect();
    let heard = compositor.heard();
    // The child quits once its input closes.
    drop(child.stdin.take());
    let mut output = finish_child(child, CHILD_BUDGET);
    output.stdout = lines.finish();
    assert_host(&output, "Wayland");
    assert_eq!(
        (heard.frames, heard.frame_callbacks),
        (1, 1),
        "the still window drew its first frame and no other: {heard:?}"
    );
    assert!(
        wakeups <= IDLE_WAKEUPS_PER_SECOND * quiet.as_secs(),
        "the idle application woke {wakeups} times in {quiet:?}, by thread: {by_thread:?}\n{}",
        describe(&output)
    );
}

/// A timer of an application goes on while the compositor suspends its only
/// window (ADR-0507). The scripted compositor withholds the window's frame
/// callback meanwhile, as a real one does for a surface nobody sees, and draws
/// no frame for the ticks.
///
/// Red-check: leave the runtimes without frames out of the owner's turn, and the ticks stop with
/// the frames.
/// ```diff
/// src/app/runner/owner_dispatch.rs
/// -        for id in frameless {
/// +        for id in frameless.into_iter().take(0) {
/// ```
pub(crate) fn a_timer_goes_on_in_a_suspended_wayland_window() {
    use flui_native::testing::wayland_compositor::{
        Configure, Offer, ScriptedCompositor, Step, ToplevelState,
    };

    let lavapipe = lavapipe();
    let compositor = ScriptedCompositor::start(Offer::default()).expect("the compositor starts");
    let mut child = spawn_child(&[
        ("WAYLAND_DISPLAY", path_text(compositor.socket())),
        (QUIT_AT_EOF, "1"),
        (TICK, "1"),
        ("WGPU_BACKEND", "vulkan"),
        ("VK_DRIVER_FILES", lavapipe),
        ("VK_ICD_FILENAMES", lavapipe),
    ]);
    let mut lines = OutputLines::follow(&mut child);
    let ticks = lines.wait_for(TICK_LINE, Duration::from_secs(30));
    compositor.play(Step::Enter(0));
    compositor.play(Step::Configure(
        Configure::default()
            .state(ToplevelState::Activated)
            .state(ToplevelState::Suspended),
    ));
    // The turn that hears of the suspension, and the ticks already written.
    std::thread::sleep(Duration::from_millis(500));
    lines.take_written();
    let before = compositor.heard().frames;
    let went_on = (0..5).all(|_| lines.wait_for(TICK_LINE, Duration::from_secs(5)));
    let after = compositor.heard().frames;
    drop(child.stdin.take());
    let mut output = finish_child(child, CHILD_BUDGET);
    output.stdout = lines.finish();
    assert_host(&output, "Wayland");
    assert!(ticks, "the shown window ticks\n{}", describe(&output));
    assert!(went_on, "a suspended one ticks on\n{}", describe(&output));
    assert_eq!(after, before, "and draws nothing\n{}", describe(&output));
}

/// An application hides its window on Wayland and shows it again, and the
/// window draws: its swap chain left the surface before the toplevel did, and a
/// new one was made for the new toplevel. Its timers go on in between.
///
/// Red-check: rebuild no surface that the window reports, and the window shown again has no
/// picture.
/// ```diff
/// src/app/runner/window_install.rs
/// -            if raster.set_surface(dispatcher.address, available) {
/// +            if !available && raster.set_surface(dispatcher.address, available) {
/// ```
pub(crate) fn a_wayland_window_hidden_and_shown_draws_again() {
    use flui_native::testing::wayland_compositor::{Offer, ScriptedCompositor};

    let lavapipe = lavapipe();
    let compositor = ScriptedCompositor::start(Offer::default()).expect("the compositor starts");
    let mut child = spawn_child(&[
        ("WAYLAND_DISPLAY", path_text(compositor.socket())),
        (QUIT_AT_EOF, "1"),
        (TICK, "1"),
        (HIDE, "1"),
        ("WGPU_BACKEND", "vulkan"),
        ("VK_DRIVER_FILES", lavapipe),
        ("VK_ICD_FILENAMES", lavapipe),
    ]);
    let mut lines = OutputLines::follow(&mut child);
    let hid = lines.wait_for(HIDDEN_LINE, Duration::from_secs(30));
    let hidden = compositor.heard();
    let deadline = Instant::now() + Duration::from_secs(10);
    let shown = loop {
        let heard = compositor.heard();
        if heard.toplevels == 2 && heard.frames > hidden.frames || Instant::now() > deadline {
            break heard;
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    drop(child.stdin.take());
    let mut output = finish_child(child, CHILD_BUDGET);
    output.stdout = lines.finish();
    assert_host(&output, "Wayland");
    assert!(hid, "a hidden window ticks on\n{}", describe(&output));
    assert_eq!(
        (hidden.toplevels, hidden.toplevel.is_some()),
        (1, false),
        "the hidden window has no toplevel: {hidden:?}"
    );
    assert!(hidden.frames > 0, "it had drawn before: {hidden:?}");
    assert_eq!(shown.toplevels, 2, "the window is shown again: {shown:?}");
    assert!(
        shown.frames > hidden.frames,
        "and draws: {shown:?}\n{}",
        describe(&output)
    );
    assert!(shown.errors.is_empty(), "{:?}", shown.errors);
}

/// A process that a driver started for itself runs beside the instance that keeps the application's name, where
/// a person's launch is handed on to that instance and ends.
///
/// Red-check: start every launch with `WhenRunning::HandOn`, and the driver's process never ticks.
/// ```diff
/// src/app/runner/main_window.rs
/// -            flui_native::WhenRunning::RunBeside
/// +            flui_native::WhenRunning::HandOn
/// ```
pub(crate) fn a_drivers_process_runs_beside_the_running_instance() {
    // The driver agent is built into a debug build alone.
    if !cfg!(debug_assertions) {
        return;
    }
    let (Some(server), Some(bus)) = (Xvfb::start(), SessionBus::start()) else {
        return;
    };
    let dir = tempfile::tempdir().expect("a temporary directory");
    let endpoint = dir.path().join("agent.sock");
    let token = "0123456789abcdef0123456789abcdef";
    let session = [
        ("DISPLAY", server.display.as_str()),
        ("DBUS_SESSION_BUS_ADDRESS", bus.address.as_str()),
        (ONE_INSTANCE, "1"),
        (QUIT_AT_EOF, "1"),
        (TICK, "1"),
    ];
    let mut first = spawn_child(&session);
    let mut first_lines = OutputLines::follow(&mut first);
    let runs = first_lines.wait_for(TICK_LINE, CHILD_BUDGET);

    let person = spawn_child(&session);
    let handed_on = finish_child(person, CHILD_BUDGET);

    let driven = [
        &session[..],
        &[
            (ENDPOINT_ENV, path_text(&endpoint)),
            (TOKEN_ENV, token),
            (EXIT_ON_DISCONNECT_ENV, "1"),
        ],
    ]
    .concat();
    let mut beside = spawn_child(&driven);
    let mut beside_lines = OutputLines::follow(&mut beside);
    let runs_beside = beside_lines.wait_for(TICK_LINE, CHILD_BUDGET);
    drop(beside.stdin.take());
    let mut beside = finish_child(beside, CHILD_BUDGET);
    beside.stdout = beside_lines.finish();
    drop(first.stdin.take());
    let mut first = finish_child(first, CHILD_BUDGET);
    first.stdout = first_lines.finish();

    assert!(runs, "the first instance runs\n{}", describe(&first));
    let said = String::from_utf8_lossy(&handed_on.stdout);
    assert!(
        said.contains(HANDED_ON_LINE) && !said.contains(TICK_LINE),
        "a person's launch ends\n{}",
        describe(&handed_on)
    );
    assert!(runs_beside, "the driver's own runs\n{}", describe(&beside));
}

/// A later process of the application whose link the running one does not declare says so and
/// ends as a failure; one whose links are all declared ends well, and one with a link too long
/// to hand on runs beside it.
///
/// Red-check: let the runner refuse no link as it is asked, and the later process ends well.
/// ```diff
/// src/app/runner/host.rs
/// -                .map(|routing| routing.refused_links(opened))
/// +                .map(|_| flui_native::RefusedLinks::default())
/// ```
pub(crate) fn a_later_process_whose_link_is_refused_ends_as_a_failure() {
    let (Some(server), Some(bus)) = (Xvfb::start(), SessionBus::start()) else {
        return;
    };
    let session = [
        ("DISPLAY", server.display.as_str()),
        ("DBUS_SESSION_BUS_ADDRESS", bus.address.as_str()),
        (ONE_INSTANCE, "1"),
        (QUIT_AT_EOF, "1"),
        (TICK, "1"),
    ];
    let mut first = spawn_child(&session);
    let mut first_lines = OutputLines::follow(&mut first);
    let runs = first_lines.wait_for(TICK_LINE, CHILD_BUDGET);

    let refused = finish_child(
        spawn_child_opening(&session, &["notes:///note/3", "other:x"]),
        CHILD_BUDGET,
    );
    let opened = finish_child(
        spawn_child_opening(&session, &["notes:///note/3"]),
        CHILD_BUDGET,
    );
    // Longer than the running instance keeps a link: not handed on, so its process runs.
    let long = format!("notes:{}", "x".repeat(9000));
    let mut beside = spawn_child_opening(&session, &[&long]);
    let mut beside_lines = OutputLines::follow(&mut beside);
    let runs_beside = beside_lines.wait_for(TICK_LINE, CHILD_BUDGET);
    drop(beside.stdin.take());
    let mut beside = finish_child(beside, CHILD_BUDGET);
    beside.stdout = beside_lines.finish();
    drop(first.stdin.take());
    let mut first = finish_child(first, CHILD_BUDGET);
    first.stdout = first_lines.finish();

    assert!(runs, "the first instance runs\n{}", describe(&first));
    assert!(
        first.status.success(),
        "and ends well\n{}",
        describe(&first)
    );
    let said = String::from_utf8_lossy(&refused.stderr);
    assert!(
        refused.status.code() == Some(1)
            && said.contains("does not open 1 of this launch's links: undeclared scheme"),
        "the refused launch fails and says why\n{}",
        describe(&refused)
    );
    assert!(
        opened.status.success() && String::from_utf8_lossy(&opened.stdout).contains(HANDED_ON_LINE),
        "the launch whose link opens ends well\n{}",
        describe(&opened)
    );
    assert!(
        runs_beside,
        "a launch past what is handed on runs on its own\n{}",
        describe(&beside)
    );
}

/// A session bus of the case's own, which activates no service.
struct SessionBus {
    daemon: Child,
    address: String,
    _config: tempfile::TempDir,
}

impl SessionBus {
    fn start() -> Option<Self> {
        if !available("dbus-daemon") {
            return None;
        }
        let dir = tempfile::tempdir().expect("a temporary directory");
        let config = dir.path().join("bus.conf");
        std::fs::write(
            &config,
            "<busconfig><type>session</type><listen>unix:tmpdir=/tmp</listen>\
             <auth>EXTERNAL</auth><policy context=\"default\">\
             <allow send_destination=\"*\" eavesdrop=\"true\"/>\
             <allow eavesdrop=\"true\"/><allow own=\"*\"/></policy></busconfig>",
        )
        .expect("the bus's configuration is written");
        let mut daemon = Command::new("dbus-daemon")
            .arg(format!("--config-file={}", path_text(&config)))
            .args(["--nofork", "--print-address"])
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("dbus-daemon starts");
        let output = daemon.stdout.take().expect("a piped output");
        let mut address = String::new();
        std::io::BufRead::read_line(&mut std::io::BufReader::new(output), &mut address)
            .expect("the bus says its address");
        let bus = Self {
            daemon,
            address: address.trim().to_owned(),
            _config: dir,
        };
        assert!(!bus.address.is_empty(), "the bus started");
        Some(bus)
    }
}

impl Drop for SessionBus {
    fn drop(&mut self) {
        let _ = self.daemon.kill();
        let _ = self.daemon.wait();
    }
}

/// The child's standard output, read line by line as the child writes it.
struct OutputLines {
    lines: mpsc::Receiver<String>,
    /// The lines taken so far.
    read: Vec<String>,
    reader: std::thread::JoinHandle<()>,
}

impl OutputLines {
    /// Takes `child`'s piped output and reads it on a thread of its own.
    fn follow(child: &mut Child) -> Self {
        let output = child.stdout.take().expect("the child's output is piped");
        let (send, lines) = mpsc::channel();
        let reader = std::thread::spawn(move || {
            for line in BufReader::new(output).lines().map_while(Result::ok) {
                if send.send(line).is_err() {
                    return;
                }
            }
        });
        Self {
            lines,
            read: Vec::new(),
            reader,
        }
    }

    /// Waits, bounded by `budget`, for a line that holds `needle`, and
    /// answers whether one came.
    fn wait_for(&mut self, needle: &str, budget: Duration) -> bool {
        let deadline = Instant::now() + budget;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            let Ok(line) = self.lines.recv_timeout(left) else {
                return false;
            };
            let found = line.contains(needle);
            self.read.push(line);
            if found {
                return true;
            }
        }
    }

    /// Take the lines the child has written by now.
    fn take_written(&mut self) {
        self.read.extend(self.lines.try_iter());
    }

    /// Everything the child wrote, once it has exited.
    fn finish(mut self) -> Vec<u8> {
        self.reader
            .join()
            .expect("the reader ends with the child's output");
        self.read.extend(self.lines.try_iter());
        self.read
            .iter()
            .flat_map(|line| [line.as_bytes(), b"\n"])
            .flatten()
            .copied()
            .collect()
    }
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
                    let sleeps = ThreadSleeps {
                        name: read("comm")?.trim_end().to_owned(),
                        count: voluntary_switches(&read("status")?)?,
                        sleeps_in: read("wchan").unwrap_or_default(),
                    };
                    Some((id, sleeps))
                })
                .collect(),
        )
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

/// How many times a thread went to sleep of its own accord, from the text of
/// its `/proc/<pid>/task/<tid>/status`; `None` when the line is missing.
fn voluntary_switches(status: &str) -> Option<u64> {
    status.lines().find_map(|line| {
        line.strip_prefix("voluntary_ctxt_switches:")
            .and_then(|count| count.trim().parse::<u64>().ok())
    })
}

/// A thread's sleeps are read from the `voluntary_ctxt_switches` line of its
/// status, not from the `nonvoluntary_ctxt_switches` line that ends the same
/// way, and a status without the line reads as nothing.
pub(crate) fn a_threads_sleeps_are_read_from_its_status() {
    let status = "Name:\tflui (pipe) w\n\
                  State:\tS (sleeping)\n\
                  nonvoluntary_ctxt_switches:\t3\n\
                  voluntary_ctxt_switches:\t56\n";
    assert_eq!(voluntary_switches(status), Some(56));
    assert_eq!(
        voluntary_switches("Name:\tflui-io\nnonvoluntary_ctxt_switches:\t3\n"),
        None
    );
}

/// The child's global subscriber when [`REPORT_WARMUP`] is set: it prints
/// [`WARMED_LINE`] for each report the engine's pipeline warm-up sends from its
/// own thread, where the child's log capture, which records only the thread
/// that runs the application, does not see it. The managed application keeps
/// a subscriber already installed.
struct WarmupReports;

impl WarmupReports {
    fn watches(metadata: &tracing::Metadata<'_>) -> bool {
        metadata.is_event() && metadata.target() == WARMUP_TARGET
    }
}

impl tracing::Subscriber for WarmupReports {
    fn register_callsite(
        &self,
        metadata: &'static tracing::Metadata<'static>,
    ) -> tracing::subscriber::Interest {
        if Self::watches(metadata) {
            tracing::subscriber::Interest::always()
        } else {
            tracing::subscriber::Interest::never()
        }
    }

    fn enabled(&self, metadata: &tracing::Metadata<'_>) -> bool {
        Self::watches(metadata)
    }

    fn new_span(&self, _span: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        tracing::span::Id::from_u64(1)
    }

    fn record(&self, _span: &tracing::span::Id, _values: &tracing::span::Record<'_>) {}

    fn record_follows_from(&self, _span: &tracing::span::Id, _follows: &tracing::span::Id) {}

    fn event(&self, event: &tracing::Event<'_>) {
        if Self::watches(event.metadata()) {
            println!("{WARMED_LINE}");
        }
    }

    fn enter(&self, _span: &tracing::span::Id) {}

    fn exit(&self, _span: &tracing::span::Id) {}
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

/// The child's side: run the application and print the host
/// `current_platform` started. Its window shows a still color under
/// [`STILL`], animates under [`ANIMATE`], prints [`TICK_LINE`] over and over
/// under [`TICK`], and otherwise quits once it paints;
/// [`QUIT_AT_EOF`] asks the application to quit once the input closes, and
/// [`REPORT_WARMUP`] prints the pipeline warm-up's reports. It does nothing
/// unless [`CHILD`] is set.
pub(crate) fn child() {
    if std::env::var_os(CHILD).is_none() {
        return;
    }
    if std::env::var_os(REPORT_WARMUP).is_some() {
        tracing::subscriber::set_global_default(WarmupReports)
            .expect("the child installs the first global subscriber");
    }
    let quits_at_eof = std::env::var_os(QUIT_AT_EOF).is_some();
    let one_instance = std::env::var_os(ONE_INSTANCE).is_some();
    let identity = flui_app::AppIdentity::try_new("native linux")
        .expect("a name")
        .with_app_id(flui_app::AppId::try_new("dev.flui.NativeLinux").expect("an id"));
    let (result, log) = flui_testing::log_capture::capture(|| {
        let application = Application::new()
            .config(
                AppConfig::new()
                    .title("native linux")
                    .application_identity(identity),
            )
            .declares(DECLARES)
            .single_instance(one_instance)
            .on_ready(move |handle, _| {
                drop(
                    handle
                        .request_show_main_window()
                        .expect("the ready application shows its main window"),
                );
                if quits_at_eof {
                    let handle = handle.clone();
                    std::thread::spawn(move || {
                        // Blocked in a read until the parent closes the
                        // input or exits; a failed read quits as well.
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
        } else if std::env::var_os(TICK).is_some() {
            application.run_resident(|_: &AppHandle| Ticking)
        } else if std::env::var_os(ANIMATE).is_some() {
            application.run_resident(|_: &AppHandle| flui_widgets::ActivityIndicator::new())
        } else {
            application.run_resident(|handle: &AppHandle| QuitOnPaint {
                handle: handle.clone(),
                asked: Arc::new(AtomicBool::new(false)),
            })
        }
    });
    if let Err(refused @ flui_app::LaunchError::LinksRefused { .. }) = &result {
        // As a `main` that returns the error ends.
        eprintln!("{refused}");
        std::process::exit(1);
    }
    result.expect("the application runs, paints and quits");
    if one_instance && log.count_containing("another instance took this launch") > 0 {
        println!("{HANDED_ON_LINE}");
        return;
    }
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
    spawn_child_opening(session, &[])
}

/// [`spawn_child`], launched with `links` to open. Each is the value of a `--skip` flag, which
/// the test harness reads as a case to leave out and the application as an argument like any.
fn spawn_child_opening(session: &[(&str, &str)], links: &[&str]) -> Child {
    let mut command = Command::new(std::env::current_exe().expect("the test binary's path"));
    command
        .args([CHILD_CASE, "--exact", "--nocapture", "--test-threads=1"])
        .args(links.iter().flat_map(|link| ["--skip", link]))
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

/// An Xvfb of the case's own ([`flui_platform::testing::xvfb`]), ended as it drops.
struct Xvfb {
    server: Child,
    display: String,
}

impl Xvfb {
    fn start() -> Option<Self> {
        if !available("Xvfb") {
            return None;
        }
        let (server, display) = flui_platform::testing::xvfb::start(|command| {
            command.args(["-screen", "0", "1024x768x24"]);
        })
        .expect("Xvfb starts");
        Some(Self { server, display })
    }
}

impl Drop for Xvfb {
    fn drop(&mut self) {
        let _ = self.server.kill();
        let _ = self.server.wait();
    }
}

/// The main window's content under [`TICK`]: a still colour, and a task that
/// prints a line for each tick of a timer.
#[derive(Clone, StatefulView)]
struct Ticking;

struct TickingState {
    task: Option<flui_scheduler::TaskToken>,
}

impl StatefulView for Ticking {
    type State = TickingState;

    fn create_state(&self, _ctx: &dyn LifecycleContext) -> TickingState {
        TickingState { task: None }
    }
}

impl ViewState<Ticking> for TickingState {
    fn init_state(&mut self, ctx: &dyn LifecycleContext) {
        let timer = ctx.timer().expect("the runtime keeps time");
        let driver = ctx.async_driver().expect("the runtime runs tasks");
        let window = std::env::var_os(HIDE)
            .map(|_| ctx.window().expect("the content is hosted in a window"));
        self.task = Some(driver.spawn_local(Box::pin(async move {
            let mut tick = 0_u32;
            loop {
                tick = tick.saturating_add(1);
                timer.sleep(Duration::from_millis(50)).await;
                println!("{TICK_LINE}");
                let Some(window) = &window else { continue };
                match tick {
                    10 => window.hide().expect("the window takes a command"),
                    20 => println!("{HIDDEN_LINE}"),
                    30 => window.show().expect("the window takes a command"),
                    _ => {}
                }
            }
        })));
    }

    fn build(&self, _view: &Ticking, _ctx: &dyn BuildContext) -> impl IntoView {
        flui_widgets::ColoredBox::new(flui_painting::styling::Color::rgb(40, 40, 200))
    }

    fn dispose(&mut self) {
        self.task = None;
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
