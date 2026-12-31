//! [`RuntimeCachesCapability`]: the caches a package keeps once for one UI runtime (ADR-0633).

use std::fmt;
use std::rc::Rc;

use flui_foundation::memory::ReclaimMemory;

use super::{Capability, ProviderContext, RuntimeLocals};
use crate::Unsupported;

/// The caches of the acquiring widget's UI runtime: `ctx.capability::<RuntimeCachesCapability>()` hands out
/// [`RuntimeCaches`].
///
/// Every host registers [`of_runtime`](Self::of_runtime), so a package shares what its widgets load without a
/// registration of its own and without a `static`.
#[derive(Debug)]
#[expect(
    clippy::exhaustive_enums,
    reason = "a capability marker has no values; it is only ever named"
)]
pub enum RuntimeCachesCapability {}

impl Capability for RuntimeCachesCapability {
    type Handle = RuntimeCaches;
    const NAME: &'static str = "runtime-caches";
}

impl RuntimeCachesCapability {
    /// The built-in provider: the caches of the runtime that asks.
    ///
    /// # Errors
    ///
    /// Never: every runtime keeps caches.
    pub fn of_runtime(ctx: &ProviderContext<'_>) -> Result<RuntimeCaches, Unsupported> {
        Ok(RuntimeCaches {
            locals: ctx.locals.clone(),
        })
    }
}

/// One cache of each type for one UI runtime, which trims them under memory pressure and ends them with itself. A
/// package names a private type for its own, so two packages never share one.
#[derive(Clone)]
pub struct RuntimeCaches {
    locals: RuntimeLocals,
}

impl RuntimeCaches {
    /// This runtime's `T`, made with `T::default()` the first time it is asked for. Once the runtime has ended, one
    /// that nobody else has.
    #[must_use]
    pub fn get<T: Default + ReclaimMemory + 'static>(&self) -> Rc<T> {
        self.locals.get_or_default_reclaimed()
    }
}

impl fmt::Debug for RuntimeCaches {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RuntimeCaches").finish_non_exhaustive()
    }
}
