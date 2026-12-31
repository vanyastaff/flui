//! What a row leaves after its answer, what one call does to it, and what a front end must have
//! been granted to send it (ADR-0421 §3).
//!
//! A row's [`Leaves`] is its bound: the kind of hold its calls may play through, set or make.
//! A call's [`Change`] is its fact, read from its parameters. A row that leaves nothing or plays
//! always passes; a row that touches a hold says its change through [`Touching`], whose [`Touch`]
//! has no [`Change::Makes`]; only a row declared to make a hold implements [`Making`], so a row
//! not declared to make one cannot say that a call made one.
//!
//! [`Method::repeats`] reads the change: a call may be sent again when its answer did not arrive
//! only when it changes nothing of the app and passes or sets (§4).

use std::collections::BTreeMap;

use super::{
    ClockSet, DialogSetAnswerer, EmulationSetPreferences, EventsSubscribe, EventsUnsubscribe, Hold,
    InputInject, InputPerformActions, InputReleaseActions, Method, OverlayShowBuildStatus,
    PerfExplain, PerfRead, PerfStart, PerfStop, RecordingStart, RecordingStop,
};
use crate::input::{
    ActionSequence, InputSource, KeyAction, PointerAction, PointerButton, ScrollPhase,
    TrackpadAction, WheelAction,
};
use crate::session::WindowHolds;

/// What a row's calls can leave in a window after their answer: the row's bound, written in the
/// table after its effect.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Leaves {
    /// Nothing outlives the answer.
    Nothing,
    /// Plays through the lease's hold of this kind and leaves the app's copy of it as it found
    /// it on every exit of its handler.
    Plays(Hold),
    /// Sets the lease's one hold of this kind, or lets it go.
    Touches(Hold),
    /// Can make a hold of this kind beside what the lease holds.
    Makes(Hold),
}

impl Leaves {
    /// The kind of hold it names; `None` for a row that leaves nothing.
    #[must_use]
    pub const fn hold(self) -> Option<Hold> {
        match self {
            Self::Nothing => None,
            Self::Plays(hold) | Self::Touches(hold) | Self::Makes(hold) => Some(hold),
        }
    }
}

/// What one call does to the hold its row names.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Change {
    /// Leaves the hold as it found it: a gesture, a clock's step or read.
    Passes,
    /// Writes the lease's one hold of the kind to the value the parameters name, the empty one
    /// included. A repeat leaves the same.
    Sets,
    /// Makes a hold, or changes held input. A repeat makes a second or is refused.
    Makes,
    /// Lets go the hold the parameters name and answers what it came to. A repeat finds none.
    Releases,
}

/// What a call of a row that touches a hold does to it: a [`Change`] with no
/// [`Change::Makes`], so a row declared to touch cannot say that a call made a hold.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Touch {
    /// Leaves the hold as it found it.
    Passes,
    /// Writes the lease's one hold of the kind, the empty one included.
    Sets,
    /// Lets go the hold the parameters name.
    Releases,
}

impl From<Touch> for Change {
    fn from(touch: Touch) -> Self {
        match touch {
            Touch::Passes => Self::Passes,
            Touch::Sets => Self::Sets,
            Touch::Releases => Self::Releases,
        }
    }
}

vocabulary! {
    /// What the person must have granted a front end before it sends a row (ADR-0421 §9).
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    #[cfg_attr(
        feature = "serde",
        derive(serde::Serialize, serde::Deserialize),
        serde(rename_all = "snake_case")
    )]
    #[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
    pub enum Authority {
        /// The operating system's input queue and its view of the app: a lane.
        Os => "os",
        /// Starting a process, or a device.
        Launch => "launch",
        /// Dialing an endpoint the caller names.
        Attach => "attach",
        /// Naming a file of the application's machine for it to read or write.
        Files => "files",
        /// Taking or refusing what a run of the tests would change in the files they hold.
        References => "references",
    }
}

/// A row that touches a hold (`touches <hold>` in the table): what each call does to it.
pub trait Touching: Method {
    /// What a call with `params` does to the row's hold.
    fn touch(params: &Self::Params) -> Touch;
}

/// A row that can make a hold (`makes <hold>` in the table): what each call does to it.
pub trait Making: Method {
    /// What a call with `params` does to the row's hold, for a caller whose lease holds `held`
    /// in the window (`None` for one that holds nothing): the row's [`Method::change`].
    fn made(params: &Self::Params, held: Option<&WindowHolds>) -> Change;
}

/// A rate writes the lease's clock, the presentation's own rate writing none; a step or a read
/// leaves it.
impl Touching for ClockSet {
    fn touch(params: &Self::Params) -> Touch {
        if params.request.rate.is_some() {
            Touch::Sets
        } else {
            Touch::Passes
        }
    }
}

/// Writes who answers the window's dialogs, the system writing none.
impl Touching for DialogSetAnswerer {
    fn touch(_: &Self::Params) -> Touch {
        Touch::Sets
    }
}

/// Writes the preferences the lease sets for the window, the empty set writing none.
impl Touching for EmulationSetPreferences {
    fn touch(_: &Self::Params) -> Touch {
        Touch::Sets
    }
}

/// A report writes the window's one status for the caller, `succeeded` writing none.
impl Touching for OverlayShowBuildStatus {
    fn touch(_: &Self::Params) -> Touch {
        Touch::Sets
    }
}

/// Sets the lease's input to none: a repeat finds nothing held and says so.
impl Touching for InputReleaseActions {
    fn touch(_: &Self::Params) -> Touch {
        Touch::Sets
    }
}

/// Reads the time line the lease's span asked for, and leaves the span running.
impl Touching for PerfRead {
    fn touch(_: &Self::Params) -> Touch {
        Touch::Passes
    }
}

/// Reads the time line the lease's span asked for, as [`PerfRead`] does.
impl Touching for PerfExplain {
    fn touch(_: &Self::Params) -> Touch {
        Touch::Passes
    }
}

macro_rules! releases {
    ($($ty:ty),+ $(,)?) => {$(
        /// Lets go the hold its parameters name and answers what it came to.
        impl Touching for $ty {
            fn touch(_: &Self::Params) -> Touch {
                Touch::Releases
            }
        }
    )+};
}

releases!(EventsUnsubscribe, PerfStop, RecordingStop);

macro_rules! makes {
    ($($ty:ty),+ $(,)?) => {$(
        /// Makes a hold beside what the lease holds.
        impl Making for $ty {
            fn made(_: &Self::Params, _: Option<&WindowHolds>) -> Change {
                Change::Makes
            }
        }
    )+};
}

makes!(EventsSubscribe, PerfStart, RecordingStart);

impl Making for InputInject {
    fn made(params: &Self::Params, held: Option<&WindowHolds>) -> Change {
        input_change(&params.actions, held)
    }
}

impl Making for InputPerformActions {
    fn made(params: &Self::Params, held: Option<&WindowHolds>) -> Change {
        input_change(&params.actions, held)
    }
}

/// [`Change::Passes`] when `actions` leave the pointers, keys and scroll or trackpad gesture
/// `held` lists as they found them, else [`Change::Makes`].
///
/// The sequence is read as it plays: tick by tick, each tick's actions in the order of the
/// sources, so two sources that name one key or both step a gesture are read in the order the
/// window gets them.
///
/// A pointer `held` lists passes only when the sequence moves it or pauses: a press, a release
/// or a cancel of its own changes what it holds, whichever button the lease pressed. A pointer
/// it does not list passes when every button the sequence pressed is released, or the contact
/// cancelled, by the sequence's end. A key passes when it ends pressed exactly when `held` lists
/// it, so lifting a held key changes held input. The gesture passes when it ends under way
/// exactly when `held` says one is. A wheel's phase opens it or, ending, closes it, a trackpad's
/// `Begin` and `End` likewise, and any pointer's cancel takes it back, as the agent's device does
/// (`flui-runtime`'s `AgentDevice`). The device carries one gesture at a time and refuses another
/// source's step while one is under way, so a sequence that steps the gesture from a second
/// source while the first one's is under way makes.
fn input_change(actions: &ActionSequence, held: Option<&WindowHolds>) -> Change {
    /// The gesture under way: none, the one `held` lists, or the one a source of the sequence
    /// began, by its index.
    #[derive(Clone, Copy, PartialEq)]
    enum Gesture {
        None,
        Held,
        Of(usize),
    }
    let (held_pointers, held_keys, held_gesture) = held.map_or((&[][..], &[][..], false), |held| {
        (&held.pointers[..], &held.keys[..], held.gesture)
    });
    let mut keys: BTreeMap<&str, bool> = held_keys.iter().map(|key| (&**key, true)).collect();
    let mut gesture = if held_gesture {
        Gesture::Held
    } else {
        Gesture::None
    };
    // The buttons each source the sequence presses on a pointer `held` does not list.
    let mut pressed: Vec<Vec<PointerButton>> = vec![Vec::new(); actions.sources.len()];
    for tick in 0..actions.ticks() {
        for (index, source) in actions.sources.iter().enumerate() {
            // A gesture's step from `index`: another source's gesture under way refuses it.
            let other_under_way = matches!(gesture, Gesture::Of(other) if other != index);
            match source {
                InputSource::Pointer { id, actions, .. } => {
                    let Some(action) = actions.get(tick) else {
                        continue;
                    };
                    if matches!(action, PointerAction::Cancel) {
                        gesture = Gesture::None;
                    }
                    let buttons = &mut pressed[index];
                    match action {
                        PointerAction::Down { .. }
                        | PointerAction::Up { .. }
                        | PointerAction::Cancel
                            if held_pointers.contains(id) =>
                        {
                            return Change::Makes;
                        }
                        PointerAction::Down { button, .. } => {
                            if !buttons.contains(button) {
                                buttons.push(*button);
                            }
                        }
                        PointerAction::Up { button } => buttons.retain(|down| down != button),
                        PointerAction::Cancel => buttons.clear(),
                        PointerAction::Move { .. } | PointerAction::Pause { .. } => {}
                    }
                }
                InputSource::Keys { actions, .. } => match actions.get(tick) {
                    Some(KeyAction::Down { key }) => {
                        keys.insert(key.as_str(), true);
                    }
                    Some(KeyAction::Up { key }) => {
                        keys.insert(key.as_str(), false);
                    }
                    Some(KeyAction::Pause { .. }) | None => {}
                },
                InputSource::Wheel { actions, .. } => {
                    let Some(WheelAction::Scroll { phase, .. }) = actions.get(tick) else {
                        continue;
                    };
                    if other_under_way {
                        return Change::Makes;
                    }
                    match phase {
                        Some(
                            ScrollPhase::Ended
                            | ScrollPhase::Cancelled
                            | ScrollPhase::MomentumEnded,
                        ) => gesture = Gesture::None,
                        Some(_) => gesture = Gesture::Of(index),
                        None => {}
                    }
                }
                InputSource::Trackpad { actions, .. } => {
                    let Some(action) = actions.get(tick) else {
                        continue;
                    };
                    if matches!(action, TrackpadAction::Pause { .. }) {
                        continue;
                    }
                    if other_under_way {
                        return Change::Makes;
                    }
                    match action {
                        TrackpadAction::Begin { .. } => gesture = Gesture::Of(index),
                        TrackpadAction::End => gesture = Gesture::None,
                        TrackpadAction::Pinch { .. }
                        | TrackpadAction::Rotate { .. }
                        | TrackpadAction::Pan { .. }
                        | TrackpadAction::Pause { .. } => {}
                    }
                }
                InputSource::Text { .. } | InputSource::Ime { .. } => {}
            }
        }
    }
    let lifted = pressed.iter().all(Vec::is_empty);
    let keys_as_found = keys
        .iter()
        .all(|(key, pressed)| *pressed == held_keys.iter().any(|held| held == key));
    if lifted && keys_as_found && (gesture != Gesture::None) == held_gesture {
        Change::Passes
    } else {
        Change::Makes
    }
}
