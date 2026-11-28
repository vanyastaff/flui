//! An action sequence lowered into the input a window takes (ADR-0400 §2): the plan
//! [`flui_protocol::input::plan`] makes of it, as ticks of input at their offsets, and the held
//! input that turns each of them into the [`PlatformInput`] a platform would deliver, with its
//! pointers' positions and buttons and the keys pressed.
//!
//! Two players play what it lowers. The development agent's injection plays a script at a
//! window's frame boundaries, and what it leaves held belongs to the input lease it went
//! through. [`host_input`] plays a sequence whole into the [`HostInput`] rows that a host with
//! no agent delivers on its own clock, and the rows a conformance table replays.
//!
//! The plan's bounds and refusals are the protocol's. Lowering refuses only what a window
//! cannot deliver: a key that is neither a W3C key name nor the text of one, a composition caret
//! outside its text, a trackpad gesture.

use std::collections::VecDeque;
use std::time::Duration;

use flui_foundation::geometry::Point;
use flui_platform::input::keyboard::{
    Code, Key, KeyEvent, KeyPress, KeyState, Modifiers, NamedKey,
};
use flui_platform::input::pointer::{
    ButtonChange, CancelReason, DeviceId, PenTool, PointerButton, PointerButtons, PointerCancel,
    PointerEvent, PointerId, PointerKind, PointerMove, PointerPosition, PointerPress,
    PointerRelease, PointerRole, PointerSample, PointerSource, Pressure, ScrollDelta, ScrollEvent,
    ScrollUnit,
};
use flui_platform::{EventTime, ImeEvent, PlatformInput};
use flui_protocol::{
    geometry::LogicalPoint, input::ActionSequence, input::ImeAction, input::PlanError,
    input::PlannedInput, input::PointerDevice, input::SourceKind, input::TimedInput,
    input::gestures,
};

use crate::HostInput;

/// The first pointer id lowered input hands out. Platforms number their pointers far below it,
/// so a lowered contact never shares an id with one of the platform's.
const INJECTED_POINTERS: u64 = 1 << 62;

/// Why a sequence cannot be lowered into the input a window takes.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
#[non_exhaustive]
pub enum LoweringError {
    /// The protocol's plan refuses the sequence: a bound, a range, a shared name.
    #[error(transparent)]
    Plan(#[from] PlanError),
    /// A window cannot deliver the input as asked: a key that is no W3C key name nor the text
    /// of one, a composition caret outside its text, a pressure outside `0..=1`, a pointer that
    /// goes down before it has moved anywhere.
    #[error("{reason}")]
    InvalidArgument {
        /// What the input breaks, for people.
        reason: &'static str,
    },
    /// A window does not take this kind of input yet: a trackpad gesture, or a source or input
    /// this build does not know.
    #[error("{reason}")]
    NotSupported {
        /// Why, for people.
        reason: &'static str,
    },
    /// The sequence ends holding input: a pointer with a button pressed or its contact down,
    /// or a key pressed. Only [`host_input`] refuses it, since only an input lease keeps held
    /// input between two sequences.
    #[error(
        "the sequence ends holding {pointers} pointer(s) and {keys} key(s), and a host with no \
         input lease keeps nothing that lets them go"
    )]
    LeftHeld {
        /// The pointers with a button pressed or their contact down.
        pointers: usize,
        /// The keys pressed.
        keys: usize,
    },
}

fn invalid(reason: &'static str) -> LoweringError {
    LoweringError::InvalidArgument { reason }
}

fn unknown_action() -> LoweringError {
    LoweringError::NotSupported {
        reason: "this app's windows do not know that kind of input",
    }
}

/// One row of host input a sequence lowers into: what a host delivers, `at` its offset from
/// the instant the sequence starts.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct TimedHostInput {
    /// When the host delivers it, from the sequence's start.
    pub at: Duration,
    /// What it delivers: [`HostInput::Platform`] for an input, [`HostInput::Frame`] at the end
    /// of each tick.
    pub input: HostInput,
}

/// `sequence` planned ([`flui_protocol::input::plan`]) and played whole from `start`, into the
/// rows of host input a host with no agent delivers: each input of a tick as
/// [`HostInput::Platform`] at the tick's start plus its offset, its event stamped `start` plus
/// that, and at the end of each tick a [`HostInput::Frame`] whose vsync is `start` plus that end
/// (no target present, no presented report), in the order a host delivers them.
///
/// The input is the agent's injection of `sequence` into a window that holds nothing: the same
/// held-input stepping, so an input that changes nothing the window sees (a release of a button
/// that is up, a move to where the pointer is) makes no row; and the same pointers, numbered
/// from `1 << 62` in the order the sequence first uses them, on the agent's device
/// ([`DeviceId::AGENT`]), so the rows and an injection of one sequence route the same events.
///
/// Held input has one owner on each path (ADR-0400 §2): on the agent's, the input lease keeps
/// what a sequence leaves held for the next one. A host with no agent has no lease, so a sequence
/// that ends holding a pointer's button, a contact or a key is refused here rather than played
/// with nothing to let it go later. For the same reason each sequence starts from nothing held,
/// a pointer's position included: a pointer goes down where the sequence itself moved it, and one
/// that goes down before any move of its own is refused, where the lease plays it at the
/// position an earlier injection left that pointer.
///
/// # Errors
///
/// [`LoweringError::Plan`] for a sequence the plan refuses; [`LoweringError::InvalidArgument`]
/// for one whose keys, composition or pointers a window cannot deliver as asked (a pointer that
/// goes down before it moves among them), or that does not fit the event timeline from `start`;
/// [`LoweringError::NotSupported`] for a trackpad source; [`LoweringError::LeftHeld`] for one
/// that ends holding input. Nothing of a refused sequence is returned.
///
/// ```rust
/// use flui_platform::EventTime;
/// use flui_protocol::geometry::LogicalPoint;
/// use flui_protocol::input::{PointerButton, gestures};
/// use flui_runtime::HostInput;
///
/// let tap = gestures::tap(
///     LogicalPoint::new(10.0, 10.0),
///     PointerButton::Primary,
///     &gestures::Defaults::WINDOWLESS,
/// );
/// let rows = flui_runtime::input_lowering::host_input(&tap, EventTime::from_nanos(0))
///     .expect("a tap lets go of what it presses");
/// assert!(matches!(rows.last().map(|row| &row.input), Some(HostInput::Frame { .. })));
/// ```
pub fn host_input(
    sequence: &ActionSequence,
    start: EventTime,
) -> Result<Vec<TimedHostInput>, LoweringError> {
    let script = lower(sequence)?;
    let mut held = Held::default();
    let mut pointers = 0_u64;
    let mut rows = Vec::new();
    let mut tick_start = Duration::ZERO;
    let event_time = |at: Duration| {
        start
            .checked_add(at)
            .ok_or_else(|| invalid("a sequence ends within the event timeline"))
    };
    for Tick { steps, lasts } in script.ticks {
        for Step { after, input } in steps {
            let at = tick_start.saturating_add(after);
            if let Some(input) =
                held.step(&mut pointers, &script.sources, input, event_time(at)?)?
            {
                rows.push(TimedHostInput {
                    at,
                    input: HostInput::Platform(input),
                });
            }
        }
        tick_start = tick_start.saturating_add(lasts);
        rows.push(TimedHostInput {
            at: tick_start,
            input: HostInput::Frame {
                vsync: event_time(tick_start)?,
                target_present: None,
                presented: None,
            },
        });
    }
    let pointers = held
        .pointers
        .iter()
        .filter(|contact| contact.buttons != PointerButtons::NONE)
        .count();
    if pointers > 0 || !held.keys.is_empty() {
        return Err(LoweringError::LeftHeld {
            pointers,
            keys: held.keys.len(),
        });
    }
    Ok(rows)
}

/// Input lowered for a window from one or more plans played in turn: their ticks, each with its
/// inputs at their offsets, and the pointer and wheel sources the inputs name.
pub(crate) struct Script {
    /// The pointer and wheel sources, by the index inputs name them with.
    sources: Vec<Source>,
    ticks: VecDeque<Tick>,
    /// How long a window at 60 Hz takes to play it, as the reply bound counts it
    /// ([`ActionSequence::plays_within`] of each sequence lowered into it). The plan's own ticks
    /// give a move that names no duration a frame to last, which that count does not add twice.
    plays: Duration,
    /// How many inputs the plans it was lowered from hold, which a window's queue bounds.
    inputs: usize,
}

/// A pointer or wheel source of a script.
pub(crate) struct Source {
    pub(crate) name: String,
    kind: PointerKind,
}

/// One tick: its inputs, and how long it lasts from its start.
pub(crate) struct Tick {
    /// In the plan's order, each at its offset from the tick's start.
    pub(crate) steps: Vec<Step>,
    pub(crate) lasts: Duration,
}

/// One input of a tick, `after` its start.
pub(crate) struct Step {
    pub(crate) after: Duration,
    pub(crate) input: Input,
}

/// What one input of a script does.
pub(crate) enum Input {
    Down {
        source: usize,
        button: PointerButton,
        pressure: Option<Pressure>,
    },
    Up {
        source: usize,
        button: PointerButton,
    },
    Move {
        source: usize,
        to: Point<f64>,
        pressure: Option<Pressure>,
    },
    Cancel {
        source: usize,
    },
    Scroll {
        source: usize,
        at: Point<f64>,
        delta: ScrollDelta,
    },
    Key {
        state: KeyState,
        key: Key,
    },
    Ime(ImeEvent),
}

/// `sequence` planned ([`flui_protocol::input::plan`]) and lowered into the input a window
/// takes.
///
/// # Errors
///
/// [`LoweringError::Plan`] for a sequence the plan refuses; [`LoweringError::InvalidArgument`]
/// for one whose keys or composition a window cannot deliver as asked;
/// [`LoweringError::NotSupported`] for a trackpad source, which this build does not lower.
pub(crate) fn lower(sequence: &ActionSequence) -> Result<Script, LoweringError> {
    let plan = flui_protocol::input::plan(sequence)?;
    let mut sources = Vec::new();
    // The script's source each planned source's inputs name, for a pointer or a wheel.
    let mut pointer_of: Vec<Option<usize>> = Vec::with_capacity(plan.sources().len());
    for planned in plan.sources() {
        let kind = match planned.kind {
            SourceKind::Pointer(device) => Some(pointer_kind(device)?),
            SourceKind::Wheel => Some(PointerKind::Mouse),
            SourceKind::Keys | SourceKind::Text | SourceKind::Ime => None,
            SourceKind::Trackpad => {
                return Err(LoweringError::NotSupported {
                    reason: "this build does not lower a trackpad gesture into a window's input yet",
                });
            }
            _ => return Err(unknown_action()),
        };
        pointer_of.push(kind.map(|kind| {
            sources.push(Source {
                name: planned
                    .id
                    .clone()
                    .expect("BUG: the plan names every pointer and wheel source"),
                kind,
            });
            sources.len() - 1
        }));
    }
    let mut ticks = VecDeque::with_capacity(plan.tick_ends().len());
    let mut inputs = plan.inputs().iter().peekable();
    let mut start = Duration::ZERO;
    for (tick, &end) in plan.tick_ends().iter().enumerate() {
        let mut steps = Vec::new();
        while let Some(timed) = inputs.next_if(|timed| timed.tick == tick) {
            steps.push(Step {
                after: timed.at.saturating_sub(start),
                input: lower_input(timed, &pointer_of)?,
            });
        }
        ticks.push_back(Tick {
            steps,
            lasts: end.saturating_sub(start),
        });
        start = end;
    }
    Ok(Script {
        sources,
        ticks,
        plays: sequence.plays_within(),
        inputs: plan.inputs().len(),
    })
}

/// One planned input as the input a window takes.
fn lower_input(timed: &TimedInput, pointer_of: &[Option<usize>]) -> Result<Input, LoweringError> {
    let source = || {
        pointer_of
            .get(timed.source)
            .copied()
            .flatten()
            .expect("BUG: a pointer input names a pointer or wheel source of its plan")
    };
    Ok(match &timed.input {
        PlannedInput::PointerDown {
            button, pressure, ..
        } => Input::Down {
            source: source(),
            button: button_of(*button),
            pressure: pressure.map(pressure_of).transpose()?,
        },
        PlannedInput::PointerUp { button, .. } => Input::Up {
            source: source(),
            button: button_of(*button),
        },
        PlannedInput::PointerMove { to, pressure } => Input::Move {
            source: source(),
            to: Point::new(to.x, to.y),
            pressure: pressure.map(pressure_of).transpose()?,
        },
        PlannedInput::PointerCancel { .. } => Input::Cancel { source: source() },
        PlannedInput::Scroll {
            at,
            delta_x,
            delta_y,
            unit,
        } => {
            let unit = match unit {
                flui_protocol::input::ScrollUnit::Line => ScrollUnit::Lines,
                _ => ScrollUnit::Pixels,
            };
            Input::Scroll {
                source: source(),
                at: point(*at),
                delta: ScrollDelta::try_new(unit, *delta_x, *delta_y)
                    .map_err(|_| invalid("a scroll delta is finite"))?,
            }
        }
        PlannedInput::KeyDown(key) => Input::Key {
            state: KeyState::Down(KeyPress::First),
            key: key_named(key)?,
        },
        PlannedInput::KeyUp(key) => Input::Key {
            state: KeyState::Up,
            key: key_named(key)?,
        },
        PlannedInput::Text(text) => Input::Ime(ImeEvent::Commit(text.clone())),
        PlannedInput::Ime(action) => Input::Ime(ime_event(action)?),
        _ => return Err(unknown_action()),
    })
}

impl Script {
    /// How many ticks the script has left.
    pub(crate) fn len(&self) -> usize {
        self.ticks.len()
    }

    /// Whether it has no tick left.
    pub(crate) fn is_empty(&self) -> bool {
        self.ticks.is_empty()
    }

    /// Take its next tick off the front.
    pub(crate) fn pop_tick(&mut self) -> Option<Tick> {
        self.ticks.pop_front()
    }

    /// The pointer and wheel sources its inputs name.
    pub(crate) fn sources(&self) -> &[Source] {
        &self.sources
    }

    /// How many inputs the plans it was lowered from hold.
    pub(crate) fn inputs(&self) -> usize {
        self.inputs
    }

    /// How long a window at 60 Hz takes to play the script: what
    /// [`ActionSequence::plays_within`] counts for each sequence it was lowered from, the bound a
    /// reply to the act counts. Saturates.
    pub(crate) fn plays_within(&self) -> Duration {
        self.plays
    }

    /// This script, then `next`: `next`'s ticks after this one's, its sources as it names them.
    pub(crate) fn then(mut self, next: Self) -> Self {
        let offset = self.sources.len();
        self.plays = self.plays.saturating_add(next.plays);
        self.inputs = self.inputs.saturating_add(next.inputs);
        self.sources.extend(next.sources);
        self.ticks.extend(next.ticks.into_iter().map(|mut tick| {
            for step in &mut tick.steps {
                step.input.shift_source(offset);
            }
            tick
        }));
        self
    }
}

impl Input {
    /// Name the source `offset` places later.
    fn shift_source(&mut self, offset: usize) {
        match self {
            Self::Down { source, .. }
            | Self::Up { source, .. }
            | Self::Move { source, .. }
            | Self::Cancel { source }
            | Self::Scroll { source, .. } => *source += offset,
            Self::Key { .. } | Self::Ime(_) => {}
        }
    }
}

/// The kind of pointer a window takes `device`'s input as.
///
/// # Errors
///
/// [`LoweringError::NotSupported`] for a device this build does not know.
pub(crate) fn pointer_kind(device: PointerDevice) -> Result<PointerKind, LoweringError> {
    Ok(match device {
        PointerDevice::Mouse => PointerKind::Mouse,
        PointerDevice::Touch => PointerKind::Touch,
        PointerDevice::Pen => PointerKind::Pen { tool: PenTool::Tip },
        PointerDevice::Virtual => PointerKind::Virtual,
        _ => return Err(unknown_action()),
    })
}

fn button_of(button: flui_protocol::input::PointerButton) -> PointerButton {
    match button {
        flui_protocol::input::PointerButton::Secondary => PointerButton::SECONDARY,
        flui_protocol::input::PointerButton::Middle => PointerButton::AUXILIARY,
        flui_protocol::input::PointerButton::Back => PointerButton::BACK,
        flui_protocol::input::PointerButton::Forward => PointerButton::FORWARD,
        _ => PointerButton::PRIMARY,
    }
}

/// A point the plan admitted: finite, and within its bound of the window.
fn point(at: LogicalPoint) -> Point<f64> {
    Point::new(at.x, at.y)
}

fn pressure_of(pressure: f64) -> Result<Pressure, LoweringError> {
    let range = invalid("a pressure is between 0 and 1");
    if !(0.0..=1.0).contains(&pressure) {
        return Err(range);
    }
    #[expect(
        clippy::cast_possible_truncation,
        reason = "a pressure in 0..=1 is a f32's to carry"
    )]
    Pressure::try_new(pressure as f32).map_err(|_| range)
}

/// A key the protocol names, by its one rule for a key ([`gestures::is_one_key`]): a W3C key name
/// (`Enter`, `Shift`), or the text the key types (`a`, `é`); `Dead` is a dead key whose accent the
/// protocol does not say. A name this window does not know, and anything that is not one key, is
/// refused rather than typed.
fn key_named(name: &str) -> Result<Key, LoweringError> {
    let refused = || invalid("a key is a W3C key name (`Enter`) or the text it types (`a`)");
    if !gestures::is_one_key(name) {
        return Err(refused());
    }
    if name == "Dead" {
        return Ok(Key::Dead(None));
    }
    if let Some(named) = NamedKey::from_w3c(name) {
        return Ok(Key::Named(named));
    }
    // A key name's shape that is no W3C name this window knows.
    if name.len() > 1 && name.bytes().all(|byte| byte.is_ascii_alphanumeric()) {
        return Err(refused());
    }
    Ok(Key::character(name))
}

fn ime_event(action: &ImeAction) -> Result<ImeEvent, LoweringError> {
    match action {
        ImeAction::SetComposition {
            text,
            caret_hidden: true,
            cursor,
        } => {
            if cursor.is_some() {
                return Err(invalid("a hidden caret has no position"));
            }
            Ok(ImeEvent::Preedit {
                text: text.clone(),
                cursor: None,
            })
        }
        ImeAction::SetComposition { text, cursor, .. } => {
            let caret = match cursor {
                None => text.len(),
                Some(cursor) => {
                    let cursor = usize::try_from(*cursor).unwrap_or(usize::MAX);
                    let chars = text.chars().count();
                    if cursor > chars {
                        return Err(invalid("a composition's caret is within its text"));
                    }
                    text.char_indices()
                        .nth(cursor)
                        .map_or(text.len(), |(at, _)| at)
                }
            };
            Ok(ImeEvent::Preedit {
                text: text.clone(),
                cursor: Some((caret, caret)),
            })
        }
        ImeAction::Commit { text } => Ok(ImeEvent::Commit(text.clone())),
        ImeAction::Cancel => Ok(ImeEvent::Preedit {
            text: String::new(),
            cursor: None,
        }),
        _ => Err(unknown_action()),
    }
}

/// What lowered input holds: its sources' pointers, as the platform's own would be, and the
/// keys it pressed. The agent keeps one for each input lease; [`host_input`] one for the
/// sequence it plays.
#[derive(Default)]
pub(crate) struct Held {
    pub(crate) pointers: Vec<Contact>,
    /// Pressed, the earliest first.
    pub(crate) keys: Vec<Key>,
}

/// One lowered pointer.
pub(crate) struct Contact {
    pub(crate) source: String,
    kind: PointerKind,
    id: PointerId,
    role: PointerRole,
    /// Where it is; `None` until it first moves.
    pub(crate) at: Option<Point<f64>>,
    pub(crate) buttons: PointerButtons,
}

impl Contact {
    /// The pointer as its events name it.
    pub(crate) fn info(&self) -> PointerSource {
        PointerSource::new(self.id, self.kind)
            .with_device(DeviceId::AGENT)
            .with_role(self.role)
    }
}

/// The modifiers `keys` hold.
pub(crate) fn modifiers_of(keys: &[Key]) -> Modifiers {
    keys.iter()
        .fold(Modifiers::NONE, |modifiers, key| match key {
            Key::Named(NamedKey::Shift) => modifiers.union(Modifiers::SHIFT),
            Key::Named(NamedKey::Control) => modifiers.union(Modifiers::CONTROL),
            Key::Named(NamedKey::Alt) => modifiers.union(Modifiers::ALT),
            Key::Named(NamedKey::AltGraph) => modifiers.union(Modifiers::ALT_GRAPH),
            Key::Named(NamedKey::Meta) => modifiers.union(Modifiers::META),
            _ => modifiers,
        })
}

/// A pointer sample at `time` and `at`, with `pressure` when the input names one.
///
/// # Errors
///
/// [`LoweringError::InvalidArgument`] for a point that is not finite.
pub(crate) fn sample(
    time: EventTime,
    at: Point<f64>,
    pressure: Option<Pressure>,
) -> Result<PointerSample, LoweringError> {
    let position = PointerPosition::try_new(at).map_err(|_| invalid("a point is finite"))?;
    let sample = PointerSample::new(time, position);
    Ok(match pressure {
        Some(pressure) => sample.with_pressure(pressure),
        None => sample,
    })
}

impl Held {
    /// The contact of `source`, made when it is first used; `pointers` counts the pointer ids
    /// handed out where it holds, and hands out the next.
    fn contact(
        &mut self,
        pointers: &mut u64,
        source: &Source,
    ) -> Result<&mut Contact, LoweringError> {
        if let Some(index) = self
            .pointers
            .iter()
            .position(|contact| contact.source == source.name)
        {
            let contact = &mut self.pointers[index];
            if contact.kind != source.kind {
                return Err(invalid(
                    "a pointer source keeps the kind of pointer it was first used as",
                ));
            }
            return Ok(contact);
        }
        let exhausted = || invalid("every pointer id lowered input hands out is taken");
        let next = pointers.checked_add(1).ok_or_else(exhausted)?;
        let id = INJECTED_POINTERS
            .checked_add(next)
            .and_then(|id| PointerId::try_from(id).ok())
            .ok_or_else(exhausted)?;
        *pointers = next;
        let role = if self
            .pointers
            .iter()
            .any(|contact| contact.kind == source.kind)
        {
            PointerRole::Additional
        } else {
            PointerRole::Primary
        };
        self.pointers.push(Contact {
            source: source.name.clone(),
            kind: source.kind,
            id,
            role,
            at: None,
            buttons: PointerButtons::NONE,
        });
        Ok(self
            .pointers
            .last_mut()
            .expect("BUG: a contact was just pushed"))
    }

    /// One input at `time`, of a script with `sources`: the held state moves on only when it
    /// makes its event; `None` for one that changes nothing the window sees.
    ///
    /// # Errors
    ///
    /// [`LoweringError::InvalidArgument`] for an input the window cannot take where the held
    /// state is: a pointer that goes down before it has moved, a source that changes its kind of
    /// pointer, a point that is not finite, no pointer id left.
    pub(crate) fn step(
        &mut self,
        pointers: &mut u64,
        sources: &[Source],
        input: Input,
        time: EventTime,
    ) -> Result<Option<PlatformInput>, LoweringError> {
        let modifiers = modifiers_of(&self.keys);
        let made = match input {
            Input::Down {
                source,
                button,
                pressure,
            } => {
                let contact = self.contact(pointers, &sources[source])?;
                let at = contact
                    .at
                    .ok_or_else(|| invalid("a pointer goes down before it has moved"))?;
                if contact.buttons.contains(button) {
                    return Ok(None);
                }
                let press = PointerPress::new(
                    contact.info(),
                    button,
                    contact.buttons,
                    sample(time, at, pressure)?,
                )
                .with_modifiers(modifiers);
                let event = if contact.buttons == PointerButtons::NONE {
                    PointerEvent::Down(press)
                } else {
                    PointerEvent::ButtonChange(ButtonChange::Pressed(press))
                };
                contact.buttons = contact.buttons.with(button);
                PlatformInput::Pointer(event)
            }
            Input::Up { source, button } => {
                let contact = self.contact(pointers, &sources[source])?;
                let (Some(at), true) = (contact.at, contact.buttons.contains(button)) else {
                    // Lifting a button that is up sends nothing.
                    return Ok(None);
                };
                let release = PointerRelease::new(
                    contact.info(),
                    button,
                    contact.buttons,
                    sample(time, at, None)?,
                )
                .with_modifiers(modifiers);
                contact.buttons = contact.buttons.without(button);
                let event = if contact.buttons == PointerButtons::NONE {
                    PointerEvent::Up(release)
                } else {
                    PointerEvent::ButtonChange(ButtonChange::Released(release))
                };
                PlatformInput::Pointer(event)
            }
            Input::Move {
                source,
                to,
                pressure,
            } => {
                let contact = self.contact(pointers, &sources[source])?;
                if contact.at == Some(to) {
                    return Ok(None);
                }
                let sample = sample(time, to, pressure)?;
                contact.at = Some(to);
                // A touch contact that is up has no position the window sees.
                if contact.kind == PointerKind::Touch && contact.buttons == PointerButtons::NONE {
                    return Ok(None);
                }
                PlatformInput::Pointer(PointerEvent::Move(
                    PointerMove::new(contact.info(), contact.buttons, sample)
                        .with_modifiers(modifiers),
                ))
            }
            Input::Cancel { source } => {
                let contact = self.contact(pointers, &sources[source])?;
                if contact.buttons == PointerButtons::NONE {
                    return Ok(None);
                }
                contact.buttons = PointerButtons::NONE;
                PlatformInput::Pointer(PointerEvent::Cancel(PointerCancel::new(
                    contact.info(),
                    time,
                    CancelReason::Platform,
                )))
            }
            Input::Scroll { source, at, delta } => {
                let contact = self.contact(pointers, &sources[source])?;
                let position =
                    PointerPosition::try_new(at).map_err(|_| invalid("a point is finite"))?;
                contact.at = Some(at);
                PlatformInput::Pointer(PointerEvent::Scroll(
                    ScrollEvent::new(contact.info(), time, position, delta)
                        .with_modifiers(modifiers),
                ))
            }
            Input::Key { state, key } => {
                let pressed = self.keys.iter().position(|held| *held == key);
                let state = match (state, pressed) {
                    (KeyState::Down(_), None) => {
                        self.keys.push(key.clone());
                        KeyState::Down(KeyPress::First)
                    }
                    // Pressing a pressed key repeats it, as WebDriver dispatches a second
                    // `keyDown` and as a platform repeats a held key.
                    (KeyState::Down(_), Some(_)) => KeyState::Down(KeyPress::AutoRepeat),
                    (KeyState::Up, Some(index)) => {
                        self.keys.remove(index);
                        KeyState::Up
                    }
                    // Lifting a key that is up sends nothing.
                    (KeyState::Up, None) => return Ok(None),
                };
                // A modifier's own event carries the modifiers as they are after it.
                PlatformInput::Keyboard(
                    KeyEvent::new(state, key, Code::Unidentified, time)
                        .with_modifiers(modifiers_of(&self.keys)),
                )
            }
            Input::Ime(event) => PlatformInput::Ime(event),
        };
        Ok(Some(made))
    }
}
