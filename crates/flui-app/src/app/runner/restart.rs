//! The desktop loop's development restart (ADR-0393 §4): the application
//! retires, its entry runs again with the hand-over open, and the
//! application it hands over is composed into the windows the loop kept.
//!
//! The loop's own parts ([`DesktopLoop`](super::main_window::DesktopLoop):
//! the development reload, the driver agent's disconnect, the terminal
//! failure; the owner platform, the raster host, the pools, the engine
//! services) are kept. What the loop built from
//! the application is its [`ApplicationScope`](crate::app::runtime::ApplicationScope),
//! dropped and built again.

use flui_foundation::panic::catch;
use std::rc::Rc;

use flui_foundation::panic::{FirstPanic, payload_text};
use flui_view::dev_reload::{CodeVersion, RestartFailure, UnappliedConfiguration};

use super::host::APP_RUNTIME;
use super::main_window::{KeptMain, compose};
use crate::app::LaunchError;
use crate::app::agent::LaterAccount;
use crate::app::application_control::contain;
use crate::app::hot_reload::CodeReload;
use crate::app::hot_reload::hand_over::EntryFailure;

/// How long a restart waits for the retired application's flush, its
/// windows' last placements and its services: the services' part of the
/// exit deadline, since what they write is the same.
const RETIRE_BOUND: std::time::Duration = super::owner_dispatch::SERVICE_SHUTDOWN_DEADLINE;

/// Why a restart composed no application.
enum Failure {
    Entry(EntryFailure),
    Launch(LaunchError),
    ComposePanicked,
}

/// What a restart composed, until the install of its main window settles.
pub(super) struct RestartComposition {
    unapplied_configuration: UnappliedConfiguration,
    /// The application the loop's agent answers for from then on, where the loop serves one.
    account: Option<LaterAccount>,
}

impl Failure {
    fn reason(&self) -> RestartFailure<'_> {
        match self {
            Self::Entry(EntryFailure::Panicked) => RestartFailure::EntryPanicked,
            Self::Entry(EntryFailure::NoApplication) => RestartFailure::NoApplication,
            Self::Entry(EntryFailure::Launch(error)) | Self::Launch(error) => {
                RestartFailure::Launch(error)
            }
            Self::ComposePanicked => RestartFailure::ComposePanicked,
        }
    }
}

/// Run the restart a poll or a raise found due, at the end of the owner's turn, and
/// report its outcome; in a loop where no UI runtime polls the hook, poll it
/// here first. Nothing when none is due, or while a UI runtime is
/// checked out (the turn is nested in one's code): the next turn runs it.
pub(super) fn restart_if_due() {
    let Some(reload) = APP_RUNTIME.with(|slot| {
        slot.borrow()
            .desktop_loop
            .as_ref()
            .map(|desktop| desktop.reload.reload())
    }) else {
        return;
    };
    if super::owner_dispatch::any_runtime_checked_out() {
        // The nested turn gives way; a restart already due asks for the
        // owner's next turn once, so it does not wait for an unrelated event
        // and a loop that pumps nested turns does not spin on it.
        if reload.restart_owed() {
            let wake = APP_RUNTIME.with(|slot| {
                let mut runtime = slot.borrow_mut();
                let desktop = runtime.desktop_loop.as_mut()?;
                if std::mem::replace(&mut desktop.restart_turn_asked, true) {
                    return None;
                }
                runtime.owner_turn_wake.clone()
            });
            if let Some(wake) = wake {
                let _ = wake();
            }
        }
        return;
    }
    // A window that closed may have been the one a reassemble's outcome waited for.
    reload.report_settled();
    reload.poll_without_ui_runtime();
    if !settle_restart(&reload) {
        return;
    }
    let Some(due) = reload.take_restart_due() else {
        return;
    };
    let version = due.version;
    APP_RUNTIME.with(|slot| {
        if let Some(desktop) = slot.borrow_mut().desktop_loop.as_mut() {
            desktop.restart_turn_asked = false;
        }
    });
    match due.raised {
        None => tracing::info!(
            layout = version.layout.get(),
            "hot reload: the new build changed the layout of kept values; restarting the \
             application"
        ),
        Some(raised) => tracing::info!(
            ?raised,
            "hot reload: an element's layout changed under its type; restarting the application"
        ),
    }
    match restart(&reload) {
        Ok(restart_composition) => {
            // A composition runs only on a started loop (`compose`), so the
            // loop is there to hold the outcome until it settles.
            APP_RUNTIME.with(|slot| {
                if let Some(desktop) = slot.borrow_mut().desktop_loop.as_mut() {
                    desktop.restarting = Some((due, restart_composition));
                }
            });
            settle_restart(&reload);
        }
        Err(failure) => {
            report_failure(&reload, version, &failure);
            request_exit_question();
        }
    }
}

/// Report the restart whose install into the kept window has settled: a
/// failed install fails it, and what it composed retires as after a failed
/// composition. Returns whether no restart still waits for its install, so
/// that the next one may run.
fn settle_restart(reload: &CodeReload) -> bool {
    let waiting = APP_RUNTIME.with(|slot| {
        slot.borrow()
            .desktop_loop
            .as_ref()
            .is_some_and(|desktop| desktop.restarting.is_some())
    });
    if !waiting {
        return true;
    }
    let Some(outcome) = super::main_window::take_kept_install_outcome() else {
        return false;
    };
    let Some((due, restart_composition)) = APP_RUNTIME.with(|slot| {
        slot.borrow_mut()
            .desktop_loop
            .as_mut()
            .and_then(|desktop| desktop.restarting.take())
    }) else {
        return true;
    };
    match outcome {
        Ok(()) => {
            // Before the report: a client that hears of the restart reads the later application.
            if let Some(account) = restart_composition.account {
                account.take_over();
            }
            reload.restarted(due, restart_composition.unapplied_configuration);
        }
        Err(error) => {
            // The install closed the window it was given: no window is kept,
            // and the next restart opens one anew.
            keep(retire_application());
            report_failure(
                reload,
                due.version,
                &Failure::Launch(LaunchError::initial_window(error)),
            );
        }
    }
    request_exit_question();
    true
}

fn report_failure(reload: &CodeReload, version: CodeVersion, failure: &Failure) {
    let reason = failure.reason();
    tracing::warn!(?reason, "hot reload: the restart composed no application");
    reload.restart_failed(version, reason);
}

/// §4 step 4: the platform asks the exit question again, which the new
/// application's policy answers.
fn request_exit_question() {
    super::host::with_owner_platform(flui_native::OwnerPlatform::request_exit_policy_reevaluation);
}

/// Retire the running application, run the entry and compose what it hands
/// over (§4 steps 1 to 3), and say what of it the loop did not apply. A
/// failure after step 1 leaves the loop with its
/// kept windows and no application.
fn restart(reload: &CodeReload) -> Result<RestartComposition, Failure> {
    // The loop holds the kept window from here: whatever fails after this,
    // it stays open for the next restart.
    keep(retire_application());
    let mut handed = reload.run_entry().map_err(Failure::Entry)?;
    if let Err(error) = super::check_window_options(&handed.config) {
        contain(|| drop(handed));
        return Err(Failure::Launch(error));
    }
    let unapplied_configuration =
        UnappliedConfiguration::default().executors(handed.config.executors.is_some());
    if unapplied_configuration.executors {
        tracing::warn!(
            "hot reload: the later application configures its executors; the loop keeps the \
             pools it started with until the process restarts"
        );
    }
    // What the operating system opens is declared to it as the run starts,
    // so the declarations stay the loop's until a process restart; the
    // later application's callback is where opened files go from now on.
    let mut opening = std::mem::take(&mut handed.opening);
    let displaced = super::host::current_open_routing()
        .and_then(|routing| routing.replace_open_files(opening.on_open_files.take()));
    contain(|| drop((displaced, opening)));
    // Read before the composition takes the configuration apart.
    let account = APP_RUNTIME
        .with(|slot| {
            let runtime = slot.borrow();
            runtime.desktop_loop.as_ref()?.served.clone()
        })
        .map(|served| served.later(&handed.config));
    let capabilities = std::mem::take(&mut handed.capabilities);
    let composed = catch(|| {
        // A plugin's `register` is user code: it runs with no borrow held.
        let slots = APP_RUNTIME.with(|slot| slot.borrow().capability_slots());
        let registry = capabilities
            .into_registry(&slots)
            .map_err(LaunchError::CapabilityConflict)?;
        compose(handed, registry)
    });
    let failure = match composed {
        Ok(Ok(())) => {
            // With no window kept (an earlier restart failed installing
            // into it), the main window opens as at a start.
            super::main_window::open_main_window_after_restart();
            return Ok(RestartComposition {
                unapplied_configuration,
                account,
            });
        }
        Ok(Err(error)) => Failure::Launch(error),
        Err(payload) => {
            tracing::error!(
                panic = payload.text().unwrap_or("a panic without a message"),
                "the later application's composition panicked"
            );
            drop(payload);
            Failure::ComposePanicked
        }
    };
    // What the composition built retires as the earlier application did; the
    // window it was given stays.
    keep(retire_application());
    Err(failure)
}

/// §4 step 1: the running application retires. Its main window's controller
/// and ingress go first, so no request of an earlier `AppHandle` is served,
/// then every UI runtime unmounts (each `State` disposed by the code that
/// made it) and every window it opened closes, with no close request asked;
/// then its flush, placements and services end and the scope drops in
/// reverse build order, and the font collection it registered on gives way
/// to a fresh one. The first panic is logged and discarded.
///
/// Returns the main window, kept open for the next application: the
/// controller's, or the one an earlier failed restart kept.
fn retire_application() -> Option<KeptMain> {
    let mut first = FirstPanic::new();
    let (controller, ingress, kept) = APP_RUNTIME.with(|slot| {
        let mut runtime = slot.borrow_mut();
        let kept = runtime
            .desktop_loop
            .as_mut()
            .and_then(|desktop| desktop.kept.take());
        (
            runtime.application.main_controller.take(),
            runtime.application.main_ingress.take(),
            kept,
        )
    });
    if let Some(ingress) = ingress {
        ingress.close();
    }
    let mut controller = controller;
    let open = controller.as_mut().and_then(|controller| {
        first
            .contain(|| controller.retire_keeping_window())
            .flatten()
    });
    first.contain(|| drop(controller));
    let kept = match open {
        Some(open) => {
            let window = Rc::clone(&open.window);
            first.contain(|| drop(open));
            let routes = APP_RUNTIME.with(|slot| slot.borrow().window_routes(window.id()));
            routes.map(|routes| KeptMain { window, routes })
        }
        None => kept,
    };
    let kept_id = kept.as_ref().map(|kept| kept.window.id());
    let opened: Vec<_> = APP_RUNTIME
        .with(|slot| slot.borrow().open_windows())
        .into_iter()
        .filter(|window| Some(window.id()) != kept_id)
        .collect();
    super::owner_dispatch::retire_installed_host(&mut first);
    // An open the earlier application asked for that has not finished, its
    // disposes' included, would install its root into the later one: it is
    // cancelled, its reply answered `Cancelled` and its reservation settled,
    // as at an exit.
    first.contain(super::secondary_window::cancel_pending_secondary_windows);
    // Closed once their presentations are gone, so no close request reaches
    // a handler of the earlier application.
    for window in opened {
        first.contain(|| {
            super::discard_window(window.as_ref(), "a window of a retired application");
        });
        first.contain(|| drop(window));
    }
    super::owner_dispatch::end_application_work(
        &mut first,
        // wall clock: bounds the wait for the retired application's threads.
        std::time::Instant::now() + RETIRE_BOUND,
        &mut |_| {},
    );
    let scope = APP_RUNTIME.with(|slot| std::mem::take(&mut slot.borrow_mut().application));
    first.contain(|| drop(scope));
    // The collection is add-only, so the later application gets a fresh one:
    // the faces it resolves are the bundled ones, the host's and its own. The
    // rebuild skips a host file that panics when read, as the feed does; one
    // that panics anyway is contained and the earlier collection stays.
    let renewed = first
        .contain(|| APP_RUNTIME.with(|slot| slot.borrow().renew_font_collection()))
        .flatten();
    if let Some(took) = renewed {
        tracing::debug!(
            took_ms = took.as_secs_f64() * 1000.0,
            "rebuilt the font collection for the later application"
        );
    }
    // Its callback for opened files goes with it: a file opened before the
    // later application is composed is logged, as with no callback.
    let open_files =
        super::host::current_open_routing().and_then(|routing| routing.replace_open_files(None));
    first.contain(|| drop(open_files));
    if let Some(payload) = first.into_payload() {
        tracing::error!(
            panic = payload_text(payload.as_ref()).unwrap_or("a panic without a message"),
            "the earlier application panicked while it retired; the restart goes on"
        );
        flui_foundation::panic::discard_payload(payload);
    }
    kept
}

/// Hold `kept` on the loop until a later restart composes an application
/// into it.
fn keep(kept: Option<KeptMain>) {
    let displaced = APP_RUNTIME.with(|slot| {
        let mut runtime = slot.borrow_mut();
        let desktop = runtime.desktop_loop.as_mut()?;
        std::mem::replace(&mut desktop.kept, kept)
    });
    contain(|| drop(displaced));
}
