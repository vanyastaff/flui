use super::*;
use crate::app::application::{DesktopRun, StartupWindow};
use crate::app::lifecycle::{ServiceDefinition, ServiceLifetime};
use crate::app::runner::RunRaising as _;
use crate::app::runner::window_routes::OwnerOpenRouted as _;
use crate::app::runtime::ExitPolicy;
use flui_native::testing::HeadlessPlatform;
use std::sync::atomic::AtomicUsize;

/// The loop a test's user code runs in.
#[derive(Clone, Copy)]
enum LoopKind {
    /// A desktop loop, which lends its `Windows`.
    Desktop,
    /// An owner platform installed with no desktop loop, which lends none.
    OwnerOnly,
}

/// Uses the loop's window capabilities from where user code runs, as the
/// application's code there may, and asserts each gives its defined answer:
/// the loop's state is not borrowed, the owner platform is reachable, and a
/// desktop loop's `Windows` admits an open, which it would refuse as
/// `LoopGone` while that state is borrowed. The admitted open is cancelled
/// as it drops.
fn use_window_capabilities(on: LoopKind) {
    APP_RUNTIME.with(|slot| {
        assert!(
            slot.try_borrow_mut().is_ok(),
            "user code runs outside the host borrow"
        );
    });
    assert!(
        with_owner_platform(|_| ()).is_some(),
        "the owner platform is reachable where user code runs"
    );
    let windows = super::super::window_host::loop_windows();
    match on {
        LoopKind::Desktop => {
            let windows = windows.expect("a desktop loop lends its Windows where user code runs");
            let opened = windows.open(
                flui_view::NewWindow::new(),
                flui_widgets::SizedBox::shrink(),
            );
            assert!(opened.is_ok(), "the open is admitted: {:?}", opened.err());
        }
        LoopKind::OwnerOnly => assert!(
            windows.is_none(),
            "an owner with no desktop loop lends no Windows"
        ),
    }
}

fn service_factory_can_use_owner_window_capabilities() {
    let attempted = Arc::new(AtomicBool::new(false));
    let observed = Arc::clone(&attempted);
    let service = ServiceDefinition::new(
        "window-capability",
        ServiceLifetime::StopsWithLastWindow,
        move |_| {
            use_window_capabilities(LoopKind::Desktop);
            observed.store(true, Ordering::SeqCst);
            Box::pin(async {})
        },
    );
    let app = DesktopRun::new(|_| flui_widgets::Text::new("unused"))
        .startup_window(StartupWindow::None)
        .config(
            AppConfig::new()
                .exit_policy(ExitPolicy::ExplicitQuit)
                .service(service),
        )
        .on_ready(|handle, _| handle.request_quit().expect("ordinary quit"));
    let result = run_with_platform(app, Box::new(HeadlessPlatform::new()));
    assert!(
        result.is_ok(),
        "service factory must run outside the host borrow: {result:?}"
    );
    assert!(attempted.load(Ordering::SeqCst));
}

fn executor_refusal_retires_service_future_outside_host_borrow() {
    use flui_runtime::execution::{
        ComputeJob, HostComputePool, HostExecutors, HostIoPool, IoFuture, SpawnError,
    };
    struct Pool;
    impl HostComputePool for Pool {
        fn spawn_job(&self, job: ComputeJob) -> Result<(), SpawnError> {
            job();
            Ok(())
        }

        fn room(&self) -> flui_runtime::execution::RoomFuture {
            flui_runtime::execution::RoomFuture::ready(Ok(()))
        }
    }
    impl HostIoPool for Pool {
        fn spawn_future(&self, future: IoFuture) -> Result<(), SpawnError> {
            use_window_capabilities(LoopKind::Desktop);
            drop(future);
            Err(SpawnError::Saturated)
        }

        fn room(&self) -> flui_runtime::execution::RoomFuture {
            flui_runtime::execution::RoomFuture::ready(Ok(()))
        }
    }
    struct Capture(Arc<AtomicBool>);
    impl Drop for Capture {
        fn drop(&mut self) {
            use_window_capabilities(LoopKind::Desktop);
            self.0.store(true, Ordering::SeqCst);
        }
    }
    let retired = Arc::new(AtomicBool::new(false));
    let observed = Arc::clone(&retired);
    let service = ServiceDefinition::new(
        "executor-reentry",
        ServiceLifetime::StopsWithLastWindow,
        move |_| {
            let capture = Capture(Arc::clone(&observed));
            Box::pin(async move {
                drop(capture);
            })
        },
    );
    let app = DesktopRun::new(|_| flui_widgets::Text::new("unused"))
        .startup_window(StartupWindow::None)
        .config(
            AppConfig::new()
                .service(service)
                .executors(HostExecutors::new(Arc::new(Pool), Arc::new(Pool))),
        );
    let result = run_with_platform(app, Box::new(HeadlessPlatform::new()));
    let Err(LaunchError::Service { source }) = result else {
        panic!("executor refusal must reach startup");
    };
    assert!(matches!(
        source.downcast_ref::<crate::app::lifecycle::ServiceStartError>(),
        Some(crate::app::lifecycle::ServiceStartError::Spawn(
            SpawnError::Saturated
        ))
    ));
    assert!(
        retired.load(Ordering::SeqCst),
        "the refused service future retires normally"
    );
}

fn runtime_frame_wake_reaches_its_window_after_sibling_installation() {
    let _owner = OwnerHostClearGuard::arm();
    let _teardown = LoopTeardown::default();
    let a_calls = Arc::new(AtomicUsize::new(0));
    let b_calls = Arc::new(AtomicUsize::new(0));
    let a_seen = Arc::clone(&a_calls);
    let b_seen = Arc::clone(&b_calls);
    Box::new(HeadlessPlatform::new())
        .run_raising(crate::app::runner::app_handler(move |owner| {
            install_owner_platform(owner);
            let a_host = with_owner_platform(|owner| {
                owner.open_routed(flui_platform::WindowOptions::default())
            })
            .expect("owner")
            .expect("open A")
            .try_ready()
            .expect("ready A");
            let b_host = with_owner_platform(|owner| {
                owner.open_routed(flui_platform::WindowOptions::default())
            })
            .expect("owner")
            .expect("open B")
            .try_ready()
            .expect("ready B");
            let a_window: Rc<dyn flui_platform::PlatformWindow> = a_host.clone();
            let b_window: Rc<dyn flui_platform::PlatformWindow> = b_host.clone();
            crate::app::runner::window_routes::WindowRoutes::of(&*a_window).route_frame_requested(
                move |_| {
                    a_seen.fetch_add(1, Ordering::SeqCst);
                    flui_platform::FrameOutcome::Produced
                },
            );
            crate::app::runner::window_routes::WindowRoutes::of(&*b_window).route_frame_requested(
                move |_| {
                    b_seen.fetch_add(1, Ordering::SeqCst);
                    flui_platform::FrameOutcome::Produced
                },
            );
            let displaced_a =
                APP_RUNTIME.with(|slot| slot.borrow().register_redraw_window(Rc::clone(&a_window)));
            drop(displaced_a);
            let mut a = super::super::host::build_ui_runtime(
                super::super::presentation_window(a_host),
                1.0,
            )
            .expect("runtime A");
            a.pump_background();
            let displaced_b =
                APP_RUNTIME.with(|slot| slot.borrow().register_redraw_window(Rc::clone(&b_window)));
            drop(displaced_b);
            let mut b = super::super::host::build_ui_runtime(
                super::super::presentation_window(b_host),
                1.0,
            )
            .expect("runtime B");
            b.pump_background();
            a_calls.store(0, Ordering::SeqCst);
            b_calls.store(0, Ordering::SeqCst);
            a.mark_rendered();
            b.mark_rendered();
            a.scheduler().frame_waker().request_frame();
            assert!(a.needs_redraw());
            assert!(!b.needs_redraw());
            b.mark_rendered();
            assert!(
                a.needs_redraw(),
                "a sibling frame cannot clear this runtime's delivery debt"
            );
            assert_eq!(
                (
                    a_calls.load(Ordering::SeqCst),
                    b_calls.load(Ordering::SeqCst)
                ),
                (1, 0),
                "a runtime wake must redraw its own window, without waking a sibling",
            );
            let released = APP_RUNTIME.with(|slot| slot.borrow().clear_redraw_windows());
            drop(released);
            Ok(())
        }))
        .expect("headless loop");
}

fn loop_frame_wake_reaches_all_open_windows_and_survives_closing_a_sibling() {
    let _owner = OwnerHostClearGuard::arm();
    let _teardown = LoopTeardown::default();
    let a_calls = Arc::new(AtomicUsize::new(0));
    let b_calls = Arc::new(AtomicUsize::new(0));
    let a_seen = Arc::clone(&a_calls);
    let b_seen = Arc::clone(&b_calls);
    Box::new(HeadlessPlatform::new())
        .run_raising(crate::app::runner::app_handler(move |owner| {
            install_owner_platform(owner);
            let a_host = with_owner_platform(|owner| {
                owner.open_routed(flui_platform::WindowOptions::default())
            })
            .expect("owner")
            .expect("open A")
            .try_ready()
            .expect("ready A");
            let b_host = with_owner_platform(|owner| {
                owner.open_routed(flui_platform::WindowOptions::default())
            })
            .expect("owner")
            .expect("open B")
            .try_ready()
            .expect("ready B");
            let panic_on_a = Arc::new(AtomicBool::new(false));
            let panic_on_a_seen = Arc::clone(&panic_on_a);
            let a_raw: Rc<dyn flui_platform::PlatformWindow> = a_host;
            let b_window: Rc<dyn flui_platform::PlatformWindow> = b_host;
            crate::app::runner::window_routes::WindowRoutes::of(&*a_raw).route_frame_requested(
                move |_| {
                    a_seen.fetch_add(1, Ordering::SeqCst);
                    flui_platform::FrameOutcome::Produced
                },
            );
            let a_window: Rc<dyn flui_platform::PlatformWindow> = Rc::new(
                flui_platform::testing::MockWindow::over(a_raw).with_redraw_hook(move || {
                    assert!(
                        !panic_on_a_seen.swap(false, Ordering::SeqCst),
                        "simulated requester panic on window A"
                    );
                }),
            );
            crate::app::runner::window_routes::WindowRoutes::of(&*b_window).route_frame_requested(
                move |_| {
                    b_seen.fetch_add(1, Ordering::SeqCst);
                    flui_platform::FrameOutcome::Produced
                },
            );

            let (displaced_1, displaced_2, displaced_3) = APP_RUNTIME.with(|slot| {
                let state = slot.borrow();
                let d1 = state.register_redraw_window(Rc::clone(&a_window));
                let d2 = state.register_redraw_window(Rc::clone(&b_window));
                // Re-registering an existing window id must stay idempotent.
                let d3 = state.register_redraw_window(Rc::clone(&a_window));
                (d1, d2, d3)
            });
            drop((displaced_1, displaced_2, displaced_3));

            let cross_thread_wake = APP_RUNTIME.with(|slot| slot.borrow().frame_wake_callback());
            a_calls.store(0, Ordering::SeqCst);
            b_calls.store(0, Ordering::SeqCst);
            cross_thread_wake();
            assert_eq!(
                (
                    a_calls.load(Ordering::SeqCst),
                    b_calls.load(Ordering::SeqCst)
                ),
                (1, 1),
                "loop-level cross-thread wake must poke every open window",
            );

            crate::app::runtime::AppRuntime::wake_frame_on_current_thread(&APP_RUNTIME);
            assert_eq!(
                (
                    a_calls.load(Ordering::SeqCst),
                    b_calls.load(Ordering::SeqCst)
                ),
                (2, 2),
                "direct owner-thread wake_frame must poke every open window without duplicates",
            );

            // FirstPanic containment: a panic in window A's redraw request must not
            // skip waking sibling window B before propagating the first panic.
            a_calls.store(0, Ordering::SeqCst);
            b_calls.store(0, Ordering::SeqCst);
            panic_on_a.store(true, Ordering::SeqCst);
            let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                cross_thread_wake();
            }));
            assert!(caught.is_err(), "first panic must propagate after fan-out");
            assert_eq!(
                (
                    a_calls.load(Ordering::SeqCst),
                    b_calls.load(Ordering::SeqCst)
                ),
                (0, 1),
                "sibling window B must still be woken when window A's redraw requester panics",
            );

            // Closing window B must release only B and keep window A registered for wakes.
            let released_b =
                APP_RUNTIME.with(|slot| slot.borrow().release_redraw_window_for(b_window.id()));
            assert!(
                released_b.has_window(),
                "closing B releases its redraw slot"
            );
            drop(released_b);

            a_calls.store(0, Ordering::SeqCst);
            b_calls.store(0, Ordering::SeqCst);
            cross_thread_wake();
            crate::app::runtime::AppRuntime::wake_frame_on_current_thread(&APP_RUNTIME);
            assert_eq!(
                (
                    a_calls.load(Ordering::SeqCst),
                    b_calls.load(Ordering::SeqCst)
                ),
                (2, 0),
                "surviving window A must keep receiving loop-level wakes after sibling B closes",
            );

            let released = APP_RUNTIME.with(|slot| slot.borrow().clear_redraw_windows());
            drop(released);
            Ok(())
        }))
        .expect("headless loop");
}

fn service_factory_replacement_refuses_obsolete_work_and_preserves_the_new_owner() {
    use flui_runtime::execution::{
        ComputeJob, HostComputePool, HostExecutors, HostIoPool, IoFuture, SpawnError,
    };
    struct Pool(Arc<AtomicUsize>);
    impl HostComputePool for Pool {
        fn spawn_job(&self, job: ComputeJob) -> Result<(), SpawnError> {
            job();
            Ok(())
        }

        fn room(&self) -> flui_runtime::execution::RoomFuture {
            flui_runtime::execution::RoomFuture::ready(Ok(()))
        }
    }
    impl HostIoPool for Pool {
        fn spawn_future(&self, future: IoFuture) -> Result<(), SpawnError> {
            self.0.fetch_add(1, Ordering::SeqCst);
            drop(future);
            Ok(())
        }

        fn room(&self) -> flui_runtime::execution::RoomFuture {
            flui_runtime::execution::RoomFuture::ready(Ok(()))
        }
    }
    struct Capture {
        owner: Arc<()>,
        retired: Arc<AtomicUsize>,
    }
    impl Drop for Capture {
        fn drop(&mut self) {
            APP_RUNTIME.with(|slot| {
                assert!(Arc::ptr_eq(&slot.borrow().loop_identity, &self.owner));
            });
            use_window_capabilities(LoopKind::OwnerOnly);
            self.retired.fetch_add(1, Ordering::SeqCst);
        }
    }
    let _owner = OwnerHostClearGuard::arm();
    let _teardown = LoopTeardown::default();
    let spawned = Arc::new(AtomicUsize::new(0));
    let retired = Arc::new(AtomicUsize::new(0));
    let seen_spawned = Arc::clone(&spawned);
    let seen_retired = Arc::clone(&retired);
    Box::new(HeadlessPlatform::new())
        .run_raising(crate::app::runner::app_handler(move |owner| {
            install_owner_platform(owner);
            APP_RUNTIME.with(|slot| {
                let mut state = slot.borrow_mut();
                state.reopen_lifecycles();
                state.install_host_executors(HostExecutors::new(
                    Arc::new(Pool(Arc::clone(&seen_spawned))),
                    Arc::new(Pool(Arc::clone(&seen_spawned))),
                ));
            });
            let observed = Arc::clone(&seen_retired);
            let service = ServiceDefinition::new(
                "replacing-factory",
                ServiceLifetime::StopsWithLastWindow,
                move |_| {
                    let previous =
                        APP_RUNTIME.with(|slot| Arc::clone(&slot.borrow().loop_identity));
                    Box::new(HeadlessPlatform::new())
                        .run_raising(crate::app::runner::app_handler(|replacement| {
                            install_owner_platform(replacement);
                            Ok(())
                        }))
                        .expect("replacement owner installed");
                    let owner = APP_RUNTIME.with(|slot| Arc::clone(&slot.borrow().loop_identity));
                    assert!(!Arc::ptr_eq(&owner, &previous));
                    let capture = Capture {
                        owner,
                        retired: Arc::clone(&observed),
                    };
                    Box::pin(async move { drop(capture) })
                },
            );
            assert!(matches!(
                super::super::host::start_service(&service),
                Err(crate::app::lifecycle::ServiceStartError::Spawn(
                    SpawnError::ShuttingDown
                ))
            ));
            assert_eq!(seen_spawned.load(Ordering::SeqCst), 0);
            assert_eq!(seen_retired.load(Ordering::SeqCst), 1);
            let successor = ServiceDefinition::new(
                "replacement-service",
                ServiceLifetime::StopsWithLastWindow,
                |_| Box::pin(async {}),
            );
            super::super::host::start_service(&successor)
                .expect("the replacement owner still admits services");
            assert_eq!(seen_spawned.load(Ordering::SeqCst), 1);
            Ok(())
        }))
        .expect("headless owner replacement");
    assert_eq!(spawned.load(Ordering::SeqCst), 1);
    assert_eq!(retired.load(Ordering::SeqCst), 1);
}

#[cfg(all(
    feature = "testing",
    not(target_os = "android"),
    not(target_os = "ios"),
    not(target_arch = "wasm32")
))]
fn multi_window_reload_wake_reassembles_every_open_window_and_survives_closing_a_sibling() {
    use crate::app::Application;
    use crate::testing::{HeadlessRun, ScriptedOutcome, ScriptedReload};
    use flui_view::dev_reload::{CodeVersion, LayoutEpoch, Revision};
    use flui_widgets::SizedBox;

    let version = |revision: u64| {
        CodeVersion::new(
            LayoutEpoch::try_new(1).expect("nonzero layout epoch"),
            Revision::try_new(revision).expect("nonzero revision"),
        )
    };

    let reload = ScriptedReload::new();
    let run = HeadlessRun::start(
        Application::new()
            .config(
                AppConfig::new()
                    .exit_policy(ExitPolicy::ExplicitQuit)
                    .dev_reload({
                        let hook = reload.clone();
                        move || hook.clone()
                    }),
            )
            .on_ready(|_, windows| {
                windows
                    .expect("the desktop runner hands on_ready the capability")
                    .open(flui_view::NewWindow::new(), SizedBox::shrink())
                    .expect("secondary window open admitted")
                    .detach();
            }),
        SizedBox::shrink(),
    );
    run.run_owner_turn();
    run.run_owner_turn();
    assert_eq!(
        run.open_windows().len(),
        2,
        "primary and secondary windows open"
    );

    // `reload.load` fires the loop's `runtime_wake_callback()`. Reporting
    // `ScriptedOutcome::Reassembled` requires every open UI runtime to receive a
    // redraw request and complete its reassemble frame.
    reload.load(version(1));
    for _ in 0..4 {
        run.run_owner_turn();
    }
    assert_eq!(
        reload.take_outcomes(),
        [ScriptedOutcome::Reassembled(version(1))],
        "loop-level reload wake must redraw and reassemble both open windows",
    );

    // Close the secondary window through the real host close route, then verify
    // the surviving primary window still receives loop-level reload wakes.
    run.open_windows()[1].simulate_close();
    run.run_owner_turn();
    assert_eq!(
        run.open_windows().len(),
        1,
        "only primary window remains open"
    );

    reload.load(version(2));
    for _ in 0..4 {
        run.run_owner_turn();
    }
    assert_eq!(
        reload.take_outcomes(),
        [ScriptedOutcome::Reassembled(version(2))],
        "surviving primary window must keep receiving loop-level reload wakes after sibling closes",
    );

    drop(run);
}

#[test]
fn host_delivery_contract() {
    let mut rows: Vec<(&str, fn())> = vec![
        (
            "service_factory_can_use_owner_window_capabilities",
            service_factory_can_use_owner_window_capabilities,
        ),
        (
            "executor_refusal_retires_service_future_outside_host_borrow",
            executor_refusal_retires_service_future_outside_host_borrow,
        ),
        (
            "service_factory_replacement_refuses_obsolete_work_and_preserves_the_new_owner",
            service_factory_replacement_refuses_obsolete_work_and_preserves_the_new_owner,
        ),
        (
            "runtime_frame_wake_reaches_its_window_after_sibling_installation",
            runtime_frame_wake_reaches_its_window_after_sibling_installation,
        ),
        (
            "loop_frame_wake_reaches_all_open_windows_and_survives_closing_a_sibling",
            loop_frame_wake_reaches_all_open_windows_and_survives_closing_a_sibling,
        ),
    ];
    #[cfg(all(
        feature = "testing",
        not(target_os = "android"),
        not(target_os = "ios"),
        not(target_arch = "wasm32")
    ))]
    rows.push((
        "multi_window_reload_wake_reassembles_every_open_window_and_survives_closing_a_sibling",
        multi_window_reload_wake_reassembles_every_open_window_and_survives_closing_a_sibling,
    ));
    crate::table_test::run_table("host delivery", &rows);
}
