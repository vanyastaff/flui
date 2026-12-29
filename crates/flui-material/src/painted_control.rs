//! [`PaintedControl`]: the states of a control and what it paints for them, for
//! a control that reads its state colours at paint (ADR-0423 §5).
//!
//! The control writes `Selected` and `Disabled`, and what it builds (an
//! `InkWell`, or the pointer region of a field) writes the pointer's and the
//! focus states on the same controller. What a family adds is how its values
//! resolve ([`PaintedStyle`]). What draws it reads them from the source at
//! paint and repaints for it, so a hover or a press repaints, and builds
//! nothing unless a value the build reads moved. A well resolves its overlay
//! itself.

use std::cell::RefCell;
use std::rc::Rc;

use flui_sdk::foundation::{Listenable, Subscription};
use flui_sdk::view::{LifecycleContext, RebuildReason};
use flui_sdk::widgets::{WidgetState, WidgetStates, WidgetStatesController};

use crate::state_source::{FollowStates, StateSource, StateStyle, follow_listener, state_source};

/// What a control's painted values resolve from, as its last build
/// read them: the overrides of its view and the theme.
pub(crate) trait PaintedStyle: 'static {
    /// What is read at paint.
    type Painted: Copy + PartialEq + 'static;

    /// What the build reads of the same resolution; `()` for a control whose
    /// build reads no state. A state change that moves it builds the control
    /// again (ADR-0423 §6).
    type Composed: Clone + Default + PartialEq + 'static;

    /// What the source holds until the first build commits, before the
    /// render object that reads it is created.
    const UNRESOLVED: Self::Painted;

    /// The painted values for the controller's `states`, and what the build
    /// reads of them. The theme's resolvers, which are application code, run
    /// in it.
    fn resolve(&self, states: WidgetStates) -> (Self::Painted, Self::Composed);
}

/// The style of the last build, `None` before the first.
pub(crate) struct LastStyle<C>(RefCell<Option<C>>);

/// What a control's state, its controller's listener and what draws it
/// share.
pub(crate) type ControlSource<C> = StateSource<LastStyle<C>>;

impl<C: PaintedStyle> StateStyle for LastStyle<C> {
    type Painted = C::Painted;
    type Build = C::Composed;
    type Built = C::Composed;

    fn resolve(&self, states: &WidgetStates) -> (C::Painted, C::Composed) {
        self.0.borrow().as_ref().map_or_else(
            || (C::UNRESOLVED, C::Composed::default()),
            |style| style.resolve(*states),
        )
    }

    fn record_build(&self, _previous: Option<C::Composed>, build: &C::Composed) -> C::Composed {
        build.clone()
    }

    fn needs_build(built: &C::Composed, build: &C::Composed) -> bool {
        built != build
    }
}

/// The states of a mounted control and the source it is painted from
/// at paint, which follows them until this drops.
pub(crate) struct PaintedControl<C: PaintedStyle> {
    states: WidgetStatesController,
    source: Rc<ControlSource<C>>,
    /// Resolves the style on every change of `states` and commits its values.
    _states_listener: Subscription,
}

impl<C: PaintedStyle> PaintedControl<C> {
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
        let source = state_source(C::UNRESOLVED, LastStyle(RefCell::new(None)));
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

    /// The build's resolve: the painted record takes `style`, which every
    /// change of the view or of the theme makes again.
    ///
    /// The replaced style drops last: a theme's resolvers hold application
    /// values, whose `Drop` runs with the new values committed.
    pub(crate) fn compose(&self, style: C) -> C::Composed {
        let replaced = self.source.style.0.replace(Some(style));
        let composed = self.source.compose(&self.states);
        drop(replaced);
        composed
    }

    /// The controller the control's well shares.
    pub(crate) fn states(&self) -> &WidgetStatesController {
        &self.states
    }

    /// The source the control is painted from.
    pub(crate) fn source(&self) -> &Rc<ControlSource<C>> {
        &self.source
    }
}
