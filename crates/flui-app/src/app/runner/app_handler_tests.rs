//! The application handler a runner passes to `Platform::run` answers with
//! the routes its own run set, and with none of another run's.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use flui_native::testing::HeadlessPlatform;
use flui_native::{AppHandler, ExitAnswer, OwnerPlatform, Platform};

use super::{
    OwnerHostClearGuard, app_handler, install_owner_platform, route_exit_policy, route_quit,
    route_wake_deadline,
};

/// A headless run of `handler`, whose bootstrap ran when this returns.
fn run(handler: Rc<dyn AppHandler>) -> Result<(), flui_native::PlatformError> {
    Box::new(HeadlessPlatform::new()).run(handler)
}

/// [`run`] that raises a panic its handler held, for a row that inspects no
/// terminal failure.
fn run_raising(handler: Rc<dyn AppHandler>) -> Result<(), flui_native::PlatformError> {
    use crate::app::runner::RunRaising as _;
    Box::new(HeadlessPlatform::new()).run_raising(handler)
}

/// A run from inside a handler, as a test does, installs its own owner and
/// sets its own routes; the outer run's exit policy, wake deadline and quit
/// still answer with the outer routes once it returns.
fn a_nested_run_leaves_the_outer_runs_routes() {
    let kept: Rc<RefCell<Option<OwnerPlatform>>> = Rc::default();
    let quits = Rc::new(Cell::new(0));
    let deadline = web_time::Instant::now();
    let outer = app_handler({
        let kept = Rc::clone(&kept);
        let quits = Rc::clone(&quits);
        move |owner| {
            route_quit(move || quits.set(quits.get() + 1));
            route_exit_policy(|| true);
            route_wake_deadline(move || Some(deadline));
            let _clear = OwnerHostClearGuard::arm();
            run_raising(app_handler(|owner| {
                install_owner_platform(owner);
                route_exit_policy(|| false);
                route_wake_deadline(|| None);
                route_quit(|| {});
                Ok(())
            }))
            .expect("the inner run");
            kept.replace(Some(owner));
            Ok(())
        }
    });
    run_raising(Rc::clone(&outer)).expect("the outer run");
    let owner = kept.take().expect("the outer bootstrap ran");
    assert_eq!(outer.exit_policy(&owner), ExitAnswer::End);
    assert_eq!(outer.wake_deadline(&owner), Some(deadline));
    outer.quit_requested(&owner);
    assert_eq!(quits.get(), 1, "the outer quit reached the outer route");
}

/// A bootstrap that fails before it sets a route answers with no route of the
/// run around it: the exit is left to the host, no deadline is asked for,
/// and its quit reaches nothing.
fn a_failed_bootstrap_answers_with_no_other_runs_routes() {
    let kept: Rc<RefCell<Option<OwnerPlatform>>> = Rc::default();
    let failed: Rc<RefCell<Option<Rc<dyn AppHandler>>>> = Rc::default();
    let quits = Rc::new(Cell::new(0));
    let outer = app_handler({
        let kept = Rc::clone(&kept);
        let failed = Rc::clone(&failed);
        let quits = Rc::clone(&quits);
        move |owner| {
            route_quit(move || quits.set(quits.get() + 1));
            route_exit_policy(|| true);
            route_wake_deadline(|| Some(web_time::Instant::now()));
            let inner = app_handler(|_| Err("the bootstrap fails".into()));
            failed.replace(Some(Rc::clone(&inner)));
            assert!(run_raising(inner).is_err(), "the inner bootstrap fails");
            kept.replace(Some(owner));
            Ok(())
        }
    });
    run_raising(outer).expect("the outer run");
    let owner = kept.take().expect("the outer bootstrap ran");
    let inner = failed.take().expect("the inner run was made");
    assert_eq!(inner.exit_policy(&owner), ExitAnswer::HostDecides);
    assert_eq!(inner.wake_deadline(&owner), None);
    inner.quit_requested(&owner);
    assert_eq!(
        quits.get(),
        0,
        "the failed run's quit reached the outer route"
    );
}

/// A runner that routes no exit policy leaves the exit to the host, as a run
/// with no handler does.
fn a_run_that_routes_no_exit_leaves_it_to_the_host() {
    let kept: Rc<RefCell<Option<OwnerPlatform>>> = Rc::default();
    let handler = app_handler({
        let kept = Rc::clone(&kept);
        move |owner| {
            kept.replace(Some(owner));
            Ok(())
        }
    });
    run_raising(Rc::clone(&handler)).expect("the run");
    let owner = kept.take().expect("the bootstrap ran");
    assert_eq!(handler.exit_policy(&owner), ExitAnswer::HostDecides);
}

/// The desktop's bell reaches the capability providers of a run, and there is
/// none to ring once the run is torn down.
fn the_desktops_bell_reaches_the_providers_of_its_run() {
    use flui_platform::capability::{
        Bell, CompletionSource, OwnerPoster, PendingCompletions, ProviderContext, RuntimeLocals,
    };

    let bell = || {
        let poster = OwnerPoster::new(|_| Ok(()));
        let completions = CompletionSource::new(poster.clone(), PendingCompletions::new());
        let locals = RuntimeLocals::new();
        let host = super::APP_RUNTIME.with(|slot| slot.borrow().host_bridge());
        ProviderContext::new(&poster, &completions, &locals, &host, None).bell()
    };
    let _clear = OwnerHostClearGuard::arm();
    let rung = Rc::new(Cell::new(0));
    let ring = Rc::clone(&rung);
    let platform = HeadlessPlatform::new().with_bell(Bell::new(move || ring.set(ring.get() + 1)));
    Box::new(platform)
        .run(app_handler(|owner| {
            install_owner_platform(owner);
            Ok(())
        }))
        .expect("the run");
    bell().expect("the host has a bell").ring();
    assert_eq!(rung.get(), 1);

    crate::app::runner::owner_dispatch::teardown_platform_ui_runtime();
    assert!(bell().is_none(), "a bell of a run that ended");
}

#[test]
fn app_handler_routes() {
    crate::table_test::run_table(
        "app handler routes",
        &[
            (
                "a nested run leaves the outer run's routes",
                a_nested_run_leaves_the_outer_runs_routes as fn(),
            ),
            (
                "a failed bootstrap answers with no other run's routes",
                a_failed_bootstrap_answers_with_no_other_runs_routes as fn(),
            ),
            (
                "the desktop's bell reaches the providers of its run",
                the_desktops_bell_reaches_the_providers_of_its_run as fn(),
            ),
            (
                "a run that routes no exit leaves it to the host",
                a_run_that_routes_no_exit_leaves_it_to_the_host as fn(),
            ),
            (
                "a bootstrap that fails refuses what launched the application",
                a_bootstrap_that_fails_refuses_what_launched_the_application as fn(),
            ),
            (
                "a bootstrap that panics refuses what launched the application",
                a_bootstrap_that_panics_refuses_what_launched_the_application as fn(),
            ),
            (
                "a bootstrap panic that is not text is held as its description",
                a_bootstrap_panic_that_is_not_text_is_held_as_its_description as fn(),
            ),
        ],
    );
}

/// How a headless run whose bootstrap ends with `bootstrap` ends and what it
/// logs, when a link and two files launched it; the application hears no
/// file.
fn launch_refused_by(
    bootstrap: impl FnOnce(OwnerPlatform) -> Result<(), flui_native::BootstrapError> + 'static,
) -> (
    Result<(), flui_native::PlatformError>,
    flui_testing::log_capture::CapturedLog,
) {
    use flui_platform::{Launch, OpenTarget, Opened, OpenedFile};

    flui_testing::log_capture::disarm_interest_cache();
    let heard = Rc::new(Cell::new(0_usize));
    let files = Rc::clone(&heard);
    let settings = crate::app::runner::OpenSettings {
        declarations: Some(flui_view::navigation::OpenDeclarations::new().url_schemes(&["myapp"])),
        on_open_files: Some(Rc::new(move |opened: &[OpenedFile], _| {
            files.set(files.get() + opened.len());
        })),
        ..crate::app::runner::OpenSettings::default()
    };
    let platform = HeadlessPlatform::new();
    platform.host_events().open(
        Opened::bounded(
            ["myapp:///note/3".to_owned()],
            ["/a.note", "/b.note"].map(OpenedFile::new),
            OpenTarget::Application,
            Launch::Cold,
        )
        .0,
    );
    let (ran, log) = flui_testing::log_capture::capture(|| {
        Box::new(platform).run(crate::app::runner::opening_app_handler(settings, bootstrap))
    });
    assert_eq!(
        heard.get(),
        0,
        "an application that did not start hears no file"
    );
    (ran, log)
}

/// The files and the link of the launch, each refused by count and reason.
fn assert_launch_refused(log: &flui_testing::log_capture::CapturedLog) {
    let refused: Vec<(Option<&str>, Option<&str>)> = log
        .records()
        .iter()
        .filter(|record| record.contains("the application did not start"))
        .map(|record| (record.field("files"), record.field("urls")))
        .collect();
    assert_eq!(
        refused,
        [(Some("2"), None), (None, Some("1"))],
        "the launch's two files and its link are refused: {log}"
    );
}

fn a_bootstrap_that_fails_refuses_what_launched_the_application() {
    let (ran, log) = launch_refused_by(|_| Err("the window could not open".into()));
    assert!(ran.is_err(), "the run fails with its bootstrap");
    assert_launch_refused(&log);
}

fn a_bootstrap_that_panics_refuses_what_launched_the_application() {
    const BOOTSTRAP_PANIC: &str = "the bootstrap panics";
    let (_, log) = launch_refused_by(|_| panic!("{BOOTSTRAP_PANIC}"));
    let held = crate::app::runner::terminal::take_terminal()
        .expect("the bootstrap's panic is held as the loop's terminal failure");
    assert_eq!(
        flui_foundation::panic::payload_text(held.as_ref()),
        Some(BOOTSTRAP_PANIC)
    );
    assert_launch_refused(&log);
}

/// The terminal slot keeps text: a payload that is not text is held as its description, the
/// payload itself discarded (ADR-0281 §2).
fn a_bootstrap_panic_that_is_not_text_is_held_as_its_description() {
    let (_, log) = launch_refused_by(|_| std::panic::panic_any(7_u32));
    let held = crate::app::runner::terminal::take_terminal()
        .expect("the bootstrap's panic is held as the loop's terminal failure");
    assert!(
        held.downcast_ref::<u32>().is_none(),
        "the payload is not held"
    );
    assert_eq!(
        flui_foundation::panic::payload_text(held.as_ref()),
        Some("a panic whose payload is not text")
    );
    assert_launch_refused(&log);
}

/// ADR-0258 §4 on the desktop runner: the web host has no headless window
/// teardown to drive these rows through.
#[cfg(not(target_arch = "wasm32"))]
mod handler_containment {
    use super::*;

    /// A routed headless window of an installed owner, torn down on drop.
    struct Routed {
        native: flui_native::testing::HeadlessHostWindow,
        window: Rc<dyn flui_platform::PlatformWindow>,
        routes: Rc<crate::app::runner::window_routes::WindowRoutes>,
        _clear: OwnerHostClearGuard,
    }

    impl Routed {
        fn open() -> Self {
            use crate::app::runner::window_routes::OwnerOpenRouted as _;

            let clear = OwnerHostClearGuard::arm();
            run(app_handler(|owner| {
                install_owner_platform(owner);
                Ok(())
            }))
            .expect("headless run");
            let host_window = super::super::with_owner_platform(|owner| {
                owner.open_routed(flui_platform::WindowOptions::default())
            })
            .expect("an installed owner")
            .and_then(flui_native::WindowOpen::try_ready)
            .expect("headless windows are ready");
            let native = (&*host_window as &dyn std::any::Any)
                .downcast_ref::<flui_native::testing::HeadlessHostWindow>()
                .expect("headless window")
                .clone();
            let window: Rc<dyn flui_platform::PlatformWindow> = host_window;
            let routes = crate::app::runner::window_routes::WindowRoutes::of(&*window);
            Self {
                native,
                window,
                routes,
                _clear: clear,
            }
        }
    }

    impl Drop for Routed {
        fn drop(&mut self) {
            crate::app::runner::owner_dispatch::teardown_platform_ui_runtime();
        }
    }

    const APPLICATION_PANIC: &str = "the application fails";

    /// The loop's terminal failure is the application's panic, taken so the next
    /// row starts with none.
    fn assert_held() {
        let held = crate::app::runner::terminal::take_terminal()
            .expect("the panic is held as the loop's terminal failure");
        assert_eq!(
            flui_foundation::panic::payload_text(held.as_ref()),
            Some(APPLICATION_PANIC)
        );
    }

    fn window_input() {
        let routed = Routed::open();
        // The capability snapshot held since the window opened is handed over
        // when the route is set, outside any platform call.
        routed.routes.route_input(|_, event| {
            assert!(
                !matches!(event, flui_platform::PlatformInput::Ime(_)),
                "{APPLICATION_PANIC}"
            );
            flui_platform::DispatchEventResult::default()
        });
        routed
            .native
            .inject_event(flui_platform::PlatformInput::Ime(
                flui_platform::ImeEvent::Enabled,
            ));
        assert_held();
    }

    fn some_popup() -> flui_foundation::PopupId {
        let ids = flui_foundation::IdMint::<flui_foundation::PopupId>::new();
        ids.next().expect("an id")
    }

    fn window_popup_input() {
        let routed = Routed::open();
        routed.routes.route_input(|popup, _| {
            assert!(popup.is_none(), "{APPLICATION_PANIC}");
            flui_platform::DispatchEventResult::default()
        });
        let event = flui_platform::PlatformInput::Ime(flui_platform::ImeEvent::Enabled);
        flui_platform::WindowHandler::popup_input(&*routed.routes, some_popup(), event);
        assert_held();
    }

    fn window_state_changed() {
        let routed = Routed::open();
        routed
            .routes
            .route_state_changed(|| panic!("{APPLICATION_PANIC}"));
        routed.native.simulate_resize(320.0, 240.0);
        assert_held();
    }

    /// A failed frame is answered `Failed` and is not terminal (ADR-0258 §4).
    fn window_frame_requested() {
        let routed = Routed::open();
        routed
            .routes
            .route_frame_requested(|_| panic!("{APPLICATION_PANIC}"));
        routed.window.request_redraw();
        assert!(
            crate::app::runner::terminal::take_terminal().is_none(),
            "a failed frame ended the loop"
        );
    }

    fn window_close_requested() {
        let routed = Routed::open();
        routed
            .routes
            .route_close_requested(|| panic!("{APPLICATION_PANIC}"), || {});
        assert!(
            !routed.native.simulate_close(),
            "a close whose handler panicked keeps the window"
        );
        assert_held();
    }

    fn window_closed() {
        let routed = Routed::open();
        routed
            .routes
            .route_close_requested(|| flui_platform::CloseDecision::Close, || {});
        routed.routes.route_closed(|| panic!("{APPLICATION_PANIC}"));
        assert!(routed.native.simulate_close(), "the window closes");
        assert_held();
    }

    fn window_surface_changed() {
        let routed = Routed::open();
        routed
            .routes
            .route_surface_changed(|_| panic!("{APPLICATION_PANIC}"));
        routed
            .native
            .simulate_surface_change(flui_platform::SurfaceChange::Release);
        assert_held();
    }

    fn window_back_requested() {
        let routed = Routed::open();
        routed
            .routes
            .route_back_requested(|| panic!("{APPLICATION_PANIC}"));
        flui_platform::WindowHandler::back_requested(&*routed.routes);
        assert_held();
    }

    fn window_location_requested() {
        let routed = Routed::open();
        routed
            .routes
            .route_location_requested(|_| panic!("{APPLICATION_PANIC}"));
        flui_platform::WindowHandler::location_requested(&*routed.routes, "/note/1".to_owned());
        assert_held();
    }

    fn window_back_gesture() {
        let routed = Routed::open();
        routed
            .routes
            .route_back_gesture(|_| panic!("{APPLICATION_PANIC}"));
        flui_platform::WindowHandler::back_gesture(
            &*routed.routes,
            flui_platform::BackGestureEvent::Committed,
        );
        assert_held();
    }

    /// An application handler method whose route panics, called the way the
    /// platform calls it.
    fn app_method(set: fn(), call: fn(&dyn AppHandler, &OwnerPlatform)) {
        let kept: Rc<RefCell<Option<OwnerPlatform>>> = Rc::default();
        let handler = app_handler({
            let kept = Rc::clone(&kept);
            move |owner| {
                set();
                kept.replace(Some(owner));
                Ok(())
            }
        });
        run(Rc::clone(&handler)).expect("the run");
        let owner = kept.take().expect("the bootstrap ran");
        call(&*handler, &owner);
        assert_held();
    }

    fn app_quit_requested() {
        app_method(
            || route_quit(|| panic!("{APPLICATION_PANIC}")),
            AppHandler::quit_requested,
        );
    }

    fn app_reopen() {
        app_method(
            || super::super::route_reopen(|| panic!("{APPLICATION_PANIC}")),
            AppHandler::reopen,
        );
    }

    fn app_exit_policy() {
        app_method(
            || route_exit_policy(|| panic!("{APPLICATION_PANIC}")),
            |handler, owner| {
                assert_eq!(
                    handler.exit_policy(owner),
                    ExitAnswer::End,
                    "a failed exit policy ends the loop"
                );
            },
        );
    }

    fn app_wake_deadline() {
        app_method(
            || route_wake_deadline(|| panic!("{APPLICATION_PANIC}")),
            |handler, owner| assert_eq!(handler.wake_deadline(owner), None),
        );
    }

    fn app_turn_deadline() {
        app_method(
            || super::super::route_turn_deadline(|| panic!("{APPLICATION_PANIC}")),
            |handler, owner| assert_eq!(handler.turn_deadline(owner), None),
        );
    }

    fn app_quit_asked() {
        app_method(
            || super::super::route_quit_asked(|| panic!("{APPLICATION_PANIC}")),
            assert_quit_refused,
        );
    }

    /// A question that failed quits nothing.
    fn assert_quit_refused(handler: &dyn AppHandler, owner: &OwnerPlatform) {
        assert_eq!(
            handler.quit_asked(owner),
            flui_native::QuitAnswer::KeepRunning
        );
    }

    fn app_opened() {
        let kept: Rc<RefCell<Option<OwnerPlatform>>> = Rc::default();
        let settings = crate::app::runner::OpenSettings {
            on_open_files: Some(Rc::new(|_, _| panic!("{APPLICATION_PANIC}"))),
            ..crate::app::runner::OpenSettings::default()
        };
        let into = Rc::clone(&kept);
        let handler = crate::app::runner::opening_app_handler(settings, move |owner| {
            into.replace(Some(owner));
            Ok(())
        });
        run(Rc::clone(&handler)).expect("the run");
        let owner = kept.take().expect("the bootstrap ran");
        open_a_file(&*handler, &owner);
        assert_held();
    }

    fn open_a_file(handler: &dyn AppHandler, owner: &OwnerPlatform) {
        use flui_platform::{Launch, OpenTarget, Opened, OpenedFile};

        let (opened, _) = Opened::bounded(
            std::iter::empty::<String>(),
            [OpenedFile::new("/a.note")],
            OpenTarget::Application,
            Launch::Running,
        );
        handler.opened(owner, opened);
    }

    fn app_ready() {
        let handler = app_handler(|_| panic!("{APPLICATION_PANIC}"));
        run(handler).expect("a bootstrap that panicked returns from the run");
        assert_held();
    }

    /// The loop's terminal failure is the routing's own panic, a borrow it
    /// found taken, taken so the next row starts with none.
    fn assert_routing_held() {
        let held = crate::app::runner::terminal::take_terminal()
            .expect("the routing's panic is held as the loop's terminal failure");
        let text = flui_foundation::panic::payload_text(held.as_ref())
            .expect("the borrow failure has a text payload");
        assert!(text.contains("borrowed"), "{text}");
    }

    /// A window handler method called while its routes are jammed, so the
    /// routing itself fails before any route runs; `then` checks the outcome
    /// while the window is still open.
    fn jammed_window_method(call: impl FnOnce(&dyn flui_platform::WindowHandler), then: fn()) {
        let routed = Routed::open();
        let jammed = routed.routes.jam();
        call(&*routed.routes);
        drop(jammed);
        then();
    }

    fn routing_window_input() {
        jammed_window_method(
            |handler| {
                handler.input(flui_platform::PlatformInput::Ime(
                    flui_platform::ImeEvent::Enabled,
                ));
            },
            assert_routing_held,
        );
    }

    fn routing_window_popup_input() {
        jammed_window_method(
            |handler| {
                let event = flui_platform::PlatformInput::Ime(flui_platform::ImeEvent::Enabled);
                handler.popup_input(some_popup(), event);
            },
            assert_routing_held,
        );
    }

    fn routing_window_state_changed() {
        jammed_window_method(|handler| handler.state_changed(), assert_routing_held);
    }

    /// A failed frame is answered `Failed` and is not terminal (ADR-0258 §4).
    fn routing_window_frame_requested() {
        jammed_window_method(
            |handler| {
                let outcome = handler.frame_requested(flui_platform::FrameRequest::new(
                    flui_platform::EventTime::from_nanos(1),
                ));
                assert!(matches!(outcome, flui_platform::FrameOutcome::Failed));
            },
            || {
                assert!(
                    crate::app::runner::terminal::take_terminal().is_none(),
                    "a failed frame ended the loop"
                );
            },
        );
    }

    fn routing_window_close_requested() {
        jammed_window_method(
            |handler| {
                assert!(
                    matches!(
                        handler.close_requested(),
                        flui_platform::CloseDecision::KeepOpen
                    ),
                    "a close whose routing panicked keeps the window"
                );
            },
            assert_routing_held,
        );
    }

    fn routing_window_closed() {
        jammed_window_method(|handler| handler.closed(), assert_routing_held);
    }

    fn routing_window_surface_changed() {
        jammed_window_method(
            |handler| {
                handler.surface_changed(flui_platform::SurfaceChange::Release);
            },
            assert_routing_held,
        );
    }

    fn routing_window_back_requested() {
        jammed_window_method(|handler| handler.back_requested(), assert_routing_held);
    }

    fn routing_window_location_requested() {
        jammed_window_method(
            |handler| handler.location_requested("/note/1".to_owned()),
            assert_routing_held,
        );
    }

    fn routing_window_back_gesture() {
        jammed_window_method(
            |handler| handler.back_gesture(flui_platform::BackGestureEvent::Cancelled),
            assert_routing_held,
        );
    }

    /// A runner handler whose bootstrap keeps the owner it is handed.
    fn runner_handler(
        kept: &Rc<RefCell<Option<OwnerPlatform>>>,
    ) -> Rc<super::super::RunnerHandler> {
        let kept = Rc::clone(kept);
        Rc::new(super::super::RunnerHandler {
            bootstrap: RefCell::new(Some(Box::new(move |owner| {
                kept.replace(Some(owner));
                Ok(())
            }))),
            routes: Rc::default(),
        })
    }

    /// An application handler method called, the way the platform calls it,
    /// while the run's routes are borrowed, so the routing itself fails.
    fn jammed_app_method(call: fn(&dyn AppHandler, &OwnerPlatform)) {
        let kept: Rc<RefCell<Option<OwnerPlatform>>> = Rc::default();
        let handler = runner_handler(&kept);
        run(Rc::clone(&handler) as Rc<dyn AppHandler>).expect("the run");
        let owner = kept.take().expect("the bootstrap ran");
        let _jammed = handler.routes.borrow_mut();
        call(&*handler, &owner);
        assert_routing_held();
    }

    fn routing_app_ready() {
        let kept: Rc<RefCell<Option<OwnerPlatform>>> = Rc::default();
        let handler = runner_handler(&kept);
        let jammed = handler.bootstrap.borrow_mut();
        run(Rc::clone(&handler) as Rc<dyn AppHandler>)
            .expect("a bootstrap whose routing panicked returns from the run");
        drop(jammed);
        assert_routing_held();
    }

    fn routing_app_quit_requested() {
        jammed_app_method(AppHandler::quit_requested);
    }

    fn routing_app_reopen() {
        jammed_app_method(AppHandler::reopen);
    }

    fn routing_app_exit_policy() {
        jammed_app_method(|handler, owner| {
            assert_eq!(
                handler.exit_policy(owner),
                ExitAnswer::End,
                "a failed exit policy ends the loop"
            );
        });
    }

    fn routing_app_wake_deadline() {
        jammed_app_method(|handler, owner| assert_eq!(handler.wake_deadline(owner), None));
    }

    fn routing_app_turn_deadline() {
        jammed_app_method(|handler, owner| assert_eq!(handler.turn_deadline(owner), None));
    }

    fn routing_app_quit_asked() {
        jammed_app_method(assert_quit_refused);
    }

    fn routing_app_opened() {
        jammed_app_method(open_a_file);
    }

    /// A question that failed takes nothing of the launch it is about.
    fn routing_app_refused_links() {
        jammed_app_method(|handler, owner| {
            use flui_platform::{Launch, OpenTarget, Opened};

            let (opened, _) = Opened::bounded(
                ["notes:///note/3".to_owned()],
                [],
                OpenTarget::Application,
                Launch::Running,
            );
            assert_eq!(handler.refused_links(owner, &opened), None);
        });
    }

    /// ADR-0258 §4: application code that panics inside a handler method never
    /// unwinds out of the platform's call (the call point's `or_resume`, which on
    /// Win32, AppKit and UIKit is an abort), nor does a panic of the routing of
    /// `flui-app` itself. One row for each per method of `AppHandler` and
    /// `WindowHandler` that a route of the run answers: a session end and a host
    /// notice go to the UI runtimes, whose dispatch contains each step. A row
    /// fails when the panic leaves the method.
    #[test]
    fn an_application_panic_never_leaves_a_handler() {
        crate::table_test::run_table(
            "an application panic never leaves a handler",
            &[
                ("AppHandler::ready", app_ready as fn()),
                ("AppHandler::quit_requested", app_quit_requested),
                ("AppHandler::reopen", app_reopen),
                ("AppHandler::exit_policy", app_exit_policy),
                ("AppHandler::wake_deadline", app_wake_deadline),
                ("AppHandler::turn_deadline", app_turn_deadline),
                ("AppHandler::quit_asked", app_quit_asked),
                ("AppHandler::opened", app_opened),
                ("WindowHandler::input", window_input),
                ("WindowHandler::popup_input", window_popup_input),
                ("WindowHandler::state_changed", window_state_changed),
                ("WindowHandler::frame_requested", window_frame_requested),
                ("WindowHandler::close_requested", window_close_requested),
                ("WindowHandler::closed", window_closed),
                ("WindowHandler::surface_changed", window_surface_changed),
                ("WindowHandler::back_requested", window_back_requested),
                (
                    "WindowHandler::location_requested",
                    window_location_requested,
                ),
                ("WindowHandler::back_gesture", window_back_gesture),
                ("routing: AppHandler::ready", routing_app_ready),
                (
                    "routing: AppHandler::quit_requested",
                    routing_app_quit_requested,
                ),
                ("routing: AppHandler::reopen", routing_app_reopen),
                ("routing: AppHandler::exit_policy", routing_app_exit_policy),
                (
                    "routing: AppHandler::wake_deadline",
                    routing_app_wake_deadline,
                ),
                (
                    "routing: AppHandler::turn_deadline",
                    routing_app_turn_deadline,
                ),
                ("routing: AppHandler::quit_asked", routing_app_quit_asked),
                ("routing: AppHandler::opened", routing_app_opened),
                (
                    "routing: AppHandler::refused_links",
                    routing_app_refused_links,
                ),
                ("routing: WindowHandler::input", routing_window_input),
                (
                    "routing: WindowHandler::popup_input",
                    routing_window_popup_input,
                ),
                (
                    "routing: WindowHandler::state_changed",
                    routing_window_state_changed,
                ),
                (
                    "routing: WindowHandler::frame_requested",
                    routing_window_frame_requested,
                ),
                (
                    "routing: WindowHandler::close_requested",
                    routing_window_close_requested,
                ),
                ("routing: WindowHandler::closed", routing_window_closed),
                (
                    "routing: WindowHandler::surface_changed",
                    routing_window_surface_changed,
                ),
                (
                    "routing: WindowHandler::back_requested",
                    routing_window_back_requested,
                ),
                (
                    "routing: WindowHandler::location_requested",
                    routing_window_location_requested,
                ),
                (
                    "routing: WindowHandler::back_gesture",
                    routing_window_back_gesture,
                ),
            ],
        );
    }
}
