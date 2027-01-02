//! The loop's record of what each UI runtime runs (ADR-0393 §3).
//!
//! The record decides; it calls nothing. `CodeReload` feeds it what the hook
//! polled and asks it, at each UI runtime's frame boundary, what that UI runtime
//! owes, then does the reassemble and reports the outcome with the hook lent.
//!
//! A reassemble's outcome is the application's (ADR-0394 §4): the record gathers what each UI
//! runtime's frame left behind after it reassembled to a version, and the version's outcome is
//! settled once no UI runtime will add to it ([`Record::take_settled`]).

use flui_foundation::UiRuntimeId;
use flui_view::dev_reload::{CodeVersion, LayoutEpoch, ReloadEvent, Revision};
use rustc_hash::FxHashMap;

/// One event loop's versions: what the application was composed from, the
/// newest version loaded, the revision each UI runtime runs, and the outcomes
/// being gathered.
#[derive(Debug, Default)]
pub(super) struct Record {
    composed_layout: ComposedLayout,
    loaded: Option<CodeVersion>,
    runtimes: FxHashMap<UiRuntimeId, Runs>,
    /// The outcome of each version a UI runtime reassembled to that is not settled yet, oldest
    /// first.
    gathering: Vec<Gathering>,
}

/// The outcome of the reassembles to one version, as the UI runtimes report it.
#[derive(Debug)]
struct Gathering {
    version: CodeVersion,
    /// The view types the frames that reported left behind, each named once, in the order they
    /// were reported.
    behind: Vec<&'static str>,
    /// A UI runtime that reassembled to the version will never report it: its walk was lost
    /// (ADR-0394 §2), so the outcome is not reported at all, as the process would not have
    /// reported it alone.
    lost: bool,
}

/// What the UI runtimes did with a version, once each of them that reassembled to it reported:
/// the view types still behind, across every UI runtime, each named once.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct VersionOutcome {
    pub(super) version: CodeVersion,
    pub(super) behind: Vec<&'static str>,
}

/// The layout the running application was composed from.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum ComposedLayout {
    /// Composed before the loop saw any version: the first version reported
    /// is taken as the one it was composed from.
    #[default]
    Unversioned,
    /// Composed from a build of this layout.
    Layout(LayoutEpoch),
    /// A restart composed nothing: no version reassembles until a later one
    /// composes an application.
    Nothing,
}

#[derive(Debug, Clone, Copy, Default)]
struct Runs {
    /// The revision the UI runtime's tree was built or reassembled from;
    /// `None` before the loop saw one.
    revision: Option<Revision>,
    /// The version the UI runtime reassembled to whose outcome it has not reported yet.
    owes: Option<PendingReload>,
}

/// A reassemble's outcome a UI runtime owes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct PendingReload {
    version: CodeVersion,
    /// The walk that names what is behind started: one that panicked is not started again.
    walking: bool,
}

/// What a UI runtime owes at its frame boundary.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Due {
    Nothing,
    /// Reassemble to this version, and report it as reassembled.
    Reassemble(CodeVersion),
}

impl Record {
    /// What one poll reported: the version loaded. `Some` is the version a
    /// restart is due for, because its layout is not the one the application
    /// was composed from.
    pub(super) fn report(&mut self, event: ReloadEvent) -> Option<CodeVersion> {
        let ReloadEvent::Loaded(version) = event else {
            return None;
        };
        if self.loaded == Some(version) {
            return None;
        }
        self.loaded = Some(version);
        match self.composed_layout {
            ComposedLayout::Unversioned => {
                self.composed_layout = ComposedLayout::Layout(version.layout);
                None
            }
            ComposedLayout::Layout(layout) if layout == version.layout => None,
            ComposedLayout::Layout(_) | ComposedLayout::Nothing => Some(version),
        }
    }

    /// A restart composed the application from a build of `layout`, from the
    /// code loaded now: every UI runtime in the record was built by that
    /// composition and runs that code, and later versions of the layout
    /// reassemble.
    #[cfg_attr(
        all(target_os = "ios", not(test)),
        expect(dead_code, reason = "only the desktop runner restarts in the process")
    )]
    pub(super) fn composed_from(&mut self, layout: LayoutEpoch) {
        self.composed_layout = ComposedLayout::Layout(layout);
        let current = self.current();
        let mut lost = Vec::new();
        for runs in self.runtimes.values_mut() {
            lost.extend(
                runs.owes
                    .take()
                    .filter(|pending_reload| pending_reload.walking),
            );
            runs.revision = current;
        }
        for pending_reload in lost {
            self.gathering_of(pending_reload.version).lost = true;
        }
    }

    /// The restart for the version [`report`](Self::report) returned composed
    /// no application.
    pub(super) fn restart_failed(&mut self) {
        self.composed_layout = ComposedLayout::Nothing;
    }

    /// A UI runtime whose tree was just built, from the code loaded now. A UI
    /// runtime already recorded keeps its record.
    pub(super) fn mounted(&mut self, runtime: UiRuntimeId) {
        let current = self.current();
        self.runtimes.entry(runtime).or_insert(Runs {
            revision: current,
            owes: None,
        });
    }

    /// What `runtime` owes at this frame boundary, recorded as done: a version
    /// of the composed layout it does not run yet.
    pub(super) fn due(&mut self, runtime: UiRuntimeId) -> Due {
        self.mounted(runtime);
        let reassembling = self.reassembling();
        let runs = self
            .runtimes
            .get_mut(&runtime)
            .expect("BUG: `mounted` just recorded the UI runtime");
        match reassembling {
            Some(version) if runs.revision != Some(version.revision) => {
                runs.revision = Some(version.revision);
                Due::Reassemble(version)
            }
            _ => Due::Nothing,
        }
    }

    /// `runtime` reassembled to `version` and owes its outcome, which its frame settles: the
    /// outcome of `version` waits for it. An outcome it still owed is lost, since the walk that
    /// would have named it panicked, and so is the version's outcome that waited for it.
    pub(super) fn reassembled(&mut self, runtime: UiRuntimeId, version: CodeVersion) {
        self.mounted(runtime);
        let runs = self
            .runtimes
            .get_mut(&runtime)
            .expect("BUG: `mounted` just recorded the UI runtime");
        let lost = runs.owes.replace(PendingReload {
            version,
            walking: false,
        });
        if let Some(lost) = lost {
            self.gathering_of(lost.version).lost = true;
        }
        let _: &mut Gathering = self.gathering_of(version);
    }

    /// The version whose outcome `runtime` owes, taken for the walk that names what is behind:
    /// `None` when it owes none, or the walk already started, as one that panicked did.
    pub(super) fn walk_owed(&mut self, runtime: UiRuntimeId) -> Option<CodeVersion> {
        let pending_reload = self.runtimes.get_mut(&runtime)?.owes.as_mut()?;
        (!std::mem::replace(&mut pending_reload.walking, true)).then_some(pending_reload.version)
    }

    /// `runtime`'s frame left `behind` after its reassemble to `version`: it adds to the outcome
    /// of `version` and owes it no longer.
    pub(super) fn reported(
        &mut self,
        runtime: UiRuntimeId,
        version: CodeVersion,
        behind: &[&'static str],
    ) {
        if let Some(runs) = self.runtimes.get_mut(&runtime)
            && runs
                .owes
                .is_some_and(|pending_reload| pending_reload.version == version)
        {
            runs.owes = None;
        }
        let gathered = &mut self.gathering_of(version).behind;
        for view in behind {
            if !gathered.contains(view) {
                gathered.push(view);
            }
        }
    }

    /// The outcomes no UI runtime adds to any more, taken, oldest first: no UI runtime owes the
    /// version's outcome, and none will reassemble to it, since each runs it already or a later
    /// version is loaded. A lost outcome is dropped unreported.
    pub(super) fn take_settled(&mut self) -> Vec<VersionOutcome> {
        let mut version_outcomes = Vec::new();
        let mut index = 0;
        while let Some(gathering) = self.gathering.get(index) {
            if self.awaits(gathering.version) {
                index += 1;
                continue;
            }
            let gathering = self.gathering.remove(index);
            if !gathering.lost {
                version_outcomes.push(VersionOutcome {
                    version: gathering.version,
                    behind: gathering.behind,
                });
            }
        }
        version_outcomes
    }

    /// Whether a UI runtime may still add to the outcome of `version`.
    fn awaits(&self, version: CodeVersion) -> bool {
        let reassembling = self.reassembling() == Some(version);
        self.runtimes.values().any(|runs| {
            runs.owes
                .is_some_and(|pending_reload| pending_reload.version == version)
                || (reassembling && runs.revision != Some(version.revision))
        })
    }

    /// The outcome being gathered for `version`, begun if none is.
    fn gathering_of(&mut self, version: CodeVersion) -> &mut Gathering {
        let found = self
            .gathering
            .iter()
            .position(|gathering| gathering.version == version);
        let index = found.unwrap_or_else(|| {
            self.gathering.push(Gathering {
                version,
                behind: Vec::new(),
                lost: false,
            });
            self.gathering.len() - 1
        });
        &mut self.gathering[index]
    }

    /// `runtime` retired: an outcome it owed waits for it no longer, and one whose walk it lost
    /// stays lost.
    pub(super) fn retired(&mut self, runtime: UiRuntimeId) {
        if let Some(pending_reload) = self
            .runtimes
            .remove(&runtime)
            .and_then(|runs| runs.owes)
            .filter(|pending_reload| pending_reload.walking)
        {
            self.gathering_of(pending_reload.version).lost = true;
        }
    }

    /// Whether `runtime` is in the record.
    #[cfg(test)]
    pub(super) fn holds(&self, runtime: UiRuntimeId) -> bool {
        self.runtimes.contains_key(&runtime)
    }

    /// Whether any UI runtime is in the record: one polls the hook at its
    /// frame boundary.
    #[cfg_attr(
        target_os = "ios",
        expect(dead_code, reason = "only the desktop loop polls without a UI runtime")
    )]
    pub(super) fn holds_any(&self) -> bool {
        !self.runtimes.is_empty()
    }

    /// The newest version loaded, of whatever layout.
    pub(super) fn loaded(&self) -> Option<CodeVersion> {
        self.loaded
    }

    /// The loaded version a UI runtime reassembles to: one of the layout the
    /// application was composed from.
    fn reassembling(&self) -> Option<CodeVersion> {
        let version = self.loaded?;
        (self.composed_layout == ComposedLayout::Layout(version.layout)).then_some(version)
    }

    /// The revision a tree built now is built from.
    fn current(&self) -> Option<Revision> {
        self.reassembling().map(|version| version.revision)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn version(layout: u64, revision: u64) -> CodeVersion {
        CodeVersion::new(
            LayoutEpoch::try_new(layout).expect("a test layout is not zero"),
            Revision::try_new(revision).expect("a test revision is not zero"),
        )
    }

    fn runtime(index: usize) -> UiRuntimeId {
        UiRuntimeId::new(index)
    }

    #[test]
    fn the_record_follows_each_order_of_versions() {
        let (a, b) = (runtime(1), runtime(2));
        let mut record = Record::default();
        record.mounted(a);
        assert_eq!(record.due(a), Due::Nothing, "nothing loaded yet");

        assert_eq!(
            record.report(ReloadEvent::Loaded(version(1, 1))),
            None,
            "the first version is the one the application was composed from"
        );
        assert_eq!(record.due(a), Due::Reassemble(version(1, 1)));
        assert_eq!(record.due(a), Due::Nothing, "once");

        record.mounted(b);
        assert_eq!(
            record.due(b),
            Due::Nothing,
            "built from the code loaded now"
        );

        assert_eq!(record.report(ReloadEvent::Loaded(version(1, 2))), None);
        assert_eq!(record.report(ReloadEvent::Loaded(version(1, 3))), None);
        assert_eq!(
            record.due(b),
            Due::Reassemble(version(1, 3)),
            "two versions before a boundary apply once, the latest"
        );
        assert_eq!(record.report(ReloadEvent::Loaded(version(1, 3))), None);
        assert_eq!(record.due(b), Due::Nothing, "a version reported twice");
        assert_eq!(record.due(a), Due::Reassemble(version(1, 3)));

        assert_eq!(record.report(ReloadEvent::Unchanged), None);
        assert_eq!(
            record.due(a),
            Due::Nothing,
            "an unchanged poll owes nothing"
        );

        assert_eq!(
            record.report(ReloadEvent::Loaded(version(2, 4))),
            Some(version(2, 4)),
            "another layout needs a restart"
        );
        assert_eq!(record.due(a), Due::Nothing, "no reassemble across layouts");
        record.restart_failed();
        assert_eq!(
            record.report(ReloadEvent::Loaded(version(1, 5))),
            Some(version(1, 5)),
            "after a failed restart every version restarts"
        );
        assert_eq!(record.due(b), Due::Nothing);

        record.retired(b);
        assert!(!record.holds(b), "a retired UI runtime leaves the record");
    }

    /// `runtime` reaches its boundary, reassembles to what it owes, and its frame leaves `views`
    /// behind.
    fn reassemble_and_report(record: &mut Record, runtime: UiRuntimeId, views: &[&'static str]) {
        let Due::Reassemble(version) = record.due(runtime) else {
            panic!("the UI runtime owes a reassemble");
        };
        record.reassembled(runtime, version);
        assert_eq!(record.walk_owed(runtime), Some(version));
        record.reported(runtime, version, views);
    }

    fn settled(version: CodeVersion, views: &[&'static str]) -> VersionOutcome {
        VersionOutcome {
            version,
            behind: views.to_vec(),
        }
    }

    /// A version's outcome settles once no UI runtime will add to it (ADR-0394 §4): every UI
    /// runtime that runs an older revision reassembled to it and reported, retired, or will
    /// reassemble to a later version instead; one built from it waits for nothing. Its view
    /// types behind are each UI runtime's, each named once.
    #[test]
    fn a_versions_outcome_settles_once_no_ui_runtime_adds_to_it() {
        let (a, b, c) = (runtime(1), runtime(2), runtime(3));
        let mut record = Record::default();
        record.mounted(a);
        record.mounted(b);
        let _ = record.report(ReloadEvent::Loaded(version(1, 1)));

        reassemble_and_report(&mut record, a, &["Root", "Shared"]);
        assert_eq!(record.take_settled(), [], "b will reassemble to it");
        record.mounted(c);
        reassemble_and_report(&mut record, b, &["Shared", "Other"]);
        assert_eq!(
            record.take_settled(),
            [settled(version(1, 1), &["Root", "Shared", "Other"])],
            "c was built from the version; each view type once"
        );
        assert_eq!(record.take_settled(), [], "taken once");

        let _ = record.report(ReloadEvent::Loaded(version(1, 2)));
        reassemble_and_report(&mut record, a, &[]);
        record.retired(b);
        assert_eq!(record.take_settled(), [], "c will reassemble to it");
        let _ = record.report(ReloadEvent::Loaded(version(1, 3)));
        assert_eq!(
            record.take_settled(),
            [settled(version(1, 2), &[])],
            "c reassembles to the later version instead"
        );

        let Due::Reassemble(version_3) = record.due(c) else {
            panic!("c owes the later version");
        };
        record.reassembled(c, version_3);
        assert_eq!(record.take_settled(), [], "c's frame has not ended");
        let _ = record.report(ReloadEvent::Loaded(version(2, 4)));
        assert_eq!(
            record.take_settled(),
            [],
            "a layout change waits for c's frame too"
        );
        record.reported(c, version_3, &["Late"]);
        assert_eq!(
            record.take_settled(),
            [settled(version(1, 3), &["Late"])],
            "a, on version 2, will not reassemble across layouts"
        );
    }

    /// A version settles on its own: a later one no UI runtime adds to is reported while an
    /// earlier one still waits for a deferred frame, which then settles it.
    #[test]
    fn a_later_version_settles_before_an_earlier_one_a_frame_still_owes() {
        let (a, b) = (runtime(1), runtime(2));
        let mut record = Record::default();
        record.mounted(a);
        record.mounted(b);
        assert_eq!(
            record.walk_owed(runtime(9)),
            None,
            "an unknown UI runtime owes nothing"
        );
        let _ = record.report(ReloadEvent::Loaded(version(1, 1)));
        reassemble_and_report(&mut record, a, &[]);
        reassemble_and_report(&mut record, b, &[]);
        assert_eq!(record.take_settled(), [settled(version(1, 1), &[])]);

        let _ = record.report(ReloadEvent::Loaded(version(1, 2)));
        let Due::Reassemble(second) = record.due(a) else {
            panic!("a owes the version");
        };
        // a's frame is deferred: it owes the outcome and has not walked.
        record.reassembled(a, second);
        reassemble_and_report(&mut record, b, &["Second"]);
        let _ = record.report(ReloadEvent::Loaded(version(1, 3)));
        reassemble_and_report(&mut record, b, &["Third"]);
        assert_eq!(record.take_settled(), [], "a will reassemble to the third");

        let _ = record.report(ReloadEvent::Loaded(version(2, 4)));
        assert_eq!(
            record.take_settled(),
            [settled(version(1, 3), &["Third"])],
            "no UI runtime reassembles across layouts, and a owes the second"
        );
        assert_eq!(record.walk_owed(a), Some(second));
        record.reported(a, second, &["First"]);
        assert_eq!(
            record.take_settled(),
            [settled(second, &["Second", "First"])]
        );
    }

    /// A UI runtime whose walk was lost (it panicked) owes its version for good: the version's
    /// outcome waits, and is dropped once that UI runtime reassembles to a later one.
    #[test]
    fn a_lost_walk_drops_its_versions_outcome() {
        let (a, b) = (runtime(1), runtime(2));
        let mut record = Record::default();
        record.mounted(a);
        record.mounted(b);
        let _ = record.report(ReloadEvent::Loaded(version(1, 1)));
        let Due::Reassemble(first) = record.due(a) else {
            panic!("a owes the version");
        };
        record.reassembled(a, first);
        assert_eq!(record.walk_owed(a), Some(first));
        assert_eq!(record.walk_owed(a), None, "a walk starts once");
        reassemble_and_report(&mut record, b, &["Other"]);
        assert_eq!(record.take_settled(), [], "a never reports it");

        let _ = record.report(ReloadEvent::Loaded(version(1, 2)));
        reassemble_and_report(&mut record, a, &[]);
        reassemble_and_report(&mut record, b, &[]);
        assert_eq!(
            record.take_settled(),
            [settled(version(1, 2), &[])],
            "the lost version is dropped unreported"
        );

        // A lost walk stays lost when its UI runtime retires, or a restart builds it anew.
        let _ = record.report(ReloadEvent::Loaded(version(1, 3)));
        for (lose, end) in [(a, Some(b)), (b, None)] {
            let Due::Reassemble(version) = record.due(lose) else {
                panic!("the UI runtime owes the version");
            };
            record.reassembled(lose, version);
            assert_eq!(record.walk_owed(lose), Some(version));
            match end {
                Some(other) => {
                    reassemble_and_report(&mut record, other, &["Other"]);
                    record.retired(lose);
                }
                None => record.composed_from(version.layout),
            }
            assert_eq!(
                record.take_settled(),
                [],
                "the lost version is not reported"
            );
            record.mounted(lose);
            let _ = record.report(ReloadEvent::Loaded(version_after(version)));
        }
    }

    fn version_after(version: CodeVersion) -> CodeVersion {
        CodeVersion::new(
            version.layout,
            Revision::try_new(version.revision.get() + 1).expect("not zero"),
        )
    }
}
