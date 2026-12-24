//! When a Win32 window's frame starts while its swap chain is full (ADR-0495),
//! on real windows with a semaphore in place of the chain's signal: held back
//! by the main loop, which serves the other windows meanwhile, and waited for
//! in the window's procedure where another loop dispatches the paint.

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use flui_foundation::{
    FrameEpoch, FrameLatency, FrameStamp, GpuFrameTime, PresentationAddress, PresentationId,
    SurfaceGeneration, UiRuntimeId,
};
use flui_platform::{
    CloseDecision, NewSwapChain, RedrawRequester, SurfaceTarget, SwapChainStatistics,
    WindowCommand, WindowLevel, WindowMode, WindowOptions,
};
use flui_testing::window_commands::AdmitAndApply as _;
use flui_testing::window_handler::RecordingWindowHandler;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, DispatchMessageW, MSG, PM_REMOVE, PeekMessageW, SIZE_RESTORED, SMTO_NORMAL,
    SendMessageTimeoutW, SendMessageW, SendNotifyMessageW, SetTimer, SetWindowsHookExW,
    USER_TIMER_MINIMUM, WH_GETMESSAGE, WM_CLOSE, WM_ENTERSIZEMOVE, WM_EXITSIZEMOVE, WM_NULL,
    WM_PAINT, WM_SIZE, WM_SIZING, WMSZ_RIGHT,
};

use crate::WindowsPlatform;
use crate::host_window::HostWindow;
use crate::owner::frame_hold::{FrameHold, HOLD_GRACE};
use crate::owner::panic_boundary::{AfterPanic, os_entry};
use crate::owner::windows::room::testing::{StandInChain, hides_a_paint};
use crate::owner::{OwnerPlatform, PlatformProxy};
use crate::platform::Platform as _;
use crate::testing::app::AppLog;

/// Long enough for a frame to start that nothing holds back, on a loaded
/// machine, and shorter than [`HOLD_GRACE`].
const PROMPT: Duration = Duration::from_millis(500);

/// How many frames a window drew, read from any thread.
#[derive(Clone, Default)]
struct Drawn(Arc<AtomicUsize>);

impl Drawn {
    fn count(&self) -> usize {
        self.0.load(Ordering::SeqCst)
    }

    /// How long until `frames` were drawn: at most ten seconds.
    fn wait_for(&self, frames: usize) -> Duration {
        let started = Instant::now();
        while self.count() < frames {
            assert!(
                started.elapsed() < Duration::from_secs(10),
                "frame {frames} never came: {} drawn",
                self.count()
            );
            std::thread::sleep(Duration::from_millis(1));
        }
        started.elapsed()
    }
}

/// The `number`-th frame of one presentation.
fn frame(number: usize) -> FrameStamp {
    FrameStamp::new(
        PresentationAddress {
            ui_runtime_id: UiRuntimeId::new(1),
            presentation_id: PresentationId::new(1),
        },
        FrameEpoch::from_raw(number.try_into().expect("a few frames")),
        SurfaceGeneration::ZERO.next(),
    )
}

/// Keeps `window` above the others of the desktop, which other tests show meanwhile: a covered
/// window presents nothing, so its frames wait for no room.
fn keep_on_top(window: &dyn HostWindow) {
    window
        .admit_and_apply(WindowCommand::SetLevel(WindowLevel::AlwaysOnTop))
        .expect("a window on top");
}

/// A shown window that counts its frames and calls `on_frame` in each.
fn open(
    owner: &OwnerPlatform,
    title: &str,
    drawn: &Drawn,
    on_frame: impl Fn() + 'static,
) -> Rc<dyn HostWindow> {
    let handler = RecordingWindowHandler::new();
    let drawn = drawn.clone();
    handler.react_to_frame(move |_| {
        drawn.0.fetch_add(1, Ordering::SeqCst);
        on_frame();
    });
    let window = owner
        .open_window(WindowOptions::default().title(title), handler)
        .expect("a window opens")
        .try_ready()
        .expect("at once");
    keep_on_top(window.as_ref());
    window
}

/// A window whose frames each present to `chain`, which holds one present, and
/// then do `after`. It asked for its first.
fn open_presenting(
    owner: &OwnerPlatform,
    drawn: &Drawn,
    chain: &StandInChain,
    after: impl Fn(&dyn RedrawRequester) + 'static,
) -> Rc<dyn HostWindow> {
    let told = chain.told(FrameLatency::Low);
    open_drawing(owner, drawn, told, move |target, redraw| {
        target.pre_present_notify(None, SwapChainStatistics::None);
        after(redraw);
    })
}

/// A window over the swap chain it is `told` of, whose frames each do `frame`.
/// It asked for its first.
fn open_drawing(
    owner: &OwnerPlatform,
    drawn: &Drawn,
    told: NewSwapChain,
    frame: impl Fn(&dyn SurfaceTarget, &dyn RedrawRequester) + 'static,
) -> Rc<dyn HostWindow> {
    type Presenter = (Arc<dyn SurfaceTarget>, Arc<dyn RedrawRequester>);
    let presenting = Rc::new(Cell::new(None::<Presenter>));
    let window = open(owner, "presenting", drawn, {
        let presenting = Rc::clone(&presenting);
        move || {
            let Some((target, redraw)) = presenting.take() else {
                return;
            };
            frame(target.as_ref(), redraw.as_ref());
            presenting.set(Some((target, redraw)));
        }
    });
    let target = window.surface_target();
    target.swap_chain_notify(Some(told));
    let redraw = window.redraw_requester();
    presenting.set(Some((target, Arc::clone(&redraw))));
    redraw.request_redraw();
    window
}

/// A window that animates: each frame asks for the next one.
fn open_animated(owner: &OwnerPlatform, drawn: &Drawn, chain: &StandInChain) -> Rc<dyn HostWindow> {
    open_presenting(owner, drawn, chain, RedrawRequester::request_redraw)
}

/// Runs a platform whose application `ready` starts, with `display` on a thread
/// of its own from then on: what the system does to the windows. The loop ends
/// with it.
fn run<T: Send + 'static>(
    ready: impl FnOnce(&AppLog, &OwnerPlatform) -> T + 'static,
    display: impl FnOnce(T) + Send + 'static,
) {
    struct QuitAtEnd(PlatformProxy);
    impl Drop for QuitAtEnd {
        fn drop(&mut self) {
            let _ = self.0.request_quit();
        }
    }
    let (started, thread) = std::sync::mpsc::channel();
    Box::new(WindowsPlatform::try_new().expect("native platform"))
        .run(crate::testing::app::with_log(move |log, owner| {
            let made = ready(log, &owner);
            let quit = QuitAtEnd(owner.proxy());
            started
                .send(std::thread::spawn(move || {
                    let _quit = quit;
                    display(made);
                }))
                .expect("the test waits for the thread");
            Ok(())
        }))
        .expect("the Win32 loop");
    if let Err(panic) = thread.recv().expect("the thread started").join() {
        std::panic::resume_unwind(panic);
    }
}

/// A frame another thread is to present keeps the room it started with. An animated
/// window over a chain of two, whose first frame is still on its way two refreshes
/// later, sends a second (ADR-0514) and no third, until one of them presented and
/// left the chain, or ended without a present.
///
/// Red-check: leave `Win32Surface::frame_sent_notify` to its default, and every
/// paint starts with the room of the first.
#[test]
fn a_frame_on_its_way_to_a_present_keeps_its_room() {
    let (drawn, sent) = (Drawn::default(), Drawn::default());
    let chain = StandInChain::new(FrameLatency::Balanced);
    run(
        {
            let sent = sent.clone();
            move |_, owner| {
                let told = chain.told(FrameLatency::Balanced);
                let window = open_drawing(owner, &drawn, told, move |target, redraw| {
                    target.frame_sent_notify(frame(sent.count() + 1));
                    sent.0.fetch_add(1, Ordering::SeqCst);
                    redraw.request_redraw();
                });
                (chain, window.surface_target(), window.redraw_requester())
            }
        },
        move |(chain, target, redraw): (
            StandInChain,
            Arc<dyn SurfaceTarget>,
            Arc<dyn RedrawRequester>,
        )| {
            sent.wait_for(2);
            std::thread::sleep(PROMPT / 2);
            assert_eq!(sent.count(), 2, "the chain takes two");
            assert!(!target.tick_has_room(Duration::ZERO), "nor one of a tick's");
            target.pre_present_notify(Some(frame(1)), SwapChainStatistics::None);
            std::thread::sleep(PROMPT / 4);
            assert_eq!(sent.count(), 2, "the present is in the chain");
            chain.shows_one();
            sent.wait_for(3);
            // As the renderer ends a frame it does not present, and as its
            // settlement wakes the window.
            target.frames_settled_notify(Some(frame(2)));
            redraw.request_redraw();
            sent.wait_for(4);
            std::thread::sleep(PROMPT / 2);
            assert_eq!(sent.count(), 4, "one frame for each room given back");
        },
    );
}

/// An animated window whose frames fit a refresh has one of them in its chain of
/// two at a time (ADR-0514), on a display whose period the system names, and two on
/// another.
///
/// Red-check: start the frame without the display's period, and every frame finds
/// the one before it in the chain.
#[test]
fn frames_that_fit_a_refresh_start_with_an_empty_chain() {
    let (drawn, presented) = (Drawn::default(), Drawn::default());
    let chain = StandInChain::new(FrameLatency::Balanced);
    run(
        {
            let presented = presented.clone();
            move |_, owner| {
                let told = chain.told(FrameLatency::Balanced);
                let window = open_drawing(owner, &drawn, told, move |target, redraw| {
                    target.pre_present_notify(None, SwapChainStatistics::None);
                    presented.0.fetch_add(1, Ordering::SeqCst);
                    redraw.request_redraw();
                });
                (chain, refresh_period(owner, window.as_ref()).is_some())
            }
        },
        move |(chain, period): (StandInChain, bool)| {
            // A machine that stands still for a frame makes the window take the
            // chain's room for a while: ten frames without that are looked for.
            let mut in_a_row = 0;
            presented.wait_for(1);
            for shown in 0..500 {
                std::thread::sleep(Duration::from_millis(2));
                let made = presented.count();
                in_a_row = if made - shown == 1 { in_a_row + 1 } else { 0 };
                if in_a_row == 10 {
                    break;
                }
                chain.shows_one();
                presented.wait_for(made + 1);
            }
            assert_eq!(in_a_row == 10, period, "{in_a_row} frames in a row");
        },
    );
}

/// A window starts its frames late before their refresh by what they take (ADR-0514): one
/// whose device tells nothing by the time until it presents them, and one whose device tells
/// that the GPU takes half a refresh that much sooner. A display whose period the system does
/// not name has no refresh to be late for.
///
/// Red-check: leave `Win32Surface::frame_gpu_time_notify` to its default, and both start as
/// late.
#[test]
fn a_window_starts_its_frames_as_late_as_what_they_take_allows() {
    let [(untold, every), (told, _)] = [false, true].map(typical_start);
    if let Some(every) = every {
        assert!(untold > every / 2, "{untold:?} of {every:?}");
        assert!(told + every / 4 < untold, "{told:?}, not {untold:?}");
    } else {
        assert!(untold.max(told) < Duration::from_millis(5), "{told:?}");
    }
}

/// The windows an application left open are gone with the loop that ran them: another loop on
/// the same thread hears nothing of them.
#[test]
fn a_window_is_gone_with_its_loop() {
    use windows::Win32::UI::WindowsAndMessaging::IsWindow;

    let drawn = Drawn::default();
    let handle = Arc::new(AtomicUsize::new(0));
    run(
        {
            let (drawn, handle) = (drawn.clone(), Arc::clone(&handle));
            move |_, owner| {
                let chain = StandInChain::new(FrameLatency::Balanced);
                let window = open_animated(owner, &drawn, &chain);
                handle.store(hwnd_of(window.as_ref()).0 as usize, Ordering::SeqCst);
                chain
            }
        },
        move |_chain| {
            drawn.wait_for(1);
        },
    );
    let hwnd = HWND(handle.load(Ordering::SeqCst) as *mut _);
    // SAFETY: a query, which a handle of no window answers false.
    let alive = unsafe { IsWindow(Some(hwnd)) }.as_bool();
    assert!(!alive, "the window outlived its loop");
}

/// How long after the chain let go of a frame a window starts its next one, once the frames
/// before taught it, and the refresh period of its display: a window without work of its own,
/// whose GPU takes half a refresh for each frame where it is `timed`.
fn typical_start(timed: bool) -> (Duration, Option<Duration>) {
    let (drawn, presented) = (Drawn::default(), Drawn::default());
    let chain = StandInChain::new(FrameLatency::Balanced);
    let (result, started) = std::sync::mpsc::channel();
    run(
        {
            let presented = presented.clone();
            move |_, owner| {
                let told = chain.told(FrameLatency::Balanced);
                let period = Rc::new(Cell::new(None));
                let gpu = Rc::clone(&period);
                let window = open_drawing(owner, &drawn, told, move |target, redraw| {
                    let frame = frame(presented.count() + 1);
                    target.frame_sent_notify(frame);
                    target.pre_present_notify(Some(frame), SwapChainStatistics::None);
                    if let Some(every) = gpu.get().filter(|_| timed) {
                        let time = GpuFrameTime::new(frame.epoch, every / 2);
                        target.frame_gpu_time_notify(time);
                    }
                    presented.0.fetch_add(1, Ordering::SeqCst);
                    redraw.request_redraw();
                });
                period.set(refresh_period(owner, window.as_ref()));
                (chain, period.get())
            }
        },
        move |(chain, period): (StandInChain, Option<Duration>)| {
            presented.wait_for(1);
            let every = period.unwrap_or(Duration::from_millis(16));
            let mut refresh = Instant::now();
            let mut waits: Vec<Duration> = (0..100)
                .map(|_| {
                    std::thread::sleep(refresh.saturating_duration_since(Instant::now()));
                    refresh = Instant::now() + every;
                    let before = presented.count();
                    chain.shows_one();
                    presented.wait_for(before + 1)
                })
                .collect();
            let learned = &mut waits[70..];
            learned.sort_unstable();
            let _ = result.send((learned[learned.len() / 2], period));
        },
    );
    started.recv().expect("the refreshes were counted")
}

/// The refresh period of the display `window` is on, where the system names it.
fn refresh_period(owner: &OwnerPlatform, window: &dyn HostWindow) -> Option<Duration> {
    let displays = owner.display_snapshot().expect("the displays");
    let on = window.state().outer.position()?.display();
    (displays.get(on)?.refresh_period).map(flui_platform::RefreshPeriod::get)
}

/// The refresh a window's frames are due after is one its own swap chain showed a
/// present at: another display's come at other times. Another chain has told none, nor
/// has one whose statistics start anew, as they do where its window moves to a display.
///
/// Red-check: hand what the statistics name to the presentation reports alone, and the
/// window knows of no refresh; or keep the last one through a disjoint read.
#[test]
fn a_chains_own_statistics_tell_when_a_refresh_began() {
    use flui_platform::{DxgiFrameStatistics, DxgiShown, DxgiStatistics};
    use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};

    run(
        |_, owner| {
            let window = open(owner, "shown", &Drawn::default(), || {});
            let (target, hwnd) = (window.surface_target(), hwnd_of(window.as_ref()));
            let told = || {
                super::proc::with_window_context(hwnd, "a refresh", |context| {
                    context.frame_room.refreshed()
                })
                .flatten()
            };
            let chains = [FrameLatency::Balanced; 2].map(StandInChain::new);
            target.swap_chain_notify(Some(chains[0].told(FrameLatency::Balanced)));
            let presents = |number, shown| {
                let made = u32::try_from(number - 1).expect("a few frames");
                let read = SwapChainStatistics::Dxgi(DxgiStatistics::new(made, shown));
                target.pre_present_notify(Some(frame(number)), read);
            };
            presents(1, DxgiShown::Nothing);
            assert_eq!(told(), None, "no present was shown");

            let (mut now, mut frequency) = (0, 0);
            // SAFETY: each call writes one `i64` through a pointer to a live local.
            unsafe {
                QueryPerformanceCounter(&raw mut now).expect("the counter");
                QueryPerformanceFrequency(&raw mut frequency).expect("its rate");
            }
            let shown = (Instant::now().checked_sub(Duration::from_secs(2)))
                .expect("the machine runs for longer");
            let first = DxgiFrameStatistics::new(1, 100, now - 2 * frequency);
            presents(2, DxgiShown::Present(first));
            let at = told().expect("the first present was shown");
            assert!(at.max(shown) - at.min(shown) < PROMPT, "two seconds ago");
            presents(3, DxgiShown::Disjoint);
            assert_eq!(told(), None, "the statistics start anew");
            let next = DxgiFrameStatistics::new(3, 200, now - frequency);
            presents(4, DxgiShown::Present(next));
            assert!(told().is_some(), "a present was shown there");

            target.swap_chain_notify(Some(chains[1].told(FrameLatency::Balanced)));
            assert_eq!(told(), None, "another chain");
        },
        |()| {},
    );
}

/// An animated window draws a frame for each present that leaves its chain and
/// none before, and another window draws while it waits. A chain that lets go
/// of none holds the frame for its grace.
///
/// Red-check: dispatch the held paint, and the other window's frame waits in
/// the first one's procedure.
#[test]
fn the_loop_holds_a_paint_back_for_its_swap_chain() {
    let (drawn, others) = (Drawn::default(), Drawn::default());
    let chain = StandInChain::new(FrameLatency::Low);
    run(
        {
            let (drawn, others) = (drawn.clone(), others.clone());
            move |_, owner| {
                open_animated(owner, &drawn, &chain);
                let other = open(owner, "other", &others, || {});
                let requester = other.redraw_requester();
                (chain, requester)
            }
        },
        move |(chain, other): (StandInChain, Arc<dyn RedrawRequester>)| {
            // The window's own first frame may precede the chain's.
            drawn.wait_for(1);
            std::thread::sleep(PROMPT / 2);
            let first = drawn.count();
            for frame in first..first + 3 {
                let before = others.count();
                other.request_redraw();
                assert!(others.wait_for(before + 1) < PROMPT, "the other window");
                std::thread::sleep(Duration::from_millis(50));
                assert_eq!(drawn.count(), frame, "the chain is full");
                chain.shows_one();
                assert!(drawn.wait_for(frame + 1) < PROMPT, "the present left");
            }
            let waited = drawn.wait_for(first + 4);
            assert!(
                (PROMPT..HOLD_GRACE * 2).contains(&waited),
                "a chain that shows nothing held the frame for {waited:?}"
            );
        },
    );
}

/// A loop the application runs of its own (a message box, a drag) finds the
/// paint the main loop held back, wherever that loop starts: in a message, posted
/// or sent, or where the main loop asks for a deadline. The window then waits for
/// its chain itself and answers the messages other threads send meanwhile. A
/// loop inside a frame starts once in a window opened before the animated one and
/// once in a window opened after it, since the system asks for their paints in an
/// order of its own.
///
/// Red-check: keep the paint held in the class's procedure, or while the
/// application is asked for its deadline, and the loop inside paints nothing.
#[test]
fn a_loop_of_the_applications_paints_what_was_held_back() {
    /// Where the loop starts, asked for by its place from 1.
    const PLACES: [&str; 4] = [
        "a frame of an earlier window",
        "a frame of a later window",
        "a request to close, sent",
        "the query of a deadline",
    ];
    let (drawn, nested) = (Drawn::default(), Drawn::default());
    let asked = Arc::new(AtomicUsize::new(0));
    let chain = StandInChain::new(FrameLatency::Low);
    // Counts the loop as it starts, and again once it drew the window.
    let run_loop = {
        let (drawn, nested, asked) = (drawn.clone(), nested.clone(), Arc::clone(&asked));
        move |place: usize| {
            if asked
                .compare_exchange(place, 0, Ordering::SeqCst, Ordering::SeqCst)
                .is_err()
            {
                return;
            }
            nested.0.fetch_add(1, Ordering::SeqCst);
            let (before, started) = (drawn.count(), Instant::now());
            while drawn.count() == before && started.elapsed() < PROMPT {
                dispatch_next();
            }
            if drawn.count() > before {
                nested.0.fetch_add(1, Ordering::SeqCst);
            }
        }
    };
    run(
        {
            let drawn = drawn.clone();
            move |log, owner| {
                let nesting = |title, place| {
                    let handler = RecordingWindowHandler::new();
                    let (in_frame, in_close) = (run_loop.clone(), run_loop.clone());
                    handler.react_to_frame(move |_| in_frame(place));
                    handler.react_to_close_request(move || {
                        in_close(3);
                        CloseDecision::KeepOpen
                    });
                    owner
                        .open_window(WindowOptions::default().title(title), handler)
                        .expect("a window opens")
                        .try_ready()
                        .expect("at once")
                };
                let earlier = nesting("earlier", 1).redraw_requester();
                let animated = address(open_animated(owner, &drawn, &chain).as_ref());
                let later = nesting("later", 2);
                log.answer_deadline_with(move || {
                    run_loop(4);
                    None
                });
                let redraws = [earlier, later.redraw_requester()];
                (chain, redraws, animated, address(later.as_ref()))
            }
        },
        move |(chain, redraws, animated, later): (
            StandInChain,
            [Arc<dyn RedrawRequester>; 2],
            usize,
            usize,
        )| {
            drawn.wait_for(1);
            for (place, name) in PLACES.iter().enumerate() {
                std::thread::sleep(PROMPT / 2);
                let before = drawn.count();
                asked.store(place + 1, Ordering::SeqCst);
                match redraws.get(place) {
                    Some(redraw) => redraw.request_redraw(),
                    None if place == 2 => send_and_return(later, WM_CLOSE),
                    None => send_and_return(later, WM_NULL),
                }
                nested.wait_for(place * 2 + 1);
                std::thread::sleep(Duration::from_millis(50));
                assert_eq!(drawn.count(), before, "{name}: the chain is full");
                assert!(answers_a_sent_message(animated), "{name}: it waits deaf");
                chain.shows_one();
                assert!(drawn.wait_for(before + 1) < PROMPT, "{name}");
                assert!(
                    nested.wait_for(place * 2 + 2) < PROMPT,
                    "{name}: drawn by the loop inside"
                );
            }
        },
    );
}

/// The main loop gives a hidden paint back before any code but its own runs: a
/// message sent while it looks for its next one, and one it dispatches past
/// FLUI's window procedures, here a timer's. The first is sent as the queue hands
/// the loop a paint, so the look after it finds the message with the paint hidden.
///
/// Red-check: keep the paint hidden in the class's procedure, or while a message
/// is dispatched.
#[test]
fn no_other_code_runs_while_the_loop_hides_a_paint() {
    /// What each kind of code saw, by its place: how often it ran, and how often
    /// with a paint hidden.
    static SENT: [AtomicUsize; 2] = [AtomicUsize::new(0), AtomicUsize::new(0)];
    static TIMER: [AtomicUsize; 2] = [AtomicUsize::new(0), AtomicUsize::new(0)];
    /// The paints the queue handed the loop, and the messages sent for them.
    static PAINTS: AtomicUsize = AtomicUsize::new(0);
    static SENT_FOR: AtomicUsize = AtomicUsize::new(0);

    fn look([ran, hidden]: &[AtomicUsize; 2]) {
        hidden.fetch_add(usize::from(hides_a_paint()), Ordering::SeqCst);
        ran.fetch_add(1, Ordering::SeqCst);
    }
    extern "system" fn on_timer(_: HWND, _: u32, _: usize, _: u32) {
        os_entry("a test's timer", (), AfterPanic::Abort, || look(&TIMER));
    }
    /// Keeps the loop inside its look for a paint until a message was sent for it.
    #[expect(unsafe_code, reason = "a hook reads the message it is lent")]
    extern "system" fn on_message(code: i32, removed: WPARAM, message: LPARAM) -> LRESULT {
        os_entry("a test's hook", (), AfterPanic::Abort, || {
            // SAFETY: with a code of zero or more `message` points at the message
            // the queue hands over, for the length of the call.
            let paints = code >= 0 && unsafe { (*(message.0 as *const MSG)).message } == WM_PAINT;
            if paints {
                let paint = PAINTS.fetch_add(1, Ordering::SeqCst) + 1;
                let started = Instant::now();
                while SENT_FOR.load(Ordering::SeqCst) < paint && started.elapsed() < PROMPT {
                    std::thread::yield_now();
                }
            }
        });
        // SAFETY: hands on what the system lent this hook, within its call.
        unsafe { CallNextHookEx(None, code, removed, message) }
    }

    let drawn = Drawn::default();
    let chain = StandInChain::new(FrameLatency::Low);
    run(
        move |_, owner| {
            open_animated(owner, &drawn, &chain);
            let handler = RecordingWindowHandler::new();
            handler.react_to_close_request(|| {
                look(&SENT);
                CloseDecision::KeepOpen
            });
            let asked = owner
                .open_window(WindowOptions::default().title("asked to close"), handler)
                .expect("a window opens")
                .try_ready()
                .expect("at once");
            start_timer(on_timer);
            hook_messages(on_message);
            (chain, address(asked.as_ref()))
        },
        move |(_chain, asked): (StandInChain, usize)| {
            let started = Instant::now();
            let ran = |code: &[AtomicUsize; 2]| code[0].load(Ordering::SeqCst);
            while ran(&SENT) < 10 || ran(&TIMER) < 10 {
                assert!(
                    started.elapsed() < Duration::from_secs(20),
                    "too few: {SENT:?}, {TIMER:?}"
                );
                if ran(&SENT) >= 10 {
                    // A message for every paint would keep the timer, whose
                    // messages come last, from ever being served.
                    SENT_FOR.store(usize::MAX, Ordering::SeqCst);
                } else if SENT_FOR.load(Ordering::SeqCst) < PAINTS.load(Ordering::SeqCst) {
                    send_and_return(asked, WM_CLOSE);
                    SENT_FOR.fetch_add(1, Ordering::SeqCst);
                } else {
                    std::thread::yield_now();
                }
            }
            for (what, [_, hidden]) in [("sent", &SENT), ("timer", &TIMER)] {
                assert_eq!(
                    hidden.load(Ordering::SeqCst),
                    0,
                    "{what}: a paint was hidden"
                );
            }
        },
    );
}

/// A chain that shows nothing keeps a loop that is not the main one from its
/// input for no longer than a slice at a time, though the paint is the window's
/// for all of the grace.
///
/// Red-check: wait the whole grace in the procedure, and one message takes a
/// second.
#[test]
fn a_full_chain_leaves_another_loop_its_input() {
    let platform = WindowsPlatform::try_new().expect("native platform");
    let (drawn, chain) = (Drawn::default(), StandInChain::new(FrameLatency::Low));
    let handler = RecordingWindowHandler::new();
    let window = platform
        .open_window(WindowOptions::default(), Rc::clone(&handler) as _)
        .expect("a window opens");
    keep_on_top(window.as_ref());
    let target = window.surface_target();
    target.swap_chain_notify(Some(chain.told(FrameLatency::Low)));
    target.pre_present_notify(None, SwapChainStatistics::None);
    handler.react_to_frame({
        let drawn = drawn.clone();
        move |_| {
            drawn.0.fetch_add(1, Ordering::SeqCst);
        }
    });
    window.redraw_requester().request_redraw();
    let (started, mut slowest) = (Instant::now(), Duration::ZERO);
    while drawn.count() == 0 {
        assert!(started.elapsed() < HOLD_GRACE * 10, "it never drew");
        let turn = Instant::now();
        dispatch_next();
        slowest = slowest.max(turn.elapsed());
    }
    let waited = started.elapsed();
    assert!(waited > HOLD_GRACE / 2, "it drew after {waited:?}");
    assert!(slowest < PROMPT, "one message took {slowest:?}");
    window.close_for_cleanup();
}

/// A paint that waits in the window's procedure for the room of a frame on another
/// thread, or of a tick, starts as that ends without a present, which no signal
/// says. The tick has its room as soon as the window is done with its last frame.
///
/// Red-check: count the end alone in `Win32Surface::frames_settled_notify` or in
/// `tick_settled_notify`, and each frame waits the rest of its slice; leave a
/// frame started once its wake returned, and the tick has none.
#[test]
fn what_ends_without_a_present_ends_the_wait_for_its_room() {
    const FRAMES: usize = 10;
    let platform = WindowsPlatform::try_new().expect("native platform");
    let (drawn, chain) = (Drawn::default(), StandInChain::new(FrameLatency::Low));
    let handler = RecordingWindowHandler::new();
    let window = platform
        .open_window(WindowOptions::default(), Rc::clone(&handler) as _)
        .expect("a window opens");
    keep_on_top(window.as_ref());
    handler.react_to_frame({
        let drawn = drawn.clone();
        move |_| {
            drawn.0.fetch_add(1, Ordering::SeqCst);
        }
    });
    let (target, redraw) = (window.surface_target(), window.redraw_requester());
    target.swap_chain_notify(Some(chain.told(FrameLatency::Low)));
    let mut waited = Duration::ZERO;
    for number in 1..=FRAMES {
        let tick = number.is_multiple_of(2);
        if tick {
            assert!(target.tick_has_room(PROMPT), "no frame is under way");
        } else {
            target.frame_sent_notify(frame(number));
        }
        let before = drawn.count();
        redraw.request_redraw();
        let target = Arc::clone(&target);
        let ended = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(10));
            if tick {
                target.tick_settled_notify();
            } else {
                target.frames_settled_notify(Some(frame(number)));
            }
            Instant::now()
        });
        while drawn.count() == before {
            dispatch_next();
        }
        waited += Instant::now().duration_since(ended.join().expect("it ends the frame"));
    }
    assert!(
        waited < Duration::from_millis(20) * u32::try_from(FRAMES).expect("a few"),
        "{FRAMES} frames waited {waited:?} for room they had"
    );
    window.close_for_cleanup();
}

/// A deadline is met by a window with nothing to paint, though its chain was full
/// when the loop went to sleep: the present left since, and no paint waits for the
/// chain to say so.
///
/// Red-check: hold a deadline back for every window whose chain is full, and it
/// comes a whole grace late.
#[test]
fn a_deadline_is_met_after_the_present_before_it_left() {
    const LATER: Duration = Duration::from_millis(150);
    let drawn = Drawn::default();
    let chain = StandInChain::new(FrameLatency::Low);
    run(
        {
            let drawn = drawn.clone();
            move |log, owner| {
                let due = Rc::new(Cell::new(None));
                log.answer_deadline_with({
                    let due = Rc::clone(&due);
                    move || due.get()
                });
                open_presenting(owner, &drawn, &chain, move |_| {
                    due.set(Some(web_time::Instant::now() + LATER));
                });
                chain
            }
        },
        move |chain| {
            drawn.wait_for(1);
            std::thread::sleep(PROMPT / 2);
            // The present of the frame before leaves while the loop sleeps.
            for _deadline in 0..3 {
                let before = drawn.count();
                chain.shows_one();
                let waited = drawn.wait_for(before + 1);
                assert!(waited < PROMPT, "the deadline came after {waited:?}");
                std::thread::sleep(LATER / 5);
            }
        },
    );
}

/// A deadline that moves with each answer does not wake the loop while the only
/// window waits for its chain.
///
/// Red-check: arm the wake deadline whatever the windows wait for, and the loop
/// asks for it hundreds of times.
#[test]
fn a_moving_deadline_sleeps_while_the_window_waits_for_its_chain() {
    let drawn = Drawn::default();
    let asked = Arc::new(AtomicUsize::new(0));
    let chain = StandInChain::new(FrameLatency::Low);
    run(
        {
            let (drawn, asked) = (drawn.clone(), Arc::clone(&asked));
            move |log, owner| {
                log.answer_deadline_with(move || {
                    asked.fetch_add(1, Ordering::SeqCst);
                    Some(web_time::Instant::now() + Duration::from_millis(1))
                });
                open_animated(owner, &drawn, &chain);
                chain
            }
        },
        move |chain| {
            drawn.wait_for(1);
            std::thread::sleep(PROMPT / 2);
            let (first, before) = (drawn.count(), asked.load(Ordering::SeqCst));
            std::thread::sleep(PROMPT / 2);
            assert_eq!(drawn.count(), first, "the chain is full");
            let asked = asked.load(Ordering::SeqCst) - before;
            assert!(asked <= 5, "the loop woke {asked} times");
            chain.shows_one();
            assert!(drawn.wait_for(first + 1) < PROMPT);
        },
    );
}

/// A step of a live resize draws at once, in its own message, so its frame waits
/// for the chain there: the window takes its new size with the content drawn for
/// it, one step per present. A chain that shows nothing holds a step no longer
/// than a slice, and the window draws once it has room.
///
/// Red-check: draw without the wait, and the frame presents past the chain's
/// depth.
#[test]
fn a_live_resize_waits_for_its_chain_in_its_own_message() {
    let platform = WindowsPlatform::try_new().expect("native platform");
    let (drawn, chain) = (Drawn::default(), StandInChain::new(FrameLatency::Low));
    let handler = RecordingWindowHandler::new();
    let window = platform
        .open_window(WindowOptions::default(), Rc::clone(&handler) as _)
        .expect("a window opens");
    keep_on_top(window.as_ref());
    let target = window.surface_target();
    target.swap_chain_notify(Some(chain.told(FrameLatency::Low)));
    let in_step = Rc::new(Cell::new(false));
    handler.react_to_frame({
        let (drawn, in_step) = (drawn.clone(), Rc::clone(&in_step));
        move |request| {
            drawn.0.fetch_add(1, Ordering::SeqCst);
            in_step.set(request.resize_step);
            target.pre_present_notify(None, SwapChainStatistics::None);
        }
    });
    let hwnd = hwnd_of(window.as_ref());
    let resize = |to: isize| {
        let started = Instant::now();
        send(hwnd, WM_SIZE, SIZE_RESTORED as usize, (300 << 16) | to);
        started.elapsed()
    };
    send(hwnd, WM_ENTERSIZEMOVE, 0, 0);
    assert!(resize(400) < PROMPT, "the chain has room");
    assert_eq!(drawn.count(), 1);
    std::thread::scope(|scope| {
        scope.spawn(|| {
            std::thread::sleep(Duration::from_millis(15));
            chain.shows_one();
        });
        let step = resize(410);
        assert!(step < PROMPT, "the step took {step:?}");
        assert_eq!(drawn.count(), 2, "in its own message");
        assert!(in_step.get(), "and says so");
    });
    let step = resize(420);
    assert!(step < PROMPT, "a step without room took {step:?}");
    assert_eq!(drawn.count(), 2, "the chain is full");
    chain.shows_one();
    let started = Instant::now();
    while drawn.count() == 2 {
        assert!(started.elapsed() < PROMPT, "the last size is never drawn");
        dispatch_next();
    }
    assert!(!in_step.get(), "its paint is no step of the resize");
    send(hwnd, WM_EXITSIZEMOVE, 0, 0);
    window.close_for_cleanup();
}

/// A step of a live resize ends once the display shows its frame, though the
/// chain takes another: the window has its next size right after a refresh, and
/// the frame of that size reaches the next one. Its chain holds two presents, or
/// the wait for room would do. A frame drawn between two steps is on the screen
/// before the window takes the next size, and a paint of the window's own waits
/// for no display.
///
/// Red-check: return as the frame is presented, and the content follows the
/// window's edge two refreshes behind; take the size without a look, and the frame
/// drawn between is shown with it.
#[test]
fn a_step_of_a_live_resize_ends_with_its_frame_shown() {
    let window = ResizedWindow::open();
    // The display shows a frame a while after it is drawn. A loaded machine may
    // make that longer than a step waits, so some steps may end before.
    let shown_in = |frame: usize, drag: &dyn Fn()| {
        let shown = AtomicBool::new(false);
        std::thread::scope(|scope| {
            scope.spawn(|| {
                window.drawn.wait_for(frame);
                std::thread::sleep(PROMPT / 25);
                shown.store(true, Ordering::SeqCst);
                window.chain.shows_one();
            });
            drag();
            shown.load(Ordering::SeqCst)
        })
    };
    let ended_shown = (0..20).filter(|step| {
        let before = window.drawn.count();
        shown_in(before + 1, &|| {
            window.step(400 + 10 * step);
            assert_eq!(window.drawn.count(), before + 1, "one frame a step");
        })
    });
    assert_eq!(ended_shown.take(3).count(), 3, "steps that ended shown");

    let paint = || {
        let (before, started) = (window.drawn.count(), Instant::now());
        window.shown.redraw_requester().request_redraw();
        while window.drawn.count() == before {
            assert!(started.elapsed() < PROMPT, "the paint never came");
            dispatch_next();
        }
        started.elapsed()
    };
    let quickest = (0..3).map(|_| {
        let took = paint();
        window.chain.shows_one();
        window.sizing(400);
        took
    });
    let quickest = quickest.min().expect("three paints");
    assert!(quickest < SLICE, "a paint takes {quickest:?}");
    let next_size_waits = (0..20).any(|_| {
        window.sizing(410);
        paint();
        shown_in(window.drawn.count(), &|| window.sizing(420))
    });
    assert!(next_size_waits, "for the frame of the paint");
    window.close();
}

/// A chain whose display does not answer holds a step for a slice, and not the
/// step after it. Another chain is asked again.
///
/// Red-check: wait at every step, or count a wait skipped in `WM_SIZING` as a
/// step, and the second one takes a slice too; keep the skipped waits over a new
/// chain, and its first step takes none.
#[test]
fn a_display_that_does_not_answer_holds_no_two_steps_in_a_row() {
    let window = ResizedWindow::open();
    let after_silence = (0..3).map(|round| {
        let silent = StandInChain::new(FrameLatency::Balanced);
        let target = window.shown.surface_target();
        target.swap_chain_notify(Some(silent.told(FrameLatency::Balanced)));
        let took = window.step(400 + 20 * round);
        assert!(took >= SLICE, "round {round}: the step took {took:?}");
        assert!(took < PROMPT, "round {round}: the step took {took:?}");
        window.step(410 + 20 * round)
    });
    let quickest = after_silence.min().expect("three rounds");
    assert!(quickest < SLICE, "the step after took {quickest:?}");
    assert_eq!(window.drawn.count(), 6, "one frame a step");
    window.close();
}

/// A step that waits for the display while the renderer draws a tick ends as the
/// tick shows nothing, which no signal says.
///
/// Red-check: let the end of a tick end the wait of a frame alone, and the step
/// takes its slice.
#[test]
fn a_tick_that_shows_nothing_ends_the_wait_for_the_display() {
    let window = ResizedWindow::open();
    let target = window.shown.surface_target();
    let drawn_for = Duration::from_millis(10);
    let waits = (0..5).map(|_| {
        let chain = StandInChain::new(FrameLatency::Balanced);
        target.swap_chain_notify(Some(chain.told(FrameLatency::Balanced)));
        assert!(target.tick_has_room(PROMPT), "no frame is under way");
        let started = Instant::now();
        std::thread::scope(|scope| {
            scope.spawn(|| {
                std::thread::sleep(drawn_for);
                target.tick_settled_notify();
            });
            window.sizing(400);
            started.elapsed()
        })
    });
    let quickest = waits.min().expect("five waits");
    assert!(
        (drawn_for..SLICE).contains(&quickest),
        "the step took {quickest:?}"
    );
    window.close();
}

/// The longest a step of a resize waits for room and for the display.
const SLICE: Duration = Duration::from_millis(50);

/// A window inside a resize, over a chain that holds two presents, whose frames
/// each present.
struct ResizedWindow {
    shown: Rc<dyn HostWindow>,
    drawn: Drawn,
    chain: StandInChain,
    _platform: WindowsPlatform,
}

impl ResizedWindow {
    fn open() -> Self {
        let platform = WindowsPlatform::try_new().expect("native platform");
        let (drawn, chain) = (Drawn::default(), StandInChain::new(FrameLatency::Balanced));
        let handler = RecordingWindowHandler::new();
        let shown = platform
            .open_window(WindowOptions::default(), Rc::clone(&handler) as _)
            .expect("a window opens");
        keep_on_top(shown.as_ref());
        let target = shown.surface_target();
        target.swap_chain_notify(Some(chain.told(FrameLatency::Balanced)));
        handler.react_to_frame({
            let drawn = drawn.clone();
            move |_| {
                target.pre_present_notify(None, SwapChainStatistics::None);
                drawn.0.fetch_add(1, Ordering::SeqCst);
            }
        });
        send(hwnd_of(shown.as_ref()), WM_ENTERSIZEMOVE, 0, 0);
        Self {
            shown,
            drawn,
            chain,
            _platform: platform,
        }
    }

    /// The user is about to make the window `width` wide.
    fn sizing(&self, width: i32) {
        let mut edges = RECT {
            right: width,
            bottom: 300,
            ..RECT::default()
        };
        let edges = std::ptr::from_mut(&mut edges) as isize;
        let hwnd = hwnd_of(self.shown.as_ref());
        send(hwnd, WM_SIZING, WMSZ_RIGHT as usize, edges);
    }

    /// One step of the resize, to `width`. Answers how long it took.
    fn step(&self, width: i32) -> Duration {
        let started = Instant::now();
        self.sizing(width);
        let size = (300 << 16) | width as isize;
        let hwnd = hwnd_of(self.shown.as_ref());
        send(hwnd, WM_SIZE, SIZE_RESTORED as usize, size);
        started.elapsed()
    }

    fn close(self) {
        send(hwnd_of(self.shown.as_ref()), WM_EXITSIZEMOVE, 0, 0);
        self.shown.close_for_cleanup();
    }
}

/// A window that shows nothing waits for no room: its frame runs the
/// application's timers and draws nothing, and the present of the frame before
/// may never leave a chain nobody looks at.
///
/// Red-check: hold back the frame of every window whose chain is full, and the
/// minimized one is asked for none.
#[test]
fn a_minimized_window_waits_for_no_room() {
    let platform = WindowsPlatform::try_new().expect("native platform");
    let (drawn, chain) = (Drawn::default(), StandInChain::new(FrameLatency::Low));
    let handler = RecordingWindowHandler::new();
    let window = platform
        .open_window(WindowOptions::default(), Rc::clone(&handler) as _)
        .expect("a window opens");
    keep_on_top(window.as_ref());
    let target = window.surface_target();
    target.swap_chain_notify(Some(chain.told(FrameLatency::Low)));
    handler.react_to_frame({
        let drawn = drawn.clone();
        move |_| {
            if drawn.0.fetch_add(1, Ordering::SeqCst) == 0 {
                target.pre_present_notify(None, SwapChainStatistics::None);
            }
        }
    });
    let hwnd = hwnd_of(window.as_ref());
    send(hwnd, WM_PAINT, 0, 0);
    assert_eq!(drawn.count(), 1, "the chain has room");
    send(hwnd, WM_PAINT, 0, 0);
    assert_eq!(drawn.count(), 1, "the chain is full");
    window
        .admit_and_apply(WindowCommand::SetMode(WindowMode::Minimized))
        .expect("a window is minimized");
    assert!(!window.state().is_seen(), "the window shows nothing");
    let before = drawn.count();
    send(hwnd, WM_PAINT, 0, 0);
    assert_eq!(drawn.count(), before + 1, "its frame started at once");
    window.close_for_cleanup();
}

/// A window with nothing to paint serves a deadline at any time, whatever its
/// chain holds: the loop sleeps no longer for it.
///
/// Red-check: hold a deadline back for every window whose chain is full.
#[test]
fn a_window_with_nothing_to_paint_holds_no_deadline_back() {
    let platform = WindowsPlatform::try_new().expect("native platform");
    let chain = StandInChain::new(FrameLatency::Low);
    let window = platform
        .open_window(WindowOptions::default(), RecordingWindowHandler::new())
        .expect("a window opens");
    keep_on_top(window.as_ref());
    let target = window.surface_target();
    target.swap_chain_notify(Some(chain.told(FrameLatency::Low)));
    target.pre_present_notify(None, SwapChainStatistics::None);
    let windows = &platform.owner().windows;
    assert!(
        windows
            .paint_without_room(hwnd_of(window.as_ref()))
            .is_some(),
        "the chain is full"
    );
    assert_eq!(windows.first_frame_hold(&[]), Some(FrameHold::Free));
    window.close_for_cleanup();
}

/// Have the messages of this thread call `on_timer` every ten milliseconds, as
/// long as the thread lives.
#[expect(unsafe_code, reason = "a timer of the test's")]
fn start_timer(on_timer: unsafe extern "system" fn(HWND, u32, usize, u32)) {
    // SAFETY: a timer of no window, whose callback is a function of the test's
    // and reads statics alone.
    let timer = unsafe { SetTimer(None, 0, USER_TIMER_MINIMUM, Some(on_timer)) };
    assert_ne!(timer, 0, "the system gives a timer");
}

/// Call `on_message` with each message this thread's queue hands over, until the
/// thread ends.
#[expect(unsafe_code, reason = "a hook of the test's thread")]
fn hook_messages(on_message: unsafe extern "system" fn(i32, WPARAM, LPARAM) -> LRESULT) {
    // SAFETY: a hook on this thread alone, whose callback is a function of the
    // test's and reads what it is lent within its call.
    unsafe { SetWindowsHookExW(WH_GETMESSAGE, Some(on_message), None, GetCurrentThreadId()) }
        .expect("the thread takes a hook");
}

/// Send window `hwnd` of another thread a message, and wait for no answer.
#[expect(unsafe_code, reason = "a message to a window of the test's")]
fn send_and_return(hwnd: usize, message: u32) {
    // SAFETY: a message with no parameters; the call takes no pointer.
    unsafe {
        SendNotifyMessageW(
            HWND(hwnd as *mut std::ffi::c_void),
            message,
            WPARAM(0),
            LPARAM(0),
        )
    }
    .expect("the window takes a message");
}

/// Send the test's own window a message, as the system does.
#[expect(unsafe_code, reason = "a message to a window of the test's")]
fn send(hwnd: HWND, message: u32, wparam: usize, lparam: isize) {
    // SAFETY: the messages carry plain integers, to a window of this thread.
    let _ = unsafe { SendMessageW(hwnd, message, Some(WPARAM(wparam)), Some(LPARAM(lparam))) };
}

/// Dispatch the next message of this thread's queue, as a loop of the application's
/// own does.
#[expect(
    unsafe_code,
    reason = "pumps the test thread's own Win32 message queue"
)]
fn dispatch_next() {
    let mut message = MSG::default();
    // SAFETY: `message` is a live local, and the messages are this thread's
    // own, for windows it created.
    unsafe {
        if PeekMessageW(&raw mut message, None, 0, 0, PM_REMOVE).as_bool() {
            DispatchMessageW(&raw const message);
        }
    }
}

/// Whether the window `hwnd` of another thread answers a message sent to it.
#[expect(unsafe_code, reason = "a message to a window of the test's")]
fn answers_a_sent_message(hwnd: usize) -> bool {
    // SAFETY: a message with no parameters; the call takes no pointer.
    let answer = unsafe {
        SendMessageTimeoutW(
            HWND(hwnd as *mut std::ffi::c_void),
            WM_NULL,
            WPARAM(0),
            LPARAM(0),
            SMTO_NORMAL,
            200,
            None,
        )
    };
    answer.0 != 0
}

fn hwnd_of(window: &dyn HostWindow) -> HWND {
    (window as &dyn std::any::Any)
        .downcast_ref::<super::WindowsWindow>()
        .expect("a Win32 window")
        .hwnd()
}

/// The handle of `window`, to send to it from another thread.
fn address(window: &dyn HostWindow) -> usize {
    hwnd_of(window).0 as usize
}
