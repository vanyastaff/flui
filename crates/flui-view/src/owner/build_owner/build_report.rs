//! What the build owner built and its tree mounted: the report of the last build pass, and the
//! running totals since the owner was made.

use std::cell::Cell;

use super::BuildOwner;
use crate::owner::RebuildReason;
use flui_foundation::RebuildReasons;

/// How many elements a frame may build and leave its room to the next one. The first frame of a page
/// builds all of it, and that room would be 16 bytes for each element from then on.
const KEPT_BUILDS: usize = 1024;

/// Per-cause rebuild counters for one `build_scope`, indexed by the
/// `RebuildReason` discriminant (`#[repr(u8)]`), sized by `RebuildReason::COUNT`
/// so a new variant grows the table with it.
#[derive(Debug, Default)]
pub(super) struct FrameBuildCounts {
    /// Which causes appeared this frame — the bitset is also the stable
    /// iteration order for the report.
    seen: Option<RebuildReasons>,
    counts: [usize; RebuildReason::COUNT],
    /// The distinct elements this pass built. Counted, so that the set that tells them apart can go
    /// before the report is read.
    elements_built: usize,
    /// Every completed build this frame, re-entries included.
    builds_run: usize,
    /// The tree's mount and unmount totals when the report was last reset, so
    /// the report's own figures are what the tree did since.
    mounted_at_reset: u64,
    unmounted_at_reset: u64,
    /// The builds of every pass before this one, folded in when a pass is reset; the current
    /// pass is added when the totals are read. A build bumps only the pass's own counters, so
    /// the totals cost the build loop nothing.
    passes_before: BuildTotals,
}

impl FrameBuildCounts {
    /// Fold this pass into [`Self::passes_before`] and start the next one.
    fn clear(&mut self, elements: &ElementCounts) {
        self.passes_before = self.totals();
        self.elements_built = 0;
        self.seen = None;
        self.counts = [0; RebuildReason::COUNT];
        self.builds_run = 0;
        self.mounted_at_reset = elements.mounted.get();
        self.unmounted_at_reset = elements.unmounted.get();
    }

    /// The builds of every pass so far, this one included. The mount and unmount figures are left at
    /// the folded ones; the owner reads them from its [`ElementCounts`].
    fn totals(&self) -> BuildTotals {
        let widen = |count: usize| u64::try_from(count).unwrap_or(u64::MAX);
        let mut totals = self.passes_before;
        totals.elements_built = totals
            .elements_built
            .saturating_add(widen(self.elements_built));
        totals.builds_run = totals.builds_run.saturating_add(widen(self.builds_run));
        for (total, &count) in totals.by_reason.iter_mut().zip(&self.counts) {
            *total = total.saturating_add(widen(count));
        }
        if let Some(seen) = self.seen {
            match &mut totals.reasons {
                Some(reasons) => reasons.merge(seen),
                None => totals.reasons = Some(seen),
            }
        }
        totals
    }

    /// A build ran to completion for `reasons`, the `first` of its element this pass or a later one.
    pub(super) fn record_build(&mut self, first: bool, reasons: RebuildReasons) {
        self.elements_built += usize::from(first);
        self.builds_run += 1;
        for reason in reasons.iter() {
            self.record(reason);
        }
    }

    fn record(&mut self, reason: RebuildReason) {
        let index = reason as u8 as usize;
        debug_assert!(
            index < self.counts.len(),
            "BUG: RebuildReason outgrew the counter table"
        );
        if let Some(slot) = self.counts.get_mut(index) {
            *slot += 1;
        }
        match &mut self.seen {
            Some(seen) => seen.insert(reason),
            None => self.seen = Some(RebuildReasons::from_reason(reason)),
        }
    }

    /// Each cause seen this frame with its count, in stable diagnostic-name order.
    fn reasons(&self) -> impl Iterator<Item = (RebuildReason, usize)> + '_ {
        self.seen
            .into_iter()
            .flat_map(RebuildReasons::iter)
            .map(|reason| {
                (
                    reason,
                    self.counts.get(reason as u8 as usize).copied().unwrap_or(0),
                )
            })
    }
}

/// How many elements the owner's tree has mounted and unmounted since the owner was made: bumped
/// by the tree where a node enters and leaves its slab, whichever kind of element it holds and
/// whichever path put it there. A node whose mount panicked and that the tree discarded counts
/// once each way.
#[derive(Debug, Default)]
pub(crate) struct ElementCounts {
    mounted: Cell<u64>,
    unmounted: Cell<u64>,
}

impl ElementCounts {
    /// A node entered the tree's slab.
    pub(crate) fn mounted_one(&self) {
        self.mounted.set(self.mounted.get().saturating_add(1));
    }

    /// A node left the tree's slab.
    pub(crate) fn unmounted_one(&self) {
        self.unmounted.set(self.unmounted.get().saturating_add(1));
    }
}

/// Per-frame rebuild telemetry, see [`BuildOwner::last_frame_build_report`].
#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[non_exhaustive]
pub struct FrameBuildReport {
    /// Distinct elements rebuilt in the most recent widget draw frame or
    /// explicit `build_scope`.
    pub elements_built: usize,
    /// Every build run this frame, re-entries included.
    ///
    /// Equal to [`elements_built`](Self::elements_built) unless an element
    /// built more than once in the frame — a self-rescheduling build or an
    /// A↔B ping-pong, which the distinct count cannot show.
    pub builds_run: usize,
    /// Rebuilt-element count per cause, in stable diagnostic-name order.
    pub by_reason: Vec<(RebuildReason, usize)>,
    /// Elements the tree mounted since the report was reset.
    pub elements_mounted: usize,
    /// Elements the tree unmounted since the report was reset.
    pub elements_unmounted: usize,
}

impl FrameBuildReport {
    /// How many rebuilt elements carried `reason`.
    #[must_use]
    pub fn count(&self, reason: RebuildReason) -> usize {
        self.by_reason
            .iter()
            .find(|(candidate, _)| *candidate == reason)
            .map_or(0, |(_, count)| *count)
    }
}

/// What a build owner has built, and its tree mounted and unmounted, since the owner was made.
///
/// The [frame report](FrameBuildReport) starts again at every build pass, so a frame that builds
/// twice (a focus repair that rebuilds within the frame) keeps only its second pass there. These
/// totals lose nothing: a harness reads them on both sides of what it measures, however many
/// frames and passes that ran, and takes the difference with
/// [`report_since_into`](Self::report_since_into).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub struct BuildTotals {
    /// Elements built, each counted once in every pass that built it: the sum of each pass's
    /// [`FrameBuildReport::elements_built`].
    pub elements_built: u64,
    /// Every build run, re-entries included.
    pub builds_run: u64,
    /// Elements the tree mounted.
    pub elements_mounted: u64,
    /// Elements the tree unmounted.
    pub elements_unmounted: u64,
    /// The causes any build carried, which orders the per-cause split of a report.
    reasons: Option<RebuildReasons>,
    /// Builds per cause, indexed by the `RebuildReason` discriminant.
    by_reason: [u64; RebuildReason::COUNT],
}

impl BuildTotals {
    /// How many builds carried `reason`.
    #[must_use]
    pub fn count(&self, reason: RebuildReason) -> u64 {
        self.by_reason
            .get(reason as u8 as usize)
            .copied()
            .unwrap_or(0)
    }

    /// Write what was built and mounted between `before` and these totals over `report`: each
    /// figure the difference of the two readings, and the per-cause split every cause whose count
    /// moved, in stable diagnostic-name order. The split reuses `report`'s storage, so a `report`
    /// with room for [`RebuildReason::COUNT`] causes is written without asking anything of the
    /// heap.
    ///
    /// `before` is an earlier reading of the same owner; a later one saturates each figure at
    /// zero.
    pub fn report_since_into(&self, before: &Self, report: &mut FrameBuildReport) {
        let since = |after: u64, before: u64| {
            usize::try_from(after.saturating_sub(before)).unwrap_or(usize::MAX)
        };
        report.elements_built = since(self.elements_built, before.elements_built);
        report.builds_run = since(self.builds_run, before.builds_run);
        report.elements_mounted = since(self.elements_mounted, before.elements_mounted);
        report.elements_unmounted = since(self.elements_unmounted, before.elements_unmounted);
        report.by_reason.clear();
        report.by_reason.extend(
            self.reasons
                .into_iter()
                .flat_map(RebuildReasons::iter)
                .map(|reason| (reason, since(self.count(reason), before.count(reason))))
                .filter(|&(_, count)| count > 0),
        );
    }
}

impl BuildOwner {
    /// What the most recent widget draw frame or explicit `build_scope`
    /// rebuilt: the number of distinct elements built this frame and, per
    /// [`RebuildReason`], how many of them
    /// carried that cause (an element scheduled for two reasons counts once in
    /// `elements_built` and once under each reason), and the elements the tree
    /// mounted and unmounted since. Reset at every
    /// `build_scope` and every binding draw frame, including a clean one.
    /// A pump that produces no draw frame leaves the previous report intact.
    pub fn last_frame_build_report(&self) -> FrameBuildReport {
        let mut report = FrameBuildReport::default();
        self.last_frame_build_report_into(&mut report);
        report
    }

    /// Write [`last_frame_build_report`](Self::last_frame_build_report) over `report`, reusing
    /// its `by_reason` storage: a `report` with room for [`RebuildReason::COUNT`] causes is
    /// written without asking anything of the heap, so a harness that reads every frame keeps
    /// its reading out of the allocations it measures.
    pub fn last_frame_build_report_into(&self, report: &mut FrameBuildReport) {
        let counts = &self.frame_builds;
        let since = |after: u64, before: u64| {
            usize::try_from(after.saturating_sub(before)).unwrap_or(usize::MAX)
        };
        report.elements_built = counts.elements_built;
        report.builds_run = counts.builds_run;
        report.elements_mounted = since(self.element_counts.mounted.get(), counts.mounted_at_reset);
        report.elements_unmounted = since(
            self.element_counts.unmounted.get(),
            counts.unmounted_at_reset,
        );
        report.by_reason.clear();
        report.by_reason.extend(counts.reasons());
    }

    /// Everything this owner has built, and its tree mounted and unmounted, since the owner was
    /// made. Two readings bracket the work between them, as [`BuildTotals`] says.
    #[must_use]
    pub fn build_totals(&self) -> BuildTotals {
        BuildTotals {
            elements_mounted: self.element_counts.mounted.get(),
            elements_unmounted: self.element_counts.unmounted.get(),
            ..self.frame_builds.totals()
        }
    }

    /// Start a fresh telemetry report without routing or draining build work.
    /// A clean binding frame still owns an empty report; lazy child service
    /// later in that frame may add its builds to it.
    pub(crate) fn clear_frame_build_report(&mut self) {
        self.frame_builds.clear(&self.element_counts);
        self.built_this_frame.clear();
        self.reentered_this_frame.clear();
    }

    /// Forgets which elements the frame built, once no build of it can follow: only a build asks,
    /// to tell a first one from a re-entry. The report keeps their number.
    ///
    /// A frame that built more than [`KEPT_BUILDS`] gives its room back here and not at the next
    /// one, which an application at rest does not reach.
    pub(crate) fn end_frame_builds(&mut self) {
        if self.built_this_frame.len() > KEPT_BUILDS {
            self.built_this_frame.clear_keeping(KEPT_BUILDS);
            self.reentered_this_frame.clear_keeping(KEPT_BUILDS);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flui_foundation::ElementId;

    /// The set that tells a first build from a re-entry goes with the frame when it is a large one,
    /// and the report still says how many elements the frame built.
    #[test]
    fn the_report_keeps_its_number_when_the_frame_forgets_its_elements() {
        for (built, forgotten) in [(KEPT_BUILDS, false), (KEPT_BUILDS + 1, true)] {
            let mut owner = BuildOwner::new();
            let reasons = RebuildReasons::from_reason(RebuildReason::InitialMount);
            for id in (1..=built).map(ElementId::new).chain([ElementId::new(1)]) {
                let first = owner.built_this_frame.insert(id);
                owner.frame_builds.record_build(first, reasons);
            }

            owner.end_frame_builds();

            assert_eq!(owner.built_this_frame.is_empty(), forgotten, "{built}");
            let report = owner.last_frame_build_report();
            assert_eq!(report.elements_built, built);
            assert_eq!(report.builds_run, built + 1);
        }
    }
}
