//! The input a window was delivered, as an agent reads it (`input.journal`, the `input.entry_added` event;
//! ADR-0288 §9).
//!
//! Once an agent has been handed the window ([`UiRuntime::dev_agent_window`]), every input the
//! window takes is journaled where it is routed, the platform's and the agent's alike, the
//! agent's marked `injected`. Each entry takes the next sequence number, from 1, and goes out to
//! the window's subscribers as an `input.entry_added` event before the app handles it, so a handler that
//! panics does not keep its input out of the journal. The journal holds the last
//! [`JOURNAL_ENTRIES`] and counts, for a reader, the ones it no longer holds.
//!
//! Input that is not a step a driver plays (a pointer entering or leaving, a device added, a
//! drag from another app, an input method turning on) is routed without an entry.

use std::collections::VecDeque;

use flui_foundation::geometry::Offset;
use flui_foundation::panic::FirstPanic;
use flui_interaction::events::PointerEventExt;
use flui_interaction::ids::InputSurface;
use flui_platform::input::keyboard::{ImeComposition, Key, KeyEvent, KeyPress, KeyState};
use flui_platform::input::pointer::{ButtonChange, PointerEvent, PointerKind};
use flui_platform::{EventTime, ImeEvent, PlatformInput};
use flui_protocol::{
    act::JournalSpan,
    events::{Event, InputEvent},
    geometry::LogicalPoint,
    input::{
        DeviceClass, InputKind, Journal, JournalEntry, JournalParams,
        counting::{CountedKey, KeyCount, text_units},
    },
};
use flui_semantics::InputCounts;

use super::UiRuntime;
use crate::input_lowering::key_name;
use crate::presentation::PresentationState;

/// The most entries a window's journal holds.
pub(crate) const JOURNAL_ENTRIES: usize = 4096;

/// A window's input journal: the entries it still holds, oldest first.
#[derive(Debug, Default)]
pub(crate) struct InputJournal {
    entries: VecDeque<JournalEntry>,
    /// The sequence number the last entry took; 0 before the first.
    last: u64,
    /// The input the platform delivered, held or not: an agent's own is not counted.
    counts: InputCounts,
    /// How much text the platform had written into the window's fields when the journal began.
    written_before: u64,
}

impl InputJournal {
    /// A journal that begins now, in a window whose fields the platform wrote `written` of text
    /// into itself ([`WrittenText`](flui_interaction::text_input::WrittenText)).
    pub(super) fn since(written: u64) -> Self {
        Self {
            written_before: written,
            ..Self::default()
        }
    }

    /// Journals `step` as the next entry.
    fn note(&mut self, step: Step, injected: bool) -> JournalEntry {
        self.last = self
            .last
            .checked_add(1)
            .expect("BUG: a window journals fewer than 2^64 inputs");
        if !injected {
            match step.step_counts {
                StepCounts::Nothing => {}
                StepCounts::Input => self.counts.count(step.kind),
                StepCounts::Text(units) => self.counts.count_text(units),
            }
        }
        let mut entry = JournalEntry::new(self.last, step.device, step.kind, step.time_us)
            .with_injected(injected);
        if let Some(at) = step.at {
            entry = entry.with_position(at);
        }
        if self.entries.len() == JOURNAL_ENTRIES {
            self.entries.pop_front();
        }
        self.entries.push_back(entry.clone());
        entry
    }

    /// What the platform delivered since the journal began, with `written`, the text it wrote into
    /// the window's fields itself.
    fn counts(&self, written: u64) -> InputCounts {
        let mut counts = self.counts;
        counts.count_text(written.saturating_sub(self.written_before));
        counts
    }

    /// The entries after `since`, at most `max_entries`, oldest first, with how many after
    /// `since` it no longer holds.
    fn read(&self, since: Option<u64>, max_entries: Option<u32>, written: u64) -> Journal {
        let since = since.unwrap_or(0);
        let first_held = self.first_held();
        let dropped = first_held.saturating_sub(since.saturating_add(1));
        let max = max_entries.map_or(usize::MAX, |max| usize::try_from(max).unwrap_or(usize::MAX));
        // Sequence numbers are consecutive, so the first entry after `since` is found by its
        // offset from the first one held.
        let skip = usize::try_from(since.saturating_add(1).saturating_sub(first_held))
            .unwrap_or(usize::MAX);
        let counts = self.counts(written);
        Journal::new(
            self.entries.iter().skip(skip).take(max).cloned().collect(),
            dropped,
        )
        .so_far(self.last, counts.iter().collect(), counts.typed())
    }

    /// The sequence number the last entry took; 0 before the first.
    pub(super) const fn last_seq(&self) -> u64 {
        self.last
    }

    /// The sequence number of the oldest entry held; the next one's while none is.
    fn first_held(&self) -> u64 {
        let next = self.last.saturating_add(1);
        self.entries.front().map_or(next, |entry| entry.seq)
    }

    /// Whether an entry after `since` may have moved the keyboard focus, besides an agent's in
    /// `own`; one no longer held may.
    fn may_have_moved_focus_since(&self, since: u64, own: Option<JournalSpan>) -> bool {
        let moves_focus = |entry: &JournalEntry| {
            !matches!(
                entry.kind,
                InputKind::PointerMove | InputKind::Scroll | InputKind::Gesture
            )
        };
        let is_own = |entry: &JournalEntry| {
            entry.injected && own.is_some_and(|own| (own.from..=own.to).contains(&entry.seq))
        };
        self.first_held() > since.saturating_add(1)
            || self
                .entries
                .iter()
                .rev()
                .take_while(|entry| entry.seq > since)
                .any(|entry| moves_focus(entry) && !is_own(entry))
    }
}

/// One entry, before it takes its sequence number.
#[derive(Debug, Clone, Copy)]
struct Step {
    device: DeviceClass,
    kind: InputKind,
    at: Option<LogicalPoint>,
    step_counts: StepCounts,
    time_us: u64,
}

/// What a step the platform delivered adds to the window's counts.
///
/// The counts are how an act through the operating system learns that all of it arrived, so they
/// say the same of one act on every platform: a text counts by its length, whether keys typed it,
/// an input method committed it or the platform wrote it into the field, and the keys that typed it
/// are not counted beside it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StepCounts {
    /// A step that some platforms add to the same act and others do not.
    Nothing,
    /// One input of its kind.
    Input,
    /// A text of so many UTF-16 code units.
    Text(u64),
}

impl StepCounts {
    /// What `key` adds, by the rule a driver expects by ([`KeyCount`]); nothing for a repeat and
    /// for a key an input method composes with.
    fn key(key: &KeyEvent) -> Self {
        let repeats = matches!(key.state, KeyState::Down(KeyPress::AutoRepeat));
        if repeats || key.composition != ImeComposition::Inactive {
            return Self::Nothing;
        }
        let is_shortcut = key.modifiers.is_command();
        let pressed = match &key.key {
            Key::Character(text) => CountedKey::Types(text.as_str()),
            named => CountedKey::Named(key_name(named)),
        };
        let count = match key.state {
            KeyState::Down(_) => KeyCount::of_press(pressed, is_shortcut),
            KeyState::Up => KeyCount::of_release(pressed, is_shortcut),
        };
        match count {
            KeyCount::Key => Self::Input,
            KeyCount::Text(units) => Self::Text(units),
            _ => Self::Nothing,
        }
    }
}

impl Step {
    fn new(device: DeviceClass, kind: InputKind, time: EventTime) -> Self {
        Self {
            device,
            kind,
            at: None,
            step_counts: StepCounts::Input,
            time_us: time.as_nanos() / 1_000,
        }
    }

    fn counting(self, step_counts: StepCounts) -> Self {
        Self {
            step_counts,
            ..self
        }
    }
}

/// The entries `input` journals as; `now` stamps the input that carries no time of its own.
fn steps_of(input: &PlatformInput, now: impl Fn() -> EventTime) -> Vec<Step> {
    match input {
        PlatformInput::Pointer(event) => pointer_step(event, &now).into_iter().collect(),
        PlatformInput::PointerFrame(frame) => frame
            .events()
            .iter()
            .filter_map(|event| pointer_step(event, &now))
            .collect(),
        PlatformInput::Keyboard(key) => vec![key_step(key)],
        PlatformInput::Ime(ImeEvent::Commit(text)) => {
            vec![
                Step::new(DeviceClass::Ime, InputKind::Text, now())
                    .counting(StepCounts::Text(text_units(text))),
            ]
        }
        PlatformInput::Ime(ImeEvent::Preedit { .. }) => {
            vec![Step::new(DeviceClass::Ime, InputKind::Composition, now())]
        }
        PlatformInput::Ime(_) | PlatformInput::DragDrop(_) | PlatformInput::Capabilities(_) => {
            Vec::new()
        }
    }
}

fn key_step(key: &KeyEvent) -> Step {
    let kind = match key.state {
        KeyState::Down(_) => InputKind::KeyDown,
        KeyState::Up => InputKind::KeyUp,
    };
    Step::new(DeviceClass::Keyboard, kind, key.time).counting(StepCounts::key(key))
}

fn pointer_step(event: &PointerEvent, now: &impl Fn() -> EventTime) -> Option<Step> {
    let kind = match event {
        PointerEvent::Down(_) | PointerEvent::ButtonChange(ButtonChange::Pressed(_)) => {
            InputKind::PointerDown
        }
        PointerEvent::Up(_) | PointerEvent::ButtonChange(ButtonChange::Released(_)) => {
            InputKind::PointerUp
        }
        PointerEvent::Move(_) => InputKind::PointerMove,
        PointerEvent::Cancel(_) => InputKind::PointerCancel,
        PointerEvent::Scroll(_) => InputKind::Scroll,
        PointerEvent::PanZoom(_)
        | PointerEvent::SmartZoom(_)
        | PointerEvent::TouchpadHold(_)
        | PointerEvent::TouchpadSwipe(_) => InputKind::Gesture,
        // Entering, leaving, a device coming or going: not a step a driver plays.
        _ => return None,
    };
    let device = match event.pointer_kind() {
        Some(PointerKind::Mouse) => DeviceClass::Mouse,
        Some(PointerKind::Touch) => DeviceClass::Touch,
        Some(PointerKind::Pen { .. }) => DeviceClass::Pen,
        Some(PointerKind::Trackpad) => DeviceClass::Trackpad,
        Some(_) | None => DeviceClass::Other,
    };
    let mut step = Step::new(device, kind, event.time().unwrap_or_else(now));
    step.at = event
        .position()
        .map(|offset| LogicalPoint::new(offset.dx, offset.dy));
    Some(step)
}

impl UiRuntime {
    /// Journals `input`, routed to `state`, once an agent has been handed the window, and sends
    /// each entry to the window's subscribers. A point `surface`, a popup, reports is written where it is
    /// in the window, so that an agent finds there what it aimed at. Answers how far the journal had
    /// come before, and the panic of a render object asked where the popup stands: the entry then names no
    /// point.
    pub(super) fn journal_input(
        &self,
        state: &PresentationState,
        surface: InputSurface,
        input: &PlatformInput,
        injected: bool,
    ) -> (u64, FirstPanic) {
        let mut first = FirstPanic::new();
        if state.dev_agent.borrow().is_none() {
            return (0, first);
        }
        let corner = match surface {
            InputSurface::Popup(popup) => first
                .contain(|| state.pipeline().with(|tree| tree.popup_corner(popup)))
                .flatten(),
            InputSurface::Window | InputSurface::Embedded(_) => Some(Offset::ZERO),
        };
        let (before, entries) = {
            let mut slot = state.dev_agent.borrow_mut();
            let Some(slot) = slot.as_mut() else {
                return (0, first);
            };
            let before = slot.journal.last_seq();
            let steps = steps_of(input, || {
                self.event_time_at(flui_foundation::MonotonicClock::now(&self.clock))
            });
            let entries = steps
                .into_iter()
                .map(|mut step| {
                    step.at = step
                        .at
                        .zip(corner)
                        .map(|(at, corner)| LogicalPoint::new(at.x + corner.dx, at.y + corner.dy));
                    slot.journal.note(step, injected)
                })
                .collect::<Vec<JournalEntry>>();
            (before, entries)
        };
        let window = super::agent::window_of(state.id());
        for entry in entries {
            state.emit_agent_event(Event::InputEntryAdded(InputEvent::new(window, entry)));
        }
        (before, first)
    }
}

/// What `input.journal` answers for `state`.
pub(super) fn read(state: &PresentationState, params: &JournalParams) -> Journal {
    state.dev_agent.borrow().as_ref().map_or_default(|slot| {
        let written = state.written.so_far();
        slot.journal.read(params.since, params.max_entries, written)
    })
}

/// The sequence number of `state`'s last journal entry; 0 before the first.
pub(super) fn last_seq(state: &PresentationState) -> u64 {
    state
        .dev_agent
        .borrow()
        .as_ref()
        .map_or(0, |slot| slot.journal.last_seq())
}

/// Whether `state`'s window took input after the entry `since` that may move the keyboard focus:
/// anything but a pointer that moved or scrolled, and an agent's entries in `own`. Entries the
/// journal no longer holds count.
pub(super) fn may_have_moved_focus_since(
    state: &PresentationState,
    since: u64,
    own: Option<JournalSpan>,
) -> bool {
    state
        .dev_agent
        .borrow()
        .as_ref()
        .is_some_and(|slot| slot.journal.may_have_moved_focus_since(since, own))
}

/// How many inputs of each kind the platform delivered to `state`, and how much text, since an agent
/// was first handed the window.
pub(super) fn counts(state: &PresentationState) -> InputCounts {
    state
        .dev_agent
        .borrow()
        .as_ref()
        .map_or(InputCounts::NONE, |slot| {
            slot.journal.counts(state.written.so_far())
        })
}
