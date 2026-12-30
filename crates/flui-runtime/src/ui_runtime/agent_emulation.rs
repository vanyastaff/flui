//! The owner half of `emulation.set_preferences` (ADR-0605): the user's preferences set for one
//! window in the host's place, as a hold of the window's driver lease.
//!
//! The call is read whole before anything is written, and its answer is the window's environment
//! under the new set: what the next frame is built in. The set, the animation clock and the root
//! are committed before the root's host is told, whose code may panic: the answer still goes, and
//! the set stands until the lease's end takes it back.
//!
//! A recording of the runtime's input tells what the host reported and no emulation, so its replay
//! would lay the window out differently. The two exclude each other: a set is refused while such a
//! recording runs, and [`emulates`] refuses every recording while a window is emulated. Only a
//! recording of the same lease whose reader keeps the lease's calls beside it, as a trace does,
//! names the set there and stands when it is made.

use flui_painting::TextSizingKind;
use flui_protocol::emulation::{self as wire, EmulationParams, TextScale};
use flui_protocol::method;
use flui_protocol::native_recording::Motion;
use flui_scheduler::DemandKind;

use super::UiRuntime;
use super::agent::AgentError;
use super::agent_environment;
use super::agent_lease::hold;
use super::agent_serve::{Answer, Serve, ServeContext};
use crate::presentation::PresentationState;
use crate::presentation::emulated::EmulatedPreferences;
use crate::recording_wire::{
    brightness_from_wire, brightness_to_wire, motion_from_wire, motion_to_wire,
};

impl Serve for method::EmulationSetPreferences {
    type Hold = hold::Emulation;

    fn serve(
        ctx: &mut ServeContext<'_, flui_protocol::window::Environment, hold::Emulation>,
        params: EmulationParams,
    ) -> Answer<flui_protocol::window::Environment> {
        let (runtime, state, window) = (ctx.runtime, ctx.state, ctx.window);
        let emulated = match read_set(&params.preferences) {
            Ok(emulated) => emulated,
            Err(refused) => return Answer::Now(Err(refused)),
        };
        if !emulated.is_empty() && runtime.records_input_past_the_calls_of(state, ctx.lease) {
            return Answer::Now(Err(AgentError::RecordingAndEmulation {
                reason: "a recording of input runs whose reader would not know of the emulation; \
                         stop the recording first",
            }));
        }
        // A window whose environment cannot be told is refused with nothing written.
        if let Err(untold) = agent_environment::read(runtime, state, window) {
            return Answer::Now(Err(untold));
        }
        let is_changed = state.emulation.get() != emulated;
        let root = match ctx.held.emulate(runtime, emulated) {
            Ok(root) => root,
            Err(ended) => return Answer::Now(Err(ended)),
        };
        if is_changed {
            // A frame is owed though no text changed: motion is read by the animations alone.
            state.mark_redraw_pending();
            state.clock().mark_demand(DemandKind::Host);
        }
        let answer = agent_environment::read(runtime, state, window);
        ctx.caught.contain(|| root.notify());
        if is_changed {
            ctx.caught.contain(|| runtime.request_redraw_for(state));
        }
        Answer::Now(answer)
    }
}

/// The set a call asks for, each value checked.
fn read_set(asked: &wire::EmulatedPreferences) -> Result<EmulatedPreferences, AgentError> {
    // A host reports a duration scale of 0 for reduced motion, which the wire names `reduce`.
    if matches!(asked.motion, Some(Motion::Scaled(scale)) if scale == 0.0) {
        return Err(INVALID_MOTION);
    }
    let motion = asked.motion.map(motion_from_wire).transpose();
    Ok(EmulatedPreferences {
        text_scale: asked.text_scale.map(TextScale::get),
        brightness: asked.brightness.map(brightness_from_wire),
        motion: motion.map_err(|_| INVALID_MOTION)?,
        high_contrast: asked.high_contrast,
    })
}

const INVALID_MOTION: AgentError = AgentError::InvalidArgument {
    reason: "`motion` is `no_preference`, `reduce` or `scaled` by a finite positive factor",
};

/// What `state` emulates, as the wire tells it; `None` where it emulates nothing.
pub(super) fn emulated_wire(state: &PresentationState) -> Option<wire::EmulatedPreferences> {
    let set = state.emulation.get();
    if set.is_empty() {
        return None;
    }
    let mut told = wire::EmulatedPreferences::new();
    told.text_scale = set
        .text_scale
        .and_then(|scale| TextScale::try_new(scale).ok());
    told.brightness = set.brightness.map(brightness_to_wire);
    told.motion = set.motion.and_then(|motion| motion_to_wire(motion).ok());
    told.high_contrast = set.high_contrast;
    Some(told)
}

/// Whether a window of `runtime` is emulated, so that a recording of its input could not be
/// replayed as it ran.
pub(super) fn emulates(runtime: &UiRuntime) -> bool {
    (runtime.presentations.iter()).any(|state| !state.emulation.get().is_empty())
}

/// The one factor the text of `state`'s last layout is sized by; `None` where it is not sized by
/// one, or by one the wire has no [`TextScale`] for, and before the first layout.
pub(super) fn laid_out_scale(state: &PresentationState) -> Option<TextScale> {
    match state.text_preparation.borrow().laid_out()? {
        TextSizingKind::Linear(factor) => TextScale::try_new(factor).ok(),
        TextSizingKind::Fixed => Some(TextScale::ONE),
        _ => None,
    }
}
