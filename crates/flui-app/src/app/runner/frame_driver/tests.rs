//! Private driver fault matrix. Scene assertions use the product pump/sink;
//! the seam injects native prelude and capture destruction failures without GPU.

use crate::app::runner::RunRaising as _;
use crate::app::runner::window_routes::OwnerOpenRouted as _;
use flui_testing::window_commands::AdmitAndApply as _;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use flui_runtime::{sink::SubmitVerdict, testing::ScriptedSink, ui_runtime::UiRuntime};

use super::super::host::OwnerHostClearGuard;
use super::super::owner_dispatch::{
    DispatchError, PresentationDispatcher, RuntimeTask, close_this_window, dispatch_platform_frame,
    dispatch_platform_ui_runtime, prepare_replacement_ui_runtime, teardown_platform_ui_runtime,
};
use super::super::window_install::WindowInstall;
use super::{FrameDriver, FrameRegistration, TestFrameDriver};

fn installed_runtime() -> PresentationDispatcher {
    let prepared = prepared_runtime();
    let dispatcher = prepared.dispatcher();
    prepared
        .submit()
        .outcome()
        .expect("idle host")
        .expect("published window");
    dispatcher
}

fn prepared_runtime() -> WindowInstall {
    let runtime = UiRuntime::for_test();
    runtime
        .attach_root_widget(&flui_widgets::SizedBox::new(10.0, 10.0))
        .expect("mount root");
    prepare_replacement_ui_runtime(
        runtime,
        crate::app::window_test_support::headless_test_window(),
    )
}

fn installed_driver(
    mut installation: WindowInstall,
    sink: ScriptedSink,
    prelude: Option<Box<dyn FnMut()>>,
) -> FrameRegistration {
    let frame = installation
        .frame_driver(FrameDriver::Test(TestFrameDriver {
            installed: None,
            sink,
            prelude,
            resize: None,
        }))
        .expect("prepare frame resources");
    installation
        .submit()
        .outcome()
        .expect("idle host")
        .expect("published window and driver");
    frame
}

fn a_reentrant_rendered_install_publishes_runtime_and_driver_together() {
    let _clear = OwnerHostClearGuard::arm();
    let outer = installed_runtime();
    let installed = Rc::new(RefCell::new(None));
    let completed = Rc::clone(&installed);
    let scenes = Arc::new(AtomicUsize::new(0));
    let delivered_scenes = Arc::clone(&scenes);
    dispatch_platform_ui_runtime(
        outer,
        RuntimeTask::TestCallback(Box::new(move |_| {
            let runtime = UiRuntime::for_test();
            runtime
                .attach_root_widget(&flui_widgets::SizedBox::new(20.0, 30.0))
                .expect("mount root");
            let window = crate::app::window_test_support::headless_test_window();
            let mut prepared = super::super::owner_dispatch::prepare_ui_runtime_alongside(
                runtime,
                Rc::clone(&window),
            );
            let dispatcher = prepared.dispatcher();
            let frame = prepared
                .frame_driver(FrameDriver::Test(TestFrameDriver {
                    installed: None,
                    sink: counting_sink(delivered_scenes),
                    prelude: None,
                    resize: None,
                }))
                .expect("prepare frame resources");
            let installation = prepared.submit();
            assert!(
                installation.outcome().is_none(),
                "reentrant admission is not readiness"
            );
            *completed.borrow_mut() = Some((dispatcher, frame.binding, window, installation));
        })),
    )
    .expect("outer operation completes");
    let (dispatcher, binding, _window, installation) = installed
        .borrow_mut()
        .take()
        .expect("installation completed");
    installation
        .outcome()
        .expect("publication and initialization completed")
        .expect("installation succeeded");
    dispatch_platform_ui_runtime(
        dispatcher,
        RuntimeTask::Frame(binding, flui_native::frame_request_now()),
    )
    .expect("new frame accepted");
    assert_eq!(
        scenes.load(Ordering::SeqCst),
        1,
        "the newly published window renders a real scene"
    );
    teardown_platform_ui_runtime();
}

fn counting_sink(count: Arc<AtomicUsize>) -> ScriptedSink {
    ScriptedSink::new(move |_, _| {
        count.fetch_add(1, Ordering::SeqCst);
        SubmitVerdict::Presented
    })
}

fn a_registered_driver_delivers_the_product_scene() {
    let _clear = OwnerHostClearGuard::arm();
    let installation = prepared_runtime();
    let dispatcher = installation.dispatcher();
    let scenes = Arc::new(AtomicUsize::new(0));
    let frame = installed_driver(installation, counting_sink(Arc::clone(&scenes)), None);
    dispatch_platform_ui_runtime(
        dispatcher,
        RuntimeTask::Frame(frame.binding, flui_native::frame_request_now()),
    )
    .expect("deliver frame");
    assert_eq!(
        scenes.load(Ordering::SeqCst),
        1,
        "the product scene left through the installed sink"
    );
    dispatch_platform_ui_runtime(
        dispatcher,
        RuntimeTask::Frame(frame.binding, flui_native::frame_request_now()),
    )
    .expect("idle delivery");
    assert_eq!(
        scenes.load(Ordering::SeqCst),
        1,
        "idle delivery did not fabricate scene damage"
    );
    teardown_platform_ui_runtime();
}

/// The flush registry's finished writes wake their wakers on the frame's
/// turn, each inside the owner's containment boundary: a waker that panics is
/// reported against the frame's presentation as a contained callback panic,
/// and the waker after it still wakes.
///
/// If reverted: wake outside containment and the frame's turn unwinds; drop
/// the report and none is read.
fn a_flush_waker_that_panics_is_reported_and_the_next_still_wakes() {
    use flui_platform::{StorageName, WriteMode, testing::MemoryStorage};
    use flui_runtime::frame_failure::{FailureDisposition, FrameFailureHandler, FrameFailureKind};
    use flui_view::__runtime::{FlushHost, OwnerNotify};
    use std::future::Future as _;
    use std::sync::atomic::AtomicBool;
    use std::task::{Context, Wake, Waker};

    struct Fails;
    impl Wake for Fails {
        fn wake(self: Arc<Self>) {
            panic!("the waker fails");
        }
    }
    struct Woken(AtomicBool);
    impl Wake for Woken {
        fn wake(self: Arc<Self>) {
            self.0.store(true, Ordering::SeqCst);
        }
    }

    let _clear = OwnerHostClearGuard::arm();
    let reports = Rc::new(RefCell::new(Vec::new()));
    let runtime = UiRuntime::for_test();
    let seen = Rc::clone(&reports);
    runtime.set_frame_failure_handler(Some(FrameFailureHandler::new(move |report| {
        if let FrameFailureKind::CallbackPanic { message, .. } = &report.kind {
            seen.borrow_mut()
                .push((report.address, report.disposition, message.to_string()));
        }
    })));
    runtime
        .attach_root_widget(&flui_widgets::SizedBox::new(10.0, 10.0))
        .expect("mount root");
    let installation = prepare_replacement_ui_runtime(
        runtime,
        crate::app::window_test_support::headless_test_window(),
    );
    let dispatcher = installation.dispatcher();
    let frame = installed_driver(installation, counting_sink(Arc::default()), None);

    /// Takes the host's flush registry back when the case ends, a failed
    /// one included, so the cases after it start without it.
    struct Installed;
    impl Drop for Installed {
        fn drop(&mut self) {
            super::super::host::APP_RUNTIME
                .with(|slot| slot.borrow_mut().application.flush_host = None);
        }
    }

    // A host with no IO pool: every write is left to the flush below.
    let host = FlushHost::new(Box::new(Err), OwnerNotify::new(|_| Ok(())));
    super::super::host::APP_RUNTIME
        .with(|slot| slot.borrow_mut().application.flush_host = Some(host.clone()));
    let _installed = Installed;
    let registry = host.registry();
    let woken = Arc::new(Woken(AtomicBool::new(false)));
    // Kept until the frame: each waits for the write the flush finishes.
    let mut changed = [registry.changed(), registry.changed()];
    for (change, waker) in changed.iter_mut().zip([
        Waker::from(Arc::new(Fails)),
        Waker::from(Arc::clone(&woken)),
    ]) {
        assert!(
            std::pin::Pin::new(change)
                .poll(&mut Context::from_waker(&waker))
                .is_pending(),
            "nothing was written yet"
        );
    }
    registry
        .publisher(
            StorageName::from_static("notes"),
            Arc::new(MemoryStorage::new()),
        )
        .publish(
            Arc::from(&b"notes"[..]),
            WriteMode::Replace,
            flui_view::persist::Revision::NONE,
        );
    assert!(
        host.flush_within(std::time::Instant::now() + std::time::Duration::from_secs(5))
            .is_complete(),
        "the flush wrote the published bytes"
    );

    dispatch_platform_ui_runtime(
        dispatcher,
        RuntimeTask::Frame(frame.binding, flui_native::frame_request_now()),
    )
    .expect("the frame's turn survives the waker's panic");
    assert_eq!(
        *reports.borrow(),
        [(
            dispatcher.address,
            FailureDisposition::Contained,
            "the waker fails".to_owned()
        )],
        "the panic is reported once, against the frame's presentation"
    );
    assert!(
        woken.0.load(Ordering::SeqCst),
        "the waker after the one that panicked still wakes"
    );
    drop(changed);
    teardown_platform_ui_runtime();
}

fn an_old_frame_binding_never_reaches_a_new_runtime() {
    let _clear = OwnerHostClearGuard::arm();
    let old_installation = prepared_runtime();
    let old_dispatcher = old_installation.dispatcher();
    let old_scenes = Arc::new(AtomicUsize::new(0));
    let old_frame = installed_driver(
        old_installation,
        counting_sink(Arc::clone(&old_scenes)),
        None,
    );
    let new_installation = prepared_runtime();
    let new_dispatcher = new_installation.dispatcher();
    let new_scenes = Arc::new(AtomicUsize::new(0));
    let new_frame = installed_driver(
        new_installation,
        counting_sink(Arc::clone(&new_scenes)),
        None,
    );
    assert_eq!(
        dispatch_platform_ui_runtime(
            old_dispatcher,
            RuntimeTask::Frame(old_frame.binding, flui_native::frame_request_now())
        ),
        Err(DispatchError::StaleRuntime)
    );
    assert_eq!(
        dispatch_platform_ui_runtime(
            new_dispatcher,
            RuntimeTask::Frame(old_frame.binding, flui_native::frame_request_now())
        ),
        Err(DispatchError::StalePresentation)
    );
    dispatch_platform_ui_runtime(
        new_dispatcher,
        RuntimeTask::Frame(new_frame.binding, flui_native::frame_request_now()),
    )
    .expect("current delivery");
    assert_eq!(
        old_scenes.load(Ordering::SeqCst),
        0,
        "stale scene never submitted"
    );
    assert_eq!(
        new_scenes.load(Ordering::SeqCst),
        1,
        "new binding delivered its own scene"
    );
    teardown_platform_ui_runtime();
}

/// A driver that counts the frames it runs, whether or not one has a scene
/// to present, installed for `installation`.
fn frame_counting_driver(installation: WindowInstall) -> (FrameRegistration, Rc<Cell<u32>>) {
    let frames = Rc::new(Cell::new(0));
    let ran = Rc::clone(&frames);
    let frame = installed_driver(
        installation,
        counting_sink(Arc::default()),
        Some(Box::new(move || ran.set(ran.get() + 1))),
    );
    (frame, frames)
}

/// What a window's frame route answers the platform: `Produced` for a frame
/// the owner ran, or took into the turn that is running, and `Declined` for a
/// request whose presentation is gone. The platform asks again for work due
/// at one instant after a frame that ran, so a refused request answered
/// `Produced` would have it ask on every turn of its loop.
fn a_frame_request_is_answered_by_what_became_of_it() {
    use flui_platform::FrameOutcome;

    let _clear = OwnerHostClearGuard::arm();
    let replaced = prepared_runtime();
    let replaced_dispatcher = replaced.dispatcher();
    let replaced_frame = installed_driver(replaced, counting_sink(Arc::default()), None);
    let installation = prepared_runtime();
    let dispatcher = installation.dispatcher();
    let (frame, frames) = frame_counting_driver(installation);
    let binding = frame.binding;
    let ask =
        move || dispatch_platform_frame(dispatcher, binding, flui_native::frame_request_now());

    // (case, dispatcher, binding, answer)
    let rows = [
        (
            "a runtime that was replaced",
            replaced_dispatcher,
            replaced_frame.binding,
            FrameOutcome::Declined,
        ),
        (
            "a binding of another presentation",
            dispatcher,
            replaced_frame.binding,
            FrameOutcome::Declined,
        ),
        (
            "the installed presentation",
            dispatcher,
            binding,
            FrameOutcome::Produced,
        ),
    ];
    for (case, dispatcher, binding, answer) in rows {
        assert_eq!(
            dispatch_platform_frame(dispatcher, binding, flui_native::frame_request_now()),
            answer,
            "{case}"
        );
    }
    assert_eq!(
        frames.get(),
        1,
        "only the installed presentation ran a frame"
    );

    // Asked from inside the owner turn that is running, the frame joins that
    // turn: the owner accepted it, so it counts, and the turn runs it once.
    let nested = Rc::new(Cell::new(None));
    let (answered, counted) = (Rc::clone(&nested), Rc::clone(&frames));
    dispatch_platform_ui_runtime(
        dispatcher,
        RuntimeTask::TestCallback(Box::new(move |_| {
            answered.set(Some((ask(), counted.get())));
        })),
    )
    .expect("the outer turn");
    assert_eq!(
        nested.get(),
        Some((FrameOutcome::Produced, 1)),
        "a frame queued behind the running turn is accepted before it runs"
    );
    assert_eq!(
        frames.get(),
        2,
        "the turn ran the frame it took: counted once, run once"
    );

    // A window calls its handler on the thread that opened it: a request from
    // another one is this crate's defect, never a quiet refusal.
    let off_thread = std::thread::spawn(ask)
        .join()
        .expect_err("a frame request off the owner thread was answered");
    assert!(
        flui_foundation::panic::payload_text(off_thread.as_ref())
            .is_some_and(|text| text.starts_with("BUG:")),
        "the request off the owner thread names its invariant"
    );

    // A presentation whose close the owner accepted refuses the frame asked
    // for behind it, and once it is closed no runtime is left to ask.
    let closing = Rc::new(Cell::new(None));
    let answered = Rc::clone(&closing);
    dispatch_platform_ui_runtime(
        dispatcher,
        RuntimeTask::TestCallback(Box::new(move |_| {
            close_this_window(dispatcher);
            answered.set(Some(ask()));
        })),
    )
    .expect("the closing turn");
    assert_eq!(
        closing.get(),
        Some(FrameOutcome::Declined),
        "a closing presentation"
    );
    assert_eq!(ask(), FrameOutcome::Declined, "a host with no runtime left");
    assert_eq!(frames.get(), 2, "a refused request ran a frame");

    // A frame the running turn took is dropped when the host shuts before
    // the turn reaches it. The platform counted it once; the request that
    // count brings is refused, so nothing is asked for twice.
    let installation = prepared_runtime();
    let dispatcher = installation.dispatcher();
    let (frame, frames) = frame_counting_driver(installation);
    let binding = frame.binding;
    let ask =
        move || dispatch_platform_frame(dispatcher, binding, flui_native::frame_request_now());
    let shut = Rc::new(Cell::new(None));
    let answered = Rc::clone(&shut);
    dispatch_platform_ui_runtime(
        dispatcher,
        RuntimeTask::TestCallback(Box::new(move |_| {
            answered.set(Some(ask()));
            teardown_platform_ui_runtime();
        })),
    )
    .expect("the turn that shuts the host");
    assert_eq!(
        shut.get(),
        Some(FrameOutcome::Produced),
        "a frame queued behind the turn that shuts the host"
    );
    assert_eq!(frames.get(), 0, "a shut host ran the frame it had queued");
    assert_eq!(ask(), FrameOutcome::Declined, "a shut host");
}

fn close_refuses_async_publication_without_cancelling_the_accepted_frame() {
    let _clear = OwnerHostClearGuard::arm();
    let installation = prepared_runtime();
    let dispatcher = installation.dispatcher();
    let scenes = Arc::new(AtomicUsize::new(0));
    let authority = Rc::new(RefCell::new(None::<super::FrameLiveness>));
    let results = Rc::new(RefCell::new(None));
    let frame = installed_driver(
        installation,
        counting_sink(Arc::clone(&scenes)),
        Some(Box::new({
            let authority = Rc::clone(&authority);
            let results = Rc::clone(&results);
            move || {
                let authority = authority.borrow().clone().expect("registered authority");
                let before = authority.is_live();
                close_this_window(dispatcher);
                let after = authority.is_live();
                *results.borrow_mut() = Some((before, after));
            }
        })),
    );
    *authority.borrow_mut() = Some(frame.liveness);
    dispatch_platform_ui_runtime(
        dispatcher,
        RuntimeTask::Frame(frame.binding, flui_native::frame_request_now()),
    )
    .expect("accepted frame completes before close");
    assert_eq!(
        *results.borrow(),
        Some((true, false)),
        "an async result is admitted before the close and refused after it"
    );
    assert_eq!(
        scenes.load(Ordering::SeqCst),
        1,
        "close preserved the accepted frame"
    );
    teardown_platform_ui_runtime();
}

struct ReentrantCapture(Arc<AtomicUsize>);

/// Run a headless platform whose bootstrap only keeps the owner capability,
/// then `scenario` with it on the same thread, as the owner's later turns run:
/// the quit a scenario asks for reaches the handler at once, not after a
/// bootstrap still running.
fn after_bootstrap(
    scenario: impl FnOnce(Rc<flui_native::OwnerPlatform>) -> Result<(), flui_native::BootstrapError>,
) {
    let kept = Rc::new(std::cell::RefCell::new(None));
    let keep = Rc::clone(&kept);
    Box::new(flui_native::testing::HeadlessPlatform::new())
        .run_raising(crate::app::runner::app_handler(move |owner| {
            keep.replace(Some(owner));
            Ok(())
        }))
        .expect("headless run");
    let owner = Rc::new(kept.take().expect("the bootstrap kept the owner"));
    scenario(owner).expect("the scenario");
}

fn native_terminal_callbacks_refuse_late_publication() {
    use flui_platform::PlatformWindow;

    for quit in [false, true] {
        let _clear = OwnerHostClearGuard::arm();
        after_bootstrap(move |owner| {
            let window: Rc<dyn PlatformWindow> = owner
                .open_routed(flui_platform::WindowOptions::default())?
                .try_ready()?;
            let runtime = UiRuntime::for_test();
            runtime.attach_root_widget(&flui_widgets::SizedBox::new(10.0, 10.0))?;
            let mut installation = prepare_replacement_ui_runtime(runtime, Rc::clone(&window));
            let dispatcher = installation.dispatcher();
            installation.terminal_callbacks();
            let scenes = Arc::new(AtomicUsize::new(0));
            let frame = installation
                .frame_driver(FrameDriver::Test(TestFrameDriver {
                    installed: None,
                    sink: counting_sink(Arc::clone(&scenes)),
                    resize: None,
                    prelude: Some(Box::new(move || {
                        if quit {
                            owner.quit();
                        } else {
                            window.close_now();
                        }
                    })),
                }))
                .expect("prepare native driver");
            installation
                .submit()
                .outcome()
                .expect("fresh host completes inline")
                .expect("installed");
            dispatch_platform_ui_runtime(
                dispatcher,
                RuntimeTask::Frame(frame.binding, flui_native::frame_request_now()),
            )
            .expect("already accepted frame finishes");
            assert!(
                !frame.liveness.is_live(),
                "an async result is refused once the window is gone: quit={quit}"
            );
            assert_eq!(scenes.load(Ordering::SeqCst), 1, "quit={quit}");
            teardown_platform_ui_runtime();
            Ok(())
        });
    }
}

impl Drop for ReentrantCapture {
    fn drop(&mut self) {
        // Reenter through the same host API, proving retirement is outside TLS.
        teardown_platform_ui_runtime();
        self.0.fetch_add(1, Ordering::SeqCst);
    }
}

fn a_prepared_single_window_rejects_close_and_quit_before_publication() {
    use flui_platform::PlatformWindow;
    for quit in [false, true] {
        let _clear = OwnerHostClearGuard::arm();
        after_bootstrap(move |owner| {
            let window: Rc<dyn PlatformWindow> = owner
                .open_routed(flui_platform::WindowOptions::default())?
                .try_ready()?;
            let mut prepared =
                prepare_replacement_ui_runtime(UiRuntime::for_test(), Rc::clone(&window));
            prepared.terminal_callbacks();
            let frame = prepared.frame_driver(FrameDriver::Test(TestFrameDriver {
                installed: None,
                sink: counting_sink(Arc::new(AtomicUsize::new(0))),
                prelude: None,
                resize: None,
            }))?;
            assert!(
                !frame.liveness.is_live(),
                "preparation grants no async publication authority"
            );
            if quit {
                owner.quit();
            } else {
                window.close_now();
            }
            let result = prepared
                .submit()
                .outcome()
                .expect("fresh host settles refusal inline");
            assert!(matches!(
                result,
                Err(super::super::installed_host::InstallError::WindowClosed)
            ));
            assert!(
                !frame.liveness.is_live(),
                "terminal preparation never publishes its driver"
            );
            teardown_platform_ui_runtime();
            Ok(())
        });
    }
}

/// Android's Back: `Destroy` fires the window's native close, which retires its
/// sole presentation and with it the UI runtime; the loop then exits and runs
/// the quit hook. A `quit()` with no `Destroy` before it leaves the close to
/// the hook.
fn a_quit_after_the_native_close_dispatches_no_second_close() {
    use flui_platform::PlatformWindow;

    for native_close in [true, false] {
        let _clear = OwnerHostClearGuard::arm();
        after_bootstrap(move |owner| {
            let window: Rc<dyn PlatformWindow> = owner
                .open_routed(flui_platform::WindowOptions::default())?
                .try_ready()?;
            let runtime = UiRuntime::for_test();
            runtime.attach_root_widget(&flui_widgets::SizedBox::new(10.0, 10.0))?;
            let installation = prepare_replacement_ui_runtime(runtime, Rc::clone(&window));
            installation.terminal_callbacks();
            installation
                .submit()
                .outcome()
                .expect("fresh host completes inline")
                .expect("installed");
            let runtimes = || {
                super::super::host::APP_RUNTIME
                    .with(|slot| slot.borrow().installed_host.logical().runtime_count())
            };
            if native_close {
                window.close_now();
                assert_eq!(runtimes(), 0, "the native close retired the runtime");
            }
            let ((), log) = flui_testing::log_capture::capture(|| owner.quit());
            assert!(
                log.contains("Quitting headless platform"),
                "vacuous-pass guard: the quit ran inside the capture\n{log}"
            );
            let complaints = log
                .records()
                .iter()
                .filter(|record| record.level <= tracing::Level::WARN)
                .count();
            assert_eq!(
                complaints,
                0,
                "native_close={native_close}\n{}",
                log.render_at_least(tracing::Level::WARN)
            );
            assert_eq!(runtimes(), 0, "native_close={native_close}");
            teardown_platform_ui_runtime();
            Ok(())
        });
    }
}

fn a_leased_driver_is_retired_after_reentrant_teardown() {
    let _clear = OwnerHostClearGuard::arm();
    let installation = prepared_runtime();
    let dispatcher = installation.dispatcher();
    let retired = Arc::new(AtomicUsize::new(0));
    let capture = ReentrantCapture(Arc::clone(&retired));
    let sink = ScriptedSink::new(move |_, _| {
        let _ = &capture;
        SubmitVerdict::Presented
    });
    let frame = installed_driver(
        installation,
        sink,
        Some(Box::new(teardown_platform_ui_runtime)),
    );
    dispatch_platform_ui_runtime(
        dispatcher,
        RuntimeTask::Frame(frame.binding, flui_native::frame_request_now()),
    )
    .expect("accepted delivery finishes cleanup");
    assert_eq!(
        retired.load(Ordering::SeqCst),
        1,
        "leased resources retire once after the callback"
    );
    assert_eq!(
        dispatch_platform_ui_runtime(
            dispatcher,
            RuntimeTask::Frame(frame.binding, flui_native::frame_request_now())
        ),
        Err(DispatchError::RuntimeUnavailable)
    );
    let next_installation = prepared_runtime();
    let next = next_installation.dispatcher();
    let scenes = Arc::new(AtomicUsize::new(0));
    let frame = installed_driver(next_installation, counting_sink(Arc::clone(&scenes)), None);
    dispatch_platform_ui_runtime(
        next,
        RuntimeTask::Frame(frame.binding, flui_native::frame_request_now()),
    )
    .expect("next incarnation runs");
    assert_eq!(scenes.load(Ordering::SeqCst), 1);
    teardown_platform_ui_runtime();
}

struct FailingCapture(Arc<AtomicUsize>);

impl Drop for FailingCapture {
    fn drop(&mut self) {
        teardown_platform_ui_runtime();
        self.0.fetch_add(1, Ordering::SeqCst);
        panic!("frame capture failure");
    }
}

fn a_driver_failure_remains_first_when_retirement_also_fails() {
    let _clear = OwnerHostClearGuard::arm();
    let installation = prepared_runtime();
    let dispatcher = installation.dispatcher();
    let retired = Arc::new(AtomicUsize::new(0));
    let capture = FailingCapture(Arc::clone(&retired));
    let sink = ScriptedSink::new(move |_, _| {
        let _ = &capture;
        SubmitVerdict::Presented
    });
    let frame = installed_driver(
        installation,
        sink,
        Some(Box::new(|| {
            teardown_platform_ui_runtime();
            panic!("frame prelude failure");
        })),
    );
    let failure = flui_foundation::panic::catch(|| {
        dispatch_platform_ui_runtime(
            dispatcher,
            RuntimeTask::Frame(frame.binding, flui_native::frame_request_now()),
        )
        .expect("admitted frame");
    })
    .expect_err("prelude failed");
    assert_eq!(failure.text(), Some("frame prelude failure"));
    assert_eq!(
        retired.load(Ordering::SeqCst),
        1,
        "competing cleanup still ran once"
    );
    let next_installation = prepared_runtime();
    let next = next_installation.dispatcher();
    let scenes = Arc::new(AtomicUsize::new(0));
    let frame = installed_driver(next_installation, counting_sink(Arc::clone(&scenes)), None);
    dispatch_platform_ui_runtime(
        next,
        RuntimeTask::Frame(frame.binding, flui_native::frame_request_now()),
    )
    .expect("host makes progress after containment");
    assert_eq!(scenes.load(Ordering::SeqCst), 1);
    teardown_platform_ui_runtime();
}

struct RetirementCapture {
    retired: Arc<AtomicUsize>,
    failure: Option<&'static str>,
}

impl Drop for RetirementCapture {
    fn drop(&mut self) {
        teardown_platform_ui_runtime();
        self.retired.fetch_add(1, Ordering::SeqCst);
        if let Some(failure) = self.failure {
            std::panic::panic_any(failure);
        }
    }
}

fn native_owners_retire_independently_after_registry_removal() {
    assert_native_retirement_failures(close_this_window);
    assert_native_retirement_failures(|_| teardown_platform_ui_runtime());
}

fn native_operation_retains_owners_after_the_last_external_handle_is_released() {
    use super::super::native_bindings::{NativeBindings, PreparedNativeWindow};
    use crate::app::window_registry::PreparedWindowRegistration;
    use flui_runtime::owner_turn::PreparedCloseRequest;

    for (resize_failure, driver_failure, handler_failure) in [
        (false, None, None),
        (false, Some("driver retirement"), None),
        (false, None, Some("handler retirement")),
        (false, Some("driver retirement"), Some("handler retirement")),
        (true, Some("driver retirement"), Some("handler retirement")),
    ] {
        let _clear = OwnerHostClearGuard::arm();
        let runtime = UiRuntime::for_test();
        let address = flui_foundation::PresentationAddress {
            ui_runtime_id: runtime.id(),
            presentation_id: runtime.presentation_id(),
        };
        let window = crate::app::window_test_support::headless_test_window();
        let native = NativeBindings::new();
        let retired = Arc::new(AtomicUsize::new(0));
        let driver_capture = RetirementCapture {
            retired: Arc::clone(&retired),
            failure: driver_failure,
        };
        let handler_capture = RetirementCapture {
            retired: Arc::clone(&retired),
            failure: handler_failure,
        };
        let router = native.close_requests();
        let close = PreparedCloseRequest::new(
            address,
            &window,
            Some(crate::app::CloseRequestHandler::new(move |_| {
                let _ = &handler_capture;
                flui_runtime::owner_turn::CloseResponse::Close
            })),
        );
        let owner = Rc::new(RefCell::new(Some(native)));
        let resize_owner = Rc::clone(&owner);
        let resize_retired = Arc::clone(&retired);
        let operation = owner.borrow().as_ref().expect("native owner").clone();
        let (frame, registration) = super::PreparedFrame::new(
            address,
            FrameDriver::Test(TestFrameDriver {
                installed: None,
                sink: ScriptedSink::new(move |_, _| {
                    let _ = &driver_capture;
                    SubmitVerdict::Presented
                }),
                prelude: None,
                resize: Some(Box::new(move |_| {
                    let outgoing = resize_owner.borrow_mut().take();
                    drop(outgoing);
                    assert_eq!(resize_retired.load(Ordering::SeqCst), 0);
                    if resize_failure {
                        std::panic::panic_any("resize failure");
                    }
                })),
            }),
        );
        operation
            .publish(
                address,
                PreparedNativeWindow {
                    text_sizing: None,
                    registration: PreparedWindowRegistration::new(&window),
                    frame: Some(frame),
                    close: Some(close),
                },
            )
            .unwrap_or_else(|_| panic!("publish complete native window"));
        let failure = flui_foundation::panic::catch(move || {
            operation.resize(address, window_metrics(80.0, 60.0, 1.0));
        })
        .err();
        assert_eq!(
            failure.as_ref().and_then(|payload| payload.text()),
            if resize_failure {
                Some("resize failure")
            } else {
                driver_failure.or(handler_failure)
            }
        );
        assert_eq!(
            retired.load(Ordering::SeqCst),
            2,
            "both native owners released"
        );
        assert!(!registration.liveness.is_live());
        assert!(
            router.take(address).is_none(),
            "outliving router has no stale handler"
        );
        assert!(owner.borrow().is_none());
    }
}

fn resize_uses_the_installed_driver_lease_through_failure_and_teardown() {
    use super::super::owner_dispatch::RuntimeEvent;
    use std::cell::Cell;

    for (close, fail, retire_failure) in [
        (false, false, None),
        (false, true, None),
        (true, false, None),
        (true, true, None),
        (true, true, Some("resize resource retirement")),
    ] {
        let _clear = OwnerHostClearGuard::arm();
        let mut installation = prepared_runtime();
        let dispatcher = installation.dispatcher();
        let retired = Arc::new(AtomicUsize::new(0));
        let capture = RetirementCapture {
            retired: Arc::clone(&retired),
            failure: retire_failure,
        };
        let scenes = Arc::new(AtomicUsize::new(0));
        let scene_count = Arc::clone(&scenes);
        let sink = ScriptedSink::new(move |_, _| {
            let _ = &capture;
            scene_count.fetch_add(1, Ordering::SeqCst);
            SubmitVerdict::Presented
        });
        let calls = Rc::new(Cell::new(0));
        let resize_calls = Rc::clone(&calls);
        let during_resize = Arc::clone(&retired);
        let frame = installation
            .frame_driver(FrameDriver::Test(TestFrameDriver {
                installed: None,
                sink,
                prelude: None,
                resize: Some(Box::new(move |metrics| {
                    assert_eq!(metrics, window_metrics(320.0, 200.0, 2.0));
                    resize_calls.set(resize_calls.get() + 1);
                    if close {
                        teardown_platform_ui_runtime();
                    }
                    assert_eq!(
                        during_resize.load(Ordering::SeqCst),
                        0,
                        "active resize retains native resources"
                    );
                    if fail && resize_calls.get() == 1 {
                        std::panic::panic_any("resize failure");
                    }
                })),
            }))
            .expect("prepare resize driver");
        installation
            .submit()
            .outcome()
            .expect("idle host")
            .expect("published resize driver");
        let resize = || {
            dispatch_platform_ui_runtime(
                dispatcher,
                RuntimeTask::Event(RuntimeEvent::Resized(window_metrics(320.0, 200.0, 2.0))),
            )
        };
        let failure = flui_foundation::panic::catch(resize).err();
        assert_eq!(
            failure.as_ref().and_then(|failure| failure.text()),
            // A resize's panic is its operation's, contained (ADR-0258 §1),
            // unless the host shut down in it, which ended the loop.
            if fail && close {
                Some("resize failure")
            } else {
                None
            }
        );
        assert_eq!(calls.get(), 1, "resize reached the installed driver");
        if close {
            assert_eq!(retired.load(Ordering::SeqCst), 1);
            assert!(!frame.liveness.is_live());
            let next_installation = prepared_runtime();
            let next = next_installation.dispatcher();
            let next_frame =
                installed_driver(next_installation, counting_sink(Arc::clone(&scenes)), None);
            dispatch_platform_ui_runtime(
                next,
                RuntimeTask::Frame(next_frame.binding, flui_native::frame_request_now()),
            )
            .expect("new binding runs");
        } else {
            resize().expect("resize restored after failure");
            assert_eq!(calls.get(), 2);
            dispatch_platform_ui_runtime(
                dispatcher,
                RuntimeTask::Frame(frame.binding, flui_native::frame_request_now()),
            )
            .expect("driver still produces frames");
        }
        assert_eq!(scenes.load(Ordering::SeqCst), 1);
        teardown_platform_ui_runtime();
        assert_eq!(retired.load(Ordering::SeqCst), 1);
    }
}

fn a_resize_that_finds_the_driver_leased_reaches_it_at_the_next_checkout() {
    let _clear = OwnerHostClearGuard::arm();
    let mut installation = prepared_runtime();
    let dispatcher = installation.dispatcher();
    let sizes = Rc::new(RefCell::new(Vec::new()));
    let seen = Rc::clone(&sizes);
    let frame = installation
        .frame_driver(FrameDriver::Test(TestFrameDriver {
            installed: None,
            sink: counting_sink(Arc::new(AtomicUsize::new(0))),
            prelude: None,
            resize: Some(Box::new(move |metrics| {
                seen.borrow_mut().push(metrics);
                if seen.borrow().len() == 1 {
                    std::panic::panic_any("deferred resize failure");
                }
            })),
        }))
        .expect("prepare resize driver");
    installation
        .submit()
        .outcome()
        .expect("idle host")
        .expect("published resize driver");
    let host = super::super::host::APP_RUNTIME.with(|slot| slot.borrow().installed_host.clone());
    // Hold the published driver out on a lease, as a frame in progress does.
    let drivers = super::FrameDrivers {
        records: vec![frame.liveness.0.upgrade().expect("live record")],
        retirement: host.native().retirement(),
    };
    let lease = drivers
        .checkout_presentation(dispatcher.address)
        .expect("lease the installed driver");
    let size = |width| window_metrics(width, 200.0, 2.0);
    host.native().resize(dispatcher.address, size(300.0));
    host.native().resize(dispatcher.address, size(320.0));
    assert!(
        sizes.borrow().is_empty(),
        "the leased driver is not reached"
    );
    drop(lease);

    let frame_now = || {
        dispatch_platform_ui_runtime(
            dispatcher,
            RuntimeTask::Frame(frame.binding, flui_native::frame_request_now()),
        )
    };
    // The resize's panic is the frame operation's, contained (ADR-0258 §1).
    frame_now().expect("the resize's panic is contained");
    assert_eq!(
        *sizes.borrow(),
        [size(320.0)],
        "the latest resize reaches the driver before its next frame"
    );
    frame_now().expect("deliver frame");
    frame_now().expect("deliver frame");
    assert_eq!(
        *sizes.borrow(),
        [size(320.0), size(320.0)],
        "a resize that panicked is tried again once, and is gone once applied"
    );
    teardown_platform_ui_runtime();
}

fn assert_native_retirement_failures(retire: fn(PresentationDispatcher)) {
    for (driver_failure, handler_failure) in [
        (None, None),
        (Some("driver retirement"), None),
        (None, Some("handler retirement")),
        (Some("driver retirement"), Some("handler retirement")),
    ] {
        let _clear = OwnerHostClearGuard::arm();
        let window = crate::app::window_test_support::headless_test_window();
        let mut installation = prepare_replacement_ui_runtime(UiRuntime::for_test(), window);
        let dispatcher = installation.dispatcher();
        let retired = Arc::new(AtomicUsize::new(0));
        let driver_capture = RetirementCapture {
            retired: Arc::clone(&retired),
            failure: driver_failure,
        };
        installation
            .frame_driver(FrameDriver::Test(TestFrameDriver {
                installed: None,
                sink: ScriptedSink::new(move |_, _| {
                    let _ = &driver_capture;
                    SubmitVerdict::Presented
                }),
                prelude: None,
                resize: None,
            }))
            .expect("prepare retirement driver");
        let handler_capture = RetirementCapture {
            retired: Arc::clone(&retired),
            failure: handler_failure,
        };
        installation.close_requests(Some(crate::app::CloseRequestHandler::new(move |_| {
            let _ = &handler_capture;
            flui_runtime::owner_turn::CloseResponse::Close
        })));
        installation
            .submit()
            .outcome()
            .expect("idle host completes installation")
            .expect("joint driver and close handler publication");
        let failure = flui_foundation::panic::catch(|| retire(dispatcher)).err();
        assert_eq!(
            failure.is_some(),
            driver_failure.or(handler_failure).is_some(),
            "retirement reports exactly the injected failure"
        );
        assert_eq!(
            failure.as_ref().and_then(|payload| payload.text()),
            driver_failure.or(handler_failure),
            "the first retirement failure stays authoritative"
        );
        assert_eq!(
            retired.load(Ordering::SeqCst),
            2,
            "both native owners retired"
        );
        let next_installation = prepared_runtime();
        let next = next_installation.dispatcher();
        let scenes = Arc::new(AtomicUsize::new(0));
        let frame = installed_driver(next_installation, counting_sink(Arc::clone(&scenes)), None);
        dispatch_platform_ui_runtime(
            next,
            RuntimeTask::Frame(frame.binding, flui_native::frame_request_now()),
        )
        .expect("next runtime delivers after retirement");
        assert_eq!(scenes.load(Ordering::SeqCst), 1);
        teardown_platform_ui_runtime();
    }
}

#[test]
fn installed_frame_driver_contract() {
    crate::table_test::run_table(
        "installed_frame_driver_contract",
        &[
            #[cfg(not(target_os = "ios"))]
            (
                "deadlines_survive_a_sibling_install_and_close",
                deadlines_survive_a_sibling_install_and_close as fn(),
            ),
            #[cfg(all(feature = "testing", not(target_os = "ios")))]
            (
                "a_window_whose_frames_are_off_wakes_the_loop_for_none_of_its_surface",
                a_window_whose_frames_are_off_wakes_the_loop_for_none_of_its_surface as fn(),
            ),
            #[cfg(all(
                feature = "testing",
                not(any(target_os = "android", target_os = "ios"))
            ))]
            (
                "the_loop_wakes_for_no_floor_of_a_window_the_raster_thread_settled",
                the_loop_wakes_for_no_floor_of_a_window_the_raster_thread_settled as fn(),
            ),
            #[cfg(all(
                feature = "testing",
                not(any(target_os = "android", target_os = "ios"))
            ))]
            (
                "a_desktop_window_draws_its_scene_plugins_frame_in_place_of_the_widget_frame",
                a_desktop_window_draws_its_scene_plugins_frame_in_place_of_the_widget_frame
                    as fn(),
            ),
            #[cfg(all(
                feature = "testing",
                not(any(target_os = "android", target_os = "ios"))
            ))]
            (
                "a_desktop_window_is_told_when_no_frame_of_it_is_on_its_way_to_a_present",
                a_desktop_window_is_told_when_no_frame_of_it_is_on_its_way_to_a_present as fn(),
            ),
            #[cfg(all(
                feature = "testing",
                not(any(target_os = "android", target_os = "ios"))
            ))]
            (
                "a_desktop_windows_grant_reaches_the_application_through_its_handle",
                a_desktop_windows_grant_reaches_the_application_through_its_handle as fn(),
            ),
            #[cfg(all(
                feature = "testing",
                not(any(target_os = "android", target_os = "ios"))
            ))]
            (
                "a_window_shows_the_colour_of_its_frames_where_they_do_not_reach",
                a_window_shows_the_colour_of_its_frames_where_they_do_not_reach as fn(),
            ),
            #[cfg(all(
                feature = "testing",
                not(any(target_os = "android", target_os = "ios"))
            ))]
            (
                "a_window_s_text_follows_the_stripes_of_its_display_and_the_user_s_wish",
                a_window_s_text_follows_the_stripes_of_its_display_and_the_user_s_wish as fn(),
            ),
            #[cfg(all(
                feature = "testing",
                not(any(target_os = "android", target_os = "ios"))
            ))]
            (
                "a_window_handle_can_change_swap_mode_and_frame_latency_at_runtime",
                a_window_handle_can_change_swap_mode_and_frame_latency_at_runtime as fn(),
            ),
            #[cfg(all(
                feature = "testing",
                not(any(target_os = "android", target_os = "ios"))
            ))]
            (
                "an_idle_window_draws_the_frame_its_snapshot_waits_for",
                an_idle_window_draws_the_frame_its_snapshot_waits_for as fn(),
            ),
            #[cfg(all(
                feature = "testing",
                not(any(target_os = "android", target_os = "ios"))
            ))]
            (
                "a_resize_step_returns_with_its_frame_drawn",
                a_resize_step_returns_with_its_frame_drawn as fn(),
            ),
            #[cfg(all(
                feature = "testing",
                not(any(target_os = "android", target_os = "ios"))
            ))]
            (
                "a_present_that_did_not_wait_arms_the_refresh_deadline_only_for_a_wanted_frame",
                a_present_that_did_not_wait_arms_the_refresh_deadline_only_for_a_wanted_frame
                    as fn(),
            ),
            #[cfg(all(not(target_os = "android"), not(target_arch = "wasm32")))]
            (
                "agent_notification_follows_live_native_initialization",
                agent_notification_follows_live_native_initialization as fn(),
            ),
            (
                "unfinished_installation_closes_its_native_window",
                unfinished_installation_closes_its_native_window as fn(),
            ),
            (
                "a_refused_window_closes_as_one_no_longer_installing",
                a_refused_window_closes_as_one_no_longer_installing,
            ),
            (
                "a_host_torn_down_answers_the_installation_in_its_queue",
                a_host_torn_down_answers_the_installation_in_its_queue,
            ),
            (
                "an_installation_dropped_with_no_step_run_is_answered",
                an_installation_dropped_with_no_step_run_is_answered,
            ),
            (
                "unpublished_window_retires_native_resources_independently",
                unpublished_window_retires_native_resources_independently as fn(),
            ),
            (
                "a_reentrant_rendered_install_publishes_runtime_and_driver_together",
                a_reentrant_rendered_install_publishes_runtime_and_driver_together as fn(),
            ),
            (
                "native_operation_retains_owners_after_the_last_external_handle_is_released",
                native_operation_retains_owners_after_the_last_external_handle_is_released
                    as fn(),
            ),
            (
                "resize_uses_the_installed_driver_lease_through_failure_and_teardown",
                resize_uses_the_installed_driver_lease_through_failure_and_teardown as fn(),
            ),
            (
                "a_resize_that_finds_the_driver_leased_reaches_it_at_the_next_checkout",
                a_resize_that_finds_the_driver_leased_reaches_it_at_the_next_checkout as fn(),
            ),
            (
                "a_registered_driver_delivers_the_product_scene",
                a_registered_driver_delivers_the_product_scene as fn(),
            ),
            (
                "a_flush_waker_that_panics_is_reported_and_the_next_still_wakes",
                a_flush_waker_that_panics_is_reported_and_the_next_still_wakes as fn(),
            ),
            (
                "an_old_frame_binding_never_reaches_a_new_runtime",
                an_old_frame_binding_never_reaches_a_new_runtime as fn(),
            ),
            (
                "a_frame_request_is_answered_by_what_became_of_it",
                a_frame_request_is_answered_by_what_became_of_it as fn(),
            ),
            (
                "close_refuses_async_publication_without_cancelling_the_accepted_frame",
                close_refuses_async_publication_without_cancelling_the_accepted_frame as fn(),
            ),
            (
                "native_terminal_callbacks_refuse_late_publication",
                native_terminal_callbacks_refuse_late_publication as fn(),
            ),
            (
                "a_prepared_single_window_rejects_close_and_quit_before_publication",
                a_prepared_single_window_rejects_close_and_quit_before_publication as fn(),
            ),
            (
                "a_quit_after_the_native_close_dispatches_no_second_close",
                a_quit_after_the_native_close_dispatches_no_second_close as fn(),
            ),
            (
                "a_leased_driver_is_retired_after_reentrant_teardown",
                a_leased_driver_is_retired_after_reentrant_teardown as fn(),
            ),
            (
                "native_owners_retire_independently_after_registry_removal",
                native_owners_retire_independently_after_registry_removal as fn(),
            ),
            (
                "a_driver_failure_remains_first_when_retirement_also_fails",
                a_driver_failure_remains_first_when_retirement_also_fails as fn(),
            ),
        ],
    );
}

#[cfg(not(target_os = "ios"))]
fn deadlines_survive_a_sibling_install_and_close() {
    use super::super::{
        desktop::DesktopWakeDeadlines, first_reveal::FirstReveal, frame_pacing::FallbackWake,
    };
    let _clear = OwnerHostClearGuard::arm();
    // Both reveal deadlines are already due, so an unrelated future deadline
    // cannot hide their loss in the owner's earliest-deadline fold.
    let now = web_time::Instant::now()
        .checked_sub(web_time::Duration::from_secs(10))
        .expect("clock supports a recent past deadline");
    let mut installed = Vec::new();
    for offset in [0, 2] {
        let reveal = Rc::new(FirstReveal::new());
        assert!(!reveal.after_frame(false, now + web_time::Duration::from_secs(offset)));
        let deadline = reveal.next_deadline().expect("armed reveal");
        let sources = Rc::new(DesktopWakeDeadlines {
            fallback: Rc::new(FallbackWake::new()),
            first_reveal: reveal,
        });
        let mut installation = super::super::owner_dispatch::prepare_ui_runtime_alongside(
            UiRuntime::for_test(),
            crate::app::window_test_support::headless_test_window(),
        );
        let dispatcher = installation.dispatcher();
        let frame = installation
            .frame_driver(FrameDriver::TestDeadlines(sources))
            .expect("deadline driver");
        installation
            .submit()
            .outcome()
            .expect("settled")
            .expect("installed");
        installed.push((dispatcher, deadline, frame));
    }
    let earliest = || super::super::host::APP_RUNTIME.with(|slot| slot.borrow().next_wake());
    assert_eq!(
        earliest(),
        Some(installed[0].1),
        "installing B retains A's earlier deadline"
    );
    let host = super::super::host::APP_RUNTIME.with(|slot| slot.borrow().installed_host.clone());
    // Use the actual published record; this private view exposes the existing
    // checkout operation without adding a test API to native storage.
    let drivers = super::FrameDrivers {
        records: vec![installed[0].2.liveness.0.upgrade().expect("live record")],
        retirement: host.native().retirement(),
    };
    let lease = drivers
        .checkout_presentation(installed[0].0.address)
        .expect("lease the installed native driver");
    assert_eq!(
        earliest(),
        Some(installed[0].1),
        "leasing A's driver does not hide its pacing metadata"
    );
    installed[0]
        .0
        .runtime()
        .lifecycle(flui_scheduler::AppLifecycleState::Hidden)
        .expect("hide A");
    assert_eq!(
        earliest(),
        Some(installed[1].1),
        "hidden A contributes no visual deadline"
    );
    installed[0]
        .0
        .runtime()
        .lifecycle(flui_scheduler::AppLifecycleState::Resumed)
        .expect("resume A");
    assert_eq!(
        earliest(),
        Some(installed[0].1),
        "resume restores the retained retry deadline"
    );
    close_this_window(installed[1].0);
    assert_eq!(
        earliest(),
        Some(installed[0].1),
        "closing B retains A's deadline"
    );
    drop(lease);
    assert_eq!(earliest(), Some(installed[0].1));
    close_this_window(installed[0].0);
    assert_eq!(
        earliest(),
        None,
        "closed presentations contribute no deadline"
    );
    teardown_platform_ui_runtime();
}

#[cfg(all(feature = "testing", not(target_os = "ios")))]
use super::super::raster_host::tests::LoopRasterHost;

/// A window whose frames are off wakes the loop for none of its raster work:
/// the surface it is owed is served only by its own frame, so the loop's
/// wake reporting it would hand the platform a past instant that no wake
/// moves. Its frames back on, the loop wakes for it again.
///
/// Red-check: let `AppRuntime::raster_wake` count every window's raster work, and the hidden
/// window's deadline is reported.
/// ```diff
/// src/app/runtime.rs
/// -                host.wake_deadline(|address, at| {
/// -                    (logical.frame_due_for(address.ui_runtime_id, at).ok()).flatten()
/// -                })
/// +                host.wake_deadline(|_, at| Some(at))
/// ```
#[cfg(all(feature = "testing", not(target_os = "ios")))]
fn a_window_whose_frames_are_off_wakes_the_loop_for_none_of_its_surface() {
    use super::super::{
        desktop::DesktopWakeDeadlines,
        first_reveal::FirstReveal,
        frame_pacing::FallbackWake,
        raster_host::{
            RasterFactory, SharedRasterHost,
            tests::{attach_a_window, owe_a_surface},
        },
    };
    let _clear = OwnerHostClearGuard::arm();
    let mut installed = Vec::new();
    for _ in 0..2 {
        let sources = Rc::new(DesktopWakeDeadlines {
            fallback: Rc::new(FallbackWake::new()),
            first_reveal: Rc::new(FirstReveal::new()),
        });
        let mut installation = super::super::owner_dispatch::prepare_ui_runtime_alongside(
            UiRuntime::for_test(),
            crate::app::window_test_support::headless_test_window(),
        );
        let dispatcher = installation.dispatcher();
        let frame = installation
            .frame_driver(FrameDriver::TestDeadlines(sources))
            .expect("deadline driver");
        installation
            .submit()
            .outcome()
            .expect("settled")
            .expect("installed");
        installed.push((dispatcher, frame));
    }
    let slots = flui_engine::testing::ScriptedSlots::new();
    let shared = SharedRasterHost::new(
        RasterFactory::Scripted(slots.clone()),
        flui_engine::RasterPlacement::Inline,
    );
    let _previous = LoopRasterHost::swap_in(&shared);
    let (hidden, shown) = (installed[1].0.address, installed[0].0.address);
    let _window = attach_a_window(&shared, shown, 1);
    let owed = owe_a_surface(&shared, &slots, hidden, 2);
    // The loop's wake for raster work alone: the runtimes' own deadlines
    // can come before the owed surface's pace on a slow run and hide it from the loop's
    // minimum.
    let earliest = || {
        super::super::host::APP_RUNTIME.with(|slot| {
            let runtime = slot.borrow();
            let raster = runtime.raster_wake();
            assert!(
                raster.is_none_or(|at| runtime.next_wake().is_some_and(|wake| wake <= at)),
                "the loop's wake counts its raster work"
            );
            raster
        })
    };
    let lifecycle = |state| {
        installed[1]
            .0
            .runtime()
            .lifecycle(state)
            .expect("the window's lifecycle changes");
    };

    lifecycle(flui_scheduler::AppLifecycleState::Hidden);
    let while_hidden = earliest();
    lifecycle(flui_scheduler::AppLifecycleState::Resumed);
    let once_resumed = earliest();

    // Everything the row installed goes before it asserts, so a failed
    // assertion leaves the table's later rows the loop they expect; the
    // loop's own raster host comes back however the row ends.
    close_this_window(installed[1].0);
    close_this_window(installed[0].0);
    teardown_platform_ui_runtime();

    assert_ne!(
        while_hidden,
        Some(owed),
        "no other window's wake reports the hidden window's surface"
    );
    assert_eq!(once_resumed, Some(owed), "its own wake reports it again");
}

/// The loop's wake waives the in-flight floor of a window whose frame the
/// raster thread settled and whose wake has returned, beside a window whose
/// frame the thread still renders, whose floor it keeps (ADR-0305 §5). Each
/// runtime is built as a runner builds one (`host::build_ui_runtime`), so the
/// rule each reads is the one `build_lending_ui_runtime` installs.
///
/// Red-check: leave `with_floor_owed` out of `build_lending_ui_runtime`, and the settled window's
/// floor is reported.
/// ```diff
/// src/app/runner/host.rs
/// -        host = host
/// -            .with_floor_owed(move |address| raster_host.floor_owed(address))
/// -            .with_window_snapshot(move |address, region, on_answer| {
/// +        let _ = raster_host;
/// +        host = host.with_window_snapshot(move |address, region, on_answer| {
/// ```
/// Red-check: owe every floor whatever the host says, and the settled window's floor is reported.
/// ```diff
/// /crates/flui-runtime/src/ui_runtime/frame_clock.rs
/// -            .is_none_or(|floor_owed| floor_owed(address))
/// +            .is_none_or(|_| true)
/// ```
#[cfg(all(
    feature = "testing",
    not(any(target_os = "android", target_os = "ios"))
))]
fn the_loop_wakes_for_no_floor_of_a_window_the_raster_thread_settled() {
    use super::super::raster_host::{
        RasterSlot,
        tests::{THREAD_WAIT, attach_two, unattached_threaded_host},
    };
    let _clear = OwnerHostClearGuard::arm();
    // Before the runtimes are built: the builder installs the rule of the
    // loop's raster host.
    let (shared, slots) = unattached_threaded_host();
    let _previous = LoopRasterHost::swap_in(&shared);
    let prepared = || {
        let runtime = super::super::host::build_ui_runtime(
            crate::app::window_test_support::headless_test_window(),
            1.0,
        )
        .expect("the runner builds a runtime");
        runtime
            .attach_root_widget(&flui_widgets::SizedBox::new(20.0, 20.0))
            .expect("the root attaches");
        super::super::owner_dispatch::prepare_ui_runtime_alongside(
            runtime,
            crate::app::window_test_support::headless_test_window(),
        )
    };
    let (mut settled, mut drawn) = (prepared(), prepared());
    let (settled_at, drawn_at) = (settled.dispatcher().address, drawn.dispatcher().address);
    let wakes = attach_two(&shared, settled_at, drawn_at);
    let install = |installation: &mut WindowInstall| {
        let dispatcher = installation.dispatcher();
        let frame = installation
            .frame_driver(FrameDriver::TestRaster(RasterSlot {
                host: shared.clone(),
                address: dispatcher.address,
                size: (20, 20),
                device: flui_engine::device::DeviceHealth::Healthy,
                renderer_dead: false,
            }))
            .expect("the raster driver");
        (dispatcher, frame)
    };
    let (settled_window, settled_frame) = install(&mut settled);
    let (drawn_window, drawn_frame) = install(&mut drawn);
    for installation in [settled, drawn] {
        installation
            .submit()
            .outcome()
            .expect("settled")
            .expect("installed");
    }
    let frame_now = |dispatcher, frame: &FrameRegistration| {
        let _outcome =
            dispatch_platform_frame(dispatcher, frame.binding, flui_native::frame_request_now());
    };
    // The first window's frame settles on the thread, whose wake returns.
    frame_now(settled_window, &settled_frame);
    let woken = flui_foundation::testing::try_eventually(THREAD_WAIT, || {
        (wakes.load(Ordering::SeqCst) > 0).then_some(())
    })
    .is_ok();
    // The second window's frame stays on the thread.
    let render = slots.hold_next_render();
    frame_now(drawn_window, &drawn_frame);
    let rendering = render.has_begun_within(THREAD_WAIT);
    // Each window's floor, read with every floor counted: while the raster
    // host is turning, its rule cannot read it and owes every floor.
    let floor_of = |dispatcher| {
        let floor = Rc::new(Cell::new(None));
        let read = Rc::clone(&floor);
        let turning = shared.clone();
        dispatch_platform_ui_runtime(
            dispatcher,
            RuntimeTask::TestCallback(Box::new(move |ui_runtime| {
                read.set(
                    turning
                        .try_with(|_| ui_runtime.next_wake())
                        .expect("the raster host is idle"),
                );
            })),
        )
        .expect("the runtime answers");
        floor.get()
    };
    // A floor rounds up from now in 50 ms steps, so which window's comes
    // first depends on when it is read. Read at a moment the settled
    // window's comes first, with no step crossed during the reads: the loop
    // reporting the earlier floor then tells the waived one from the kept.
    let loop_wake = || super::super::host::APP_RUNTIME.with(|slot| slot.borrow().next_wake());
    let read = flui_foundation::testing::try_eventually(THREAD_WAIT, || {
        let (settled_floor, drawn_floor) = (floor_of(settled_window), floor_of(drawn_window));
        let earliest = loop_wake();
        let unmoved =
            (floor_of(settled_window), floor_of(drawn_window)) == (settled_floor, drawn_floor);
        (unmoved && settled_floor.is_some() && settled_floor < drawn_floor).then_some((
            settled_floor,
            drawn_floor,
            earliest,
        ))
    })
    .ok();

    // Everything the row installed goes before it asserts, so a failed
    // assertion leaves the table's later rows the loop they expect.
    render.release();
    close_this_window(settled_window);
    close_this_window(drawn_window);
    teardown_platform_ui_runtime();

    assert!(
        woken,
        "the thread settled the first frame and woke its window"
    );
    assert!(rendering, "the thread renders the second frame");
    let Some((settled_floor, drawn_floor, earliest)) = read else {
        panic!("the settled window's floor never came first: both windows hold a frame in flight");
    };
    assert_ne!(
        earliest, settled_floor,
        "the loop wakes for no floor of the settled window"
    );
    assert_eq!(
        earliest, drawn_floor,
        "it wakes for the rendering window's floor"
    );
}

/// A desktop window whose scene hook draws a scene shows that
/// scene, lent to its slot, and runs no widget frame; a hook that draws
/// nothing leaves the window its widget frame (ADR-0391). Either way the
/// hook is asked once for the wake's frame, at the window's physical size,
/// the frame request the wake served is consumed, and the frame reveals the
/// window. A hook that panics is contained, the widget frame runs and the reload
/// hook beside it is still served. A window whose frames are off does not ask
/// the hook. The plugin's scene and a widget frame the pump ran each answer the
/// open through `Windows` the window's first frame waits for; a wake whose
/// frames are off answers nothing.
///
/// Red-check: take the `ScenePlugin::own_frame` call out of `DesktopFrameDriver::turn`, and the
/// drawing hook is never asked.
/// ```diff
/// src/app/runner/desktop.rs
/// -            if let Some(owned) = scene_plugin.own_frame(ui_runtime, raster) {
/// +            if let Some(owned) = false
/// +                .then(|| scene_plugin.own_frame(ui_runtime, raster))
/// +                .flatten()
/// +            {
/// ```
/// Red-check: drop the `PluginFrame` instead of finishing it, and the frame request stays
/// scheduled.
/// ```diff
/// src/app/runner/desktop.rs
/// -            let _served = caught.contain(|| owned.finish(ui_runtime, &self.raster));
/// +            let _served = caught.contain(|| drop(owned));
/// ```
/// Red-check: skip the plugin frame's `after_presented`, and the window is never revealed.
/// ```diff
/// src/app/runner/desktop.rs
/// -            let _paced =
/// -                caught.contain(|| self.after_presented(crate::app::runner::run_now(), None));
/// ```
/// Red-check: take the `frames_run` check out of `own_frame`, and the hidden window asks the hook.
/// ```diff
/// src/app/hot_reload/scene.rs
/// -        if !ui_runtime.scheduler().frames_run() {
/// -            return None;
/// -        }
/// ```
/// Red-check: take the first frame's answer out of the plugin's branch of `turn`, and the window
/// the plugin draws never answers its open.
/// ```diff
/// src/app/runner/desktop.rs
///              // `Windows` is answered at the plugin's first scene on it.
/// -            caught.contain(|| first_frame_ran(&mut self.first_mount));
/// ```
#[cfg(all(
    feature = "testing",
    not(any(target_os = "android", target_os = "ios"))
))]
fn a_desktop_window_draws_its_scene_plugins_frame_in_place_of_the_widget_frame() {
    use flui_engine::testing::{ScriptedSlots, SlotCall};
    use flui_view::dev_reload::{DevReloadHook, DevSceneHook, ReloadEvent, ReloadWake};

    use super::super::{
        desktop::{DesktopFrameDriver, DesktopWakeDeadlines},
        first_reveal::FirstReveal,
        frame_pacing::FallbackWake,
        raster_host::{RasterFactory, RasterSlot, SharedRasterHost, tests::attach_a_window},
    };
    use crate::app::hot_reload::CodeReload;

    /// What a scene plugin's hook does when it is asked for a frame.
    #[derive(Debug, Clone, Copy, PartialEq)]
    enum Answer {
        /// The application installs no scene hook.
        NotInstalled,
        /// Draws an empty scene.
        Draws,
        /// Has no scene to draw.
        DrawsNothing,
        /// Panics, as user code may.
        Panics,
    }

    /// A scene plugin's hook, recording the size of each frame it was asked
    /// for.
    struct SceneHook {
        answer: Answer,
        asked: Arc<flui_foundation::sync::CrossThreadMutex<Vec<(f64, f64)>>>,
    }

    impl DevSceneHook for SceneHook {
        #[expect(unsafe_code, reason = "implements `scene_frame`, an `unsafe fn`")]
        unsafe fn scene_frame(
            &mut self,
            width: f64,
            height: f64,
            render: &mut dyn FnMut(&flui_layer::Scene, bool) -> bool,
        ) -> bool {
            self.asked.lock().push((width, height));
            match self.answer {
                Answer::Draws => render(
                    &flui_layer::Scene::new(flui_layer::LayerTree::default()),
                    true,
                ),
                Answer::NotInstalled | Answer::DrawsNothing => false,
                Answer::Panics => std::panic::panic_any("a scene plugin's hook panics"),
            }
        }
    }

    /// The reload hook installed beside it: its first poll delivers a version.
    struct OneVersion {
        /// The reassembles reported to the hook.
        reassembled: Arc<std::sync::atomic::AtomicUsize>,
        loaded: bool,
    }

    impl DevReloadHook for OneVersion {
        fn attach(&mut self, _wake: ReloadWake) {}

        fn poll(&mut self) -> ReloadEvent {
            if std::mem::replace(&mut self.loaded, true) {
                ReloadEvent::Unchanged
            } else {
                ReloadEvent::Loaded(flui_view::dev_reload::CodeVersion::new(
                    flui_view::dev_reload::LayoutEpoch::try_new(1).expect("not zero"),
                    flui_view::dev_reload::Revision::try_new(1).expect("not zero"),
                ))
            }
        }

        fn applied(&mut self, outcome: &flui_view::dev_reload::ReloadOutcome<'_>) {
            if matches!(
                outcome,
                flui_view::dev_reload::ReloadOutcome::Reassembled { .. }
            ) {
                self.reassembled
                    .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            }
        }
    }

    /// One wake of the window: what its hook answers and whether its frames
    /// are on.
    #[derive(Debug, Clone, Copy)]
    struct Case {
        answer: Answer,
        shown: bool,
    }
    /// What the wake made of the window's frame.
    #[derive(Debug, PartialEq)]
    struct Seen {
        asked: Vec<(f64, f64)>,
        lent: usize,
        /// Widget frames the slot rendered.
        rendered: usize,
        scheduled: Option<bool>,
        revealed: bool,
        /// Outcomes of the reassemble the wake's boundary ran, reported to the hook.
        reassembled: usize,
        /// Whether the wake ran the first frame an open through `Windows`
        /// waits for: a widget frame the pump ran, or the plugin's scene.
        answered: bool,
        /// Whether the window was told the colour it shows where its frames do not reach.
        told_its_color: bool,
    }

    const SIZE: (u32, u32) = (20, 30);
    let size = (f64::from(SIZE.0), f64::from(SIZE.1));
    for (case, expected) in [
        // The plugin's scene is lent to the window's slot and no widget
        // frame renders beside it.
        (
            Case {
                answer: Answer::Draws,
                shown: true,
            },
            Seen {
                asked: vec![size],
                lent: 1,
                rendered: 0,
                scheduled: Some(false),
                revealed: true,
                reassembled: 1,
                answered: true,
                told_its_color: true,
            },
        ),
        // A hook that draws nothing lends no scene: the widget frame runs.
        (
            Case {
                answer: Answer::DrawsNothing,
                shown: true,
            },
            Seen {
                asked: vec![size],
                lent: 0,
                rendered: 1,
                scheduled: Some(false),
                revealed: true,
                reassembled: 1,
                answered: true,
                told_its_color: true,
            },
        ),
        // A hook that panics is contained and dropped: the widget frame runs.
        (
            Case {
                answer: Answer::Panics,
                shown: true,
            },
            Seen {
                asked: vec![size],
                lent: 0,
                rendered: 1,
                scheduled: Some(false),
                revealed: true,
                reassembled: 1,
                answered: true,
                told_its_color: true,
            },
        ),
        // A window whose frames are off is not drawn: the hook is not asked.
        (
            Case {
                answer: Answer::Draws,
                shown: false,
            },
            Seen {
                asked: vec![],
                lent: 0,
                rendered: 0,
                scheduled: Some(false),
                revealed: false,
                reassembled: 1,
                answered: false,
                told_its_color: false,
            },
        ),
        // No scene hook is installed: the widget frame runs.
        (
            Case {
                answer: Answer::NotInstalled,
                shown: true,
            },
            Seen {
                asked: vec![],
                lent: 0,
                rendered: 1,
                scheduled: Some(false),
                revealed: true,
                reassembled: 1,
                answered: true,
                told_its_color: true,
            },
        ),
    ] {
        let Case { answer, shown } = case;
        let _clear = OwnerHostClearGuard::arm();
        let slots = ScriptedSlots::new();
        let shared = SharedRasterHost::new(
            RasterFactory::Scripted(slots.clone()),
            flui_engine::RasterPlacement::Inline,
        );
        let _previous = LoopRasterHost::swap_in(&shared);
        let runtime = UiRuntime::for_test();
        runtime
            .attach_root_widget(&flui_widgets::SizedBox::new(20.0, 30.0))
            .expect("the root attaches");
        let host_window = crate::app::window_test_support::headless_test_host_window();
        let window: Rc<dyn flui_platform::PlatformWindow> = host_window.clone();
        let asked = Arc::new(flui_foundation::sync::CrossThreadMutex::new(Vec::new()));
        let reassembled = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let mut config = crate::app::AppConfig::new().dev_reload({
            let reassembled = Arc::clone(&reassembled);
            move || OneVersion {
                reassembled: Arc::clone(&reassembled),
                loaded: false,
            }
        });
        if answer != Answer::NotInstalled {
            let asked = Arc::clone(&asked);
            config = config.dev_scene(move || SceneHook {
                answer,
                asked: Arc::clone(&asked),
            });
        }
        let reload = CodeReload::from_config(&config).register_ui_runtime(&runtime);
        let mut installation =
            super::super::owner_dispatch::prepare_ui_runtime_alongside(runtime, Rc::clone(&window));
        let dispatcher = installation.dispatcher();
        let _window = attach_a_window(&shared, dispatcher.address, 1);
        let first_reveal = Rc::new(FirstReveal::new());
        let first_mount = Rc::new(super::super::window_host::FirstMount::default());
        let frame = installation
            .frame_driver(FrameDriver::Desktop(DesktopFrameDriver {
                deadlines: Rc::new(DesktopWakeDeadlines {
                    fallback: Rc::new(FallbackWake::new()),
                    first_reveal: Rc::clone(&first_reveal),
                }),
                raster: RasterSlot {
                    host: shared,
                    address: dispatcher.address,
                    size: SIZE,
                    device: flui_engine::device::DeviceHealth::Healthy,
                    renderer_dead: false,
                },
                scene_plugin: reload.scene_plugin(),
                code_reload: reload,
                reveal_window: Rc::downgrade(&window),
                uncovered: super::super::uncovered_color::UncoveredColor::of(&host_window),
                device_retry: None,
                first_mount: Some(Rc::clone(&first_mount)),
            }))
            .expect("the desktop driver");
        installation
            .submit()
            .outcome()
            .expect("settled")
            .expect("installed");
        if !shown {
            dispatcher
                .runtime()
                .lifecycle(flui_scheduler::AppLifecycleState::Hidden)
                .expect("the window's lifecycle changes");
        }
        let _outcome =
            dispatch_platform_frame(dispatcher, frame.binding, flui_native::frame_request_now());
        if !shown {
            // The frame of a window nobody sees leaves its wake to the owner's
            // turn (ADR-0507).
            super::super::owner_dispatch::serve_unseen_runtimes();
        }
        // The frame request the wake served, still held, would keep the
        // window's next request from waking it.
        let scheduled = Rc::new(Cell::new(None));
        let read = Rc::clone(&scheduled);
        dispatch_platform_ui_runtime(
            dispatcher,
            RuntimeTask::TestCallback(Box::new(move |ui_runtime| {
                read.set(Some(ui_runtime.scheduler().is_frame_scheduled()));
            })),
        )
        .expect("the runtime answers");
        let seen = Seen {
            asked: asked.lock().clone(),
            lent: slots
                .calls()
                .iter()
                .filter(|call| matches!(call, SlotCall::Immediate(..)))
                .count(),
            rendered: slots.renders().len(),
            scheduled: scheduled.get(),
            reassembled: reassembled.load(std::sync::atomic::Ordering::Relaxed),
            answered: first_mount.has_frame(),
            told_its_color: uncovered_color(&*host_window).is_some(),
            // A window the wake's frame revealed earns no second reveal.
            revealed: !first_reveal.after_frame(true, web_time::Instant::now()),
        };

        // Everything the row installed goes before it asserts, so a failed
        // assertion leaves the table's later rows the loop they expect.
        close_this_window(dispatcher);
        teardown_platform_ui_runtime();

        assert_eq!(seen, expected, "{case:?}");
    }
}

/// A desktop window's wake tells the window's host once no frame of it is on
/// its way to a present, and not while a raster thread still holds one
/// (`SurfaceTarget::frames_settled_notify`): a Wayland window holds a
/// configure back for the frame under way until one or the other.
///
/// Red-check: take the `notify_if_settled` call out of `DesktopFrameDriver::wake`, and the window is
/// never told.
/// ```diff
/// src/app/runner/desktop.rs
/// -        let _told = caught.contain(|| raster.notify_if_settled());
/// ```
/// Red-check: let `RasterHost::settled_target` ignore the frames the thread holds, and the window
/// is told while the thread renders.
/// ```diff
/// src/app/runner/raster_host/frame_submit.rs
/// -        slot.pending
/// -            .is_empty()
/// -            .then(|| std::sync::Arc::clone(&slot.surface_target))
/// +        Some(std::sync::Arc::clone(&slot.surface_target))
/// ```
#[cfg(all(
    feature = "testing",
    not(any(target_os = "android", target_os = "ios"))
))]
fn a_desktop_window_is_told_when_no_frame_of_it_is_on_its_way_to_a_present() {
    use flui_engine::testing::ScriptedSlots;

    use super::super::{
        desktop::{DesktopFrameDriver, DesktopWakeDeadlines},
        first_reveal::FirstReveal,
        frame_pacing::FallbackWake,
        raster_host::{
            RasterFactory, RasterSlot, SharedRasterHost,
            tests::{THREAD_WAIT, attach_a_window},
        },
    };
    use crate::app::hot_reload::CodeReload;

    const SIZE: (u32, u32) = (20, 30);
    let _clear = OwnerHostClearGuard::arm();
    let slots = ScriptedSlots::new();
    let shared = SharedRasterHost::new(
        RasterFactory::Scripted(slots.clone()),
        flui_engine::RasterPlacement::Threaded,
    );
    let _previous = LoopRasterHost::swap_in(&shared);
    let runtime = UiRuntime::for_test();
    runtime
        .attach_root_widget(&flui_widgets::SizedBox::new(20.0, 30.0))
        .expect("the root attaches");
    let window = crate::app::window_test_support::headless_test_window();
    let reload =
        CodeReload::from_config(&crate::app::AppConfig::new()).register_ui_runtime(&runtime);
    let mut installation =
        super::super::owner_dispatch::prepare_ui_runtime_alongside(runtime, Rc::clone(&window));
    let dispatcher = installation.dispatcher();
    let target = attach_a_window(&shared, dispatcher.address, 1);
    let frame = installation
        .frame_driver(FrameDriver::Desktop(DesktopFrameDriver {
            deadlines: Rc::new(DesktopWakeDeadlines {
                fallback: Rc::new(FallbackWake::new()),
                first_reveal: Rc::new(FirstReveal::new()),
            }),
            raster: RasterSlot {
                host: shared,
                address: dispatcher.address,
                size: SIZE,
                device: flui_engine::device::DeviceHealth::Healthy,
                renderer_dead: false,
            },
            scene_plugin: reload.scene_plugin(),
            code_reload: reload,
            reveal_window: Rc::downgrade(&window),
            uncovered: a_window_told_no_color(),
            device_retry: None,
            first_mount: None,
        }))
        .expect("the desktop driver");
    installation
        .submit()
        .outcome()
        .expect("settled")
        .expect("installed");

    // The window's first frame stays on the thread.
    let render = slots.hold_next_render();
    let before = target.frames_settled().len();
    let _outcome =
        dispatch_platform_frame(dispatcher, frame.binding, flui_native::frame_request_now());
    let rendering = render.has_begun_within(THREAD_WAIT);
    let told_while_rendering = target.frames_settled().len() - before;
    render.release();
    // Once the thread settled it, the window's next wake, which has no work
    // of its own, tells the host.
    let told = || target.frames_settled().len() - before;
    let _in_time = flui_foundation::testing::try_eventually(THREAD_WAIT, || {
        if told() != told_while_rendering {
            return Some(());
        }
        let _outcome =
            dispatch_platform_frame(dispatcher, frame.binding, flui_native::frame_request_now());
        None
    });
    let told_after = told();

    // Everything the row installed goes before it asserts, so a failed
    // assertion leaves the table's later rows the loop they expect.
    close_this_window(dispatcher);
    teardown_platform_ui_runtime();

    assert!(rendering, "the thread renders the first frame");
    assert_eq!(
        told_while_rendering, 0,
        "a frame on the raster thread may still present"
    );
    assert!(told_after > 0, "the settled frame holds nothing back");
}

/// A desktop window of this thread's owner host, drawn by its own driver
/// through a raster host over scripted slots, with a fixed box in it.
#[cfg(all(
    feature = "testing",
    not(any(target_os = "android", target_os = "ios"))
))]
struct ScriptedDesktopWindow {
    slots: flui_engine::testing::ScriptedSlots,
    raster_host: super::super::raster_host::SharedRasterHost,
    dispatcher: PresentationDispatcher,
    frame: FrameRegistration,
    handle: flui_view::WindowHandle,
    window: Rc<dyn flui_native::HostWindow>,
    _target: std::sync::Arc<flui_engine::testing::FakeWindow>,
    _previous: LoopRasterHost,
    _clear: OwnerHostClearGuard,
}

/// What the headless `window` was told to show where its frames do not reach.
#[cfg(all(
    feature = "testing",
    not(any(target_os = "android", target_os = "ios"))
))]
fn uncovered_color(
    window: &dyn flui_native::HostWindow,
) -> Option<flui_painting::styling::OpaqueColor> {
    (window as &dyn std::any::Any)
        .downcast_ref::<flui_native::testing::HeadlessHostWindow>()
        .expect("a headless window")
        .window_system()
        .uncovered_color
}

/// For a driver whose window no test looks at.
#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn a_window_told_no_color() -> super::super::uncovered_color::UncoveredColor {
    super::super::uncovered_color::UncoveredColor::of(
        &crate::app::window_test_support::headless_test_host_window(),
    )
}

#[cfg(all(
    feature = "testing",
    not(any(target_os = "android", target_os = "ios"))
))]
impl ScriptedDesktopWindow {
    /// A window whose frames the owner draws.
    fn open() -> Self {
        Self::open_placed(flui_engine::RasterPlacement::Inline)
    }

    fn open_placed(placement: flui_engine::RasterPlacement) -> Self {
        use super::super::{
            desktop::{DesktopFrameDriver, DesktopWakeDeadlines},
            first_reveal::FirstReveal,
            frame_pacing::FallbackWake,
            raster_host::{RasterFactory, RasterSlot, SharedRasterHost, tests::attach_a_window},
        };
        use crate::app::hot_reload::CodeReload;

        let clear = OwnerHostClearGuard::arm();
        let slots = flui_engine::testing::ScriptedSlots::new();
        let raster_host = SharedRasterHost::new(RasterFactory::Scripted(slots.clone()), placement);
        let previous = LoopRasterHost::swap_in(&raster_host);
        let runtime = UiRuntime::for_test();
        let source = flui_view::testing::windows::window_source();
        let handle = source.handle();
        assert!(runtime.install_window(runtime.presentation_id(), source));
        runtime
            .attach_root_widget(&flui_widgets::SizedBox::new(20.0, 30.0))
            .expect("the root attaches");
        let host_window = crate::app::window_test_support::headless_test_host_window();
        let window: Rc<dyn flui_platform::PlatformWindow> = host_window.clone();
        let reload =
            CodeReload::from_config(&crate::app::AppConfig::new()).register_ui_runtime(&runtime);
        let mut installation =
            super::super::owner_dispatch::prepare_ui_runtime_alongside(runtime, Rc::clone(&window));
        let dispatcher = installation.dispatcher();
        let target = attach_a_window(&raster_host, dispatcher.address, 1);
        let frame = installation
            .frame_driver(FrameDriver::Desktop(DesktopFrameDriver {
                deadlines: Rc::new(DesktopWakeDeadlines {
                    fallback: Rc::new(FallbackWake::new()),
                    first_reveal: Rc::new(FirstReveal::new()),
                }),
                raster: RasterSlot {
                    host: raster_host.clone(),
                    address: dispatcher.address,
                    size: (20, 30),
                    device: flui_engine::device::DeviceHealth::Healthy,
                    renderer_dead: false,
                },
                scene_plugin: reload.scene_plugin(),
                code_reload: reload,
                reveal_window: Rc::downgrade(&window),
                uncovered: super::super::uncovered_color::UncoveredColor::of(&host_window),
                device_retry: None,
                first_mount: None,
            }))
            .expect("the desktop driver");
        installation
            .submit()
            .outcome()
            .expect("settled")
            .expect("installed");
        Self {
            slots,
            raster_host,
            dispatcher,
            frame,
            handle,
            window: host_window,
            _target: target,
            _previous: previous,
            _clear: clear,
        }
    }

    /// The platform asks the window for a frame.
    fn request_frame(&self) {
        self.request(flui_native::frame_request_now());
    }

    fn request(&self, request: flui_platform::FrameRequest) {
        let _outcome = dispatch_platform_frame(self.dispatcher, self.frame.binding, request);
    }

    /// Close the window and take the owner's runtime down.
    fn close(&self) {
        close_this_window(self.dispatcher);
        teardown_platform_ui_runtime();
    }
}

/// What a desktop window's presented frame was granted reaches the
/// application through the window's handle (ADR-0462 §3): the host stamps
/// the window's next frame request with its slot's grant, and the UI runtime
/// hands the request's grant to the window's source. A surface that granted
/// `Mailbox` for a `Tearing` request is read as such.
///
/// Red-check: drop the stamp from `dispatch_platform_frame`, and the handle reads `None`.
/// ```diff
/// src/app/runner/owner_dispatch.rs
/// -            request = request.present_grant(grant);
/// +            let _ = grant;
/// ```
/// Red-check: drop the hand-off from `UiRuntime::note_frame_request`, and the handle reads `None`.
/// ```diff
/// /crates/flui-runtime/src/ui_runtime/input.rs
/// -                    window.note_present_grant(grant);
/// +                    let _ = (window, grant);
/// ```
#[cfg(all(
    feature = "testing",
    not(any(target_os = "android", target_os = "ios"))
))]
fn a_desktop_windows_grant_reaches_the_application_through_its_handle() {
    use flui_engine::{PresentGrant, PresentedMode, SwapMode};

    let downgraded = PresentGrant::new(SwapMode::Tearing, PresentedMode::Mailbox, false);
    let window = ScriptedDesktopWindow::open();

    window.slots.answer_present_grant(Some(downgraded));
    window.request_frame();
    let before = window.handle.present_grant();
    window.request_frame();
    let after = window.handle.present_grant();

    window.close();

    assert_eq!(
        window.slots.renders().len(),
        1,
        "the first frame presented, and the second had nothing to draw"
    );
    assert_eq!(before, Ok(None), "the grant rides the next frame request");
    assert_eq!(after, Ok(Some(downgraded)));
}

/// A window shows the colour its frames clear to where they do not reach, from its first one on,
/// and a colour the application sets later.
///
/// Red-check:
/// ```diff
/// src/app/runner/desktop.rs
///          // Before the window is first seen.
/// -        caught.contain(|| self.uncovered.follow(ui_runtime, presentation));
/// ```
#[cfg(all(
    feature = "testing",
    not(any(target_os = "android", target_os = "ios"))
))]
fn a_window_shows_the_colour_of_its_frames_where_they_do_not_reach() {
    use flui_painting::styling::{Color, OpaqueColor};

    let window = ScriptedDesktopWindow::open();
    let uncovered = || uncovered_color(&*window.window);
    let before = uncovered();
    window.request_frame();
    let first = uncovered();
    let night = OpaqueColor::try_new(Color::rgb(18, 18, 18)).expect("opaque");
    let set = window.handle.set_background(night);
    window.request_frame();
    let changed = uncovered();
    window.close();

    assert_eq!(before, None, "the host's own");
    assert_eq!(first, Some(OpaqueColor::WHITE));
    assert!(set.is_ok(), "{set:?}");
    assert_eq!(changed, Some(night));
}

/// The stripes of a window's display reach its slot ahead of the next frame, which repaints; a
/// user who then wants grayscale text takes them back with a frame of its own, and the same
/// display told again draws nothing.
///
/// Red-check: drop `follow_text_stripes` from `RasterHost::before_frame`, and no
/// `SlotCall::Subpixels` reaches the backend.
/// ```diff
/// src/app/runner/raster_host/slot_surface.rs
/// -            | self.follow_text_stripes(address, wanted.stripes)
/// ```
#[cfg(all(
    feature = "testing",
    not(any(target_os = "android", target_os = "ios"))
))]
fn a_window_s_text_follows_the_stripes_of_its_display_and_the_user_s_wish() {
    use super::super::owner_dispatch::RuntimeEvent;

    use flui_engine::testing::SlotCall;
    use flui_platform::{
        DisplayKey, DisplayPixels, DisplayRegistry, SubpixelOrder, SystemPreferences,
        TextSmoothing, WindowDisplay,
    };

    let window = ScriptedDesktopWindow::open();
    window.request_frame();
    let told = || -> Vec<Option<SubpixelOrder>> {
        let calls = window.slots.calls();
        (calls.iter())
            .filter_map(|call| {
                if let SlotCall::Subpixels(_, order) = *call {
                    Some(order)
                } else {
                    None
                }
            })
            .collect()
    };
    assert_eq!(told(), [], "a window on an unknown display is told nothing");

    let id = DisplayRegistry::new()
        .mint(&DisplayKey::Injected(1))
        .expect("an id");
    let display = WindowDisplay::new(id, None).with_pixels(Some(DisplayPixels {
        scale_factor: flui_foundation::geometry::DevicePixelRatio::ONE,
        subpixels: Ok(Some(SubpixelOrder::Bgr)),
    }));
    for _ in 0..2 {
        dispatch_platform_ui_runtime(
            window.dispatcher,
            RuntimeTask::Event(RuntimeEvent::DisplayChanged(
                flui_runtime::owner::DisplayUpdate::new(Some(display)),
            )),
        )
        .expect("the window hears of its display");
        window.request_frame();
        assert_eq!(told(), [Some(SubpixelOrder::Bgr)]);
        assert_eq!(
            window.slots.renders().len(),
            2,
            "one frame draws the change"
        );
    }

    dispatch_platform_ui_runtime(
        window.dispatcher,
        RuntimeTask::TestCallback(Box::new(|runtime| {
            runtime.apply_system_preferences_for_test(
                SystemPreferences::default().with_text_smoothing(TextSmoothing::Grayscale),
            );
        })),
    )
    .expect("the user's wish arrives");
    window.request_frame();
    assert_eq!(told(), [Some(SubpixelOrder::Bgr), None]);
    assert_eq!(window.slots.renders().len(), 3);
    window.close();
}

/// Calling `WindowHandle::set_swap_mode` and `WindowHandle::set_frame_latency`
/// after a window opens sends `SlotChange::SwapMode` and
/// `SlotChange::FrameLatency` to that window's slot on the next frame, updates
/// `WindowHandle::present_grant` once the frame presents, ignores repeated
/// identical values, and answers `WindowClosed` after the window closes.
///
/// Red-check: drop `follow_swap_mode` from `RasterHost::before_frame`, and no `SlotCall::SwapMode`
/// reaches the backend.
/// ```diff
/// src/app/runner/raster_host/slot_surface.rs
/// -            | self.follow_swap_mode(address, wanted.swap_mode)
/// ```
/// Red-check: drop `follow_frame_latency` from `RasterHost::before_frame`, and no
/// `SlotCall::FrameLatency` reaches the backend.
/// ```diff
/// src/app/runner/raster_host/slot_surface.rs
/// -            | self.follow_swap_mode(address, wanted.swap_mode)
/// -            | self.follow_frame_latency(address, wanted.frame_latency);
/// +            | self.follow_swap_mode(address, wanted.swap_mode);
/// ```
#[cfg(all(
    feature = "testing",
    not(any(target_os = "android", target_os = "ios"))
))]
fn a_window_handle_can_change_swap_mode_and_frame_latency_at_runtime() {
    use flui_engine::{FrameLatency, PresentGrant, PresentedMode, SwapMode, testing::SlotCall};
    use flui_view::WindowClosed;

    let initial_grant = PresentGrant::new(SwapMode::Paced, PresentedMode::Fifo, false);
    let updated_grant = PresentGrant::new(SwapMode::Newest, PresentedMode::Mailbox, false);
    let window = ScriptedDesktopWindow::open();

    window.slots.answer_present_grant(Some(initial_grant));
    window.request_frame();
    assert_eq!(window.slots.renders().len(), 1, "initial frame presented");

    window
        .handle
        .set_swap_mode(SwapMode::Newest)
        .expect("open window accepts swap mode");
    window
        .handle
        .set_frame_latency(FrameLatency::Low)
        .expect("open window accepts frame latency");
    assert!(
        !window.slots.calls().iter().any(|call| matches!(
            call,
            SlotCall::SwapMode(_, _) | SlotCall::FrameLatency(_, _)
        )),
        "changes apply ahead of the next frame, not synchronously inside the setter"
    );

    window.slots.answer_present_grant(Some(updated_grant));
    window.request_frame();
    assert_eq!(
        window.slots.renders().len(),
        2,
        "changing swap mode and latency repaints and presents a frame"
    );
    let swap_calls: Vec<SwapMode> = window
        .slots
        .calls()
        .iter()
        .filter_map(|call| {
            if let SlotCall::SwapMode(_, mode) = *call {
                Some(mode)
            } else {
                None
            }
        })
        .collect();
    let latency_calls: Vec<FrameLatency> = window
        .slots
        .calls()
        .iter()
        .filter_map(|call| {
            if let SlotCall::FrameLatency(_, latency) = *call {
                Some(latency)
            } else {
                None
            }
        })
        .collect();
    assert_eq!(swap_calls, [SwapMode::Newest]);
    assert_eq!(latency_calls, [FrameLatency::Low]);

    // The next frame request delivers the updated present grant to the handle.
    window.request_frame();
    assert_eq!(window.handle.present_grant(), Ok(Some(updated_grant)));

    // Setting the same values again sends no duplicate slot configuration.
    window
        .handle
        .set_swap_mode(SwapMode::Newest)
        .expect("repeated swap mode succeeds");
    window
        .handle
        .set_frame_latency(FrameLatency::Low)
        .expect("repeated latency succeeds");
    window.request_frame();
    assert_eq!(
        window
            .slots
            .calls()
            .iter()
            .filter(|call| matches!(call, SlotCall::SwapMode(_, _)))
            .count(),
        1
    );
    assert_eq!(
        window
            .slots
            .calls()
            .iter()
            .filter(|call| matches!(call, SlotCall::FrameLatency(_, _)))
            .count(),
        1
    );

    window.close();
    assert_eq!(
        window.handle.set_swap_mode(SwapMode::Paced),
        Err(WindowClosed)
    );
    assert_eq!(
        window.handle.set_frame_latency(FrameLatency::Balanced),
        Err(WindowClosed)
    );
}

/// A window with nothing new to draw answers a snapshot it holds no image for
/// (ADR-0472 §2): the frame its host then asks for draws the held scene in
/// full into the retained image, and the request is sent again after it.
///
/// Red-check: drop `owes_kept_image` from `dispatch_platform_frame`, and no frame is drawn and the
/// snapshot is never answered.
/// ```diff
/// src/app/runner/owner_dispatch.rs
/// -        if raster_host.owes_kept_image(dispatcher.address) {
/// -            request = request.content_lost();
/// -        }
/// ```
#[cfg(all(
    feature = "testing",
    not(any(target_os = "android", target_os = "ios"))
))]
fn an_idle_window_draws_the_frame_its_snapshot_waits_for() {
    use flui_engine::{
        executor::{SnapshotAnswer, SnapshotRefusal},
        testing::{ScriptedSnapshot, SlotCall},
    };
    use flui_layer::DamageRegion;
    use flui_runtime::snapshot::WindowSnapshotAnswer;

    let window = ScriptedDesktopWindow::open();
    window.request_frame();
    window.request_frame();
    assert_eq!(window.slots.renders().len(), 1, "the window is idle");

    window
        .slots
        .script_snapshot(ScriptedSnapshot::Immediate(SnapshotAnswer::Refused(
            SnapshotRefusal::NoImage,
        )));
    let answers = Rc::new(RefCell::new(Vec::new()));
    let told = Rc::clone(&answers);
    window.raster_host.request_window_snapshot(
        window.dispatcher.address,
        None,
        Box::new(move |answer| told.borrow_mut().push(answer)),
    );
    assert!(
        answers.borrow().is_empty(),
        "the snapshot waits for a frame"
    );

    window.request_frame();
    let kept = window
        .slots
        .calls()
        .iter()
        .filter(|call| matches!(call, SlotCall::KeepNextImage(_)))
        .count();
    assert_eq!(kept, 1, "the frame is drawn into the retained image");
    assert!(
        matches!(
            window.slots.renders().as_slice(),
            [_, (_, DamageRegion::Full(_))]
        ),
        "one more frame, of the whole window: {:?}",
        window.slots.renders()
    );
    assert!(
        matches!(
            answers.borrow().as_slice(),
            [WindowSnapshotAnswer::Pixels(_)]
        ),
        "the snapshot is answered with pixels: {:?}",
        answers.borrow()
    );

    window.request_frame();
    assert_eq!(window.slots.renders().len(), 2, "the window is idle again");
    window.close();
}

/// A step of a live resize answers the platform once its frame is drawn, on a
/// raster thread too, since the window already has its new size. Frames in
/// flight before it, as many as the window may have, take no place from it. A
/// frame that takes longer than the bound holds the platform no longer, and the
/// thread draws on. A frame that is no step waits for nothing.
///
/// Red-check: answer without the wait after the turn, and the step returns before its frame may
/// be drawn.
/// ```diff
/// src/app/runner/owner_dispatch.rs
/// -    if let Some(raster_host) = step {
/// -        raster_host.await_frames(dispatcher.address, RESIZE_STEP_BOUND);
/// -    }
/// ```
/// Red-check: leave out the wait before the turn, and a step behind other frames draws none.
/// ```diff
/// src/app/runner/owner_dispatch.rs
/// -        request.resize_step && raster_host.await_frames(dispatcher.address, RESIZE_STEP_BOUND)
/// +        request.resize_step
/// ```
/// Red-check: wait far past the bound, and the last step waits for the release that does not come
/// before it answers.
/// ```diff
/// src/app/runner/owner_dispatch.rs
/// -        raster_host.await_frames(dispatcher.address, RESIZE_STEP_BOUND);
/// +        raster_host.await_frames(dispatcher.address, RESIZE_STEP_BOUND * 40);
/// ```
/// Red-check: wait for every frame, and those before a step return at the bound.
/// ```diff
/// src/app/runner/owner_dispatch.rs
/// -        request.resize_step && raster_host.await_frames(dispatcher.address, RESIZE_STEP_BOUND)
/// +        raster_host.await_frames(dispatcher.address, RESIZE_STEP_BOUND)
/// ```
/// the bound.
#[cfg(all(
    feature = "testing",
    not(any(target_os = "android", target_os = "ios"))
))]
fn a_resize_step_returns_with_its_frame_drawn() {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::{Duration, Instant};

    use super::super::{owner_dispatch::RESIZE_STEP_BOUND, raster_host::tests::THREAD_WAIT};

    let window = ScriptedDesktopWindow::open_placed(flui_engine::RasterPlacement::Threaded);
    let redrawn = || flui_native::frame_request_now().content_lost();
    let step = || {
        let started = Instant::now();
        window.request(redrawn().resize_step());
        started.elapsed()
    };
    let all_settled = || {
        window
            .raster_host
            .await_frames(window.dispatcher.address, THREAD_WAIT)
    };
    // Whether the thread was let go of the frame it held when a step behind
    // `ahead` others returned, and how many frames it had drawn by then.
    let step_behind = |ahead: usize| {
        let before = window.slots.renders().len();
        let held = window.slots.hold_next_render();
        let mut at_once = true;
        for frame in 0..ahead {
            let asked = Instant::now();
            window.request(redrawn());
            at_once &= asked.elapsed() < RESIZE_STEP_BOUND;
            // Or the next would take the place of one the thread has not taken.
            assert!(frame > 0 || held.has_begun_within(THREAD_WAIT));
        }
        let released = Arc::new(AtomicBool::new(false));
        let release = std::thread::spawn({
            let released = Arc::clone(&released);
            move || {
                crate::hold::hold_for(Duration::from_millis(20));
                released.store(true, Ordering::SeqCst);
                held.release();
            }
        });
        let waited = step();
        let seen = (
            released.load(Ordering::SeqCst),
            window.slots.renders().len() - before,
        );
        release.join().expect("the release thread ends");
        assert!(all_settled(), "the thread draws");
        (at_once && waited < RESIZE_STEP_BOUND).then_some(seen)
    };
    // What a loaded machine held for the whole bound shows nothing.
    let in_time = |ahead: usize| (0..50).find_map(|_| step_behind(ahead));
    let alone = in_time(0);
    let behind_two = in_time(2);

    let held = window.slots.hold_next_render();
    let waited = step();
    held.release();
    let draws_on = all_settled();
    window.close();

    assert_eq!(alone, Some((true, 1)), "its own frame");
    assert_eq!(behind_two, Some((true, 3)), "both before it, and its own");
    assert!(
        (RESIZE_STEP_BOUND..RESIZE_STEP_BOUND * 20).contains(&waited),
        "it answered after {waited:?}"
    );
    assert!(draws_on, "the late frame is drawn");
}

/// A desktop window whose present did not wait for the refresh (`Mailbox` on
/// a surface the display paces, ADR-0462 §2) arms the refresh deadline only
/// while it still wants a frame, so a still window runs no pump at that
/// deadline; and it arms it before the first frame's reveal, so a reveal
/// that panics leaves the next frame paced.
///
/// Red-check: arm in `DesktopFrameDriver::pace_unblocked_present` whatever the gate, and the still
/// window is armed.
/// ```diff
/// src/app/runner/desktop.rs
/// -        if wants_frame && self.raster.paces_by_refresh() {
/// +        if self.raster.paces_by_refresh() {
/// ```
/// Red-check: pace after the reveal in `DesktopFrameDriver::after_presented`, and the reveal's
/// panic leaves the window unarmed.
/// ```diff
/// src/app/runner/desktop.rs
/// -        if let Some((ui_runtime, presentation)) = paced {
/// -            self.pace_unblocked_present(ui_runtime, presentation, at);
/// -        }
///          if self.deadlines.first_reveal.after_frame(true, at) {
///              self.reveal();
///          }
/// +        if let Some((ui_runtime, presentation)) = paced {
/// +            self.pace_unblocked_present(ui_runtime, presentation, at);
/// +        }
/// ```
#[cfg(all(
    feature = "testing",
    not(any(target_os = "android", target_os = "ios"))
))]
fn a_present_that_did_not_wait_arms_the_refresh_deadline_only_for_a_wanted_frame() {
    use flui_engine::{PresentGrant, PresentedMode, SwapMode};
    use flui_foundation::panic::{FirstPanic, discard_payload};
    use flui_platform::{
        PlatformWindow,
        testing::{MockWindow, WindowCall},
    };

    use super::super::{
        desktop::{DesktopFrameDriver, DesktopWakeDeadlines},
        first_reveal::FirstReveal,
        frame_pacing::{FallbackWake, keeps_frame_gate_open},
        raster_host::tests::{window_frame, window_shown},
    };
    use crate::app::hot_reload::CodeReload;

    let (mut ui_runtime, mut slot, slots) = window_shown();
    slots.answer_present_grant(Some(PresentGrant::new(
        SwapMode::Newest,
        PresentedMode::Mailbox,
        false,
    )));
    assert!(
        window_frame(&mut slot, &mut ui_runtime),
        "the frame presents"
    );
    let presentation = slot.address.presentation_id;
    let window: Rc<dyn PlatformWindow> = Rc::new(MockWindow::new().with_observer(|call| {
        assert!(
            !matches!(call, WindowCall::RevealAfterFirstFrame),
            "scripted reveal failure"
        );
    }));
    let reload =
        CodeReload::from_config(&crate::app::AppConfig::new()).register_ui_runtime(&ui_runtime);
    let driver = DesktopFrameDriver {
        deadlines: Rc::new(DesktopWakeDeadlines {
            fallback: Rc::new(FallbackWake::new()),
            first_reveal: Rc::new(FirstReveal::new()),
        }),
        raster: slot,
        scene_plugin: reload.scene_plugin(),
        code_reload: reload,
        reveal_window: Rc::downgrade(&window),
        uncovered: a_window_told_no_color(),
        device_retry: None,
        first_mount: None,
    };
    let period = ui_runtime.frame_interval(presentation);
    let armed = |driver: &DesktopFrameDriver| {
        driver
            .deadlines
            .fallback
            .next_wake(web_time::Instant::now(), period)
            .is_some()
    };
    let wants_frame = |ui_runtime: &UiRuntime| {
        keeps_frame_gate_open(
            ui_runtime.needs_redraw(),
            ui_runtime.scheduler().is_frame_scheduled(),
            ui_runtime.has_pending_work(),
        )
    };

    // The window wants a frame, and its first reveal panics.
    ui_runtime.request_redraw();
    assert!(wants_frame(&ui_runtime));
    let mut caught = FirstPanic::new();
    let revealed = caught.contain(|| {
        driver.after_presented(web_time::Instant::now(), Some((&ui_runtime, presentation)));
    });
    assert!(revealed.is_none(), "the scripted reveal panicked");
    if let Some(payload) = caught.into_payload() {
        discard_payload(payload);
    }
    assert!(armed(&driver), "a wanted frame waits for the refresh");

    // A still window.
    ui_runtime.mark_rendered();
    assert!(
        !wants_frame(&ui_runtime),
        "the window wants no frame: redraw {}, scheduled {}, tree work {}, input work {}, due \
         work {}",
        ui_runtime.needs_redraw(),
        ui_runtime.scheduler().is_frame_scheduled(),
        ui_runtime.has_pending_tree_work(),
        ui_runtime.has_pending_input_work(),
        ui_runtime.has_pending_due_work()
    );
    driver.after_presented(web_time::Instant::now(), Some((&ui_runtime, presentation)));
    assert!(!armed(&driver), "a still window arms no deadline");
}

fn unpublished_window_retires_native_resources_independently() {
    struct Capture {
        retired: Arc<AtomicUsize>,
        failure: Option<&'static str>,
    }
    impl Drop for Capture {
        fn drop(&mut self) {
            self.retired.fetch_add(1, Ordering::SeqCst);
            if let Some(failure) = self.failure {
                std::panic::panic_any(failure);
            }
        }
    }
    for (deferred, incoming_failure) in [(false, false), (true, false), (false, true), (true, true)]
    {
        for (driver_failure, handler_failure) in [
            (None, None),
            (Some("unpublished driver"), None),
            (None, Some("unpublished handler")),
            (Some("unpublished driver"), Some("unpublished handler")),
        ] {
            let _clear = OwnerHostClearGuard::arm();
            let outer = installed_runtime();
            let retired = Arc::new(AtomicUsize::new(0));
            let driver = Capture {
                retired: Arc::clone(&retired),
                failure: driver_failure,
            };
            let handler = Capture {
                retired: Arc::clone(&retired),
                failure: handler_failure,
            };
            let mut installation = super::super::owner_dispatch::prepare_ui_runtime_alongside(
                UiRuntime::for_test(),
                crate::app::window_test_support::headless_test_window(),
            );
            let frame = installation
                .frame_driver(FrameDriver::Test(TestFrameDriver {
                    installed: None,
                    sink: ScriptedSink::new(move |_, _| {
                        let _ = &driver;
                        SubmitVerdict::Presented
                    }),
                    prelude: None,
                    resize: None,
                }))
                .expect("prepare unpublished driver");
            installation.close_requests(Some(crate::app::CloseRequestHandler::new(move |_| {
                let _ = &handler;
                flui_runtime::owner_turn::CloseResponse::Close
            })));
            let failure = flui_foundation::panic::catch(|| {
                if deferred {
                    dispatch_platform_ui_runtime(
                        outer,
                        RuntimeTask::TestCallback(Box::new(move |_| {
                            let receipt = installation.submit();
                            assert!(receipt.outcome().is_none());
                            drop(receipt);
                            assert!(!incoming_failure, "preparation failure");
                        })),
                    )
                    .expect("admit cancellation");
                } else if incoming_failure {
                    let _installation = installation;
                    panic!("preparation failure");
                } else {
                    drop(installation);
                }
            })
            .err();
            assert_eq!(
                failure.as_ref().and_then(|failure| failure.text()),
                // A deferred callback's panic is its operation's, contained
                // (ADR-0258 §1): its accepted FIFO tail, the cancelled
                // proposal's retirement, runs in the same turn.
                if incoming_failure && !deferred {
                    Some("preparation failure")
                } else {
                    driver_failure.or(handler_failure)
                }
            );
            assert_eq!(
                retired.load(Ordering::SeqCst),
                2,
                "both prepared resources retire; deferred={deferred}"
            );
            assert!(!frame.liveness.is_live());
            let next = prepared_runtime();
            let dispatcher = next.dispatcher();
            let scenes = Arc::new(AtomicUsize::new(0));
            let frame = installed_driver(next, counting_sink(Arc::clone(&scenes)), None);
            dispatch_platform_ui_runtime(
                dispatcher,
                RuntimeTask::Frame(frame.binding, flui_native::frame_request_now()),
            )
            .expect("host recovers after abandoned resources");
            assert_eq!(scenes.load(Ordering::SeqCst), 1);
        }
    }
}

fn unfinished_installation_closes_its_native_window() {
    use super::super::owner_dispatch::RuntimeEvent;
    for (deferred, publish) in [(false, false), (true, false), (false, true)] {
        let _clear = OwnerHostClearGuard::arm();
        let outer = installed_runtime();
        let window = crate::app::window_test_support::headless_test_window();
        let closed = Arc::new(AtomicUsize::new(0));
        let closing = Arc::clone(&closed);
        let installation = super::super::owner_dispatch::prepare_ui_runtime_alongside(
            UiRuntime::for_test(),
            Rc::clone(&window),
        );
        installation.on_close(move || {
            dispatch_platform_ui_runtime(
                outer,
                RuntimeTask::Event(RuntimeEvent::WindowFocus(false)),
            )
            .expect("native close can reenter the same owner without a registry borrow");
            closing.fetch_add(1, Ordering::SeqCst);
        });
        if publish {
            installation
                .submit()
                .outcome()
                .expect("idle host completes publication")
                .expect("successful window installation");
        } else if deferred {
            dispatch_platform_ui_runtime(
                outer,
                RuntimeTask::TestCallback(Box::new(move |_| {
                    let receipt = installation.submit();
                    assert!(receipt.outcome().is_none());
                    drop(receipt);
                })),
            )
            .expect("drain cancelled installation");
        } else {
            drop(installation);
        }
        assert_eq!(
            closed.load(Ordering::SeqCst),
            usize::from(!publish),
            "only unfinished installation owns native closure; deferred={deferred}, publish={publish}"
        );
        if publish {
            window.close_now();
            assert_eq!(
                closed.load(Ordering::SeqCst),
                1,
                "published window stays open until explicitly closed"
            );
        }
        drop(window);
    }
}

fn installing() -> bool {
    super::super::host::APP_RUNTIME.with(|slot| slot.borrow().installed_host.has_pending_installs())
}

/// The platform asks whether the application may exit as the refused window closes. It asks once,
/// so the window may not count as still being installed by then.
fn a_refused_window_closes_as_one_no_longer_installing() {
    let _clear = OwnerHostClearGuard::arm();
    let outer = installed_runtime();
    let asked = Rc::new(RefCell::new(Vec::new()));
    let (queued, closing) = (Rc::clone(&asked), Rc::clone(&asked));
    let installation = super::super::owner_dispatch::prepare_ui_runtime_alongside(
        UiRuntime::for_test(),
        crate::app::window_test_support::headless_test_window(),
    );
    installation.on_close(move || closing.borrow_mut().push(("closes", installing())));
    dispatch_platform_ui_runtime(
        outer,
        RuntimeTask::TestCallback(Box::new(move |_| {
            let receipt = installation.submit();
            // Read outside: the owner contains a panic of this callback.
            queued.borrow_mut().push(("queued", installing()));
            drop(receipt);
        })),
    )
    .expect("drain the cancelled installation");
    assert_eq!(*asked.borrow(), [("queued", true), ("closes", false)]);
}

fn a_host_torn_down_answers_the_installation_in_its_queue() {
    use super::super::installed_host::InstallError;
    use flui_runtime::owner::PublicationError;

    let _clear = OwnerHostClearGuard::arm();
    let outer = installed_runtime();
    let waiting = Rc::new(RefCell::new(None));
    let admitted = Rc::clone(&waiting);
    let installation = super::super::owner_dispatch::prepare_ui_runtime_alongside(
        UiRuntime::for_test(),
        crate::app::window_test_support::headless_test_window(),
    );
    dispatch_platform_ui_runtime(
        outer,
        RuntimeTask::TestCallback(Box::new(move |_| {
            let receipt = installation.submit();
            let queued = receipt.outcome().is_none();
            *admitted.borrow_mut() = Some((receipt, queued));
            teardown_platform_ui_runtime();
        })),
    )
    .expect("the callback is delivered");
    let (receipt, queued) = waiting.borrow_mut().take().expect("admitted");
    assert!(queued, "it waits behind the callback");
    assert!(
        matches!(
            receipt.outcome(),
            Some(Err(InstallError::Logical(PublicationError::Closed)))
        ),
        "{:?}",
        receipt.outcome()
    );
}

/// An unwind drops a half or a receipt with no step run. Whoever waits is answered before the
/// window closes, and the window is off the list by then.
fn an_installation_dropped_with_no_step_run_is_answered() {
    use super::super::installed_host::{InstallError, SplitInstall};
    use flui_runtime::owner::{NativeInstall, RecoveryState};

    for committed in [false, true] {
        let _clear = OwnerHostClearGuard::arm();
        let _outer = installed_runtime();
        let asked = Rc::new(RefCell::new(Vec::new()));
        let closing = Rc::clone(&asked);
        let installation = super::super::owner_dispatch::prepare_ui_runtime_alongside(
            UiRuntime::for_test(),
            crate::app::window_test_support::headless_test_window(),
        );
        installation.on_close(move || closing.borrow_mut().push(installing()));
        let SplitInstall {
            prepared,
            native,
            receipt,
        } = installation.split();
        assert!(installing());
        assert!(receipt.outcome().is_none());
        if committed {
            let published = Box::new(native).commit(prepared, RecoveryState::Healthy);
            drop(published.expect("an open host publishes it"));
        } else {
            drop(native);
            drop(prepared);
        }
        assert!(
            matches!(
                receipt.outcome(),
                Some(Err(InstallError::InitializationFailed))
            ),
            "committed={committed}: {:?}",
            receipt.outcome()
        );
        assert_eq!(*asked.borrow(), [false], "committed={committed}");
    }
}

#[cfg(all(not(target_os = "android"), not(target_arch = "wasm32")))]
fn agent_notification_follows_live_native_initialization() {
    use flui_platform::PlatformWindow;
    use flui_view::dev_agent::{AgentWindow, DevAgentHook};

    #[derive(Clone, Copy, Debug)]
    enum DuringInstall {
        Keep,
        Close,
        Teardown,
        Panic,
        CloseAndPanic,
        CloseFromAgent,
    }

    std::thread_local! {
        /// The window to close from the agent's hook. The hook is `Send` and
        /// the window is the owner thread's, so the hook finds it here, on the
        /// owner thread it runs on.
        static CLOSE_FROM_AGENT: std::cell::RefCell<Option<flui_native::testing::HeadlessHostWindow>> =
            const { std::cell::RefCell::new(None) };
    }

    struct Agent {
        opened: Arc<AtomicUsize>,
        live: Arc<AtomicUsize>,
    }
    impl DevAgentHook for Agent {
        fn attach(&mut self) -> bool {
            true
        }
        fn detach(&mut self) {}
        fn window_opened(&mut self, window: AgentWindow) {
            self.opened.fetch_add(1, Ordering::SeqCst);
            self.live
                .fetch_add(usize::from(window.is_open()), Ordering::SeqCst);
            if let Some(native) = CLOSE_FROM_AGENT.with(|slot| slot.borrow_mut().take()) {
                native.close_now();
            }
        }
    }

    for case in [
        DuringInstall::Keep,
        DuringInstall::Close,
        DuringInstall::Teardown,
        DuringInstall::Panic,
        DuringInstall::CloseAndPanic,
        DuringInstall::CloseFromAgent,
    ] {
        let _clear = OwnerHostClearGuard::arm();
        let host = crate::app::window_test_support::headless_test_host_window();
        let mock = (&*host as &dyn std::any::Any)
            .downcast_ref::<flui_native::testing::HeadlessHostWindow>()
            .expect("a headless window")
            .clone();
        let window: Rc<dyn PlatformWindow> = host;
        let opened = Arc::new(AtomicUsize::new(0));
        let live = Arc::new(AtomicUsize::new(0));
        CLOSE_FROM_AGENT.with(|slot| {
            *slot.borrow_mut() =
                matches!(case, DuringInstall::CloseFromAgent).then(|| mock.clone());
        });
        // The loop's development agents, as a runner starts them.
        super::super::dev_agents::start(&crate::AppConfig::new().dev_agent(Agent {
            opened: Arc::clone(&opened),
            live: Arc::clone(&live),
        }));
        let runtime = UiRuntime::for_test();
        runtime
            .attach_root_widget(&flui_widgets::SizedBox::new(10.0, 10.0))
            .expect("mount root");
        let agent_window = super::super::dev_agents::vend(&runtime, runtime.presentation_id())
            .expect("vend mounted presentation");
        let mut installation = prepare_replacement_ui_runtime(runtime, Rc::clone(&window));
        installation.dev_agent(Some(agent_window));
        let native = Rc::clone(&window);
        installation
            .frame_driver(FrameDriver::Test(TestFrameDriver {
                sink: ScriptedSink::always_presents(),
                installed: Some(Box::new(move || match case {
                    DuringInstall::Keep | DuringInstall::CloseFromAgent => {}
                    DuringInstall::Close => {
                        native.close_now();
                    }
                    DuringInstall::Teardown => teardown_platform_ui_runtime(),
                    DuringInstall::Panic => panic!("native initialization failed"),
                    DuringInstall::CloseAndPanic => {
                        native.close_now();
                        panic!("native initialization failed");
                    }
                })),
                prelude: None,
                resize: None,
            }))
            .expect("prepare native driver");
        let completed = flui_foundation::panic::catch(|| installation.submit());
        if matches!(case, DuringInstall::Panic | DuringInstall::CloseAndPanic) {
            let failure = completed.err().expect("native failure stays authoritative");
            assert_eq!(failure.text(), Some("native initialization failed"));
        } else {
            let result = completed
                .expect("installation is contained")
                .outcome()
                .expect("initialization completed");
            assert_eq!(
                result.is_ok(),
                matches!(case, DuringInstall::Keep),
                "{case:?}"
            );
        }
        assert_eq!(
            opened.load(Ordering::SeqCst),
            usize::from(matches!(
                case,
                DuringInstall::Keep | DuringInstall::CloseFromAgent
            )),
            "only live native initialization can notify the agent: {case:?}"
        );
        assert_eq!(
            live.load(Ordering::SeqCst),
            opened.load(Ordering::SeqCst),
            "every notified window is live at handover: {case:?}"
        );
        super::super::dev_agents::end();
        teardown_platform_ui_runtime();
        let next = prepared_runtime();
        let dispatcher = next.dispatcher();
        let scenes = Arc::new(AtomicUsize::new(0));
        let frame = installed_driver(next, counting_sink(Arc::clone(&scenes)), None);
        dispatch_platform_ui_runtime(
            dispatcher,
            RuntimeTask::Frame(frame.binding, flui_native::frame_request_now()),
        )
        .expect("the next installation can render after recovery");
        assert_eq!(scenes.load(Ordering::SeqCst), 1, "{case:?}");
        teardown_platform_ui_runtime();
    }
}

/// A window's metrics from a logical size and scale, as a platform reports them.
fn window_metrics(width: f64, height: f64, scale: f64) -> flui_foundation::geometry::WindowMetrics {
    flui_foundation::geometry::WindowMetrics::from_logical(
        flui_foundation::geometry::Size::new(width, height),
        flui_foundation::geometry::DevicePixelRatio::try_new(scale).expect("a ratio in range"),
    )
    .expect("valid window metrics")
}

#[test]
fn next_wake_returns_none_while_owner_checkout_is_active() {
    let _clear = OwnerHostClearGuard::arm();
    let dispatcher = installed_runtime();
    let observed = Rc::new(Cell::new(false));
    let seen = Rc::clone(&observed);
    let outcome = flui_foundation::panic::catch(|| {
        dispatch_platform_ui_runtime(
            dispatcher,
            RuntimeTask::TestCallback(Box::new(move |_| {
                let wake = super::super::host::APP_RUNTIME.with(|slot| slot.borrow().next_wake());
                assert!(
                    wake.is_none(),
                    "next_wake must return None while owner checkout is busy"
                );
                seen.set(true);
            })),
        )
    });
    assert!(
        outcome.is_ok(),
        "next_wake during an active owner checkout must not panic"
    );
    assert!(
        observed.get(),
        "callback ran and observed None from next_wake"
    );
    teardown_platform_ui_runtime();
}
