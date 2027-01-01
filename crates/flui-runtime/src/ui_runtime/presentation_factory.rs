//! Assembly capabilities that can be borrowed independently of runtime checkout.

use std::sync::Arc;

use flui_interaction::pointer::InteractionDispatchHandle;
use flui_scheduler::{AsyncDriver, ClockSource, PresentationScopeFactory, WeakUpdateScheduler};
use flui_view::__runtime::{BuildInProgress, GlobalKeyScope};

use super::{UiCommandSender, UiRuntime};
use crate::presentation::{PresentationState, PresentationWindow, RuntimeCapabilities};

/// Preparing a presentation keeps no strong scheduler or owner-frame root alive.
/// Assembly does not grant permission to publish: the host must revalidate the
/// exact authorizing presentation after platform callbacks have returned.
pub struct PresentationFactory {
    global_key_scope: GlobalKeyScope,
    build_in_progress: BuildInProgress,
    async_driver: AsyncDriver,
    completion_factory: PresentationScopeFactory,
    interaction_dispatch_handle: InteractionDispatchHandle,
    scheduler: WeakUpdateScheduler,
    wake: Arc<dyn Fn() + Send + Sync>,
    sender: UiCommandSender,
    capabilities: crate::capability::CapabilityRegistry,
    completions: flui_platform::capability::CompletionSource,
    locals: flui_platform::capability::RuntimeLocals,
    close: crate::runtime_services::CloseServices,
    clock: ClockSource,
    text: flui_rendering::TextContextHandle,
    drag: flui_interaction::drag::DragHandle,
    render_owners: crate::render_owners::RenderOwners,
}

impl std::fmt::Debug for PresentationFactory {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PresentationFactory")
            .finish_non_exhaustive()
    }
}

impl UiRuntime {
    /// Capture assembly capabilities without borrowing this runtime during assembly.
    #[must_use]
    pub fn presentation_factory(&self) -> PresentationFactory {
        PresentationFactory {
            global_key_scope: self.global_key_scope.clone(),
            build_in_progress: self.build_in_progress.clone(),
            async_driver: self.owner_frame.async_driver(),
            completion_factory: self.owner_frame.presentation_scope_factory(),
            interaction_dispatch_handle: self.interaction_lane.dispatch_handle(),
            scheduler: self.scheduler.downgrade(),
            wake: Arc::clone(&self.wake),
            sender: self.sender_prototype.clone(),
            capabilities: self.capabilities.clone(),
            completions: self.owner_jobs.completions().clone(),
            locals: self.owner_jobs.locals().clone(),
            close: self.close.clone(),
            clock: self.clock.clone(),
            text: self.text.clone(),
            drag: self.drag.handle(),
            render_owners: self.render_owners,
        }
    }
}

impl PresentationFactory {
    /// A sender into this runtime's inbox stamped for `presentation_id`.
    pub(crate) fn command_sender_for(
        &self,
        presentation_id: flui_foundation::PresentationId,
    ) -> UiCommandSender {
        UiCommandSender {
            presentation_id,
            ..self.sender.clone()
        }
    }

    /// Assembly may call platform code; callers must release host registry borrows.
    ///
    /// # Errors
    ///
    /// [`RefusedAssembly`] with the untouched window and the reason: the scheduler has already
    /// been retired ([`AssemblyRefusal::RuntimeRetired`]), or the render id domain's table leased
    /// the presentation's owner no seal ([`AssemblyRefusal::RenderOwners`], ADR-0565 §3).
    /// Successful assembly still requires host authorization before publication.
    pub fn assemble(
        &self,
        window: PresentationWindow,
    ) -> Result<PresentationState, RefusedAssembly> {
        let refused = |window, reason| RefusedAssembly { window, reason };
        let Some(scheduler) = self.scheduler.upgrade() else {
            return Err(refused(window, AssemblyRefusal::RuntimeRetired));
        };
        // The owner leases its seal before the presentation's identity is minted.
        let pipeline_owner = match self.render_owners.build(self.text.clone()) {
            Ok(owner) => owner,
            Err(refusal) => return Err(refused(window, AssemblyRefusal::RenderOwners(refusal))),
        };
        let element_tree = match flui_view::__runtime::ElementTree::try_new() {
            Ok(tree) => tree,
            Err(refusal) => return Err(refused(window, AssemblyRefusal::RenderOwners(refusal))),
        };
        let (_, presentation_id) = crate::runtime_services::next_identity();
        // A window that has reported no drawable area yet starts at
        // `DevicePixelRatio::ONE`; its first metrics observation sets its
        // ratio before anything is drawn.
        let device_pixel_ratio = window.window().state().metrics.map_or(
            flui_foundation::geometry::DevicePixelRatio::ONE,
            flui_foundation::geometry::WindowMetrics::scale,
        );
        let Ok(completion_scope) = self.completion_factory.create() else {
            return Err(refused(window, AssemblyRefusal::RuntimeRetired));
        };
        let command_sender = self.command_sender_for(presentation_id);
        Ok(PresentationState::new(
            presentation_id,
            pipeline_owner,
            element_tree,
            Some(device_pixel_ratio),
            window,
            RuntimeCapabilities {
                global_key_scope: self.global_key_scope.clone(),
                build_in_progress: self.build_in_progress.clone(),
                async_driver: self.async_driver.clone(),
                completion_scope,
                interaction_dispatch_handle: self.interaction_dispatch_handle.clone(),
                scheduler: &scheduler,
                wake: Arc::clone(&self.wake),
                command_sender,
                capabilities: self.capabilities.clone(),
                completions: self.completions.clone(),
                locals: self.locals.clone(),
                close: self.close.clone(),
                clock: &self.clock,
                drag: self.drag.clone(),
            },
        ))
    }
}

/// Why [`PresentationFactory::assemble`] built no presentation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum AssemblyRefusal {
    /// The runtime's scheduler has been retired.
    #[error("the UI runtime has retired")]
    RuntimeRetired,
    /// The render id domain's table leased the presentation's owner no seal (ADR-0565 §3).
    #[error("the presentation's render owner was refused: {0}")]
    RenderOwners(flui_foundation::generation::SealRefused),
}

/// A refused assembly: the window, untouched, and why.
#[derive(Debug)]
pub struct RefusedAssembly {
    /// The window, which no presentation holds.
    pub window: PresentationWindow,
    /// Why no presentation was built.
    pub reason: AssemblyRefusal,
}
