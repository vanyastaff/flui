//! When a Win32 window's frame starts while its swap chain is full (ADR-0495),
//! on real windows with a semaphore in place of the chain's signal: held back
//! by the main loop, which serves the other windows meanwhile, and waited for
//! in the window's procedure where another loop dispatches the paint.

use crate::hold::hold_for;
use flui_foundation::testing::try_eventually;
use std::cell::{Cell, RefCell};
use std::num::NonZeroU32;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use flui_foundation::geometry::Size;
use flui_foundation::sync::CrossThreadMutex;
use flui_foundation::{
    FrameEpoch, FrameLatency, FrameStamp, GpuFrameTime, PresentationAddress, PresentationId,
    SurfaceGeneration, UiRuntimeId,
};
use flui_platform::{
    AspectRatio, CloseDecision, NewSwapChain, RedrawRequester, SettledFrames, SizeConstraints,
    SurfaceTarget, SwapChainStatistics, WindowCommand, WindowLevel, WindowMode, WindowOptions,
};
use flui_testing::window_commands::AdmitAndApply as _;
use flui_testing::window_handler::RecordingWindowHandler;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{GetUpdateRect, ValidateRect};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, DispatchMessageW, GetClientRect, GetWindowRect, MSG, PM_REMOVE, PeekMessageW,
    SIZE_RESTORED, SMTO_NORMAL, SPI_GETDRAGFULLWINDOWS, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOZORDER,
    SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SendMessageTimeoutW, SendMessageW, SendNotifyMessageW,
    SetTimer, SetWindowPos, SetWindowsHookExW, SystemParametersInfoW, USER_TIMER_MINIMUM,
    WH_GETMESSAGE, WM_CLOSE, WM_ENTERSIZEMOVE, WM_EXITSIZEMOVE, WM_NULL, WM_PAINT, WM_SIZE,
    WM_SIZING, WMSZ_RIGHT,
};
use windows::core::BOOL;

use super::resize_step::NextSize;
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
struct FrameCounter(Arc<AtomicUsize>);

impl FrameCounter {
    fn count(&self) -> usize {
        self.0.load(Ordering::SeqCst)
    }

    /// How long until `frames` were drawn: at most ten seconds.
    fn wait_for(&self, frames: usize) -> Duration {
        let started = Instant::now();
        try_eventually(Duration::from_secs(10), || {
            (self.count() >= frames).then_some(())
        })
        .unwrap_or_else(|never| panic!("frame {frames}: {never}, {} drawn", self.count()));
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
    frame_counter: &FrameCounter,
    on_frame: impl Fn() + 'static,
) -> Rc<dyn HostWindow> {
    let handler = RecordingWindowHandler::new();
    let frame_counter = frame_counter.clone();
    handler.react_to_frame(move |_| {
        frame_counter.0.fetch_add(1, Ordering::SeqCst);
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
    frame_counter: &FrameCounter,
    chain: &StandInChain,
    after: impl Fn(&dyn RedrawRequester) + 'static,
) -> Rc<dyn HostWindow> {
    let told = chain.told(FrameLatency::Low);
    open_drawing(owner, frame_counter, told, move |target, redraw| {
        target.pre_present_notify(None, SwapChainStatistics::None);
        after(redraw);
    })
}

/// A window over the swap chain it is `told` of, whose frames each do `frame`.
/// It asked for its first.
fn open_drawing(
    owner: &OwnerPlatform,
    frame_counter: &FrameCounter,
    told: NewSwapChain,
    frame: impl Fn(&dyn SurfaceTarget, &dyn RedrawRequester) + 'static,
) -> Rc<dyn HostWindow> {
    type Presenter = (Arc<dyn SurfaceTarget>, Arc<dyn RedrawRequester>);
    let presenting = Rc::new(Cell::new(None::<Presenter>));
    let window = open(owner, "presenting", frame_counter, {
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
fn open_animated(
    owner: &OwnerPlatform,
    frame_counter: &FrameCounter,
    chain: &StandInChain,
) -> Rc<dyn HostWindow> {
    open_presenting(owner, frame_counter, chain, RedrawRequester::request_redraw)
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
/// ```diff windows
/// src/window/windows/window.rs
/// -        self.room.sent(frame);
/// ```
#[test]
fn a_frame_on_its_way_to_a_present_keeps_its_room() {
    let (frame_counter, sent) = (FrameCounter::default(), FrameCounter::default());
    let chain = StandInChain::new(FrameLatency::Balanced);
    run(
        {
            let sent = sent.clone();
            move |_, owner| {
                let told = chain.told(FrameLatency::Balanced);
                let window = open_drawing(owner, &frame_counter, told, move |target, redraw| {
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
            hold_for(PROMPT / 2);
            assert_eq!(sent.count(), 2, "the chain takes two");
            assert!(!target.tick_has_room(Duration::ZERO), "nor one of a tick's");
            target.pre_present_notify(Some(frame(1)), SwapChainStatistics::None);
            hold_for(PROMPT / 4);
            assert_eq!(sent.count(), 2, "the present is in the chain");
            chain.on_present_left();
            sent.wait_for(3);
            // As the renderer ends a frame it does not present, and as its
            // settlement wakes the window.
            target.frames_settled_notify(SettledFrames::Undrawn(frame(2)));
            redraw.request_redraw();
            sent.wait_for(4);
            hold_for(PROMPT / 2);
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
/// ```diff windows
/// src/window/windows/frames.rs
/// -                    room.on_frame_started(now, period.map(|period| FramePace::of(period, saves)));
/// +                    room.on_frame_started(now, None);
/// ```
#[test]
fn frames_that_fit_a_refresh_start_with_an_empty_chain() {
    let (frame_counter, presented) = (FrameCounter::default(), FrameCounter::default());
    let chain = StandInChain::new(FrameLatency::Balanced);
    run(
        {
            let presented = presented.clone();
            move |_, owner| {
                let told = chain.told(FrameLatency::Balanced);
                let window = open_drawing(owner, &frame_counter, told, move |target, redraw| {
                    target.pre_present_notify(None, SwapChainStatistics::None);
                    presented.0.fetch_add(1, Ordering::SeqCst);
                    redraw.request_redraw();
                });
                (
                    chain,
                    refresh_period(
                        &owner.display_snapshot().expect("the displays"),
                        window.as_ref(),
                    )
                    .is_some(),
                )
            }
        },
        move |(chain, period): (StandInChain, bool)| {
            // A machine that stands still for a frame makes the window take the
            // chain's room for a while: ten frames without that are looked for.
            let mut in_a_row = 0;
            presented.wait_for(1);
            for shown in 0..500 {
                hold_for(Duration::from_millis(2));
                let made = presented.count();
                in_a_row = if made - shown == 1 { in_a_row + 1 } else { 0 };
                if in_a_row == 10 {
                    break;
                }
                chain.on_present_left();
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
/// ```diff windows
/// src/window/windows/window.rs
/// -        self.room.gpu(time);
/// ```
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

    let frame_counter = FrameCounter::default();
    let handle = Arc::new(AtomicUsize::new(0));
    run(
        {
            let (frame_counter, handle) = (frame_counter.clone(), Arc::clone(&handle));
            move |_, owner| {
                let chain = StandInChain::new(FrameLatency::Balanced);
                let window = open_animated(owner, &frame_counter, &chain);
                handle.store(hwnd_of(window.as_ref()).0 as usize, Ordering::SeqCst);
                chain
            }
        },
        move |_chain| {
            frame_counter.wait_for(1);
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
    let (frame_counter, presented) = (FrameCounter::default(), FrameCounter::default());
    let chain = StandInChain::new(FrameLatency::Balanced);
    // When the last frame began, which the window's thread says itself: this one may wake late.
    let begun = Arc::new(CrossThreadMutex::new(Instant::now()));
    let (result, started) = std::sync::mpsc::channel();
    run(
        {
            let (presented, begun) = (presented.clone(), Arc::clone(&begun));
            move |_, owner| {
                let told = chain.told(FrameLatency::Balanced);
                let period = Rc::new(Cell::new(None));
                let gpu = Rc::clone(&period);
                let window = open_drawing(owner, &frame_counter, told, move |target, redraw| {
                    *begun.lock() = Instant::now();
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
                period.set(refresh_period(
                    &owner.display_snapshot().expect("the displays"),
                    window.as_ref(),
                ));
                (chain, period.get())
            }
        },
        move |(chain, period): (StandInChain, Option<Duration>)| {
            presented.wait_for(1);
            let every = period.unwrap_or(Duration::from_millis(16));
            let mut refresh = Instant::now();
            let mut waits: Vec<Duration> = (0..100)
                .map(|_| {
                    // A sleep ends late, which on a fast display is a good part of a refresh:
                    // the next one is due after the refresh, not after the sleep.
                    hold_for(refresh.saturating_duration_since(Instant::now()));
                    refresh = (refresh + every).max(Instant::now());
                    let (before, let_go) = (presented.count(), Instant::now());
                    chain.on_present_left();
                    presented.wait_for(before + 1);
                    begun.lock().saturating_duration_since(let_go)
                })
                .collect();
            let learned = &mut waits[70..];
            learned.sort_unstable();
            let _ = result.send((learned[learned.len() / 2], period));
        },
    );
    started.recv().expect("the refreshes were counted")
}

/// The refresh period of the display among `displays` that `window` is on, where the system
/// names it.
fn refresh_period(
    displays: &flui_platform::DisplaySnapshot,
    window: &dyn HostWindow,
) -> Option<Duration> {
    let on = window.state().outer.position()?.display();
    (displays.get(on)?.refresh_period).map(flui_platform::RefreshPeriod::get)
}

/// The refresh a window's frames are due after is one its own swap chain showed a
/// present at: another display's come at other times. Another chain has told none, nor
/// has one whose statistics start anew, as they do where its window moves to a display.
///
/// Red-check: hand what the statistics name to the presentation reports alone, and the
/// window knows of no refresh; or keep the last one through a disjoint read.
/// ```diff windows
/// src/window/windows/window.rs
/// -        self.room.showed(began);
/// ```
/// ```diff windows
/// src/window/windows/window.rs
/// -            self.room.showed(None);
/// ```
#[test]
fn a_chains_own_statistics_tell_when_a_refresh_began() {
    use flui_platform::{DxgiFrameStatistics, DxgiShown, DxgiStatistics};

    run(
        |_, owner| {
            let window = open(owner, "shown", &FrameCounter::default(), || {});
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

            let (now, frequency) = performance_counter();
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
/// ```diff windows
/// src/owner/windows.rs
/// -                && paints.hold(paint)
/// +                && false
/// +                && paints.hold(paint)
/// ```
#[test]
fn the_loop_holds_a_paint_back_for_its_swap_chain() {
    let (frame_counter, others) = (FrameCounter::default(), FrameCounter::default());
    let chain = StandInChain::new(FrameLatency::Low);
    run(
        {
            let (frame_counter, others) = (frame_counter.clone(), others.clone());
            move |_, owner| {
                open_animated(owner, &frame_counter, &chain);
                let other = open(owner, "other", &others, || {});
                let requester = other.redraw_requester();
                (chain, requester)
            }
        },
        move |(chain, other): (StandInChain, Arc<dyn RedrawRequester>)| {
            // The window's own first frame may precede the chain's.
            frame_counter.wait_for(1);
            hold_for(PROMPT / 2);
            let first = frame_counter.count();
            for frame in first..first + 3 {
                let before = others.count();
                other.request_redraw();
                assert!(others.wait_for(before + 1) < PROMPT, "the other window");
                hold_for(Duration::from_millis(50));
                assert_eq!(frame_counter.count(), frame, "the chain is full");
                chain.on_present_left();
                assert!(
                    frame_counter.wait_for(frame + 1) < PROMPT,
                    "the present left"
                );
            }
            let waited = frame_counter.wait_for(first + 4);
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
/// Red-check: keep the paint held while the application is asked for its deadline and a
/// message is sent to the class's procedure, and the loop inside paints nothing.
/// ```diff windows
/// src/owner/windows.rs
/// -        class.held_paints.release();
/// @@
/// -            let armed = deadline.arm(self.query_wake_deadline(), frame_count());
/// +            paints.hold_again(without_room.clone());
/// +            let armed = deadline.arm(self.query_wake_deadline(), frame_count());
/// ```
#[test]
fn a_loop_of_the_applications_paints_what_was_held_back() {
    /// Where the loop starts, asked for by its place from 1.
    const PLACES: [&str; 4] = [
        "a frame of an earlier window",
        "a frame of a later window",
        "a request to close, sent",
        "the query of a deadline",
    ];
    let (frame_counter, nested) = (FrameCounter::default(), FrameCounter::default());
    let asked = Arc::new(AtomicUsize::new(0));
    let chain = StandInChain::new(FrameLatency::Low);
    // Counts the loop as it starts, and again once it drew the window.
    let run_loop = {
        let (frame_counter, nested, asked) =
            (frame_counter.clone(), nested.clone(), Arc::clone(&asked));
        move |place: usize| {
            if asked
                .compare_exchange(place, 0, Ordering::SeqCst, Ordering::SeqCst)
                .is_err()
            {
                return;
            }
            nested.0.fetch_add(1, Ordering::SeqCst);
            let (before, started) = (frame_counter.count(), Instant::now());
            while frame_counter.count() == before && started.elapsed() < PROMPT {
                dispatch_next();
            }
            if frame_counter.count() > before {
                nested.0.fetch_add(1, Ordering::SeqCst);
            }
        }
    };
    run(
        {
            let frame_counter = frame_counter.clone();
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
                let animated = address(open_animated(owner, &frame_counter, &chain).as_ref());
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
            frame_counter.wait_for(1);
            for (place, name) in PLACES.iter().enumerate() {
                hold_for(PROMPT / 2);
                let before = frame_counter.count();
                asked.store(place + 1, Ordering::SeqCst);
                match redraws.get(place) {
                    Some(redraw) => redraw.request_redraw(),
                    None if place == 2 => send_and_return(later, WM_CLOSE),
                    None => send_and_return(later, WM_NULL),
                }
                nested.wait_for(place * 2 + 1);
                hold_for(Duration::from_millis(50));
                assert_eq!(frame_counter.count(), before, "{name}: the chain is full");
                assert!(answers_a_sent_message(animated), "{name}: it waits deaf");
                chain.on_present_left();
                assert!(frame_counter.wait_for(before + 1) < PROMPT, "{name}");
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
/// ```diff windows
/// src/owner/windows.rs
/// -        class.held_paints.release();
/// ```
/// ```diff windows
/// src/owner/windows.rs
/// -            paints.release();
///              return NextMessage::Taken;
/// ```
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

    let frame_counter = FrameCounter::default();
    let chain = StandInChain::new(FrameLatency::Low);
    run(
        move |_, owner| {
            open_animated(owner, &frame_counter, &chain);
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
/// ```diff windows
/// src/window/windows/frames.rs
/// -        let slice = Instant::now() + ROOM_SLICE;
/// +        let slice = Instant::now() + ROOM_SLICE * 100;
/// ```
#[test]
fn a_full_chain_leaves_another_loop_its_input() {
    let platform = WindowsPlatform::try_new().expect("native platform");
    let (frame_counter, chain) = (
        FrameCounter::default(),
        StandInChain::new(FrameLatency::Low),
    );
    let handler = RecordingWindowHandler::new();
    let window = platform
        .open_window(WindowOptions::default(), Rc::clone(&handler) as _)
        .expect("a window opens");
    keep_on_top(window.as_ref());
    let target = window.surface_target();
    target.swap_chain_notify(Some(chain.told(FrameLatency::Low)));
    target.pre_present_notify(None, SwapChainStatistics::None);
    handler.react_to_frame({
        let frame_counter = frame_counter.clone();
        move |_| {
            frame_counter.0.fetch_add(1, Ordering::SeqCst);
        }
    });
    window.redraw_requester().request_redraw();
    let (started, mut slowest) = (Instant::now(), Duration::ZERO);
    while frame_counter.count() == 0 {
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
/// Red-check: count the end alone in `Win32Surface::frames_settled_notify` and in
/// `tick_settled_notify`, and each frame waits the rest of its slice; leave a
/// frame started once its wake returned, and the tick has none.
/// ```diff windows
/// src/window/windows/window.rs
/// -        if self.room.settled(settled.frame()) {
/// -            self.end_wait_for_room();
/// -        }
/// +        self.room.settled(settled.frame());
/// @@
/// -        if self.room.tick_settled() {
/// -            self.end_wait_for_room();
/// -        }
/// +        self.room.tick_settled();
/// ```
/// ```diff windows
/// src/window/windows/frames.rs
/// -        if self.delivery.dispatch_frame(request) {
/// -            self.frame_room.chain.window_rests();
/// -        }
/// +        let _ = self.delivery.dispatch_frame(request);
/// ```
#[test]
fn what_ends_without_a_present_ends_the_wait_for_its_room() {
    const FRAMES: usize = 10;
    let platform = WindowsPlatform::try_new().expect("native platform");
    let (frame_counter, chain) = (
        FrameCounter::default(),
        StandInChain::new(FrameLatency::Low),
    );
    let handler = RecordingWindowHandler::new();
    let window = platform
        .open_window(WindowOptions::default(), Rc::clone(&handler) as _)
        .expect("a window opens");
    keep_on_top(window.as_ref());
    handler.react_to_frame({
        let frame_counter = frame_counter.clone();
        move |_| {
            frame_counter.0.fetch_add(1, Ordering::SeqCst);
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
        let before = frame_counter.count();
        redraw.request_redraw();
        let target = Arc::clone(&target);
        let ended = std::thread::spawn(move || {
            hold_for(Duration::from_millis(10));
            if tick {
                target.tick_settled_notify();
            } else {
                target.frames_settled_notify(SettledFrames::Undrawn(frame(number)));
            }
            Instant::now()
        });
        while frame_counter.count() == before {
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
/// ```diff windows
/// src/window/windows/set.rs
/// -                held.iter()
/// -                    .find(|paint| paint.window() == window.hwnd())
/// -                    .map_or(FrameHold::Free, |paint| FrameHold::Until(paint.until()))
/// +                self.paint_without_room(window.hwnd())
/// +                    .map_or(FrameHold::Free, |paint| FrameHold::Until(paint.until()))
/// ```
#[test]
fn a_deadline_is_met_after_the_present_before_it_left() {
    const LATER: Duration = Duration::from_millis(150);
    let frame_counter = FrameCounter::default();
    let chain = StandInChain::new(FrameLatency::Low);
    run(
        {
            let frame_counter = frame_counter.clone();
            move |log, owner| {
                let due = Rc::new(Cell::new(None));
                log.answer_deadline_with({
                    let due = Rc::clone(&due);
                    move || due.get()
                });
                open_presenting(owner, &frame_counter, &chain, move |_| {
                    due.set(Some(web_time::Instant::now() + LATER));
                });
                chain
            }
        },
        move |chain| {
            frame_counter.wait_for(1);
            hold_for(PROMPT / 2);
            // The present of the frame before leaves while the loop sleeps.
            for _deadline in 0..3 {
                let before = frame_counter.count();
                chain.on_present_left();
                let waited = frame_counter.wait_for(before + 1);
                assert!(waited < PROMPT, "the deadline came after {waited:?}");
                hold_for(LATER / 5);
            }
        },
    );
}

/// A deadline that moves with each answer does not wake the loop while the only
/// window waits for its chain.
///
/// Red-check: arm the wake deadline whatever the windows wait for, and the loop
/// asks for it hundreds of times.
/// ```diff windows
/// src/owner/windows.rs
/// -            let first = armed.and_then(|_| self.windows.first_frame_hold(&held));
/// +            let first = None;
/// ```
#[test]
fn a_moving_deadline_sleeps_while_the_window_waits_for_its_chain() {
    let frame_counter = FrameCounter::default();
    let asked = Arc::new(AtomicUsize::new(0));
    let chain = StandInChain::new(FrameLatency::Low);
    run(
        {
            let (frame_counter, asked) = (frame_counter.clone(), Arc::clone(&asked));
            move |log, owner| {
                log.answer_deadline_with(move || {
                    asked.fetch_add(1, Ordering::SeqCst);
                    Some(web_time::Instant::now() + Duration::from_millis(1))
                });
                open_animated(owner, &frame_counter, &chain);
                chain
            }
        },
        move |chain| {
            frame_counter.wait_for(1);
            hold_for(PROMPT / 2);
            let (first, before) = (frame_counter.count(), asked.load(Ordering::SeqCst));
            hold_for(PROMPT / 2);
            assert_eq!(frame_counter.count(), first, "the chain is full");
            let asked = asked.load(Ordering::SeqCst) - before;
            assert!(asked <= 5, "the loop woke {asked} times");
            chain.on_present_left();
            assert!(frame_counter.wait_for(first + 1) < PROMPT);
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
/// ```diff windows
/// src/window/windows/live_resize.rs
/// -            if !self.starts_frame(hwnd) {
/// -                return false;
/// -            }
/// ```
#[test]
fn a_live_resize_waits_for_its_chain_in_its_own_message() {
    let platform = WindowsPlatform::try_new().expect("native platform");
    let (frame_counter, chain) = (
        FrameCounter::default(),
        StandInChain::new(FrameLatency::Low),
    );
    let handler = RecordingWindowHandler::new();
    let window = platform
        .open_window(WindowOptions::default(), Rc::clone(&handler) as _)
        .expect("a window opens");
    keep_on_top(window.as_ref());
    let target = window.surface_target();
    target.swap_chain_notify(Some(chain.told(FrameLatency::Low)));
    let in_step = Rc::new(Cell::new(false));
    handler.react_to_frame({
        let (frame_counter, in_step) = (frame_counter.clone(), Rc::clone(&in_step));
        move |request| {
            frame_counter.0.fetch_add(1, Ordering::SeqCst);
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
    assert_eq!(frame_counter.count(), 1);
    std::thread::scope(|scope| {
        scope.spawn(|| {
            hold_for(Duration::from_millis(15));
            chain.on_present_left();
        });
        let step = resize(410);
        assert!(step < PROMPT, "the step took {step:?}");
        assert_eq!(frame_counter.count(), 2, "in its own message");
        assert!(in_step.get(), "and says so");
    });
    let step = resize(420);
    assert!(step < PROMPT, "a step without room took {step:?}");
    assert_eq!(frame_counter.count(), 2, "the chain is full");
    chain.on_present_left();
    let started = Instant::now();
    while frame_counter.count() == 2 {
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
/// ```diff windows
/// src/window/windows/live_resize.rs
/// -        if !self.waits_until_shown(hwnd, ROOM_SLICE.saturating_sub(waited)) {
/// -            self.frame_room.chain().step_skips_display();
/// -        }
/// ```
/// ```diff windows
/// src/window/windows/live_resize.rs
/// -        self.waits_until_shown(hwnd, ROOM_SLICE);
/// ```
#[test]
fn a_step_of_a_live_resize_ends_with_its_frame_shown() {
    let window = ResizedWindow::open();
    // The display shows a frame a while after it is drawn. A loaded machine may
    // make that longer than a step waits, so some steps may end before.
    let shown_in = |frame: usize, drag: &dyn Fn()| {
        let shown = AtomicBool::new(false);
        std::thread::scope(|scope| {
            scope.spawn(|| {
                window.frame_counter.wait_for(frame);
                hold_for(PROMPT / 25);
                shown.store(true, Ordering::SeqCst);
                window.chain.on_present_left();
            });
            drag();
            shown.load(Ordering::SeqCst)
        })
    };
    let ended_shown = (0..20).filter(|step| {
        let before = window.frame_counter.count();
        shown_in(before + 1, &|| {
            window.step(400 + 10 * step);
            assert_eq!(window.frame_counter.count(), before + 1, "one frame a step");
        })
    });
    assert_eq!(ended_shown.take(3).count(), 3, "steps that ended shown");

    let paint = || {
        let (before, started) = (window.frame_counter.count(), Instant::now());
        window.shown.redraw_requester().request_redraw();
        while window.frame_counter.count() == before {
            assert!(started.elapsed() < PROMPT, "the paint never came");
            dispatch_next();
        }
        started.elapsed()
    };
    let quickest = (0..3).map(|_| {
        let took = paint();
        window.chain.on_present_left();
        window.sizing(window.width());
        took
    });
    let quickest = quickest.min().expect("three paints");
    assert!(quickest < SLICE, "a paint takes {quickest:?}");
    let next_size_waits = (0..20).any(|_| {
        window.sizing(window.width());
        paint();
        shown_in(window.frame_counter.count(), &|| {
            window.sizing(window.width());
        })
    });
    assert!(next_size_waits, "for the frame of the paint");
    window.close();
}

/// A chain whose display does not answer holds a step for a slice, and not the
/// step after it. Another chain is asked again.
///
/// Red-check: wait at every step, or count a wait skipped in `WM_SIZING` as a
/// step, and the second one takes a slice too.
/// ```diff windows
/// src/window/windows/live_resize.rs
/// -            let due = chain.awaits_display();
/// +            let due = true;
/// ```
/// ```diff windows
/// src/window/windows/live_resize.rs
/// -        self.waits_until_shown(hwnd, ROOM_SLICE);
/// +        if !self.waits_until_shown(hwnd, ROOM_SLICE) {
/// +            self.frame_room.chain().step_skips_display();
/// +        }
/// ```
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
    assert_eq!(window.frame_counter.count(), 6, "one frame a step");
    window.close();
}

/// A step that waits for the display while the renderer draws a tick ends as the
/// tick shows nothing, which no signal says.
///
/// Red-check: let the end of a tick end the wait of a frame alone, and the step
/// takes its slice.
/// ```diff windows
/// src/owner/counted_room.rs
/// -        self.turns.tick_settled();
/// -        self.may_end_wait()
/// +        self.turns.tick_settled();
/// +        matches!(self.turns.awaits(), Some(Awaits::Start)) && self.may_end_wait()
/// ```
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
                hold_for(drawn_for);
                target.tick_settled_notify();
            });
            window.sizing(window.width());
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

/// The size a drag proposes is drawn before the window takes it, as a step of the
/// resize: the frame reads the window at that size, and its present waits for the
/// moment the desktop shows it beside the size, on a swap chain made for it too. The
/// window's paints outside a step are presented at once.
///
/// Red-check: draw in `WM_SIZE` alone, and the window has its size first; publish the
/// window's own size, and the frame is of the size before; forget the wait with the
/// chain before, and a frame on a new chain is shown a refresh apart from its size.
/// ```diff windows
/// src/window/windows/proc.rs
/// -                                ctx.draw_ahead(hwnd, edges(*proposed));
/// ```
/// ```diff windows
/// src/window/windows/proc.rs
/// -    if let super::resize_step::NextSize::Coming(next) = next_size {
/// +    if false && let super::resize_step::NextSize::Coming(next) = next_size {
/// ```
/// ```diff windows
/// src/owner/windows/room.rs
/// -            before_size: kept.before_size,
/// ```
#[test]
fn a_size_is_drawn_before_the_window_takes_it() {
    let window = ResizedWindow::open();
    let hwnd = hwnd_of(window.shown.as_ref());
    let seen = Rc::new(RefCell::new(Vec::new()));
    window.handler.react_to_frame({
        let (seen, shown) = (Rc::clone(&seen), Rc::clone(&window.shown));
        let next_chain = Cell::new(Some(StandInChain::new(FrameLatency::Balanced)));
        move |request| {
            let target = shown.surface_target();
            if let Some(chain) = next_chain.take() {
                target.swap_chain_notify(Some(chain.told(FrameLatency::Balanced)));
            }
            let waits = Cell::new(false);
            target.before_shown(&|| waits.set(true));
            seen.borrow_mut().push(SeenFrame {
                step: request.resize_step,
                waits: waits.get(),
                told: told_width(shown.as_ref()),
                window: client_width(hwnd),
            });
        }
    });
    let mut before = client_width(hwnd);
    for width in [400, 410, 420] {
        window.step(width);
        let now = client_width(hwnd);
        assert_ne!(now, before, "the window took its size");
        assert_eq!(told_width(window.shown.as_ref()), now);
        let step = SeenFrame {
            step: true,
            waits: true,
            told: now,
            window: before,
        };
        assert_eq!(seen.take(), [step], "one frame a step");
        before = now;
    }
    send(hwnd, WM_PAINT, 0, 0);
    let paint = SeenFrame {
        step: false,
        waits: false,
        told: before,
        window: before,
    };
    assert_eq!(seen.take(), [paint]);
    window.close();
}

/// A size the window does not take is told and drawn for no longer than until the
/// drag says more: at its next proposal, after which steps are drawn as the window
/// takes them, or at its end. The window is told and painted at its own size then.
///
/// Red-check: draw each proposal ahead, and a window of one size is drawn in another
/// for as long as the drag lasts; forget the one before the end, or its paint, and it
/// stays so.
/// ```diff windows
/// src/window/windows/resize_step.rs
/// -            Self::Coming(_) | Self::Refused => Self::Refused,
/// +            Self::Coming(_) | Self::Refused => Self::Coming(next),
/// ```
/// ```diff windows
/// src/window/windows/live_resize.rs
/// -            self.on_size_kept(hwnd, client);
/// ```
/// ```diff windows
/// src/window/windows/live_resize.rs
/// -        self.redraw_if_still_owned(hwnd);
/// ```
#[test]
fn a_size_the_window_does_not_take_is_drawn_ahead_once() {
    let window = ResizedWindow::open();
    let own = client_width(hwnd_of(window.shown.as_ref()));
    window.sizing(400);
    assert_eq!(window.frame_counter.count(), 1);
    assert_ne!(told_width(window.shown.as_ref()), own);
    window.takes_paint();
    for (width, paints) in [(410, true), (420, false)] {
        window.sizing(width);
        assert_eq!(told_width(window.shown.as_ref()), own);
        assert_eq!(
            window.frame_counter.count(),
            1,
            "a proposal draws nothing now"
        );
        assert_eq!(window.takes_paint(), paints, "its own size, once");
    }
    window.step(430);
    assert_eq!(window.frame_counter.count(), 2, "the size it took is drawn");
    window.chain.on_present_left();
    window.drags_again();
    let own = client_width(hwnd_of(window.shown.as_ref()));
    window.sizing(440);
    assert_eq!(
        window.frame_counter.count(),
        3,
        "another drag may give its sizes"
    );
    window.takes_paint();
    window.drags_again();
    assert_eq!(told_width(window.shown.as_ref()), own);
    assert!(window.takes_paint(), "its own size again");
    window.close();
}

/// A drag over a desktop that shows an outline gives the window its size as it ends:
/// no proposal of it is drawn, or told to the application. The window asks the system
/// at the start of each drag, since the user may change it at any time.
///
/// Red-check: draw the first proposal all the same, and the window shows the content of
/// a size it does not take; ask nothing, and it does so on every such desktop.
/// ```diff windows
/// src/window/windows/resize_step.rs
/// -            Self::Unknown => Self::Coming(next),
/// -            Self::Coming(_) | Self::Refused => Self::Refused,
/// +            Self::Unknown | Self::Refused => Self::Coming(next),
/// +            Self::Coming(_) => Self::Refused,
/// ```
/// ```diff windows
/// src/window/windows/live_resize.rs
/// -        self.next_size.set(NextSize::of_drag(drags_show_contents()));
/// ```
#[test]
fn a_drag_that_shows_an_outline_is_drawn_when_it_ends() {
    let window = ResizedWindow::open();
    let hwnd = hwnd_of(window.shown.as_ref());
    let own = client_width(hwnd);
    let mut contents = BOOL::from(false);
    // SAFETY: writes one `BOOL` through a pointer to a live local.
    unsafe {
        SystemParametersInfoW(
            SPI_GETDRAGFULLWINDOWS,
            0,
            Some((&raw mut contents).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    }
    .expect("a setting every desktop has");
    send(hwnd, WM_EXITSIZEMOVE, 0, 0);
    window.next_size(Some(NextSize::of_drag(!contents.as_bool())));
    send(hwnd, WM_ENTERSIZEMOVE, 0, 0);
    let asked = window.next_size(None);
    assert_eq!(asked, NextSize::of_drag(contents.as_bool()));

    window.next_size(Some(NextSize::of_drag(false)));
    for width in [400, 410] {
        window.sizing(width);
        assert_eq!(window.frame_counter.count(), 0);
        assert_eq!(told_width(window.shown.as_ref()), own);
    }
    window.step(420);
    assert_eq!(
        window.frame_counter.count(),
        1,
        "the size it has at the end"
    );
    window.close();
}

/// The present of a size drawn ahead is held back from the first moment after a refresh
/// of the window's display, when the desktop may still be composing for it. The chain's
/// own statistics tell of that refresh. A display whose period the system does not name
/// has none to wait for.
///
/// Red-check: wait for the GPU alone, and the present follows the refresh at once.
/// ```diff windows
/// src/window/windows/window.rs
/// -            super::live_resize::await_time_to_show(&self.room);
/// ```
#[test]
fn a_frame_before_its_size_is_not_presented_right_after_a_refresh() {
    use flui_platform::{DxgiFrameStatistics, DxgiShown, DxgiStatistics};

    let window = ResizedWindow::open();
    let displays = window.platform.display_snapshot().expect("the displays");
    if let Some(period) = refresh_period(&displays, window.shown.as_ref()) {
        let since_refresh = Rc::new(Cell::new(None));
        window.handler.react_to_frame({
            let (since_refresh, shown) = (Rc::clone(&since_refresh), Rc::clone(&window.shown));
            move |_| {
                let target = shown.surface_target();
                let presents = |number, shown| {
                    let made = u32::try_from(number - 1).expect("a few frames");
                    let read = SwapChainStatistics::Dxgi(DxgiStatistics::new(made, shown));
                    target.pre_present_notify(Some(frame(number)), read);
                };
                presents(1, DxgiShown::Nothing);
                let (refreshed, (now, _)) = (Instant::now(), performance_counter());
                let first = DxgiFrameStatistics::new(1, 100, now);
                presents(2, DxgiShown::Present(first));
                target.before_shown(&|| {});
                since_refresh.set(Some(refreshed.elapsed()));
            }
        });
        window.sizing(400);
        let since_refresh = since_refresh.take().expect("a frame drawn ahead");
        let held = Duration::from_millis(1).min(period / 4);
        assert!(since_refresh >= held, "{since_refresh:?} of {period:?}");
    }
    window.close();
}

/// What the performance counter reads now, and how much it counts in a second.
fn performance_counter() -> (i64, i64) {
    use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};

    let (mut now, mut frequency) = (0, 0);
    // SAFETY: each call writes one `i64` through a pointer to a live local.
    unsafe {
        QueryPerformanceCounter(&raw mut now).expect("the counter");
        QueryPerformanceFrequency(&raw mut frequency).expect("its rate");
    }
    (now, frequency)
}

/// A window with a proportion and a least size is proposed what it takes: the drag
/// gives it that size, and its steps are drawn ahead to the end.
///
/// Red-check: hold the proportion alone, and the window takes another size than the
/// one drawn, so every later step of the drag is drawn after its window's size.
/// ```diff windows
/// src/window/windows/holds.rs
/// -            least: content(limits.ptMinTrackSize),
/// +            least: PixelSize::new(0, 0),
/// ```
#[test]
fn a_proportion_at_the_least_size_is_drawn_ahead_too() {
    let window = ResizedWindow::open();
    let shown = window.shown.as_ref();
    let square = NonZeroU32::MIN;
    for command in [
        WindowCommand::SetConstraints(
            SizeConstraints::try_new(Some(Size::new(200.0, 300.0)), None).expect("a least size"),
        ),
        WindowCommand::SetAspectRatio(Some(AspectRatio::new(square, square))),
    ] {
        shown.admit_and_apply(command).expect("a window takes it");
    }
    let draws_a_step = |width| {
        let before = window.frame_counter.count();
        window.step(width);
        assert_eq!(window.frame_counter.count(), before + 1, "one frame a step");
        assert_eq!(window.next_size(None), NextSize::Unknown, "{width}, taken");
        window.chain.on_present_left();
        window.width()
    };
    let least = draws_a_step(10);
    assert!(least > 10, "the least size at this display's scale");
    assert_eq!(draws_a_step(least + 100), least + 100);
    assert_eq!(draws_a_step(least - 50), least);
    window.close();
}

/// What a frame of a [`ResizedWindow`] finds.
#[derive(Debug, PartialEq, Eq)]
struct SeenFrame {
    step: bool,
    /// Whether its present waits for the size beside it.
    waits: bool,
    /// The width of the content the application is told of, in pixels.
    told: i32,
    /// The width the system gives the client area.
    window: i32,
}

/// The width of `window`'s content as its state says, in pixels.
fn told_width(window: &dyn HostWindow) -> i32 {
    let metrics = window.state().metrics.expect("a window with content");
    metrics.physical().width
}

/// The width the system gives the client area of `hwnd`.
fn client_width(hwnd: HWND) -> i32 {
    let mut client = RECT::default();
    // SAFETY: a plain query of a live window into a live local.
    unsafe { GetClientRect(hwnd, &raw mut client) }.expect("a live window");
    client.right
}

/// The longest a step of a resize waits for room and for the display.
const SLICE: Duration = Duration::from_millis(50);

/// A window inside a resize, over a chain that holds two presents, whose frames
/// each present.
struct ResizedWindow {
    shown: Rc<dyn HostWindow>,
    handler: Rc<RecordingWindowHandler>,
    frame_counter: FrameCounter,
    chain: StandInChain,
    platform: WindowsPlatform,
}

impl ResizedWindow {
    fn open() -> Self {
        let platform = WindowsPlatform::try_new().expect("native platform");
        let (frame_counter, chain) = (
            FrameCounter::default(),
            StandInChain::new(FrameLatency::Balanced),
        );
        let handler = RecordingWindowHandler::new();
        let shown = platform
            .open_window(WindowOptions::default(), Rc::clone(&handler) as _)
            .expect("a window opens");
        keep_on_top(shown.as_ref());
        let target = shown.surface_target();
        target.swap_chain_notify(Some(chain.told(FrameLatency::Balanced)));
        handler.react_to_frame({
            let frame_counter = frame_counter.clone();
            move |_| {
                target.pre_present_notify(None, SwapChainStatistics::None);
                frame_counter.0.fetch_add(1, Ordering::SeqCst);
            }
        });
        let window = Self {
            shown,
            handler,
            frame_counter,
            chain,
            platform,
        };
        window.drag_starts();
        window
    }

    /// The user takes the window's edge, over a desktop that shows the window's contents
    /// meanwhile, whatever this one is set to.
    fn drag_starts(&self) {
        send(hwnd_of(self.shown.as_ref()), WM_ENTERSIZEMOVE, 0, 0);
        self.next_size(Some(NextSize::of_drag(true)));
    }

    /// What is known of the window's next size, after `set` where that is given.
    fn next_size(&self, set: Option<NextSize>) -> NextSize {
        let hwnd = hwnd_of(self.shown.as_ref());
        super::proc::with_window_context(hwnd, "the next size", |context| {
            if let Some(next) = set {
                context.next_size.set(next);
            }
            context.next_size.get()
        })
        .expect("a live window")
    }

    /// Whether the window has something to paint, which it is taken to have painted then.
    fn takes_paint(&self) -> bool {
        let hwnd = hwnd_of(self.shown.as_ref());
        // SAFETY: asks for the update region of a live window of this thread, and empties it.
        unsafe {
            let asked = GetUpdateRect(hwnd, None, false).as_bool();
            assert!(ValidateRect(Some(hwnd), None).as_bool(), "a live window");
            asked
        }
    }

    /// The window's rectangle, whose right edge the user drags.
    fn edges(&self) -> RECT {
        let mut edges = RECT::default();
        // SAFETY: a plain query of a live window into a live local.
        unsafe { GetWindowRect(hwnd_of(self.shown.as_ref()), &raw mut edges) }
            .expect("a live window");
        edges
    }

    fn width(&self) -> i32 {
        let RECT { left, right, .. } = self.edges();
        right - left
    }

    /// The user is about to make the window `width` wide: the rectangle it gets.
    fn sizing(&self, width: i32) -> RECT {
        let mut edges = self.edges();
        edges.right = edges.left + width;
        let held = std::ptr::from_mut(&mut edges) as isize;
        let hwnd = hwnd_of(self.shown.as_ref());
        send(hwnd, WM_SIZING, WMSZ_RIGHT as usize, held);
        edges
    }

    /// One step of the resize, to `width`. Answers how long it took.
    fn step(&self, width: i32) -> Duration {
        let started = Instant::now();
        let held = self.sizing(width);
        let (width, height) = (held.right - held.left, held.bottom - held.top);
        let hwnd = hwnd_of(self.shown.as_ref());
        let flags = SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE;
        // SAFETY: gives a live window of this thread another size.
        unsafe { SetWindowPos(hwnd, None, 0, 0, width, height, flags) }.expect("a live window");
        started.elapsed()
    }

    /// The user lets the edge go and takes it again.
    fn drags_again(&self) {
        send(hwnd_of(self.shown.as_ref()), WM_EXITSIZEMOVE, 0, 0);
        self.drag_starts();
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
/// ```diff windows
/// src/window/windows/frames.rs
/// -        if presents {
/// +        if presents || true {
/// ```
#[test]
fn a_minimized_window_waits_for_no_room() {
    let platform = WindowsPlatform::try_new().expect("native platform");
    let (frame_counter, chain) = (
        FrameCounter::default(),
        StandInChain::new(FrameLatency::Low),
    );
    let handler = RecordingWindowHandler::new();
    let window = platform
        .open_window(WindowOptions::default(), Rc::clone(&handler) as _)
        .expect("a window opens");
    keep_on_top(window.as_ref());
    let target = window.surface_target();
    target.swap_chain_notify(Some(chain.told(FrameLatency::Low)));
    handler.react_to_frame({
        let frame_counter = frame_counter.clone();
        move |_| {
            if frame_counter.0.fetch_add(1, Ordering::SeqCst) == 0 {
                target.pre_present_notify(None, SwapChainStatistics::None);
            }
        }
    });
    let hwnd = hwnd_of(window.as_ref());
    send(hwnd, WM_PAINT, 0, 0);
    assert_eq!(frame_counter.count(), 1, "the chain has room");
    send(hwnd, WM_PAINT, 0, 0);
    assert_eq!(frame_counter.count(), 1, "the chain is full");
    window
        .admit_and_apply(WindowCommand::SetMode(WindowMode::Minimized))
        .expect("a window is minimized");
    assert!(!window.state().is_seen(), "the window shows nothing");
    let before = frame_counter.count();
    send(hwnd, WM_PAINT, 0, 0);
    assert_eq!(
        frame_counter.count(),
        before + 1,
        "its frame started at once"
    );
    window.close_for_cleanup();
}

/// A window with nothing to paint serves a deadline at any time, whatever its
/// chain holds: the loop sleeps no longer for it.
///
/// Red-check: hold a deadline back for every window whose chain is full.
/// ```diff windows
/// src/window/windows/set.rs
/// -                held.iter()
/// -                    .find(|paint| paint.window() == window.hwnd())
/// -                    .map_or(FrameHold::Free, |paint| FrameHold::Until(paint.until()))
/// +                self.paint_without_room(window.hwnd())
/// +                    .map_or(FrameHold::Free, |paint| FrameHold::Until(paint.until()))
/// ```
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
