//! `PresentationForest` — the insertion-ordered collection of
//! [`PresentationState`]s one `UiRuntime` owns (ADR-0043 §1).
//!
//! A UI runtime holds any number of presentations:
//! `UiRuntime::install_presentation` is the production entry point
//! that assembles and installs a second (third, ...) presentation sharing
//! this UI runtime's `GlobalKeyScope` and dispatch handles, with its own real
//! `WindowRegistry` mapping (`runner/owner_dispatch.rs::install_presentation_alongside`).
//! Opening a genuinely independent, unrelated window still installs a second
//! UI runtime (`AppRuntime`'s `UiRuntimeId`-keyed map) — this forest is for windows
//! that share one UI runtime's GlobalKey scope, focus arbitration, and scheduler.
//!
//! Iteration order is insertion (mount) order: a plain `Vec`, never
//! reordered. Pump, reassemble fan-out, and the composite registry all rely
//! on this — see their own docs for why mount order is the observable
//! contract, not an implementation accident.

use flui_foundation::PresentationId;
use flui_view::__runtime::GlobalKeyRegistryComposite;

use super::presentation::PresentationState;

/// The insertion-ordered set of presentations one `UiRuntime` owns.
pub(crate) struct PresentationForest {
    presentations: Vec<PresentationState>,
    /// Cached composite `GlobalKey` registry spanning every presentation in
    /// mount order; rebuilt only on structural forest mutations so
    /// `UiRuntime::enter` is O(1) with zero allocations for multi-presentation
    /// runtimes.
    global_keys: GlobalKeyRegistryComposite,
}

impl std::fmt::Debug for PresentationForest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_list()
            .entries(self.presentations.iter().map(PresentationState::id))
            .finish()
    }
}

impl PresentationForest {
    pub(crate) fn reserve_presentation(&mut self) {
        self.presentations.reserve(1);
    }

    pub(crate) fn take_all(&mut self) -> Vec<PresentationState> {
        let taken = std::mem::take(&mut self.presentations);
        self.global_keys = GlobalKeyRegistryComposite::assemble(std::iter::empty());
        taken
    }
    /// Construct a forest holding exactly one presentation — every UI runtime's
    /// starting shape; [`Self::install`] grows it from there.
    pub(crate) fn single(presentation: PresentationState) -> Self {
        let global_keys =
            GlobalKeyRegistryComposite::assemble(std::iter::once(presentation.widgets()));
        Self {
            presentations: vec![presentation],
            global_keys,
        }
    }

    /// Install another presentation into this forest.
    ///
    /// Production entry point: `UiRuntime::install_presentation` is the
    /// UI runtime-level caller, and `runner/owner_dispatch.rs::install_presentation_alongside`
    /// is the caller that also mints this presentation's real
    /// `WindowRegistry` mapping — the two steps a hosted presentation needs
    /// to be genuinely dispatchable, not just forest-resident.
    pub(crate) fn install(&mut self, presentation: PresentationState) {
        // A presentation installed after a reassemble adopts into the image the others keep
        // (ADR-0394 §2): a view an earlier image's retained closure builds there is behind too.
        #[cfg(feature = "hot-reload")]
        if let Some(first) = self.presentations.first() {
            presentation.widgets().keep_image_of(first.widgets());
        }
        self.presentations.push(presentation);
        self.rebuild_global_keys();
    }

    /// The number of presentations currently installed.
    #[must_use]
    pub(crate) fn len(&self) -> usize {
        self.presentations.len()
    }

    /// This UI runtime's primary (and, until the ratchet lifts, only) production
    /// presentation.
    ///
    /// # Panics
    ///
    /// Panics if the forest is empty — a `UiRuntime` never exists without at
    /// least one presentation; an empty forest is a construction bug, not a
    /// reachable runtime state.
    #[must_use]
    pub(crate) fn primary(&self) -> &PresentationState {
        self.presentations
            .first()
            .expect("BUG: PresentationForest is never empty for a live UiRuntime")
    }

    /// Look up a presentation by its exact generational id.
    ///
    /// Production caller: [`super::ui_runtime::UiRuntime::close_presentation_entered`]'s
    /// step 2–3 phase resolves the presentation to close through this
    /// before removing it via [`Self::remove`] below.
    pub(crate) fn get(&self, id: PresentationId) -> Option<&PresentationState> {
        self.presentations.iter().find(|p| p.id() == id)
    }

    /// Remove and return the presentation with the given id, if present.
    ///
    /// Production caller: [`super::ui_runtime::UiRuntime::close_presentation_entered`]'s
    /// steps 4–6 — the only path today that removes a member from a genuine
    /// `N>1` forest rather than dropping the whole forest at once (the
    /// UI runtime's own `Drop` still does the latter).
    pub(crate) fn remove(&mut self, id: PresentationId) -> Option<PresentationState> {
        let index = self.presentations.iter().position(|p| p.id() == id)?;
        let removed = self.presentations.remove(index);
        self.rebuild_global_keys();
        Some(removed)
    }

    /// The cached composite `GlobalKey` registry spanning all presentations in
    /// mount order.
    #[inline]
    pub(crate) fn global_keys(&self) -> &GlobalKeyRegistryComposite {
        &self.global_keys
    }

    fn rebuild_global_keys(&mut self) {
        self.global_keys = GlobalKeyRegistryComposite::assemble(
            self.presentations.iter().map(PresentationState::widgets),
        );
    }

    /// Iterate every presentation in mount (insertion) order.
    ///
    /// Mount order is the observable contract for pump processing, hot-reload
    /// reassemble fan-out, and the UI runtime composite registry's try-in-order
    /// resolution — never re-sorted or reversed.
    pub(crate) fn iter(&self) -> impl Iterator<Item = &PresentationState> {
        self.presentations.iter()
    }
}
