//! What each view of a window built over a perf span: the build owner's
//! [`BuildProfile`], as `perf.stop` reports it.
//!
//! The profile times each build, so it runs only while a span that reports views does. It keeps
//! one entry per view type and place of creation, both fixed in the app's code, and the report
//! names the [`MAX_VIEWS`] costliest at most.

use flui_foundation::ShortSort as _;
use std::cmp::Ordering;
use std::rc::Rc;

use flui_foundation::RebuildReason;
use flui_foundation::inspect::kind_of;
use flui_protocol::perf::{BuildCause, CauseCount, ViewCost};
use flui_view::__runtime::{BuildOwner, BuildProfile, ViewBuilds};

use super::ms;
use crate::presentation::PresentationState;

/// The most views a span reports, whatever `views` asks for.
pub(in crate::ui_runtime) const MAX_VIEWS: usize = 64;

/// How many views a span reports when `views` is absent.
pub(in crate::ui_runtime) const DEFAULT_VIEWS: usize = 10;

/// What a window's views built since a span began.
#[derive(Debug)]
pub(in crate::ui_runtime) struct ViewCosts {
    profile: Rc<BuildProfile>,
    /// How many of them the report names.
    kept: usize,
}

impl ViewCosts {
    /// Counts the builds of `presentation` from now, to report the `asked` costliest views;
    /// `None` when none is asked for, and then no build is timed.
    pub(super) fn start(presentation: &PresentationState, asked: Option<u32>) -> Option<Self> {
        let kept = kept(asked);
        (kept > 0).then(|| Self {
            profile: presentation
                .widgets()
                .with_build_owner(BuildOwner::profile_builds),
            kept,
        })
    }

    /// The views that built, the costliest first.
    pub(super) fn report(&self) -> Vec<ViewCost> {
        let mut views = self.profile.views();
        views.retain(|view| view.builds > 0);
        views.sort_short_by(costlier_first);
        views.truncate(self.kept);
        views.iter().map(cost).collect()
    }
}

/// How many views a report names when `asked` were asked for.
fn kept(asked: Option<u32>) -> usize {
    asked.map_or(DEFAULT_VIEWS, |asked| {
        usize::try_from(asked).map_or(MAX_VIEWS, |asked| asked.min(MAX_VIEWS))
    })
}

/// By the time their builds took, then by how many there were, then by name.
fn costlier_first(one: &ViewBuilds, other: &ViewBuilds) -> Ordering {
    let place = |view: &ViewBuilds| {
        view.created_at
            .map(|at| (at.file(), at.line(), at.column()))
    };
    (other.time, other.builds)
        .cmp(&(one.time, one.builds))
        .then_with(|| (one.view, place(one)).cmp(&(other.view, place(other))))
}

fn cost(view: &ViewBuilds) -> ViewCost {
    let mut cost = ViewCost::new(kind_of(view.view), view.view);
    cost.created_at = view.created_at.map(ToString::to_string);
    cost.builds = view.builds;
    cost.skips = view.skips;
    cost.ms = ms(view.time);
    cost.causes = view
        .causes()
        .map(|(reason, builds)| CauseCount::new(cause(reason), builds))
        .collect();
    cost.uncompared = view.uncompared.map(str::to_owned);
    cost
}

/// `reason` on the wire.
fn cause(reason: RebuildReason) -> BuildCause {
    match reason {
        RebuildReason::InitialMount => BuildCause::InitialMount,
        RebuildReason::ParentUpdate => BuildCause::ParentUpdate,
        RebuildReason::StateChange => BuildCause::StateChange,
        RebuildReason::DependencyChange => BuildCause::DependencyChange,
        RebuildReason::AnimationTick => BuildCause::AnimationTick,
        RebuildReason::AsyncCompletion => BuildCause::AsyncCompletion,
        RebuildReason::LayoutChange => BuildCause::LayoutChange,
        RebuildReason::ChildListChange => BuildCause::ChildListChange,
        RebuildReason::RootChange => BuildCause::RootChange,
        RebuildReason::HotReload => BuildCause::HotReload,
        RebuildReason::SignalChange => BuildCause::SignalChange,
        _ => BuildCause::Unknown,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A cause the tree learns is one the protocol names: both spell it the same.
    #[test]
    fn every_reason_to_rebuild_has_its_name_on_the_wire() {
        for reason in RebuildReason::ALL {
            assert_eq!(cause(reason).name(), reason.as_str());
        }
    }

    #[test]
    fn a_report_names_ten_views_unless_asked_and_never_more_than_the_cap() {
        for (asked, named) in [
            (None, DEFAULT_VIEWS),
            (Some(0), 0),
            (Some(3), 3),
            (Some(65), MAX_VIEWS),
            (Some(u32::MAX), MAX_VIEWS),
        ] {
            assert_eq!(kept(asked), named, "{asked:?}");
        }
    }
}
