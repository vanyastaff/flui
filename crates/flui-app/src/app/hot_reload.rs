//! The host half of the development-reload seam (ADR-0311).
//!
//! `flui-app` names no reload tool. An application that wants hot reload
//! installs a [`DevReloadHook`] or a
//! [`DevSceneHook`](flui_view::dev_reload::DevSceneHook) on its configuration
//! ([`AppConfig::dev_reload`], `AppConfig::dev_scene`); this module is the
//! only code that calls them, and every runner goes through the
//! crate-private wrappers below:
//!
//! - `CodeReload` (desktop and iOS): attaches the reload hook once per loop,
//!   polls it at each UI runtime's frame boundary and keeps the loop's record of
//!   versions (`record`, ADR-0393 §3), which reassembles each UI runtime once
//!   per version, and reports each outcome to the hook's `applied` and to the
//!   loop's development agents (ADR-0393 §5);
//! - `ScenePlugin` (`scene`; every native runner: desktop, iOS and Android):
//!   lets the scene hook own a presentation's frame (ADR-0391). Every native
//!   runner asks it the same way, at the start of each presentation's frame,
//!   and runs `PluginFrame::finish` in place of the widget frame when the
//!   plugin drew.
//!
//! With no hook installed every wrapper is inert: attaching starts nothing,
//! polling never reloads, and no scene plugin claims a frame. The Android
//! runner drives no reload hook and the web runner neither, which
//! `log_undriven_hooks` says as they start.
//!
//! # Failure containment
//!
//! The hook is user code. Each call runs with the hook lent out of its slot
//! and nothing borrowed, so a hook that re-enters the host (a `wake` whose
//! redraw pumps a frame synchronously) finds the slot empty and the nested
//! call is a no-op instead of a deadlock. A call that panics is logged, and
//! the hook is dropped, inside its own containment because its `Drop` may
//! panic too, and never called again; the frame that caught the panic
//! continues, and the UI runtime is untouched.

#[cfg(not(target_arch = "wasm32"))]
use flui_foundation::panic::catch;
#[cfg(all(not(target_os = "android"), not(target_arch = "wasm32")))]
use std::{rc::Rc, sync::Arc};

#[cfg(all(not(target_os = "android"), not(target_arch = "wasm32")))]
use flui_foundation::UiRuntimeId;
#[cfg(all(not(target_os = "android"), not(target_arch = "wasm32")))]
use flui_view::dev_reload::DevReloadHook;
#[cfg(all(not(target_os = "android"), not(target_arch = "wasm32")))]
use flui_view::dev_reload::ReloadWake;
#[cfg(all(
    not(target_os = "android"),
    not(target_os = "ios"),
    not(target_arch = "wasm32")
))]
use flui_view::dev_reload::UnappliedConfiguration;
#[cfg(all(not(target_os = "android"), not(target_arch = "wasm32")))]
use flui_view::dev_reload::{CodeVersion, ReloadOutcome, RestartFailure};

#[cfg(all(not(target_os = "android"), not(target_arch = "wasm32")))]
use crate::app::AppConfig;
#[cfg(all(not(target_os = "android"), not(target_arch = "wasm32")))]
use crate::app::ui_runtime::UiRuntime;
#[cfg(all(not(target_os = "android"), not(target_arch = "wasm32")))]
use flui_foundation::panic::FirstPanic;

#[cfg(all(
    not(target_os = "android"),
    not(target_os = "ios"),
    not(target_arch = "wasm32")
))]
pub(crate) mod hand_over;
#[cfg(not(target_arch = "wasm32"))]
mod hook_slot;
#[cfg(all(
    any(flui_dev_reload, feature = "testing"),
    any(target_os = "linux", target_os = "macos", windows)
))]
pub(crate) mod launcher;
// Only the desktop and iOS runners poll the hook.
#[cfg(all(not(target_os = "android"), not(target_arch = "wasm32")))]
mod record;
mod reload_hook;
mod scene;
#[cfg(all(
    not(target_os = "android"),
    not(target_os = "ios"),
    not(target_arch = "wasm32")
))]
pub(crate) use hand_over::EntrySlot;

#[cfg(all(not(target_os = "android"), not(target_arch = "wasm32")))]
use record::Due;
pub(crate) use reload_hook::DevReloadFactory;
#[cfg(all(not(target_os = "android"), not(target_arch = "wasm32")))]
use reload_hook::LoopHook;
pub(crate) use scene::DevSceneFactory;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use scene::ScenePlugin;
#[cfg(target_os = "android")]
pub(crate) use scene::warn_of_an_unloaded_plugin;

/// Say once, as the loop starts, which hooks `config` installs that this host never calls
/// (ADR-0311 §4), nor their factories.
#[cfg(any(target_os = "android", target_arch = "wasm32"))]
pub(crate) fn log_undriven_hooks(config: &crate::app::AppConfig) {
    if config.dev_reload.is_some() {
        tracing::warn!(
            "a DevReloadHook is installed, and this host does not drive it: nothing reloads here"
        );
    }
    #[cfg(target_arch = "wasm32")]
    if config.dev_scene.is_some() {
        tracing::warn!(
            "a DevSceneHook is installed, and this host does not drive it: the widget tree draws"
        );
    }
}

/// A restart the loop owes (ADR-0393 §4): its target, and why a reassemble raised to it
/// (ADR-0394 §2). One value, taken whole, so a reason never outlives the restart it belongs to.
#[cfg(all(not(target_os = "android"), not(target_arch = "wasm32")))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct DueRestart {
    /// The version the restart composes the application from.
    pub(crate) version: flui_view::dev_reload::CodeVersion,
    /// Why a reassemble raised to it; `None` when only a version of another layout made it due.
    pub(crate) raised: Option<flui_view::dev_reload::RaiseReason>,
}

/// What lending the hook for one call produced.
#[cfg(not(target_arch = "wasm32"))]
enum HookCallOutcome<R> {
    /// No hook: none was installed, a call already has it, or it panicked
    /// earlier.
    Absent,
    /// The call returned.
    Returned(R),
    /// The call panicked; the hook is gone.
    Panicked,
}

/// Log a hook's panic and drop the hook without letting its `Drop` unwind
/// into the frame.
#[cfg(not(target_arch = "wasm32"))]
fn disable<H: ?Sized>(what: &'static str, hook: Box<H>) {
    contain(|| {
        tracing::error!(
            call = what,
            "a development hook panicked; it is dropped and not called again in this run"
        );
    });
    contain(|| drop(hook));
}

/// Run `body`, swallowing a panic and discarding its payload under
/// containment (ADR-0281 §2). (`application_control::contain` does the same,
/// but is not compiled for Android.)
#[cfg(not(target_arch = "wasm32"))]
fn contain(body: impl FnOnce()) {
    drop(catch(body));
}

/// The desktop and iOS driver: the hooks a loop started with, if any; `Default`
/// drives none.
#[cfg(all(not(target_os = "android"), not(target_arch = "wasm32")))]
#[derive(Clone, Default)]
pub(crate) struct CodeReload {
    reload: Option<Rc<LoopHook>>,
    scene: ScenePlugin,
}

#[cfg(all(not(target_os = "android"), not(target_arch = "wasm32")))]
impl CodeReload {
    pub(crate) fn from_config(config: &AppConfig) -> Self {
        Self {
            reload: config
                .dev_reload
                .as_ref()
                .map(|factory| Rc::new(LoopHook::build(factory))),
            scene: ScenePlugin::build(config),
        }
    }

    /// The loop's scene hook, which the runner's frame
    /// driver asks at the start of each presentation's frame.
    pub(crate) fn scene_plugin(&self) -> ScenePlugin {
        self.scene.clone()
    }

    /// Attach the hook for this loop, handing it `wake` to request a frame
    /// with. The returned guard detaches it when dropped, so it must outlive
    /// the event loop.
    ///
    /// Called once, as the loop starts. `None` when no hook is installed, or its factory or its
    /// `attach` panicked.
    pub(crate) fn attach(&self, wake: Arc<dyn Fn() + Send + Sync>) -> Option<HookAttachment> {
        let reload = self.reload.as_ref()?;
        let wake = ReloadWake::new(move || wake());
        match reload.lend("attach", |hook| hook.attach(wake)) {
            HookCallOutcome::Returned(()) => Some(HookAttachment {
                reload: Rc::clone(reload),
            }),
            HookCallOutcome::Absent | HookCallOutcome::Panicked => None,
        }
    }

    /// Record a UI runtime the runner has just mounted as running the code
    /// loaded now, so it reassembles to every later version, including one
    /// another UI runtime's boundary polls before this UI runtime's first
    /// frame. The runner calls this right after the root attaches and keeps
    /// the handle as long as the UI runtime: dropping it removes the UI
    /// runtime from the record.
    pub(crate) fn register_ui_runtime(&self, ui_runtime: &UiRuntime) -> RuntimeReload {
        let runtime = ui_runtime.id();
        if let Some(reload) = &self.reload {
            reload.state.borrow_mut().record.mounted(runtime);
        }
        RuntimeReload {
            reload: self.clone(),
            runtime,
        }
    }
}

/// Whether this target's runner restarts the application in the process
/// (ADR-0393 §4): the desktop runner does; the iOS runner does not yet, and
/// reports each restart as failed.
#[cfg(all(not(target_os = "android"), not(target_arch = "wasm32")))]
const RESTARTS_IN_PROCESS: bool = cfg!(not(target_os = "ios"));

/// The desktop loop's side of a restart (ADR-0393 §4): it takes the restart a
/// poll found due, runs the entry through the hand-over and reports the
/// outcome here, which writes the record.
#[cfg(all(
    not(target_os = "android"),
    not(target_os = "ios"),
    not(target_arch = "wasm32")
))]
impl CodeReload {
    /// Poll the hook in an owner turn of a loop where no UI runtime polls it
    /// at a frame boundary (ADR-0393 §3): no window draws, or the restart
    /// that retired them composed nothing. A version of another layout is a
    /// restart due now; one of the composed layout is recorded for the UI
    /// runtimes built later.
    pub(crate) fn poll_without_ui_runtime(&self) {
        let Some(reload) = &self.reload else {
            return;
        };
        if reload.state.borrow().record.holds_any() {
            return;
        }
        let polled = reload.lend("poll", DevReloadHook::poll);
        if let HookCallOutcome::Returned(event) = polled {
            let mut slot = reload.state.borrow_mut();
            if let Some(version) = slot.record.report(event) {
                slot.restart_to(version);
            }
        }
    }

    /// The restart a poll or a raise found due, taken; `None` when none is. A raised restart
    /// runs to the newest version loaded, so a version reported after the raise replaces its
    /// target and keeps its reason.
    pub(crate) fn take_restart_due(&self) -> Option<DueRestart> {
        let mut slot = self.reload.as_ref()?.state.borrow_mut();
        let mut due = slot.restart_due.take()?;
        if due.raised.is_some() {
            due.version = slot.record.loaded().unwrap_or(due.version);
        }
        Some(due)
    }

    /// Whether a poll or a raise found a restart due that has not run yet.
    pub(crate) fn restart_owed(&self) -> bool {
        self.reload
            .as_ref()
            .is_some_and(|reload| reload.state.borrow().restart_due.is_some())
    }

    /// Run the entry of the code now loaded, with the hand-over open (§4
    /// step 2). The entry's panic is the application's: it fails this restart
    /// and the hook stays attached.
    ///
    /// # Errors
    ///
    /// What [`hand_over::run_entry`] refuses; a hook that is gone, or lent to
    /// a call this one runs inside, hands nothing over.
    pub(crate) fn run_entry(&self) -> Result<hand_over::HandedRun, hand_over::EntryFailure> {
        let Some(reload) = &self.reload else {
            return Err(hand_over::EntryFailure::NoApplication);
        };
        match reload.lend("run_entry", |hook| {
            hand_over::run_entry(|| hook.run_entry())
        }) {
            HookCallOutcome::Returned(handed) => handed,
            HookCallOutcome::Absent | HookCallOutcome::Panicked => {
                Err(hand_over::EntryFailure::NoApplication)
            }
        }
    }

    /// The restart `due` composed the application (§4 step 4): later versions
    /// of its layout reassemble, and `unapplied_configuration` and its raise are reported.
    pub(crate) fn restarted(
        &self,
        due: DueRestart,
        unapplied_configuration: UnappliedConfiguration,
    ) {
        let Some(reload) = &self.reload else {
            return;
        };
        reload
            .state
            .borrow_mut()
            .record
            .composed_from(due.version.layout);
        // The restart built every UI runtime anew: what the reassembles before it gathered is
        // settled, and reported before it.
        reload.report_settled();
        reload.report(&ReloadOutcome::restarted(
            due.version,
            unapplied_configuration,
            due.raised,
        ));
    }

    /// The restart to `version` composed nothing, for `reason`: no version
    /// reassembles until a later restart composes an application.
    pub(crate) fn restart_failed(&self, version: CodeVersion, reason: RestartFailure<'_>) {
        let Some(reload) = &self.reload else {
            return;
        };
        reload.state.borrow_mut().record.restart_failed();
        reload.report_settled();
        reload.report(&ReloadOutcome::restart_failed(version, reason));
    }

    /// Report the outcomes a retired UI runtime settled (ADR-0394 §4): the owner turn after a
    /// window closed reports what the windows left open gathered, though none of them draws.
    pub(crate) fn report_settled(&self) {
        if let Some(reload) = &self.reload {
            reload.report_settled();
        }
    }
}

/// One UI runtime's place in the loop's record (ADR-0393 §3), which its frame
/// driver holds as long as the UI runtime. Dropping it removes the UI runtime
/// from the record.
#[cfg(all(not(target_os = "android"), not(target_arch = "wasm32")))]
#[must_use = "dropping the handle removes the UI runtime from the record"]
pub(crate) struct RuntimeReload {
    reload: CodeReload,
    runtime: UiRuntimeId,
}

#[cfg(all(not(target_os = "android"), not(target_arch = "wasm32")))]
impl RuntimeReload {
    /// The loop's scene hook.
    pub(crate) fn scene_plugin(&self) -> ScenePlugin {
        self.reload.scene_plugin()
    }

    /// Poll the hook at the UI runtime's frame boundary, then do what the
    /// record says the UI runtime owes and report it to the hook.
    ///
    /// A version of the layout the application was composed from reaches
    /// every UI runtime once: each reassembles to the latest such version when
    /// its own boundary finds it on an older one. A version of another layout
    /// needs a restart (ADR-0393 §4): on the desktop the loop runs it in the
    /// owner turn after this frame (`CodeReload::take_restart_due`), which
    /// the hook's wake asks for; no UI runtime reassembles to it. A host that
    /// cannot restart reports [`RestartFailure::NoApplication`], and no later
    /// version reassembles. A reassemble whose adopt is refused raises to a
    /// restart the same way (ADR-0394 §2, [`Self::raise`]).
    pub(crate) fn poll_and_apply(&self, ui_runtime: &UiRuntime) {
        let Some(reload) = &self.reload.reload else {
            return;
        };
        let id = self.runtime;
        debug_assert_eq!(
            ui_runtime.id(),
            id,
            "BUG: a handle polled for another UI runtime"
        );
        let polled = reload.lend("poll", DevReloadHook::poll);
        let (restart, due, wake) = {
            let mut slot = reload.state.borrow_mut();
            let restart = match polled {
                HookCallOutcome::Returned(event) => slot.record.report(event),
                HookCallOutcome::Absent | HookCallOutcome::Panicked => None,
            };
            let restart_owed = RESTARTS_IN_PROCESS && restart.is_some();
            let restart = restart.and_then(|version| {
                if RESTARTS_IN_PROCESS {
                    slot.restart_to(version);
                    None
                } else {
                    slot.record.restart_failed();
                    Some(version)
                }
            });
            let wake = restart_owed.then(|| slot.turn.clone()).flatten();
            (restart, slot.record.due(id), wake)
        };
        // The turn after this frame runs the restart; asked with nothing borrowed.
        if let Some(wake) = wake {
            wake();
        }
        if let Some(version) = restart {
            tracing::warn!(
                layout = version.layout.get(),
                "hot reload: the new build changed the layout of kept values, and this host \
                 cannot restart the application; restart it to run the new code"
            );
            reload.report(&ReloadOutcome::restart_failed(
                version,
                RestartFailure::NoApplication,
            ));
        }
        if let Due::Reassemble(version) = due {
            // An outcome a deferred frame still owes is the earlier version's: recorded first, and
            // settled only once this reassemble is recorded too, since the record already has this
            // UI runtime on the new version and would not wait for it.
            self.record_owed(ui_runtime);
            tracing::info!(
                revision = version.revision.get(),
                "hot reload: reassembling"
            );
            // The code of the image of this version, which the hook lends as a handle of its
            // own, so no user code runs while the hook is lent (ADR-0394 §2); a version the hook
            // lends no image for keeps none.
            let image = match reload.lend("image_code", |hook| hook.image_code(version)) {
                HookCallOutcome::Returned(Some(image)) => {
                    flui_view::dev_reload::ReassembleImage::Lent(image)
                }
                HookCallOutcome::Returned(None)
                | HookCallOutcome::Absent
                | HookCallOutcome::Panicked => flui_view::dev_reload::ReassembleImage::Without,
            };
            // A presentation whose reassemble panicked leaves the others reassembled: the
            // reassemble is recorded below as any other, the raise and the report (user code)
            // run under the same hold, and the first panic of them all is raised last.
            let mut first = FirstPanic::new();
            let reassembled = ui_runtime.perform_reassemble_entered(image, &mut first);
            // With no presentation mounted no frame comes: its outcome is reported at once.
            let framed = reassembled.is_some();
            let adoptions = reassembled.unwrap_or_default();
            // The loop answers this reassemble's adoptions here, so the owners' copy of them is
            // not answered again at the next boundary.
            let _ = ui_runtime.take_adoptions_entered();
            // Its frame adopts by the parent's view what the pass left behind: the outcome names
            // what is still behind when that frame ends (`report_owed`), and waits for every UI
            // runtime that reassembles to the version (ADR-0394 §4). Owed before the raise, whose
            // wake is user code.
            reload.state.borrow_mut().record.reassembled(id, version);
            first.contain(|| reload.report_settled());
            if let Some(view) = adoptions.refused() {
                first.contain(|| Self::raise(reload, Some(version), view));
            }
            if !framed {
                first.contain(|| self.report_owed(ui_runtime));
            }
            first.resume();
        } else {
            // A version this poll loaded leaves the reassembles to an earlier one settled, which
            // a UI runtime that will not reassemble to it waited for.
            reload.report_settled();
            // An element an update or a mount found behind since and could not adopt raises as
            // one the reassemble refused does; the view types still behind are the next
            // reassemble's to name, which adopts the whole tree again (ADR-0394 §2).
            if let Some(view) = ui_runtime.take_adoptions_entered().refused() {
                Self::raise(reload, None, view);
            }
        }
    }

    /// Report the outcome of the reassemble this UI runtime ran: it names the view types whose
    /// elements are still behind (ADR-0394 §2). The runner calls it after each turn whose gate did
    /// not defer the widget frame, a turn that panicked included: after a drawn frame that is what
    /// the frame left; where no widget frame comes (frames off, a scene plugin's frame) it is what
    /// the pass left. A later reassemble reports one still owed before its own pass, with what is
    /// behind then. It is taken before the walk, which asks the loader's image: one that panics
    /// there would panic on every turn after, and an outcome the app never reports is one
    /// `flui run` answers by replacing the process.
    pub(crate) fn report_owed(&self, ui_runtime: &UiRuntime) {
        if self.record_owed(ui_runtime)
            && let Some(reload) = &self.reload.reload
        {
            reload.report_settled();
        }
    }

    /// The outcome this UI runtime owes, recorded: what its tree leaves behind now, added to the
    /// version's (ADR-0394 §4). Answers whether one was owed; reports nothing.
    fn record_owed(&self, ui_runtime: &UiRuntime) -> bool {
        let Some(reload) = &self.reload.reload else {
            return false;
        };
        let Some(version) = reload.state.borrow_mut().record.walk_owed(self.runtime) else {
            return false;
        };
        let behind = ui_runtime.behind_entered();
        if !behind.behind().is_empty() {
            tracing::info!(
                behind = ?behind.behind(),
                "hot reload: these view types keep running the code of an earlier build"
            );
        }
        reload
            .state
            .borrow_mut()
            .record
            .reported(self.runtime, version, behind.behind());
        true
    }

    /// A reassemble refused the adopt of an element of `view` (ADR-0394 §2): the UI runtime
    /// keeps the revision it reassembled to, and the loop owes a raise to a restart, which runs
    /// in the owner turn after this frame as one for a changed layout does. A host that cannot
    /// restart says so; the refused element runs the code that matches its memory until the
    /// application is restarted.
    fn raise(reload: &LoopHook, version: Option<CodeVersion>, view: &'static str) {
        if !RESTARTS_IN_PROCESS {
            tracing::warn!(
                view,
                "hot reload: an element's layout changed under its type, and this host cannot \
                 restart the application; restart it to run the new code there"
            );
            return;
        }
        let wake = {
            let mut slot = reload.state.borrow_mut();
            // A restart already due keeps its target, and its reason when it has one.
            let Some(target) = slot
                .restart_due
                .map(|due| due.version)
                .or(version)
                .or(slot.record.loaded())
            else {
                return;
            };
            let raised = slot
                .restart_due
                .and_then(|due| due.raised)
                .unwrap_or(flui_view::dev_reload::RaiseReason::element_refused(view));
            slot.restart_due = Some(DueRestart {
                version: target,
                raised: Some(raised),
            });
            slot.turn.clone()
        };
        tracing::info!(
            view,
            "hot reload: an element's layout changed under its type; the application restarts"
        );
        // The turn after this frame runs the restart; asked with nothing borrowed.
        if let Some(wake) = wake {
            wake();
        }
    }
}

#[cfg(all(not(target_os = "android"), not(target_arch = "wasm32")))]
impl Drop for RuntimeReload {
    fn drop(&mut self) {
        if let Some(reload) = &self.reload.reload {
            reload.state.borrow_mut().record.retired(self.runtime);
        }
    }
}

/// Detaches the loop's hook when dropped. Must outlive the event loop.
#[cfg(all(not(target_os = "android"), not(target_arch = "wasm32")))]
pub(crate) struct HookAttachment {
    reload: Rc<LoopHook>,
}

#[cfg(all(not(target_os = "android"), not(target_arch = "wasm32")))]
impl Drop for HookAttachment {
    fn drop(&mut self) {
        self.reload.end();
    }
}

/// The development reload a desktop loop attached when it started.
///
/// The loop holds it, not the application scope: the hook is the tool's that
/// loads new code, so a restart (ADR-0393 §4) keeps it attached, and the
/// later application's own `AppConfig::dev_reload` is not installed. The scene
/// hook is the loop's in the same way (`AppConfig::dev_scene`). Dropped
/// at the loop's exit, which detaches the hook.
#[cfg(all(
    not(target_os = "android"),
    not(target_os = "ios"),
    not(target_arch = "wasm32")
))]
pub(crate) struct LoopReload {
    reload: CodeReload,
    /// Detaches the hook when dropped; `None` when none attached.
    #[cfg_attr(not(test), expect(dead_code, reason = "held for its `Drop`"))]
    attached: Option<HookAttachment>,
}

#[cfg(all(
    not(target_os = "android"),
    not(target_os = "ios"),
    not(target_arch = "wasm32")
))]
impl LoopReload {
    /// Attach the hook `config` installs, if any, handing it `wake`, which
    /// asks for a frame; `turn` asks for an owner turn, in which a restart a
    /// frame found due runs.
    pub(crate) fn attach(
        config: &AppConfig,
        wake: Arc<dyn Fn() + Send + Sync>,
        turn: Arc<dyn Fn() + Send + Sync>,
    ) -> Self {
        let reload = CodeReload::from_config(config);
        let attached = reload.attach(wake);
        if attached.is_some()
            && let Some(hook) = &reload.reload
        {
            hook.state.borrow_mut().turn = Some(turn);
        }
        Self { reload, attached }
    }

    /// The driver each UI runtime this loop installs registers with.
    pub(crate) fn reload(&self) -> CodeReload {
        self.reload.clone()
    }

    /// Whether a hook is attached to this loop.
    #[cfg(test)]
    pub(crate) fn is_attached(&self) -> bool {
        self.attached.is_some()
    }
}

#[cfg(all(test, not(target_os = "android"), not(target_arch = "wasm32")))]
mod tests;
