//! [`SelectionControl`]: the states and the painted colours of a control whose
//! `CustomPaint` painter draws it (`Checkbox`, `Radio`, `Switch`), read at
//! paint (ADR-0423 §5).
//!
//! The control writes `Selected` and `Disabled`, and the `InkWell` it builds
//! writes `Hovered`, `Pressed` and the focus states on the same controller.
//! What a family adds is its colours ([`ControlColors`]). Its painter reads
//! them from the source and returns a listenable of that source from
//! `repaint`, so a hover or a press repaints and builds nothing. No field of
//! such a build follows the states: the well resolves its overlay itself.

use std::cell::RefCell;
use std::rc::Rc;

use flui_sdk::foundation::{Listenable, Subscription};
use flui_sdk::view::{LifecycleContext, RebuildReason};
use flui_sdk::widgets::{WidgetState, WidgetStates, WidgetStatesController};

use crate::state_source::{FollowStates, StateSource, StateStyle, follow_listener, state_source};

/// What a selection control's painted colours resolve from, as its last build
/// read them: the overrides of its view and the theme.
pub(crate) trait ControlColors: 'static {
    /// What the painter reads.
    type Painted: Copy + PartialEq + 'static;

    /// What the source holds until the first build commits, before the
    /// painter that reads it is created.
    const UNRESOLVED: Self::Painted;

    /// The colours for the controller's `states`. The theme's resolvers,
    /// which are application code, run in it.
    fn resolve(&self, states: WidgetStates) -> Self::Painted;
}

/// The colours of the last build, `None` before the first.
pub(crate) struct ControlStyle<C>(RefCell<Option<C>>);

/// What a selection control's state, its controller's listener and its painter
/// share.
pub(crate) type ControlSource<C> = StateSource<ControlStyle<C>>;

impl<C: ControlColors> StateStyle for ControlStyle<C> {
    type Painted = C::Painted;
    type Build = ();
    type Built = ();

    fn resolve(&self, states: &WidgetStates) -> (C::Painted, ()) {
        let colors = self.0.borrow();
        (
            colors
                .as_ref()
                .map_or(C::UNRESOLVED, |colors| colors.resolve(*states)),
            (),
        )
    }

    fn record_build(&self, _previous: Option<()>, (): &()) {}

    fn needs_build((): &(), (): &()) -> bool {
        false
    }
}

/// The states of a mounted selection control and the source its painter
/// reads, which follows them until this drops.
pub(crate) struct SelectionControl<C: ControlColors> {
    states: WidgetStatesController,
    source: Rc<ControlSource<C>>,
    /// Resolves the colours on every change of `states` and commits them.
    _states_listener: Subscription,
}

impl<C: ControlColors> SelectionControl<C> {
    /// A control mounting `selected` and `interactive`, both seeded so that
    /// the first build reads them: the well's node writes the same `Disabled`
    /// after it (ADR-0322 §3).
    pub(crate) fn mount(selected: bool, interactive: bool, ctx: &dyn LifecycleContext) -> Self {
        let mut initial = WidgetStates::NONE;
        if selected {
            initial = initial.with_state(WidgetState::Selected);
        }
        if !interactive {
            initial = initial.with_state(WidgetState::Disabled);
        }
        let states = WidgetStatesController::new(initial);
        let source = state_source(C::UNRESOLVED, ControlStyle(RefCell::new(None)));
        let rebuild = ctx.rebuild_handle();
        let states_listener = states.listen(follow_listener(&states, &source, move || {
            rebuild.schedule(RebuildReason::StateChange);
        }));
        Self {
            states,
            source,
            _states_listener: states_listener,
        }
    }

    /// Writes the states of the view a `did_update_view` received. They resolve
    /// in the build that follows, which reads that view and its theme.
    pub(crate) fn update(&self, selected: bool, interactive: bool) {
        self.source.before_build(|| {
            self.states.update(WidgetState::Disabled, !interactive);
            self.states.update(WidgetState::Selected, selected);
        });
    }

    /// The build's resolve: the painted record takes `colors`, which every
    /// change of the view or of the theme makes again.
    ///
    /// The replaced colours drop last: a theme's resolvers hold application
    /// values, whose `Drop` runs with the new colours committed.
    pub(crate) fn compose(&self, colors: C) {
        let replaced = self.source.style.0.replace(Some(colors));
        self.source.compose(&self.states);
        drop(replaced);
    }

    /// The controller the control's well shares.
    pub(crate) fn states(&self) -> &WidgetStatesController {
        &self.states
    }

    /// The source the control's painter reads.
    pub(crate) fn source(&self) -> &Rc<ControlSource<C>> {
        &self.source
    }
}
