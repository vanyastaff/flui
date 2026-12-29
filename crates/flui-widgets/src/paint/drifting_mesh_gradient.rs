//! [`DriftingMeshGradient`]: fills its box with a mesh gradient that sways without end.

use std::iter::zip;
use std::rc::Rc;
use std::time::Duration;

use flui_animation::{Animatable, Animation, ConstantAnimation, MotionPolicy};
use flui_foundation::CreationSite;
use flui_layer::{MeshTrack, RepeatTrack, TrackTime};
use flui_painting::styling::MeshGradient;
use flui_view::environment::MediaQuery;
use flui_view::prelude::{BuildContext, LifecycleContext, StatefulView};
use flui_view::{Child, IntoView, RebuildHandle, ViewState};

use crate::animated::animated_mesh_gradient::MovingMeshView;
use crate::{MotionScope, RepeatingMotion, TickerMode};

/// Fills its bounds with a [`MeshGradient`] that sways between its resting place and others without
/// end, behind its child: a quiet, living background.
///
/// Each [`sway`](Self::sway) takes the points and the colours towards a mesh of its own and back,
/// slowest at both ends. The sways add up, so a few of periods with no common one, such as 7, 11 and
/// 13 seconds, make a motion nobody sees repeat.
///
/// While the frame clock runs at its own rate the whole motion is stated once
/// ([`MeshTrack`]): the raster side draws every frame of it and the tree may sleep. Under a clock
/// slowed or paused the tree moves the mesh. Under reduced motion, under a [`TickerMode`] that is
/// off, and with nothing to drive it, the mesh stands at rest.
///
/// A new resting mesh is shown at once. The box is laid out, cut and hit as [`MeshGradientBox`](crate::MeshGradientBox)'s.
///
/// ```
/// use std::time::Duration;
///
/// use flui_foundation::geometry::Point;
/// use flui_painting::styling::{Color, MeshGradient};
/// use flui_widgets::DriftingMeshGradient;
///
/// let colors = [Color::rgb(48, 25, 120), Color::rgb(240, 110, 150), Color::rgb(90, 180, 250)];
/// let mesh = MeshGradient::try_even(3, colors.repeat(3)).expect("three rows of three colors");
/// let left = mesh.clone().with_point_at(1, 1, Point::new(0.3, 0.6));
/// let up = mesh.clone().with_point_at(1, 1, Point::new(0.6, 0.2));
/// let backdrop = DriftingMeshGradient::new(mesh)
///     .sway(left, Duration::from_secs(7))
///     .sway(up, Duration::from_secs(11));
/// # let _ = backdrop;
/// ```
#[derive(Clone, StatefulView)]
pub struct DriftingMeshGradient {
    mesh: MeshGradient,
    sways: Vec<(MeshGradient, Duration)>,
    child: Child,
    #[view(site)]
    site: CreationSite,
}

impl DriftingMeshGradient {
    /// A box filled with `mesh`, which stays until a [`sway`](Self::sway) moves it.
    #[track_caller]
    pub fn new(mesh: MeshGradient) -> Self {
        Self {
            mesh,
            sways: Vec::new(),
            child: Child::empty(),
            site: CreationSite::here(),
        }
    }

    /// Sways towards `mesh` and back once in each `period`, beside the other sways.
    ///
    /// # Panics
    ///
    /// Where `mesh` has another number of columns or rows than the resting one, and for a period of nothing
    /// or of more than the 584 years a clock counts.
    #[must_use]
    pub fn sway(mut self, mesh: MeshGradient, period: Duration) -> Self {
        assert_eq!(
            (mesh.columns(), mesh.rows()),
            (self.mesh.columns(), self.mesh.rows()),
            "a mesh sways towards one of its own columns and rows",
        );
        assert!(
            !period.is_zero() && u64::try_from(period.as_nanos()).is_ok(),
            "a sway takes a time that a clock counts: {period:?}",
        );
        self.sways.push((mesh, period));
        self
    }

    /// Sets the child painted over the gradient.
    #[must_use]
    pub fn child(mut self, child: impl IntoView) -> Self {
        self.child = Child::some(child.into_view());
        self
    }

    /// The motion whose sways run as `rounds`, one for each, says.
    fn track(&self, rounds: impl IntoIterator<Item = RepeatTrack>) -> MeshTrack {
        let sways = zip(&self.sways, rounds);
        sways.fold(
            MeshTrack::still(self.mesh.clone()),
            |track, ((mesh, _), rounds)| {
                track
                    .try_swaying(mesh, rounds)
                    .expect("BUG: `sway` takes a mesh of the same grid")
            },
        )
    }
}

impl std::fmt::Debug for DriftingMeshGradient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DriftingMeshGradient")
            .field("mesh", &self.mesh)
            .field("sways", &self.sways.len())
            .finish_non_exhaustive()
    }
}

/// The rounds of the sways, in their order, and what they run on.
#[derive(Debug)]
pub struct DriftingMeshGradientState {
    rounds: Vec<RepeatingMotion>,
    scope: MotionScope,
    rebuild: RebuildHandle,
}

impl DriftingMeshGradientState {
    /// Has a round for each sway of `view`: those there were go on from where they are.
    fn fit(&mut self, view: &DriftingMeshGradient) {
        for (rounds, (_, period)) in zip(&self.rounds, &view.sways) {
            rounds.set_period(*period);
        }
        let kept = self.rounds.len().min(view.sways.len());
        for mut ended in self.rounds.split_off(kept) {
            ended.dispose();
        }
        for (_, period) in &view.sways[self.rounds.len()..] {
            let mut rounds =
                RepeatingMotion::new("DriftingMeshGradient", *period, self.rebuild.clone());
            rounds.follow(&self.scope);
            rounds.run(true);
            self.rounds.push(rounds);
        }
    }
}

impl StatefulView for DriftingMeshGradient {
    type State = DriftingMeshGradientState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        let mut state = DriftingMeshGradientState {
            rounds: Vec::new(),
            scope: MotionScope::of(ctx),
            rebuild: ctx.rebuild_handle(),
        };
        state.fit(self);
        state
    }
}

impl ViewState<DriftingMeshGradient> for DriftingMeshGradientState {
    fn init_state(&mut self, ctx: &dyn LifecycleContext) {
        self.did_change_dependencies(ctx);
    }

    fn did_change_dependencies(&mut self, ctx: &dyn LifecycleContext) {
        self.scope = MotionScope::of(ctx);
        for rounds in &mut self.rounds {
            rounds.follow(&self.scope);
        }
    }

    fn build(&self, view: &DriftingMeshGradient, ctx: &dyn BuildContext) -> impl IntoView {
        let moves = self.rounds.iter().all(RepeatingMotion::is_driven)
            && !self.rounds.is_empty()
            && TickerMode::is_enabled(ctx)
            && MediaQuery::motion_of(ctx) != Some(MotionPolicy::Reduce);
        // One view whatever moves it, so the child keeps its state as the clock changes pace.
        let shown = |source: Rc<dyn Animation<MeshGradient>>| {
            MovingMeshView::new(source, view.mesh.clone(), view.child.clone())
        };
        let resting = || shown(Rc::new(ConstantAnimation::new(view.mesh.clone())));
        if !moves {
            return resting();
        }
        let tracks: Option<Vec<_>> = self.rounds.iter().map(RepeatingMotion::track).collect();
        if let Some(rounds) = tracks {
            return resting().with_track(Some(view.track(rounds)));
        }
        let phases: Vec<_> = (self.rounds.iter())
            .map(|rounds| Rc::clone(rounds.phase()))
            .collect();
        // The rounds tick together, each frame, so one of them tells of all.
        let tick: Rc<dyn Animation<f64>> = Rc::clone(&phases[0]);
        let view = view.clone();
        shown(Rc::new(Drift { view, phases }.animate(tick)))
    }

    fn did_update_view(&mut self, _old: &DriftingMeshGradient, new: &DriftingMeshGradient) {
        self.fit(new);
    }

    fn dispose(&mut self) {
        for rounds in &mut self.rounds {
            rounds.dispose();
        }
    }
}

/// The mesh of `view` with its sways where `phases` stand.
struct Drift {
    view: DriftingMeshGradient,
    phases: Vec<Rc<dyn Animation<f64>>>,
}

impl Animatable for Drift {
    type Value = MeshGradient;

    fn transform(&self, _first: f64) -> MeshGradient {
        let rounds = self.phases.iter().map(|phase| held(phase.value()));
        self.view.track(rounds).mesh_at(TrackTime::ZERO)
    }
}

/// Rounds that stand at `phase`.
fn held(phase: f64) -> RepeatTrack {
    RepeatTrack::try_new(TrackTime::ZERO, Duration::from_secs(1), phase, phase)
        .expect("BUG: a phase is finite")
}
