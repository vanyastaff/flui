//! Build phase management.
//!
//! This module provides:
//! - [`BuildOwner`] - Manages dirty elements and build scheduling
//! - [`ElementOwner`] - Split-borrow handle threaded through Element
//!   lifecycle (mount/unmount/update) so per-frame registries
//!   (GlobalKey, dirty heap, inactive queue) are updated without a
//!   blanket `&mut BuildOwner` borrow across the recursive traversal.
//! - [`RecoveredPanic`] / [`RecoveredAt`] / [`LifecycleHook`] - What a
//!   per-child containment seam records about a caught lifecycle-hook
//!   panic, what element it happened to, and the drain
//!   (`BuildOwner::take_recovered_panics`) that collects them.

mod build_owner;
mod dirty_queue;
mod dirty_reasons;
mod element_owner;
mod external_build_inbox;
mod global_key_registry;
mod global_key_reservations;
mod global_key_scope;
mod keep_alive;
#[cfg(any(flui_dev_reload, feature = "testing"))]
mod kept_image;
mod layout_builder;
mod mark_every_element;
mod presentation_capabilities;
mod rebuild_handle;
mod recovered_panic;
mod unmount_hooks;

pub use build_owner::{BuildOwner, BuildProfile, BuildTotals, FrameBuildReport, ViewBuilds};
pub use external_build_inbox::BuildPremise;
pub use presentation_capabilities::{CapabilitySource, PresentationCapabilities};
// `OwnerTag`/`claim_and_register`/`release_and_unregister` (ADR-0043) stay
// crate-internal to `global_key_scope`, reached by `BuildOwner` and
// `ElementOwner`'s register/unregister paths via the module path directly —
// never part of the public surface: callers observe conflicts and
// reclamation through tracing and panics, not by naming an owner's tag.
pub use global_key_reservations::DuplicateGlobalKey;
pub use global_key_scope::GlobalKeyScope;
// The identity-preserving intra-tree registry and the per-frame reservation
// ledger are implementation detail of the two owners: callers read them
// through `BuildOwner`'s `element_for_global_key` / `take_global_key_diagnostics`,
// never by naming the containers.
pub(crate) use dirty_reasons::DirtyReasons;
pub(crate) use global_key_registry::GlobalKeyRegistry;
pub(crate) use global_key_reservations::GlobalKeyReservations;
pub(crate) use global_key_scope::ScopedKeyOwner;
pub(crate) use keep_alive::KeepAliveHolds;
pub use keep_alive::{KeepAliveHandle, KeepAliveLease};
#[cfg(any(flui_dev_reload, feature = "testing"))]
pub(crate) use kept_image::KeptImage;
pub use rebuild_handle::RebuildHandle;
pub use unmount_hooks::UnmountHook;
pub(crate) use unmount_hooks::UnmountHooks;
// `RebuildReason` is flui-foundation's (ADR-0040: observation events carry
// typed causes, and foundation is the only crate below every emitter); it is
// named here beside the handle that takes it.
pub use flui_foundation::RebuildReason;
// Internal scheduling handle — `pub(crate)`: captured by `ElementCore` at mount,
// no public consumer. See `ExternalBuildScheduler`.
pub(crate) use build_owner::{BuildAdmission, ExternalBuildScheduler};
pub use element_owner::ElementOwner;
#[cfg(test)]
pub(crate) use external_build_inbox::ExternalBuildInbox;
// Build-time live-tree handle carried on `ElementOwner` during a
// `build_scope` drain. Crate-internal.
pub(crate) use element_owner::BuildHandle;
// A per-child containment seam's caught-and-substituted panic,
// what it happened to, and the enum naming which lifecycle hook it
// was caught inside.
pub use recovered_panic::{LifecycleHook, RecoveredAt, RecoveredPanic};
pub(crate) use recovered_panic::{LifecyclePanicHandoff, StagedRecoveredPanic};

/// Emit one tree observation through the UI runtime's observer slot (ADR-0040).
///
/// Owns the two contract halves every emission site relies on:
/// - **Laziness**: `f` (which constructs the payload) runs only when an
///   observer is installed — the off path is one `Option` load + branch.
/// - **Panic policy**: the observer call runs contained (`FirstPanic`); on
///   unwind the observer is REMOVED from the slot (`detached()` is not
///   called — the observer just proved it cannot be trusted to run) and the
///   detachment is logged. The frame survives.
pub(crate) fn emit_observation(
    slot: &mut Option<std::rc::Rc<dyn flui_foundation::observe::TreeObserver>>,
    f: impl FnOnce(&dyn flui_foundation::observe::TreeObserver),
) {
    let Some(observer) = slot.as_deref() else {
        return;
    };
    let mut emission = flui_foundation::panic::FirstPanic::new();
    if emission.contain(|| f(observer)).is_none() {
        // Destroy both before reporting, each under containment (ADR-0281).
        drop(emission);
        crate::drop_contained(slot.take());
        // A panicking log is contained and discarded.
        flui_foundation::panic::FirstPanic::new().contain(|| {
            tracing::error!(
                "TreeObserver panicked during emission; observer detached (no detached() call)"
            );
        });
    }
}
