//! Reverse ownership index for inherited dependencies.
//!
//! An [`InheritedBehavior`](crate::element::InheritedBehavior) owns the
//! notification-facing `provider -> dependents` map. Teardown needs the inverse
//! question: which providers retain this dependent? Keeping that sparse index
//! on [`BuildOwner`](super::BuildOwner) avoids adding a collection to every
//! element node while making registration and lifecycle cleanup symmetric.

use rustc_hash::{FxHashMap, FxHashSet};

use flui_foundation::ElementId;
use smallvec::SmallVec;

/// The usual element reads one inherited value. A text reads three, the style, the sizing and the
/// direction around it, and a page is mostly text, so three stay inline. A text in a selection area
/// reads that too and keeps its list on the heap.
const INLINE_PROVIDERS: usize = 3;

/// The providers one dependent reads.
pub(crate) type ProviderIds = SmallVec<[ElementId; INLINE_PROVIDERS]>;

/// Sparse reverse index owned by one element tree.
#[derive(Debug, Default)]
pub(crate) struct InheritedDependencies {
    /// Active dependent -> providers currently retaining it.
    active: FxHashMap<ElementId, ProviderIds>,
    /// A failed lookup still depends on ancestry. Lifecycle reads accumulate;
    /// build reads belong only to the latest successful build (ADR-0074 §5.5).
    lifecycle_misses: FxHashSet<ElementId>,
    build_misses: FxHashSet<ElementId>,
    /// Deactivated elements that had dependencies.
    ///
    /// Provider registrations are removed during `deactivate`, and
    /// `did_change_dependencies` fires if that element is reactivated. This
    /// sparse marker preserves the lifecycle fact without retaining stale provider
    /// ids or adding state to every element node.
    inactive_with_dependencies: FxHashSet<ElementId>,
}

impl InheritedDependencies {
    pub(crate) fn register_miss(&mut self, dependent: ElementId, lifecycle: bool) {
        if lifecycle {
            self.lifecycle_misses.insert(dependent);
        } else {
            self.build_misses.insert(dependent);
        }
    }

    pub(crate) fn reset_build_misses(&mut self, dependent: ElementId) {
        self.build_misses.remove(&dependent);
    }

    /// Make room for the providers among `providers` that `dependent` does not
    /// hold yet, in one allocation, before they are registered one by one.
    ///
    /// A list that outgrows its inline slots would otherwise double, and a
    /// control that reads five values keeps eight slots. `providers` names
    /// each provider once; the caller registers each of them next, so a list
    /// created here is not left empty. The cost is that of the registrations
    /// that follow: one look through the held list per provider, so a
    /// dependent with `k` providers pays O(k²) a build. `k` counts the
    /// distinct provider types one element reads, a handful in practice
    /// (eight stay inline); an element that read hundreds would spend that
    /// quadratic time here and in [`Self::register`] alike, and the list,
    /// not this check, is what to replace then.
    pub(crate) fn reserve(
        &mut self,
        dependent: ElementId,
        providers: impl Iterator<Item = ElementId>,
    ) {
        let held = self.active.get(&dependent);
        let added = providers
            .filter(|provider| !held.is_some_and(|held| held.contains(provider)))
            .count();
        let held = held.map_or(0, ProviderIds::len);
        if held + added > INLINE_PROVIDERS {
            self.active
                .entry(dependent)
                .or_default()
                .reserve_exact(added);
        }
    }

    /// Record one active dependency, deduplicating repeated reads.
    pub(crate) fn register(&mut self, dependent: ElementId, provider: ElementId) {
        let providers = self.active.entry(dependent).or_default();
        if !providers.contains(&provider) {
            providers.push(provider);
        }
    }

    /// Append the providers `dependent` currently depends on to `into`. Used
    /// by the build drain to reset the dependent's masks before re-deriving
    /// them from the build's reads (ADR-0074 §5.5 reset-on-build); the drain
    /// keeps `into` across builds.
    pub(crate) fn copy_providers_into(
        &self,
        dependent: ElementId,
        into: &mut smallvec::SmallVec<[ElementId; 8]>,
    ) {
        if let Some(providers) = self.active.get(&dependent) {
            into.extend_from_slice(providers);
        }
    }

    /// Remove an active dependency from the reverse index.
    ///
    /// Used when a provider itself unmounts and releases its forward map, and
    /// by the build drain when reset-on-build prunes a provider the dependent's
    /// latest build no longer read.
    pub(crate) fn unregister(&mut self, dependent: ElementId, provider: ElementId) {
        let Some(providers) = self.active.get_mut(&dependent) else {
            return;
        };
        providers.retain(|candidate| *candidate != provider);
        if providers.is_empty() {
            self.active.remove(&dependent);
        }
    }

    /// Detach an element from every provider while retaining the lifecycle fact
    /// that a reactivation must run `didChangeDependencies`.
    pub(crate) fn deactivate(&mut self, dependent: ElementId) -> ProviderIds {
        let providers = self.active.remove(&dependent).unwrap_or_default();
        let lifecycle_miss = self.lifecycle_misses.remove(&dependent);
        let build_miss = self.build_misses.remove(&dependent);
        if !providers.is_empty() || lifecycle_miss || build_miss {
            self.inactive_with_dependencies.insert(dependent);
        }
        providers
    }

    /// Complete permanent teardown and return any still-active providers.
    pub(crate) fn unmount(&mut self, dependent: ElementId) -> ProviderIds {
        self.inactive_with_dependencies.remove(&dependent);
        self.lifecycle_misses.remove(&dependent);
        self.build_misses.remove(&dependent);
        self.active.remove(&dependent).unwrap_or_default()
    }

    /// Consume the reactivation marker.
    pub(crate) fn activate(&mut self, dependent: ElementId) -> bool {
        self.inactive_with_dependencies.remove(&dependent)
    }

    /// Whether `dependent` read an inherited value, found or not: its
    /// lookups depend on what its ancestors publish.
    pub(crate) fn reads_inherited(&self, dependent: ElementId) -> bool {
        self.active.contains_key(&dependent)
            || self.lifecycle_misses.contains(&dependent)
            || self.build_misses.contains(&dependent)
    }
}

impl super::BuildOwner {
    /// After `id`'s build: if it published another set of types than the one
    /// its node's scope names (ADR-0322 §5), re-derive the scope there and
    /// down the subtree, and wake every descendant that read an inherited
    /// value, since the provider it resolves may have moved. A first build
    /// publishes before any child exists, so that one touches one node.
    pub(super) fn refresh_provided_scope(
        &mut self,
        tree: &mut crate::tree::ElementTree,
        id: ElementId,
    ) {
        let scope_stale = tree
            .get_mut(id)
            .is_some_and(|node| node.element_mut().take_provided_scope_stale());
        if !scope_stale {
            return;
        }
        for (descendant, depth) in tree.refresh_provided_scope(id, &self.child_manager_registry) {
            if self.inherited_dependencies.reads_inherited(descendant) {
                self.pending_dependency_changes.insert(descendant);
                self.schedule_build_for(descendant, depth, crate::RebuildReason::DependencyChange);
            }
        }
    }
}
