//! The application's code that ran, as an agent reads it (`app.trail`, and the `trail` of an
//! act's answer; ADR-0496).
//!
//! The [`Trail`] is the host's, one for all its windows ([`DevAgentHost`](crate::dev_agent)): a
//! window's graph adds the handlers called, the signals written and the views built, the window's
//! keyboard route the keys, and the `tracing` layer of `flui-log` the marks. An act takes the
//! number of the last entry as its first input is about to go out, and its answer reads what came
//! after ([`ActTrail`]).

use flui_foundation::trail::{Entry, Place, Query, Reading, Trail, TrailStep, WindowTrail};
use flui_foundation::{CreationSite, PresentationId};
use flui_protocol::overlay::SourceLocation;
use flui_protocol::trail as wire;

use super::agent::window_of;
use crate::presentation::PresentationState;

/// The most entries an act's answer carries, several alike as one: an answer an agent reads whole.
/// The rest is counted, and `app.trail` has it.
const ACT_ENTRIES: usize = 32;

/// The trail from where an act's input began.
///
/// What it reads is what ran since, in the act's window or in no known one: an entry of a timer
/// that fell due meanwhile is among them, and the numbers say no more than the order.
#[derive(Debug, Clone)]
pub(super) struct ActTrail {
    trail: WindowTrail,
    /// The number of the last entry before the act's first input.
    since: u64,
}

impl ActTrail {
    /// The trail from now on in `state`'s window: taken before an act's first input goes out.
    /// `None` in a build that records nothing.
    pub(super) fn begin(state: &PresentationState) -> Option<Self> {
        if !CreationSite::KEPT {
            return None;
        }
        let trail = state.dev_agent.borrow().as_ref()?.trail.clone();
        let since = trail.trail().last_seq();
        Some(Self { trail, since })
    }

    /// What ran in `state`'s window since the act began, for its answer.
    pub(super) fn answer(&self, state: &PresentationState) -> wire::Trail {
        let reading = self.trail.read(self.since, ACT_ENTRIES);
        let mut answer = to_wire(reading, self.since, self.trail.trail());
        for entry in &mut answer.entries {
            // The act's own window: its answer needs no name for it.
            entry.window = None;
        }
        answer.input_waits = input_waits(state);
        answer
    }
}

/// Whether input of `state`'s window has code of the application still to reach: a gesture waits for
/// its deadline, a wheel for its end, a pointer's move for the next frame, its event for the commit of
/// the frame that shows the tree it is for. Read from what the owner last found, so no recognizer is
/// asked and none can panic here.
pub(super) fn input_waits(state: &PresentationState) -> bool {
    flui_interaction::__runtime::has_pending_deadlines_snapshot(state.gestures())
        || state.gestures().has_pending_motion()
        || (state.frame_commit_state() == crate::epoch::FrameCommitState::Committed
            && state.gestures().has_pending_hover_refresh())
        || !state.held_pointer_input().borrow().is_empty()
}

/// `app.trail`: what `trail` holds after `params.since`, up to `params.until`, without what ran in
/// windows other than `params.window`: one that has closed is asked of as one that is open.
pub(crate) fn read(trail: &Trail, params: wire::TrailParams) -> wire::Trail {
    let since = params.since.map_or(0, wire::TrailEntryId::get);
    let max_entries = params
        .max_entries
        .unwrap_or(wire::TrailParams::DEFAULT_MAX_ENTRIES);
    let reading = trail.read(&Query {
        since,
        until: params.until.map(wire::TrailEntryId::get),
        window: (params.window).and_then(|window| PresentationId::from_u64(window.as_u64())),
        framework: params.include_framework,
        max_entries: usize::try_from(max_entries).unwrap_or(usize::MAX),
    });
    to_wire(reading, since, trail)
}

/// `reading` of `trail` from `since`, as the protocol says it.
fn to_wire(reading: Reading, since: u64, trail: &Trail) -> wire::Trail {
    let Reading {
        entries,
        dropped,
        framework,
        omitted,
    } = reading;
    let mut answer = wire::Trail::new(entries.into_iter().map(entry_to_wire).collect());
    answer.since = wire::TrailEntryId::from_u64(since);
    answer.dropped = dropped;
    answer.framework = framework;
    answer.omitted = omitted;
    answer.marks_unseen = (!trail.takes_marks()).then_some(if cfg!(debug_assertions) {
        wire::MarksUnseen::NoLayer
    } else {
        wire::MarksUnseen::CompiledOut
    });
    answer
}

fn entry_to_wire(entry: Entry) -> wire::TrailEntry {
    let framework = entry.is_framework();
    let Entry {
        seq,
        times,
        window,
        place,
        trail_step,
    } = entry;
    let kind = match &trail_step {
        TrailStep::Handler { .. } => wire::TrailKind::Handler,
        TrailStep::Key { .. } => wire::TrailKind::Key,
        TrailStep::Write { .. } => wire::TrailKind::Write,
        TrailStep::Build { .. } => wire::TrailKind::Build,
        TrailStep::Mark { .. } => wire::TrailKind::Mark,
        _ => wire::TrailKind::Unknown,
    };
    let id = wire::TrailEntryId::from_u64(seq).expect("BUG: a trail numbers its entries from 1");
    let mut line = wire::TrailEntry::new(id, kind);
    line.times = times;
    line.window = window.map(|window: PresentationId| window_of(window));
    line.at = place
        .map(|Place { file, line, column }| SourceLocation::new(file.into_owned(), line, column));
    line.framework = framework;
    match trail_step {
        TrailStep::Handler { function: name } | TrailStep::Build { view: name } => {
            line.name = Some(name.to_owned());
        }
        TrailStep::Key { taken } => line.taken = Some(taken),
        TrailStep::Write { readers } => {
            line.readers = Some(u64::try_from(readers).unwrap_or(u64::MAX));
        }
        TrailStep::Mark { text } => line.text = Some(text.to_string()),
        _ => {}
    }
    line
}
