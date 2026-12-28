//! Where a UI runtime's render owners lease their seals (ADR-0548 §3).
//!
//! Every owner of a runtime is built by one [`RenderOwners`]: the primary presentation's in
//! `UiRuntime::construct`, a later one in `PresentationFactory::assemble`. In a shipped build it
//! has no field and builds on the render id domain's table; the crate's own lib tests hand it a
//! table of their own through `RuntimeHostServices::with_render_seals`.

use flui_foundation::generation::SealRefused;
#[cfg(test)]
use flui_foundation::{generation::SealPool, markers};
use flui_rendering::{PipelineOwner, TextContextHandle};

/// Where this runtime's render owners lease.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct RenderOwners {
    /// A test's own table, or `None` for the domain's.
    #[cfg(test)]
    seals: Option<&'static SealPool<markers::Render>>,
}

impl RenderOwners {
    /// The owners of a test that leases from `seals`.
    #[cfg(test)]
    pub(crate) fn on(seals: &'static SealPool<markers::Render>) -> Self {
        Self { seals: Some(seals) }
    }

    /// A pipeline owner measuring through `text`, on a seal of this value's table.
    ///
    /// # Errors
    ///
    /// [`SealRefused`] when the table has no seal to lease.
    #[cfg_attr(
        not(test),
        expect(
            clippy::unused_self,
            reason = "a shipped build has one table to lease from"
        )
    )]
    pub(crate) fn build(self, text: TextContextHandle) -> Result<PipelineOwner, SealRefused> {
        #[cfg(test)]
        if let Some(seals) = self.seals {
            return PipelineOwner::try_new_in(text, seals);
        }
        PipelineOwner::try_new(text)
    }
}
