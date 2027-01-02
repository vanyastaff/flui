//! A delivery a read queues for a Win32 window without draining reaches its
//! handler in a turn of the window's own message queue, with nothing else to
//! carry it.

use crate::hold::hold_for;
use flui_foundation::testing::try_eventually;
use std::cell::RefCell;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use flui_platform::WindowOptions;
use flui_platform::testing::{HandlerCall, RecordingWindowHandler};
use flui_testing::window_commands::AdmitAndApply as _;
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, MSG, PM_REMOVE, PeekMessageW, TranslateMessage,
};

use super::proc::DELIVER_QUEUED;
use crate::WindowsPlatform;
use crate::owner::windows::control::testing::FullQueue;
use crate::platform::Platform;

/// Dispatch this thread's messages until `done`, for at most two seconds.
#[expect(
    unsafe_code,
    reason = "pumps the test thread's own Win32 message queue"
)]
fn pump_until(done: impl Fn() -> bool) -> bool {
    try_eventually(Duration::from_secs(2), || {
        let mut message = MSG::default();
        // SAFETY: `message` is a stack-local out-parameter, and the messages
        // are this thread's own, for windows it created and still owns.
        unsafe {
            while PeekMessageW(&raw mut message, None, 0, 0, PM_REMOVE).as_bool() {
                let _ = TranslateMessage(&raw const message);
                DispatchMessageW(&raw const message);
            }
        }
        done().then_some(())
    })
    .is_ok()
}

#[test]
fn a_queued_delivery_reaches_the_handler_with_no_other_input() {
    let platform = WindowsPlatform::try_new().expect("native platform");
    let handler = RecordingWindowHandler::new();
    let window = platform
        .open_window(
            WindowOptions::default()
                .title("delivery queued by a read")
                .visible(false),
            handler.clone(),
        )
        .expect("a hidden window opens");
    pump_until(|| false);
    handler.take_calls();

    window.delivery().state_changed_after_read();
    assert!(
        handler.calls().is_empty(),
        "nothing ran inside the read: {:?}",
        handler.calls()
    );
    assert!(
        pump_until(|| handler.count(&HandlerCall::StateChanged) == 1),
        "the state change never reached the idle window's handler"
    );
    window.close_now();
}

/// The posts of `hwnd` waiting in this thread's queue for `message`, taken
/// out and dispatched: how many there were.
#[expect(
    unsafe_code,
    reason = "takes the test thread's own Win32 messages for one window"
)]
fn take_posts(hwnd: HWND, message: u32) -> usize {
    let mut taken = 0;
    let mut posted = MSG::default();
    // SAFETY: `posted` is a stack-local out-parameter; the messages are this
    // thread's own, for a window it created and still owns.
    unsafe {
        while PeekMessageW(&raw mut posted, Some(hwnd), message, message, PM_REMOVE).as_bool() {
            taken += 1;
            DispatchMessageW(&raw const posted);
        }
    }
    taken
}

/// The window's handle, read the way an embedder reads it.
fn hwnd_of(window: &dyn crate::HostWindow) -> HWND {
    let surface = flui_platform::PlatformWindow::surface_target(window);
    let raw_window_handle::RawWindowHandle::Win32(handle) =
        raw_window_handle::HasWindowHandle::window_handle(&*surface)
            .expect("a live Win32 window has a handle")
            .as_raw()
    else {
        panic!("not a Win32 window");
    };
    HWND(handle.hwnd.get() as *mut std::ffi::c_void)
}

/// A thousand deliveries queued without draining are one `DELIVER_QUEUED`
/// waiting in the queue, and, when the queue is full, one item for the
/// owner's turn.
#[test]
fn a_burst_of_queued_deliveries_is_one_post_and_one_debt() {
    let platform = WindowsPlatform::try_new().expect("native platform");
    let handler = RecordingWindowHandler::new();
    let window = platform
        .open_window(
            WindowOptions::default()
                .title("a burst of deliveries")
                .visible(false),
            handler.clone(),
        )
        .expect("a hidden window opens");
    pump_until(|| false);
    handler.take_calls();
    let hwnd = hwnd_of(window.as_ref());
    let raised = window.delivery();
    let burst = || {
        for _ in 0..1000 {
            raised.state_changed_after_read();
        }
    };

    burst();
    assert_eq!(
        take_posts(hwnd, DELIVER_QUEUED),
        1,
        "one post for the burst"
    );
    assert!(
        handler.count(&HandlerCall::StateChanged) > 0,
        "the burst was delivered"
    );

    let signal = Arc::clone(&platform.owner().owner_control.signal);
    {
        let _full = FullQueue::fill();
        burst();
    }
    assert_eq!(
        signal.outside_turn_len_for_test(),
        1,
        "one item for the owner's turn for the refused burst"
    );
    assert_eq!(take_posts(hwnd, DELIVER_QUEUED), 0, "nothing was queued");
    window.close_now();
}

/// With the thread's queue full, every post a window makes to itself is
/// refused: a burst of frame requests on a hidden window from another thread,
/// a delivery queued for it without draining, a close posted for it, and, once
/// the last window closes, the exit policy's request. Each still runs, from
/// the owner's turn, and the burst is one frame.
fn refused_work_runs_from_the_owners_turn_and_the_loop_still_ends(close: Close) {
    let frames = Arc::new(AtomicUsize::new(0));
    let delivered = Arc::new(AtomicBool::new(false));
    let watchdog_fired = Arc::new(AtomicBool::new(false));
    let close_asked = Arc::new(AtomicBool::new(false));
    let (counted, heard, fired, asked, asking) = (
        Arc::clone(&frames),
        Arc::clone(&delivered),
        Arc::clone(&watchdog_fired),
        Arc::clone(&close_asked),
        Arc::clone(&close_asked),
    );
    let (finish, finished) = std::sync::mpsc::channel::<()>();
    let (worker_tx, worker_rx) = std::sync::mpsc::channel();
    Box::new(WindowsPlatform::try_new().expect("native platform"))
        .run(crate::testing::app::with_log(move |log, owner| {
            // The host's own policy: the loop ends with its last window.
            log.answer_exit_policy(crate::platform::ExitAnswer::HostDecides);
            let handler = RecordingWindowHandler::new();
            handler.react_to_frame(move |_| {
                counted.fetch_add(1, Ordering::SeqCst);
            });
            let window = owner
                .open_window(
                    WindowOptions::default()
                        .title("refused posts")
                        .visible(false),
                    handler,
                )
                .expect("the window opens")
                .try_ready()
                .expect("the window opens at once");
            let requester = window.redraw_requester();
            {
                let _full = FullQueue::fill();
                window
                    .delivery()
                    .diagnose(move || heard.store(true, Ordering::SeqCst));
                std::thread::scope(|scope| {
                    scope
                        .spawn(move || {
                            for _ in 0..1000 {
                                requester.request_redraw();
                            }
                        })
                        .join()
                        .expect("the requesting thread");
                });
            }
            let proxy = owner.proxy();
            let watchdog = proxy.clone();
            let window = RefCell::new(Some(window));
            owner.on_wake(Box::new(move || {
                // Once the worker asks, the last window closes while the
                // queue is full again.
                if asked.load(Ordering::SeqCst)
                    && let Some(window) = window.borrow_mut().take()
                {
                    let _full = FullQueue::fill();
                    match close {
                        Close::Command => window.close_now(),
                        Close::Posted => {
                            let hwnd = hwnd_of(window.as_ref());
                            let (queue, identity) =
                                super::proc::with_window_context(hwnd, "close", |context| {
                                    (context.queue.clone(), context.identity)
                                })
                                .expect("the window's context");
                            super::proc::post_close(&queue, hwnd, identity)
                                .expect("the close is owed to the owner's turn");
                        }
                    }
                }
            }));
            worker_tx
                .send(std::thread::spawn(move || {
                    // Time for what the owner's turn runs, and for any frame
                    // past the one the burst asked for.
                    hold_for(Duration::from_millis(300));
                    asking.store(true, Ordering::SeqCst);
                    proxy.wake().expect("the owner takes a wake");
                    if finished.recv_timeout(Duration::from_secs(3)).is_err() {
                        fired.store(true, Ordering::SeqCst);
                        let _ = watchdog.request_quit();
                    }
                }))
                .expect("worker handle");
            Ok(())
        }))
        .expect("the Win32 loop");
    let _ = finish.send(());
    worker_rx
        .recv()
        .expect("worker")
        .join()
        .expect("worker completed");
    assert_eq!(
        frames.load(Ordering::SeqCst),
        1,
        "a thousand refused frame requests on a hidden window are one frame"
    );
    assert!(
        delivered.load(Ordering::SeqCst),
        "a delivery raised on another thread was lost with its post"
    );
    assert!(
        !watchdog_fired.load(Ordering::SeqCst),
        "the last window was to close and the loop did not end: the close or the exit policy was lost with its post"
    );
}

/// How the last window is closed under the full queue.
#[derive(Clone, Copy)]
enum Close {
    /// `WindowCommand::Close` on the owner thread, whose exit-policy post is
    /// refused.
    Command,
    /// The posted close a close the handler granted behind a running method
    /// takes.
    Posted,
}

#[test]
fn window_posts_under_a_full_queue() {
    crate::table_test::run_table(
        "window_posts_under_a_full_queue",
        &[
            ("the_last_window_closed_by_command", || {
                refused_work_runs_from_the_owners_turn_and_the_loop_still_ends(Close::Command);
            }),
            ("the_last_window_closed_by_a_posted_close", || {
                refused_work_runs_from_the_owners_turn_and_the_loop_still_ends(Close::Posted);
            }),
        ],
    );
}

/// A panic of what was queued for the handler, which runs as the first menu's window is destroyed,
/// leaves neither the other menu nor the close undone.
#[test]
fn a_panic_as_a_menu_goes_still_closes_the_window() {
    use std::num::NonZeroU64;

    use flui_foundation::PopupId;
    use flui_foundation::geometry::{Point, Rect, Size};
    use flui_platform::popup::{
        PlacementSide, PopupCommand, PopupPage, PopupPlacement, PopupShow, PopupSurfaceChange,
    };
    use flui_platform::{WindowCommand, WindowExtent};

    let platform = WindowsPlatform::try_new().expect("native platform");
    let handler = RecordingWindowHandler::new();
    let window = platform
        .open_window(WindowOptions::default(), handler.clone())
        .expect("a window opens");
    pump_until(|| false);
    for id in [1, 2] {
        let id = PopupId::from_wire(NonZeroU64::new(id).expect("counted from one"));
        let size = WindowExtent::try_new(Size::new(100.0, 60.0)).expect("an extent");
        let anchor = Rect::from_ltrb(20.0, 30.0, 120.0, 54.0);
        let page = PopupPage::new(size, anchor, PopupPlacement::new(PlacementSide::Below));
        let show = PopupShow::new(id, page.at(Point::new(20.0, 54.0)));
        window
            .admit_and_apply(WindowCommand::Popup(PopupCommand::Show(Box::new(show))))
            .expect("admitted");
    }
    let is_release = |call: &HandlerCall| {
        matches!(
            call,
            HandlerCall::PopupSurfaceChanged(_, PopupSurfaceChange::Release)
        )
    };
    let shown = |call: &HandlerCall| {
        matches!(call, HandlerCall::PopupSurfaceChanged(..)) && !is_release(call)
    };
    assert!(pump_until(|| {
        handler.calls().iter().filter(|call| shown(call)).count() == 2
    }));
    handler.take_calls();

    let panics = AtomicBool::new(true);
    handler.react_to_state_change(move || {
        assert!(!panics.swap(false, Ordering::SeqCst), "queued before");
    });
    window.delivery().state_changed_after_read();
    let closed = flui_foundation::panic::catch(|| window.close_now());
    assert!(closed.is_err(), "the panic goes on once the window closed");
    let calls = handler.take_calls();
    assert_eq!(calls.iter().filter(|call| is_release(call)).count(), 2);
    assert!(calls.contains(&HandlerCall::Closed));
}

/// Re-entrantly reading window state, querying gesture metrics, and applying a window command
/// inside `state_changed` during a cross-DPI + snap-rectangle `WM_DPICHANGED` transition must not
/// double-borrow `WindowContext` or lose the target DPI scale.
#[test]
#[expect(
    unsafe_code,
    reason = "sends synchronous WM_DPICHANGED to an owned test HWND"
)]
fn reentrant_state_read_and_command_during_dpi_and_snap_transition() {
    use flui_foundation::geometry::Size;
    use flui_platform::{WindowCommand, WindowExtent};
    use windows::Win32::Foundation::{LPARAM, RECT, WPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{SendMessageW, WM_DPICHANGED};

    let platform = WindowsPlatform::try_new().expect("native platform");
    let handler = RecordingWindowHandler::new();
    let initial_size = WindowExtent::try_new(Size::new(400.0, 300.0)).expect("valid extent");
    let window = platform
        .open_window(
            WindowOptions::default()
                .visible(false)
                .title("cross-dpi-snap")
                .size(initial_size),
            handler.clone(),
        )
        .expect("window opens");
    pump_until(|| false);
    handler.take_calls();

    let reentrant_reads = Arc::new(AtomicUsize::new(0));
    let observed = Arc::clone(&reentrant_reads);
    let win_in_cb = std::rc::Rc::downgrade(&window);
    handler.react_to_state_change(move || {
        if let Some(win) = win_in_cb.upgrade() {
            let state = win.state();
            let scale = state.metrics.map_or(1.0, |metrics| metrics.scale().get());
            assert!(scale >= 1.0);
            let _ = win.gesture_geometry().expect("re-entrant gesture geometry");
            observed.fetch_add(1, Ordering::SeqCst);
            let target_title = format!("dpi-scale-{scale}");
            if state.title.as_deref() != Some(target_title.as_str()) {
                win.admit_and_apply(WindowCommand::SetTitle(target_title))
                    .expect("re-entrant SetTitle during DPI transition");
            }
        }
    });

    let hwnd = hwnd_of(window.as_ref());
    for (dpi, snapped) in [
        (
            144_u32,
            RECT {
                left: 0,
                top: 0,
                right: 960,
                bottom: 1040,
            },
        ),
        (
            192_u32,
            RECT {
                left: 960,
                top: 0,
                right: 2880,
                bottom: 2080,
            },
        ),
    ] {
        // SAFETY: `hwnd` is owned by this test thread and `snapped` is a stack-local `RECT` valid
        // for the synchronous `SendMessageW` call.
        unsafe {
            SendMessageW(
                hwnd,
                WM_DPICHANGED,
                Some(WPARAM(((dpi << 16) | dpi) as usize)),
                Some(LPARAM((&raw const snapped) as isize)),
            );
        }
    }
    pump_until(|| reentrant_reads.load(Ordering::SeqCst) >= 2);
    assert!(
        reentrant_reads.load(Ordering::SeqCst) >= 2,
        "both cross-DPI transitions notified state_changed cleanly"
    );
    assert_eq!(window.state().metrics.expect("drawable").scale().get(), 2.0);
    assert_eq!(window.state().title.as_deref(), Some("dpi-scale-2"));
    window.close_now();
}

/// Running a nested Win32 `PeekMessageW` + `DispatchMessageW` pump inside a window handler callback
/// while new deliveries are queued must neither re-borrow held window state nor strand queued work.
#[test]
#[expect(
    unsafe_code,
    reason = "pumps a nested Win32 message loop inside a handler callback"
)]
fn nested_message_pump_inside_handler_callback_delivers_queued_work_without_reborrowing() {
    let platform = WindowsPlatform::try_new().expect("native platform");
    let handler = RecordingWindowHandler::new();
    let window = platform
        .open_window(
            WindowOptions::default().visible(false).title("nested-pump"),
            handler.clone(),
        )
        .expect("window opens");
    pump_until(|| false);
    handler.take_calls();

    let nested_entered = Arc::new(AtomicBool::new(false));
    let nested_delivered = Arc::new(AtomicBool::new(false));
    let entered = Arc::clone(&nested_entered);
    let delivered = Arc::clone(&nested_delivered);
    let win_in_cb = std::rc::Rc::downgrade(&window);

    handler.react_to_state_change(move || {
        if entered.swap(true, Ordering::SeqCst) {
            return;
        }
        if let Some(win) = win_in_cb.upgrade() {
            let flag = Arc::clone(&delivered);
            win.delivery().diagnose(move || {
                flag.store(true, Ordering::SeqCst);
            });
            let mut msg = MSG::default();
            // SAFETY: pumps this thread's own queued Win32 messages re-entrantly, as modal Win32
            // dialogs and shell operations do.
            unsafe {
                while PeekMessageW(&raw mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                    let _ = TranslateMessage(&raw const msg);
                    DispatchMessageW(&raw const msg);
                }
            }
        }
    });

    window.delivery().state_changed_after_read();
    assert!(
        pump_until(
            || nested_entered.load(Ordering::SeqCst) && nested_delivered.load(Ordering::SeqCst)
        ),
        "nested pump inside handler callback must complete and drain queued delivery"
    );
    window.close_now();
}
