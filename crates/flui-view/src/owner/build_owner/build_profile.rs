//! What each view of a window builds while somebody measures it: how often, why, for how long,
//! and what keeps it from being skipped.
//!
//! A [`BuildProfile`] counts from the moment [`BuildOwner::profile_builds`] hands it out until
//! its last handle is dropped, so a measurement that ends early leaves nothing on. A build with
//! no profile alive pays one check of a list and is not timed.
//!
//! Views are told apart by their type and the place they were created at, both fixed in the
//! program's text, so a profile's size does not grow with how long it counts.

use std::any::TypeId;
use std::cell::RefCell;
use std::panic::Location;
use std::rc::{Rc, Weak};

use flui_foundation::RebuildReasons;
use flui_foundation::panic::catch;
use flui_foundation::work_track::{SubjectKey, WorkKind, WorkTrack};
use rustc_hash::FxHashMap;
use smallvec::SmallVec;
use web_time::{Duration, Instant};

use super::BuildOwner;
use crate::owner::RebuildReason;
use crate::view::ElementBase;

/// What each view of one window built since the profile was asked for.
#[derive(Debug, Default)]
pub struct BuildProfile {
    views: RefCell<FxHashMap<ViewSite, ViewBuilds>>,
}

/// A view as the profile tells it from the others: its type, and where it was created when its
/// build of the program keeps that.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct ViewSite {
    view_type: TypeId,
    created_at: Option<&'static Location<'static>>,
}

/// The builds of every element of one view, created at one place.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct ViewBuilds {
    /// The view's [`type_name`](core::any::type_name).
    pub view: &'static str,
    /// Where the view was created, for one that records it
    /// ([`View::creation_site`](crate::View::creation_site)).
    pub created_at: Option<&'static Location<'static>>,
    /// Builds that ran to completion, first ones included.
    pub builds: u64,
    /// Times a parent handed the element an equal view that built nothing: one handed to an
    /// element that builds in that pass for a reason of its own is not counted.
    pub skips: u64,
    /// The time its builds took, `did_change_dependencies` before them included. What its children
    /// built is counted at the children. Comparing it with the view before, `did_update_view` and
    /// its render object's update run while its parent's children are reconciled, and are in no
    /// view's time.
    pub time: Duration,
    /// What keeps two of its views from being compared, so that each build of its parent builds
    /// it too ([`View::uncompared`](crate::View::uncompared)).
    pub uncompared: Option<&'static str>,
    by_reason: [u64; RebuildReason::COUNT],
}

impl ViewBuilds {
    fn new(element: &dyn ElementBase) -> Self {
        Self {
            view: element.view_type_name(),
            created_at: element.creation_site().location(),
            builds: 0,
            skips: 0,
            time: Duration::ZERO,
            // The view's own code: a panic in it costs the name alone.
            uncompared: catch(|| element.uncompared()).ok().flatten(),
            by_reason: [0; RebuildReason::COUNT],
        }
    }

    /// What the builds ran for, each cause with the number of builds that carried it. One build
    /// can carry several.
    pub fn causes(&self) -> impl Iterator<Item = (RebuildReason, u64)> + '_ {
        RebuildReason::ALL
            .into_iter()
            .zip(self.by_reason)
            .filter(|&(_, builds)| builds > 0)
    }
}

impl BuildProfile {
    /// The views that built or were skipped so far, in no order.
    #[must_use]
    pub fn views(&self) -> Vec<ViewBuilds> {
        self.views.borrow().values().cloned().collect()
    }

    fn count(&self, element: &dyn ElementBase, count: impl FnOnce(&mut ViewBuilds)) {
        let site = ViewSite {
            view_type: element.view_type_id(),
            created_at: element.creation_site().location(),
        };
        if let Some(view) = self.views.borrow_mut().get_mut(&site) {
            count(view);
            return;
        }
        // The view's own code says what keeps it from being compared: nothing is borrowed.
        let mut view = ViewBuilds::new(element);
        count(&mut view);
        self.views.borrow_mut().insert(site, view);
    }
}

/// What measures a window's builds now: the profiles that count them, and the track that keeps
/// their order.
#[derive(Debug, Default)]
pub(crate) struct BuildProfiles {
    profiles: RefCell<SmallVec<[Weak<BuildProfile>; 1]>>,
    /// The time line a perf span keeps of this window, where one does (ADR-0603 §2).
    track: RefCell<Weak<WorkTrack>>,
}

impl BuildProfiles {
    fn add(&self) -> Rc<BuildProfile> {
        let profile = Rc::new(BuildProfile::default());
        let mut profiles = self.profiles.borrow_mut();
        profiles.retain(|earlier| earlier.strong_count() > 0);
        profiles.push(Rc::downgrade(&profile));
        profile
    }

    /// Whether somebody holds a profile.
    fn are_held(&self) -> bool {
        self.profiles
            .borrow()
            .iter()
            .any(|profile| profile.strong_count() > 0)
    }

    /// When a build that starts now started, for [`Self::built`] and [`Self::tracked`]; `None`
    /// when nobody measures. One reading serves the totals and the time line, so the two agree.
    pub(super) fn start(&self) -> Option<Instant> {
        (self.are_held() || self.track.borrow().strong_count() > 0).then(Instant::now)
    }

    /// The build of `element` that began at `started` ended after `time`, by returning or by a
    /// panic that was caught: the time line takes it either way.
    pub(super) fn tracked(&self, element: &dyn ElementBase, started: Instant, time: Duration) {
        let Some(track) = self.track.borrow().upgrade() else {
            return;
        };
        let created_at = element.creation_site().location();
        let subject = track.subject(
            SubjectKey::Type(element.view_type_id(), created_at),
            element.view_type_name(),
            created_at,
        );
        track.record(WorkKind::Build, subject, started, time);
    }

    /// `element` built for `reasons` in `time`.
    #[cold]
    #[inline(never)]
    pub(super) fn built(&self, element: &dyn ElementBase, reasons: RebuildReasons, time: Duration) {
        self.each(|profile| {
            profile.count(element, |view| {
                view.builds = view.builds.saturating_add(1);
                view.time = view.time.saturating_add(time);
                for reason in reasons.iter() {
                    if let Some(count) = view.by_reason.get_mut(usize::from(reason as u8)) {
                        *count = count.saturating_add(1);
                    }
                }
            });
        });
    }

    /// `element` was handed a view equal to the one it holds, which builds nothing unless the
    /// element is to build anyway.
    pub(crate) fn skipped(&self, element: &dyn ElementBase) {
        if !self.are_held() || element.is_dirty() {
            return;
        }
        self.each(|profile| {
            profile.count(element, |view| view.skips = view.skips.saturating_add(1));
        });
    }

    /// Counts in each profile somebody holds, with the list free: a view's own code runs in it.
    fn each(&self, count: impl Fn(&BuildProfile)) {
        let held: SmallVec<[Rc<BuildProfile>; 1]> = self
            .profiles
            .borrow()
            .iter()
            .filter_map(Weak::upgrade)
            .collect();
        for profile in &held {
            count(profile);
        }
    }
}

impl BuildOwner {
    /// Starts to count what each view of this owner's tree builds, until the profile is dropped.
    #[must_use = "a dropped profile counts nothing"]
    pub fn profile_builds(&self) -> Rc<BuildProfile> {
        self.build_profiles.add()
    }

    /// Writes each build of this owner's tree into `track` while a strong handle of it lives
    /// (ADR-0603 §2). A window has one time line: a later track takes the place of an earlier one.
    pub fn track_work(&self, track: &Rc<WorkTrack>) {
        *self.build_profiles.track.borrow_mut() = Rc::downgrade(track);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A measurement that ended leaves nothing on and nothing behind, though no view built since.
    #[test]
    fn a_dropped_profile_is_forgotten() {
        let profiles = BuildProfiles::default();
        assert!(profiles.start().is_none());
        for _ in 0..100 {
            let profile = profiles.add();
            assert!(profiles.start().is_some());
            drop(profile);
            assert!(profiles.start().is_none(), "no build is timed for nobody");
        }
        assert_eq!(profiles.profiles.borrow().len(), 1);
    }
}
