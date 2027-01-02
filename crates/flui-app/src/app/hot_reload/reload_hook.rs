//! The host half of the reload hook (ADR-0311 §1, §2): the factory an application installs with
//! [`AppConfig::dev_reload`](crate::AppConfig::dev_reload), and the hook an event loop built with
//! it, beside the loop's record of versions.

use std::{fmt, rc::Rc};

use flui_view::dev_reload::DevReloadHook;

type Factory = dyn Fn() -> Option<Box<dyn DevReloadHook>>;

/// What gives an event loop its reload hook, once. Clones of the configuration share the factory
/// and never a hook.
#[derive(Clone)]
pub(crate) struct DevReloadFactory(
    #[cfg_attr(
        any(target_arch = "wasm32", target_os = "android"),
        expect(dead_code, reason = "the web and Android runners drive no reload hook")
    )]
    Rc<Factory>,
);

impl DevReloadFactory {
    /// Each loop runs `make` for a hook of its own.
    pub(crate) fn new<H: DevReloadHook>(make: impl Fn() -> H + 'static) -> Self {
        Self(Rc::new(move || Some(Box::new(make()))))
    }

    /// The first loop takes `hook`, which has run already; a later one gets none.
    #[cfg(all(
        any(flui_dev_reload, feature = "testing"),
        any(target_os = "linux", target_os = "macos", windows)
    ))]
    pub(super) fn of_one(hook: impl DevReloadHook) -> Self {
        let hook: std::cell::Cell<Option<Box<dyn DevReloadHook>>> =
            std::cell::Cell::new(Some(Box::new(hook)));
        Self(Rc::new(move || hook.take()))
    }
}

impl fmt::Debug for DevReloadFactory {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DevReloadFactory").finish_non_exhaustive()
    }
}

#[cfg(all(not(target_os = "android"), not(target_arch = "wasm32")))]
pub(super) use driven::LoopHook;

#[cfg(all(not(target_os = "android"), not(target_arch = "wasm32")))]
mod driven {
    use std::{
        cell::{Cell, RefCell},
        sync::Arc,
    };

    use flui_view::dev_reload::{CodeVersion, DevReloadHook, ReloadOutcome};

    use super::{
        super::{DueRestart, HookCallOutcome, hook_slot::HookSlot, record::Record},
        DevReloadFactory,
    };

    /// The reload hook an event loop built, and what the loop knows of the versions it reported.
    pub(in super::super) struct LoopHook {
        hook: HookSlot<dyn DevReloadHook>,
        /// The loop ended. A call that has the hook lent then retires it when it returns.
        ended: Cell<bool>,
        pub(in super::super) state: RefCell<LoopState>,
    }

    /// What one loop keeps beside its hook. Never borrowed while the hook runs.
    #[derive(Default)]
    pub(in super::super) struct LoopState {
        /// The loop's versions and what each UI runtime runs.
        pub(in super::super) record: Record,
        /// The restart the loop owes, from the poll that found a version of another layout, or the
        /// reassemble that raised (ADR-0394 §2), until the owner turn after its frame takes it
        /// (ADR-0393 §4).
        pub(in super::super) restart_due: Option<DueRestart>,
        /// Asks the loop for an owner turn, in which a due restart runs: set by the loop that
        /// attached the hook (`LoopReload::attach`).
        pub(in super::super) turn: Option<Arc<dyn Fn() + Send + Sync>>,
    }

    impl LoopState {
        /// A version of another layout is due: it is the restart's target, and a raise already
        /// owed stays its reason.
        pub(in super::super) fn restart_to(&mut self, version: CodeVersion) {
            let raised = self.restart_due.and_then(|due| due.raised);
            self.restart_due = Some(DueRestart { version, raised });
        }
    }

    impl LoopHook {
        /// Ask `factory` for this loop's hook, on its owner thread.
        pub(in super::super) fn build(factory: &DevReloadFactory) -> Self {
            Self {
                hook: HookSlot::build(|| (factory.0)()),
                ended: Cell::new(false),
                state: RefCell::default(),
            }
        }

        /// Run `call` on the hook, as [`HookSlot::lend`], and retire the hook after it when the
        /// loop ended meanwhile.
        pub(in super::super) fn lend<R>(
            &self,
            what: &'static str,
            call: impl FnOnce(&mut dyn DevReloadHook) -> R,
        ) -> HookCallOutcome<R> {
            let lent = self.hook.lend(what, call);
            if self.ended.get() && matches!(lent, HookCallOutcome::Returned(_)) {
                self.retire();
            }
            lent
        }

        /// Tell the hook what the host did with a version, then the loop's development agents
        /// (ADR-0393 §5), each with nothing borrowed. A hook lent to another call (it re-entered
        /// the host) misses the report; one that panics in `applied` is retired like in any call,
        /// and the agents are still told.
        pub(in super::super) fn report(&self, outcome: &ReloadOutcome<'_>) {
            let _reported = self.lend("applied", |hook| hook.applied(outcome));
            crate::app::runner::code_reloaded(outcome);
        }

        /// Report the outcome of each version no UI runtime adds to any more (ADR-0394 §4),
        /// oldest first: one for the version, naming what every UI runtime that reassembled to it
        /// left behind.
        pub(in super::super) fn report_settled(&self) {
            let settled = self.state.borrow_mut().record.take_settled();
            for settled in settled {
                self.report(&ReloadOutcome::reassembled(
                    settled.version,
                    &settled.behind,
                ));
            }
        }

        /// The loop ended: forget its versions, detach the hook and destroy it. Where a call has
        /// the hook lent, that call's [`lend`](Self::lend) does the last two.
        pub(in super::super) fn end(&self) {
            self.ended.set(true);
            drop(self.state.take());
            self.retire();
        }

        fn retire(&self) {
            let _detached = self.hook.lend("detach", DevReloadHook::detach);
            self.hook.destroy();
        }
    }
}
