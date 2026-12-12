//! The host half of the development-reload seam (ADR-0311 §1).
//!
//! `flui-app` names no reload tool. An application that wants hot reload
//! installs a [`DevReloadHook`] on its configuration
//! ([`AppConfig::dev_reload`]); this module is the only code that calls
//! it, and every runner goes through the crate-private wrappers below:
//!
//! - `CodeReload` (desktop and iOS): attaches the hook once per loop,
//!   polls it at each UI runtime's frame boundary and keeps the loop's record of
//!   versions (`record`, ADR-0393 §3), which reassembles each UI runtime once
//!   per version, and reports each outcome to the hook's `applied` and to the
//!   loop's development agents (ADR-0393 §5);
//! - `ScenePlugin` (every native runner: desktop, iOS and Android): lets the
//!   hook's scene plugin own a presentation's frame (ADR-0391). Every native
//!   runner asks it the same way, at the start of each presentation's frame,
//!   and runs `PluginFrame::finish` in place of the widget frame when the
//!   plugin drew. The Android runner never attaches or polls.
//!
//! With no hook installed every wrapper is inert: attaching starts nothing,
//! polling never reloads, and no scene plugin claims a frame. The web runner
//! drives no hook.
//!
//! # Failure containment
//!
//! The hook is user code. Each call runs with the hook lent out of its slot
//! and no lock held, so a hook that re-enters the host (a `wake` whose
//! redraw pumps a frame synchronously) finds the slot empty and the nested
//! call is a no-op instead of a deadlock. A call that panics is logged, and
//! the hook is dropped — inside its own containment, because its `Drop` may
//! panic too — and never called again; the frame that caught the panic
//! continues, and the UI runtime is untouched.

#[cfg(not(target_arch = "wasm32"))]
use flui_foundation::panic::catch;
use std::{fmt, sync::Arc};

#[cfg(all(not(target_os = "android"), not(target_arch = "wasm32")))]
use flui_foundation::UiRuntimeId;
use flui_foundation::sync::CrossThreadMutex;
use flui_view::dev_reload::DevReloadHook;
#[cfg(all(not(target_os = "android"), not(target_arch = "wasm32")))]
use flui_view::dev_reload::ReloadWake;
#[cfg(all(
    not(target_os = "android"),
    not(target_os = "ios"),
    not(target_arch = "wasm32")
))]
use flui_view::dev_reload::Unapplied;
#[cfg(all(not(target_os = "android"), not(target_arch = "wasm32")))]
use flui_view::dev_reload::{CodeVersion, ReloadOutcome, RestartFailure};

#[cfg(not(target_arch = "wasm32"))]
use crate::app::AppConfig;
#[cfg(not(target_arch = "wasm32"))]
use crate::app::runner::raster_host::RasterSlot;
#[cfg(not(target_arch = "wasm32"))]
use crate::app::ui_runtime::UiRuntime;
#[cfg(not(target_arch = "wasm32"))]
use flui_foundation::panic::FirstPanic;

#[cfg(all(
    not(target_os = "android"),
    not(target_os = "ios"),
    not(target_arch = "wasm32")
))]
pub(crate) mod hand_over;
#[cfg(all(
    any(flui_dev_reload, feature = "testing"),
    any(target_os = "linux", target_os = "macos", windows)
))]
pub(crate) mod launcher;
// Only the desktop and iOS runners poll the hook, so the record is read
// nowhere else.
#[cfg_attr(
    any(target_arch = "wasm32", target_os = "android"),
    expect(
        dead_code,
        reason = "only the desktop and iOS runners poll the hook for ui_runtimes"
    )
)]
mod record;
#[cfg(all(
    not(target_os = "android"),
    not(target_os = "ios"),
    not(target_arch = "wasm32")
))]
pub(crate) use hand_over::EntrySlot;

#[cfg(all(not(target_os = "android"), not(target_arch = "wasm32")))]
use record::Due;
use record::Record;

/// A development reload driver installed on an [`AppConfig`].
///
/// Built by [`AppConfig::dev_reload`]. `Clone` shares the one hook and
/// its bookkeeping, so every window opened with clones of the same
/// configuration is driven by the same hook: attached once per loop, polled
/// at each UI runtime's frame boundary, and each version applied once to every
/// UI runtime through the one record of versions they share.
#[derive(Clone)]
pub struct DevReload(Arc<CrossThreadMutex<Slot>>);

// The web runner drives no hook, and the Android runner only asks it for
// scene frames, so neither reads the ui_runtime bookkeeping.
#[cfg_attr(
    any(target_arch = "wasm32", target_os = "android"),
    expect(
        dead_code,
        reason = "only the desktop and iOS runners poll the hook for ui_runtimes"
    )
)]
struct Slot {
    /// `None` while a call has the hook lent out, and for good once it
    /// panicked.
    hook: Option<Box<dyn DevReloadHook>>,
    /// Between a successful `attach` and its `detach`.
    attached: bool,
    /// A `detach` arrived while the hook was lent; the lender runs it when
    /// the call returns.
    detach_owed: bool,
    /// The loop's versions and what each UI runtime runs. Cleared when the
    /// loop ends.
    record: Record,
    /// Whether the log said once that a host whose executor turns on a raster
    /// thread asks the hook for no scene frame.
    unlent_noted: bool,
    /// The restart the loop owes, from the poll that found a version of another layout, or the
    /// reassemble that raised (ADR-0394 §2), until the owner turn after its frame takes it
    /// (ADR-0393 §4).
    restart_due: Option<DueRestart>,
    /// Asks the loop for an owner turn, in which a due restart runs: set by
    /// the loop that attached the hook (`LoopReload::attach`).
    turn: Option<Arc<dyn Fn() + Send + Sync>>,
}

impl DevReload {
    pub(crate) fn new(hook: impl DevReloadHook) -> Self {
        Self(Arc::new(CrossThreadMutex::new(Slot {
            hook: Some(Box::new(hook)),
            attached: false,
            detach_owed: false,
            record: Record::default(),
            unlent_noted: false,
            restart_due: None,
            turn: None,
        })))
    }
}

/// A restart the loop owes (ADR-0393 §4): its target, and why a reassemble raised to it
/// (ADR-0394 §2). One value, taken whole, so a reason never outlives the restart it belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct DueRestart {
    /// The version the restart composes the application from.
    pub(crate) version: flui_view::dev_reload::CodeVersion,
    /// Why a reassemble raised to it; `None` when only a version of another layout made it due.
    pub(crate) raised: Option<flui_view::dev_reload::RaiseReason>,
}

#[cfg_attr(
    any(target_arch = "wasm32", target_os = "android"),
    expect(
        dead_code,
        reason = "only the desktop and iOS runners poll the hook for ui_runtimes"
    )
)]
impl Slot {
    /// A version of another layout is due: it is the restart's target, and a raise already owed
    /// stays its reason.
    fn restart_to(&mut self, version: flui_view::dev_reload::CodeVersion) {
        let raised = self.restart_due.and_then(|due| due.raised);
        self.restart_due = Some(DueRestart { version, raised });
    }
}

impl fmt::Debug for DevReload {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let slot = self.0.lock();
        f.debug_struct("DevReload")
            .field("installed", &slot.hook.is_some())
            .field("attached", &slot.attached)
            .finish_non_exhaustive()
    }
}

/// What lending the hook for one call produced.
#[cfg(not(target_arch = "wasm32"))]
enum Lent<R> {
    /// No hook: none was installed, a call already has it, or it panicked
    /// earlier.
    Absent,
    /// The call returned.
    Returned(R),
    /// The call panicked; the hook is gone.
    Panicked,
}

#[cfg(not(target_arch = "wasm32"))]
impl DevReload {
    /// Run `call` on the hook with the hook out of the slot and no lock
    /// held. See the module docs for why.
    fn lend<R>(
        &self,
        what: &'static str,
        call: impl FnOnce(&mut dyn DevReloadHook) -> R,
    ) -> Lent<R> {
        let Some(mut hook) = self.0.lock().hook.take() else {
            return Lent::Absent;
        };
        match catch(|| call(hook.as_mut())) {
            Ok(value) => {
                let owed = std::mem::take(&mut self.0.lock().detach_owed);
                if owed && catch(|| hook.detach()).is_err() {
                    disable("detach", hook);
                    return Lent::Returned(value);
                }
                self.0.lock().hook = Some(hook);
                Lent::Returned(value)
            }
            Err(payload) => {
                drop(payload);
                disable(what, hook);
                Lent::Panicked
            }
        }
    }

    /// A presentation's executor turns on a raster thread, which cannot draw
    /// a lent scene within the call, so the hook is asked for no scene frame
    /// there. Logged once per hook, with no lock held: a subscriber is not
    /// ours.
    fn note_unlent_host(&self) {
        let first = !std::mem::replace(&mut self.0.lock().unlent_noted, true);
        if first {
            tracing::info!(
                "development reload hook installed on a host whose raster executor turns on its \
                 own thread; a scene plugin cannot draw there, so its windows draw their widget \
                 trees"
            );
        }
    }

    /// Tell the hook what the host did with a version, then the loop's development agents
    /// (ADR-0393 §5), each with no lock held. A hook lent to another call (it re-entered the
    /// host) misses the report; one that panics in `applied` is disabled like in any call, and
    /// the agents are still told.
    #[cfg(not(target_os = "android"))]
    fn report(&self, outcome: &ReloadOutcome<'_>) {
        let _reported = self.lend("applied", |hook| hook.applied(outcome));
        crate::app::runner::code_reloaded(outcome);
    }

    /// Report the outcome of each version no UI runtime adds to any more (ADR-0394 §4), oldest
    /// first: one for the version, naming what every UI runtime that reassembled to it left
    /// behind.
    #[cfg(not(target_os = "android"))]
    fn report_settled(&self) {
        let settled = self.0.lock().record.take_settled();
        for settled in settled {
            self.report(&ReloadOutcome::reassembled(
                settled.version,
                &settled.behind,
            ));
        }
    }

    /// The loop ended: detach the hook and forget every UI runtime.
    #[cfg(not(target_os = "android"))]
    fn detach(&self) {
        let wake = {
            let mut slot = self.0.lock();
            if !slot.attached {
                return;
            }
            slot.attached = false;
            slot.record.clear();
            slot.restart_due = None;
            slot.turn.take()
        };
        drop(wake);
        if let Lent::Absent = self.lend("detach", DevReloadHook::detach) {
            // A call has the hook lent (or it is gone for good, where this
            // flag is never read): that call's lender runs the detach.
            self.0.lock().detach_owed = true;
        }
    }
}

/// Log a hook's panic and drop the hook without letting its `Drop` unwind
/// into the frame.
#[cfg(not(target_arch = "wasm32"))]
fn disable(what: &'static str, hook: Box<dyn DevReloadHook>) {
    contain(|| {
        tracing::error!(
            call = what,
            "development reload hook panicked; hot reload is disabled until the app restarts"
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

/// The desktop and iOS driver: the configuration's hook, if any; `Default`
/// drives no hook.
#[cfg(all(not(target_os = "android"), not(target_arch = "wasm32")))]
#[derive(Clone, Default)]
pub(crate) struct CodeReload(Option<DevReload>);

#[cfg(all(not(target_os = "android"), not(target_arch = "wasm32")))]
impl CodeReload {
    pub(crate) fn from_config(config: &AppConfig) -> Self {
        Self(config.dev_reload.clone())
    }

    /// The scene-plugin driver of the same hook, which the runner's frame
    /// driver asks at the start of each presentation's frame.
    pub(crate) fn scene_plugin(&self) -> ScenePlugin {
        ScenePlugin(self.0.clone())
    }

    /// Attach the hook for this loop, handing it `wake` to request a frame
    /// with. The returned guard detaches it when dropped, so it must outlive
    /// the event loop.
    ///
    /// `None` when no hook is installed, when it is already attached to a
    /// live loop (refused with a warning: the hook's contract is one attach
    /// per detach), or when `attach` panicked.
    pub(crate) fn attach(&self, wake: Arc<dyn Fn() + Send + Sync>) -> Option<HookAttachment> {
        let reload = self.0.as_ref()?;
        {
            let mut slot = reload.0.lock();
            slot.hook.as_ref()?;
            if slot.attached {
                drop(slot);
                tracing::warn!(
                    "development reload hook is already attached to a running loop; this loop \
                     runs without hot reload"
                );
                return None;
            }
            slot.attached = true;
        }
        let wake = ReloadWake::new(move || wake());
        match reload.lend("attach", |hook| hook.attach(wake)) {
            Lent::Returned(()) => Some(HookAttachment {
                reload: reload.clone(),
            }),
            Lent::Absent | Lent::Panicked => {
                reload.0.lock().attached = false;
                None
            }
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
        if let Some(reload) = &self.0 {
            reload.0.lock().record.mounted(runtime);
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
        let Some(reload) = &self.0 else {
            return;
        };
        {
            let slot = reload.0.lock();
            if !slot.attached || slot.record.holds_any() {
                return;
            }
        }
        let polled = reload.lend("poll", DevReloadHook::poll);
        if let Lent::Returned(event) = polled {
            let mut slot = reload.0.lock();
            if let Some(version) = slot.record.report(event) {
                slot.restart_to(version);
            }
        }
    }

    /// The restart a poll or a raise found due, taken; `None` when none is. A raised restart
    /// runs to the newest version loaded, so a version reported after the raise replaces its
    /// target and keeps its reason.
    pub(crate) fn take_restart_due(&self) -> Option<DueRestart> {
        let mut slot = self.0.as_ref()?.0.lock();
        let mut due = slot.restart_due.take()?;
        if due.raised.is_some() {
            due.version = slot.record.loaded().unwrap_or(due.version);
        }
        Some(due)
    }

    /// Whether a poll or a raise found a restart due that has not run yet.
    pub(crate) fn restart_owed(&self) -> bool {
        self.0
            .as_ref()
            .is_some_and(|reload| reload.0.lock().restart_due.is_some())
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
        let Some(reload) = &self.0 else {
            return Err(hand_over::EntryFailure::NoApplication);
        };
        match reload.lend("run_entry", |hook| {
            hand_over::run_entry(|| hook.run_entry())
        }) {
            Lent::Returned(handed) => handed,
            Lent::Absent | Lent::Panicked => Err(hand_over::EntryFailure::NoApplication),
        }
    }

    /// The restart `due` composed the application (§4 step 4): later versions
    /// of its layout reassemble, and `unapplied` and its raise are reported.
    pub(crate) fn restarted(&self, due: DueRestart, unapplied: Unapplied) {
        let Some(reload) = &self.0 else {
            return;
        };
        reload.0.lock().record.composed_from(due.version.layout);
        // The restart built every UI runtime anew: what the reassembles before it gathered is
        // settled, and reported before it.
        reload.report_settled();
        reload.report(&ReloadOutcome::restarted(
            due.version,
            unapplied,
            due.raised,
        ));
    }

    /// The restart to `version` composed nothing, for `reason`: no version
    /// reassembles until a later restart composes an application.
    pub(crate) fn restart_failed(&self, version: CodeVersion, reason: RestartFailure<'_>) {
        let Some(reload) = &self.0 else {
            return;
        };
        reload.0.lock().record.restart_failed();
        reload.report_settled();
        reload.report(&ReloadOutcome::restart_failed(version, reason));
    }

    /// Report the outcomes a retired UI runtime settled (ADR-0394 §4): the owner turn after a
    /// window closed reports what the windows left open gathered, though none of them draws.
    pub(crate) fn report_settled(&self) {
        if let Some(reload) = &self.0 {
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
    /// The scene-plugin driver of the same hook.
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
        let Some(reload) = &self.reload.0 else {
            return;
        };
        let id = self.runtime;
        debug_assert_eq!(
            ui_runtime.id(),
            id,
            "BUG: a handle polled for another UI runtime"
        );
        // After a detach cleared the record, a later loop's poll records the
        // UI runtime again, at the code loaded then.
        reload.0.lock().record.mounted(id);
        let polled = reload.lend("poll", DevReloadHook::poll);
        let (restart, due, wake) = {
            let mut slot = reload.0.lock();
            let restart = match polled {
                Lent::Returned(event) => slot.record.report(event),
                Lent::Absent | Lent::Panicked => None,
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
        // The turn after this frame runs the restart; asked with no lock held.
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
                Lent::Returned(Some(image)) => flui_view::dev_reload::ReassembleImage::Lent(image),
                Lent::Returned(None) | Lent::Absent | Lent::Panicked => {
                    flui_view::dev_reload::ReassembleImage::Without
                }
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
            reload.0.lock().record.reassembled(id, version);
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
            && let Some(reload) = &self.reload.0
        {
            reload.report_settled();
        }
    }

    /// The outcome this UI runtime owes, recorded: what its tree leaves behind now, added to the
    /// version's (ADR-0394 §4). Answers whether one was owed; reports nothing.
    fn record_owed(&self, ui_runtime: &UiRuntime) -> bool {
        let Some(reload) = &self.reload.0 else {
            return false;
        };
        let Some(version) = reload.0.lock().record.walk_owed(self.runtime) else {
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
            .0
            .lock()
            .record
            .reported(self.runtime, version, behind.behind());
        true
    }

    /// A reassemble refused the adopt of an element of `view` (ADR-0394 §2): the UI runtime
    /// keeps the revision it reassembled to, and the loop owes a raise to a restart, which runs
    /// in the owner turn after this frame as one for a changed layout does. A host that cannot
    /// restart says so; the refused element runs the code that matches its memory until the
    /// application is restarted.
    fn raise(reload: &DevReload, version: Option<CodeVersion>, view: &'static str) {
        if !RESTARTS_IN_PROCESS {
            tracing::warn!(
                view,
                "hot reload: an element's layout changed under its type, and this host cannot \
                 restart the application; restart it to run the new code there"
            );
            return;
        }
        let wake = {
            let mut slot = reload.0.lock();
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
        // The turn after this frame runs the restart; asked with no lock held.
        if let Some(wake) = wake {
            wake();
        }
    }
}

#[cfg(all(not(target_os = "android"), not(target_arch = "wasm32")))]
impl Drop for RuntimeReload {
    fn drop(&mut self) {
        if let Some(reload) = &self.reload.0 {
            reload.0.lock().record.retired(self.runtime);
        }
    }
}

/// Detaches the loop's hook when dropped. Must outlive the event loop.
#[cfg(all(not(target_os = "android"), not(target_arch = "wasm32")))]
pub(crate) struct HookAttachment {
    reload: DevReload,
}

#[cfg(all(not(target_os = "android"), not(target_arch = "wasm32")))]
impl Drop for HookAttachment {
    fn drop(&mut self) {
        self.reload.detach();
    }
}

/// The development reload a desktop loop attached when it started.
///
/// The loop holds it, not the application scope: the hook is the tool's that
/// loads new code, so a restart (ADR-0393 §4) keeps it attached, and the
/// later application's own `AppConfig::dev_reload` is not installed. Dropped
/// at the loop's exit, which detaches the hook.
#[cfg(all(
    not(target_os = "android"),
    not(target_os = "ios"),
    not(target_arch = "wasm32")
))]
pub(crate) struct LoopReload {
    reload: CodeReload,
    /// Detaches the hook when dropped; `None` when none attached.
    _attached: Option<HookAttachment>,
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
            && let Some(hook) = &reload.0
        {
            hook.0.lock().turn = Some(turn);
        }
        Self {
            reload,
            _attached: attached,
        }
    }

    /// The driver each UI runtime this loop installs registers with.
    pub(crate) fn reload(&self) -> CodeReload {
        self.reload.clone()
    }

    /// Whether a hook is attached to this loop.
    #[cfg(test)]
    pub(crate) fn is_attached(&self) -> bool {
        self.reload
            .0
            .as_ref()
            .is_some_and(|reload| reload.0.lock().attached)
    }
}

/// The scene-plugin driver every native runner holds: the configuration's
/// hook, if any, may draw a presentation's frame itself, in place of the
/// widget tree (ADR-0391).
///
/// Each runner asks [`own_frame`](Self::own_frame) at the start of every
/// presentation's frame on the owner thread, after the owner-inbox drain and
/// before its dirty gate, and on a [`PluginFrame`] runs
/// [`PluginFrame::finish`] instead of the widget pipeline.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone)]
pub(crate) struct ScenePlugin(Option<DevReload>);

#[cfg(target_os = "android")]
impl ScenePlugin {
    /// `internal_data_path` is the app's internal files directory, where
    /// `flui run --scene` pushes the plugin (`/data/local/tmp` without one);
    /// it is read only to warn about a pushed plugin nothing will load.
    pub(crate) fn from_config(
        config: &AppConfig,
        internal_data_path: Option<&std::path::Path>,
    ) -> Self {
        // `flui_hot_reload::ScenePluginHook::LIBRARY_NAME`; this crate does not
        // name the reload tool.
        const SCENE_LIBRARY: &str = "libflui_scene.so";
        if config.dev_reload.is_some() {
            tracing::info!(
                "development reload hook installed; the Android runner drives only its \
                 `scene_frame` (no attach, poll or detach)"
            );
        } else {
            let pushed = internal_data_path
                .unwrap_or_else(|| std::path::Path::new("/data/local/tmp"))
                .join(SCENE_LIBRARY);
            if pushed.exists() {
                tracing::warn!(
                    path = %pushed.display(),
                    "a scene plugin is on the device, but no DevReloadHook is installed on the \
                     AppConfig, so it will not be loaded; install \
                     `flui_hot_reload::ScenePluginHook` with `AppConfig::dev_reload`"
                );
            }
        }
        Self(config.dev_reload.clone())
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl ScenePlugin {
    /// Let the hook's scene plugin own `ui_runtime`'s frame in `raster`'s
    /// window, drawn at the window's physical size. Run inside the runtime's
    /// entry, after its owner-inbox drain and before the frame's gate.
    ///
    /// `Some` when the plugin's scene was shown: the caller runs no widget
    /// frame this wake and hands the answer to [`PluginFrame::finish`]. `None`
    /// with no hook installed (one `Option` check), while the presentation's
    /// frames are off (its window cannot be seen, so nothing is drawn), on a
    /// host whose executor turns on a raster thread (which cannot draw a lent
    /// scene within the call), and when the hook drew nothing, refused the
    /// scene or panicked: the widget frame runs as without a hook.
    pub(crate) fn own_frame(
        &self,
        ui_runtime: &UiRuntime,
        raster: &RasterSlot,
    ) -> Option<PluginFrame> {
        let reload = self.0.as_ref()?;
        if !ui_runtime.scheduler().frames_enabled() {
            return None;
        }
        if !raster.lends_scenes() {
            reload.note_unlent_host();
            return None;
        }
        let (width, height) = raster.size;
        let rendered = reload.lend("scene_frame", |hook| {
            let mut render = |scene: &flui_layer::Scene, reset_fonts: bool| {
                let font_reset = if reset_fonts {
                    flui_engine::executor::FontReset::Reset
                } else {
                    flui_engine::executor::FontReset::Keep
                };
                raster.render_immediate(scene, font_reset)
            };
            // SAFETY: `render` lends the scene to the raster executor's
            // `render_immediate`, which traverses it synchronously and keeps no
            // reference past the call. It ignores AnnotatedRegion payloads;
            // cached images are concrete Arc<Vec<u8>> data, and first font
            // admission copies source bytes into the host registry's
            // Arc<[u8]>. Recorded GPU commands retain no plugin trait objects.
            // This callback retains no image-dependent payload, including
            // when rendering unwinds.
            #[expect(unsafe_code, reason = "`scene_frame` is an `unsafe fn`")]
            unsafe {
                hook.scene_frame(f64::from(width), f64::from(height), &mut render)
            }
        });
        matches!(rendered, Lent::Returned(true)).then_some(PluginFrame(()))
    }
}

/// A presentation's frame the scene plugin drew: what the frame accepted
/// beside its visual pass is still owed.
#[cfg(not(target_arch = "wasm32"))]
#[must_use = "a frame the scene plugin drew still owes the runtime its background work"]
pub(crate) struct PluginFrame(());

#[cfg(not(target_arch = "wasm32"))]
impl PluginFrame {
    /// After the runtime's entry, in place of the widget frame: the runtime's
    /// background pump consumes the frame request and serves the work no
    /// visual pass is needed for (owner commands, async tasks, due input
    /// deadlines), so a request made while the plugin draws asks for the next
    /// frame instead of finding the latch still set, and a due deadline does
    /// not wake the loop again for a frame that never serves it. Then the
    /// window reports what the lent render left of a panic. A panic of either
    /// leaves the other to run and resumes once both have.
    pub(crate) fn finish(self, ui_runtime: &mut UiRuntime, raster: &RasterSlot) {
        // The frame is spent here, once.
        let Self(()) = self;
        let mut caught = FirstPanic::new();
        let _served = caught.contain(|| ui_runtime.pump_background());
        let _reported = caught.contain(|| raster.report_frame_panic(ui_runtime));
        caught.resume();
    }
}

#[cfg(all(test, not(target_os = "android"), not(target_arch = "wasm32")))]
mod tests;
