//! How a main window's installation ends other than by committing, with a
//! link lent to it (ADR-0339 §5). Each end closes the native window, leaves
//! no presentation registered and no window the loop waits for, and gives the
//! link back to be refused in the log after the one opening it caused; the
//! next link opens the main window.
//!
//! The windows are installed by the desktop runner's own
//! [`install_desktop_window`]: the test wraps it at the controller, where an
//! installation submitted during an owner turn has not committed yet.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use flui_platform::{Launch, OpenTarget, OpenedItems};
use flui_view::NewWindow;
use flui_view::navigation::OpenDeclarations;
use flui_view::prelude::*;
use flui_widgets::prelude::*;
use flui_widgets::{Router, SizedBox};

use super::super::desktop::{InstalledWindow, RenderedMain, install_desktop_window};
use super::super::host::APP_RUNTIME;
use super::super::native_bindings::PreparedNativeWindow;
use super::super::owner_dispatch::{
    PresentationDispatcher, RuntimeTask, dispatch_platform_ui_runtime,
};
use super::Installer;
use crate::app::window_registry::PreparedWindowRegistration;
use crate::app::{AppConfig, AppHandle, AppWindowError, Application, ExitPolicy};
use crate::testing::{HeadlessRun, HeadlessRunHandle};

#[derive(Routable, Debug, Clone, PartialEq)]
enum Page {
    #[route("/")]
    Home,
    #[route("/note/:id")]
    Note { id: u32 },
}

/// What ends the installation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum End {
    /// The runtime refuses the root.
    RootNotAttached,
    /// The installer's caller lets go of the installation it was handed.
    Cancelled,
    /// The native window was mapped to another presentation meanwhile.
    NativeRefused,
    /// Applying the window's first facts panics.
    InitializationPanicked,
}

/// The panic of a lifecycle listener the root registered.
const LISTENER: &str = "the lifecycle listener panics";

/// The pages the main window's Router built.
type Built = Rc<RefCell<Vec<Page>>>;

fn router(built: &Built) -> Router<Page> {
    let built = Rc::clone(built);
    Router::new(Page::Home, move |page: &Page, _: &dyn BuildContext| {
        built.borrow_mut().push(page.clone());
        SizedBox::new(10.0, 10.0).into_view().boxed()
    })
}

fn link(url: &str) -> OpenedItems {
    OpenedItems::bounded(
        [url.to_owned()],
        [],
        OpenTarget::Application,
        Launch::Running,
    )
    .0
}

fn turns(run: &HeadlessRunHandle, count: usize) {
    for _ in 0..count {
        run.run_owner_turn();
    }
}

/// Have the main window's controller install with `installer`, and hand back
/// the one it had.
fn replace_installer(installer: Installer) -> Installer {
    APP_RUNTIME.with(|slot| {
        let mut runtime = slot.borrow_mut();
        let controller = runtime
            .application
            .main_controller
            .as_mut()
            .expect("the resident run keeps its controller");
        controller
            .installer
            .replace(installer)
            .expect("the controller owns its installer")
    })
}

/// An installer whose window ends as `end` says, counting its calls.
fn ending(end: End, calls: Rc<Cell<u32>>, built: &Built) -> Installer {
    let built = Rc::clone(built);
    let listening = RefCell::new(None);
    Box::new(move |_, window, host, opening| {
        calls.set(calls.get() + 1);
        let platform_window: Rc<dyn flui_platform::PlatformWindow> = window.clone();
        let rendered = install_desktop_window(
            &|runtime| {
                let root = flui_widgets::app_root(router(&built));
                runtime.attach_root_widget(&root)?;
                match end {
                    // The runtime's own refusal: a second root.
                    End::RootNotAttached => runtime.attach_root_widget(&root)?,
                    End::InitializationPanicked => {
                        // The installation starts the runtime again, which its listener
                        // hears.
                        runtime.update_host_lifecycle(flui_scheduler::AppLifecycleState::Hidden);
                        listening.replace(Some(
                            runtime
                                .scheduler()
                                .listen_lifecycle_state(|_| panic!("{LISTENER}")),
                        ));
                    }
                    End::Cancelled | End::NativeRefused => {}
                }
                Ok(())
            },
            &AppConfig::new(),
            crate::app::hot_reload::CodeReload::default(),
            window,
            host,
            opening,
            InstalledWindow::Main,
        )?;
        assert!(
            rendered.installation.outcome().is_none(),
            "the installation commits after this owner turn"
        );
        match end {
            End::Cancelled => {
                drop::<RenderedMain>(rendered);
                return Err(AppWindowError::Cancelled);
            }
            End::NativeRefused => {
                let registration = PreparedWindowRegistration::new(&platform_window);
                let other = flui_foundation::PresentationAddress {
                    ui_runtime_id: flui_runtime::ui_runtime::UiRuntime::for_test().id(),
                    presentation_id: rendered.address.presentation_id,
                };
                let native = APP_RUNTIME.with(|slot| slot.borrow().installed_host.native().clone());
                native
                    .publish(
                        other,
                        PreparedNativeWindow {
                            text_sizing: None,
                            registration,
                            frame: None,
                            close: None,
                        },
                    )
                    .map_err(|(error, _)| error)
                    .expect("nothing maps the window yet");
            }
            End::RootNotAttached | End::InitializationPanicked => {}
        }
        Ok(rendered)
    })
}

fn waited_for() -> usize {
    APP_RUNTIME.with(|slot| {
        slot.borrow()
            .pending_window_reservations
            .load(std::sync::atomic::Ordering::Acquire)
    })
}

/// Run what the loop owes behind an owner turn of the runtime at `beside`: a
/// main window the loop opens there is installed by the turn's tail, after
/// the installer returned.
fn turn_behind(beside: flui_foundation::PresentationAddress) {
    dispatch_platform_ui_runtime(
        PresentationDispatcher {
            owner_thread: std::thread::current().id(),
            address: beside,
        },
        RuntimeTask::TestCallback(Box::new(|_| {})),
    )
    .expect("the open window takes the turn");
}

fn a_link_outlives_an_installation_that_ends_as(end: End) {
    flui_testing::log_capture::disarm_interest_cache();
    let built = Built::default();
    let factory_built = Rc::clone(&built);
    let run = HeadlessRun::start_resident(
        Application::new()
            .declares(OpenDeclarations::new().url_schemes(&["myapp"]))
            .config(AppConfig::new().exit_policy(ExitPolicy::ExplicitQuit))
            .on_ready(|_, windows| {
                windows
                    .expect("the desktop runner hands on_ready the capability")
                    .open(NewWindow::new(), SizedBox::new(10.0, 10.0))
                    .expect("the runner admits the open")
                    .detach();
            }),
        move |_: &AppHandle| router(&factory_built),
    );
    turns(&run, 4);
    let beside = APP_RUNTIME
        .with(|slot| slot.borrow().installed_host.native().first_address())
        .expect("a window beside the main one is open");
    let calls = Rc::new(Cell::new(0));
    let real = replace_installer(ending(end, Rc::clone(&calls), &built));

    let (caught, log) = flui_testing::log_capture::capture(|| {
        flui_foundation::panic::catch(|| {
            run.open(link("myapp:///note/3"));
            turn_behind(beside);
        })
        .err()
        .and_then(|caught| {
            flui_foundation::panic::payload_text(caught.payload()).map(str::to_owned)
        })
    });
    // The panic is the application's, so the turn it broke hands it on.
    let expected = (end == End::InitializationPanicked).then(|| LISTENER.to_owned());
    assert_eq!(caught, expected, "{end:?}: {log}");
    let ((), later) = flui_testing::log_capture::capture(|| turns(&run, 12));
    assert_eq!(
        calls.get(),
        1,
        "{end:?}: the link caused one opening: {later}"
    );
    let count = |text: &str| log.count_containing(text) + later.count_containing(text);
    assert_eq!(
        count("opened URLs were refused"),
        1,
        "{end:?}: refused once: {log}{later}"
    );
    let reason = match end {
        End::Cancelled => "its window closed",
        End::RootNotAttached | End::NativeRefused | End::InitializationPanicked => {
            "its window could not be opened"
        }
    };
    assert_eq!(count(reason), 1, "{end:?}: {log}{later}");
    assert_eq!(run.open_windows().len(), 1, "{end:?}: its window closed");
    assert_eq!(waited_for(), 0, "{end:?}: the loop waits for no window");
    let runtimes = APP_RUNTIME.with(|slot| {
        slot.borrow()
            .installed_host
            .logical()
            .runtime_ids()
            .expect("no publication runs here")
    });
    assert_eq!(
        runtimes,
        [beside.ui_runtime_id],
        "{end:?}: its UI runtime is gone"
    );

    drop(replace_installer(real));
    built.borrow_mut().clear();
    run.open(link("myapp:///note/4"));
    turns(&run, 4);
    assert_eq!(
        run.open_windows().len(),
        2,
        "{end:?}: the next link opens the window"
    );
    assert!(
        built.borrow().contains(&Page::Note { id: 4 }),
        "{end:?}: on its page: {:?}",
        built.borrow()
    );
    drop(run);
}

#[test]
fn a_root_that_is_not_attached_refuses_the_link() {
    a_link_outlives_an_installation_that_ends_as(End::RootNotAttached);
}

#[test]
fn a_cancelled_installation_refuses_the_link() {
    a_link_outlives_an_installation_that_ends_as(End::Cancelled);
}

#[test]
fn a_native_window_mapped_already_refuses_the_link() {
    a_link_outlives_an_installation_that_ends_as(End::NativeRefused);
}

#[test]
fn an_initialization_that_panics_refuses_the_link() {
    a_link_outlives_an_installation_that_ends_as(End::InitializationPanicked);
}
