//! Test support for `flui-view` (ADR-0243).
//!
//! [`Recorder`] stands where a test observes a position in the tree: it
//! records its element's lifecycle calls into a [`Recording`] and runs the
//! test's hooks with the context each call receives, so a test reads a
//! `BuildContext` inside a build driven by `BuildOwner::build_scope`, as
//! production does (ADR-0400 §5).

use std::{cell::RefCell, rc::Rc};

use crate::{
    key::registry::{GlobalKeyRegistryHandle, RegistryActivation, activate_registry},
    owner::BuildOwner,
    tree::ElementTree,
};

pub mod lazy_page;
pub mod lazy_window;
mod recorder;
pub mod seam;
pub mod stale;
pub mod windows;

pub use recorder::{Record, Recorder, RecorderState, Recording};

// The reconciler's trace collector and its direct driver.
pub use crate::tree::test_utils::{CollectedEvent, ReconcileEventCollector, reconcile_children};

/// Scope that makes `tree` and `owner` the registry `GlobalKey::current_*`
/// lookups read on this thread, for a test that drives an element tree
/// without a `UiRuntime`.
///
/// Production activates the registry its `WidgetsBinding` owns inside
/// `UiRuntime::enter`. The registry is popped when the returned guard drops;
/// guards pop last-in first-out, so declare one before anything else that
/// activates a registry in the same test.
#[must_use = "the registry is deactivated as soon as the guard drops"]
pub fn activate_global_key_registry(
    tree: &Rc<RefCell<ElementTree>>,
    owner: &Rc<RefCell<BuildOwner>>,
) -> GlobalKeyRegistryActivation {
    let owner_for_lookup = Rc::clone(owner);
    let owner_for_visit = Rc::clone(owner);
    let tree_for_visit = Rc::clone(tree);
    let handle = GlobalKeyRegistryHandle::new(
        move |key| Ok(owner_for_lookup.borrow().element_for_global_key(key)),
        move |key, f| {
            let Some(id) = owner_for_visit.borrow().element_for_global_key(key) else {
                return Ok(false);
            };
            let tree = tree_for_visit.borrow();
            if let Some(node) = tree.get(id) {
                f(node.element());
            }
            Ok(true)
        },
    );
    GlobalKeyRegistryActivation {
        _activation: activate_registry(handle),
    }
}

/// Guard returned by [`activate_global_key_registry`]; deactivates the
/// registry on drop. Owner-thread only (`!Send`).
#[must_use = "the registry is deactivated as soon as the guard drops"]
pub struct GlobalKeyRegistryActivation {
    _activation: RegistryActivation,
}

impl std::fmt::Debug for GlobalKeyRegistryActivation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("GlobalKeyRegistryActivation")
    }
}
