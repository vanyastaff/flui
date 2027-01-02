//! [`AnimationRegistryScope`]: the shared frame registry handed to a subtree.

use flui_animation::AnimationRegistry;
use flui_foundation::CreationSite;

use crate::impl_inherited_view;
use crate::prelude::*;

/// Provides a shared [`AnimationRegistry`] to its descendant implicitly-animated
/// widgets.
///
/// A binding (or a test harness) wraps the application subtree in
/// `AnimationRegistryScope::new(binding.animation_registry(), child)`. Every implicitly-animated
/// widget below (`AnimatedOpacity`, …) acquires this registry in `init_state`
/// through [`AnimationRegistryScope::maybe_of`] and creates an owning controller in it, so
/// the binding's frame advances all of them on the same clock (a virtual one
/// under a headless host, so deterministically, with no `thread::sleep`).
///
/// FLUI is non-singleton, so there is no ambient ticker owner: the registry is
/// handed down explicitly as inherited data, scoped to a subtree.
///
/// Without a registry, finite animations settle through the common unbound
/// policy; infinite repeats park until a registry is provided. Gesture
/// ownership is stricter and unrelated: gesture widgets require their
/// presentation's `GestureArenaScope`.
///
/// Replacing the registry notifies retained states, which rebind their owning
/// controllers in `did_change_dependencies` without restarting accepted motion.
#[derive(Clone)]
pub struct AnimationRegistryScope {
    /// The shared registry handed to descendants. Cloning the scope clones this
    /// `Rc`-backed handle, so all clones observe the same registry.
    animation_registry: Option<AnimationRegistry>,
    /// The wrapped subtree the registry is provided to.
    child: BoxedView,
    site: CreationSite,
}

impl AnimationRegistryScope {
    /// Read the subtree's registry while registering a lifecycle dependency.
    /// Rebind owned animations from init_state and did_change_dependencies.
    #[must_use]
    pub fn maybe_of(ctx: &dyn LifecycleContext) -> Option<AnimationRegistry> {
        ctx.depend_on::<Self, _>(|scope| scope.animation_registry.clone())
            .flatten()
    }

    /// Whether a state holding `current` still holds the subtree's registry
    /// `incoming`: both absent, or one registry. A state rebinds only when
    /// this is false, so a fresh clone of the same registry restarts nothing.
    pub fn same_registry(
        current: Option<&AnimationRegistry>,
        incoming: Option<&AnimationRegistry>,
    ) -> bool {
        match (current, incoming) {
            (None, None) => true,
            (Some(current), Some(incoming)) => current.is_same(incoming),
            _ => false,
        }
    }

    /// Wrap `child` in a scope that provides `animation_registry` to its descendants.
    #[must_use]
    #[track_caller]
    pub fn new(animation_registry: AnimationRegistry, child: impl IntoView) -> Self {
        Self {
            animation_registry: Some(animation_registry),
            child: BoxedView::new(child.into_view()),
            site: CreationSite::here(),
        }
    }

    /// The shared registry this scope provides — what a descendant implicitly-
    /// animated widget reads in `init_state` to register its controller against.
    #[must_use]
    pub fn animation_registry(&self) -> Option<&AnimationRegistry> {
        self.animation_registry.as_ref()
    }

    /// Provide a subtree with no frame registry. Finite animations settle.
    #[must_use]
    #[track_caller]
    pub fn detached(child: impl IntoView) -> Self {
        Self {
            animation_registry: None,
            child: BoxedView::new(child.into_view()),
            site: CreationSite::here(),
        }
    }
}

impl std::fmt::Debug for AnimationRegistryScope {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AnimationRegistryScope")
            .field("animation_registry", &self.animation_registry)
            .finish_non_exhaustive()
    }
}

impl InheritedView for AnimationRegistryScope {
    type Data = Option<AnimationRegistry>;

    fn data(&self) -> &Self::Data {
        &self.animation_registry
    }

    fn child(&self) -> &BoxedView {
        &self.child
    }

    fn update_should_notify(&self, old: &Self) -> bool {
        !Self::same_registry(
            old.animation_registry.as_ref(),
            self.animation_registry.as_ref(),
        )
    }
}

impl_inherited_view!(AnimationRegistryScope, site = site);
