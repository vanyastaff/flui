//! An action sequence lowered into the input a window takes (ADR-0400 §2): the plan
//! [`flui_protocol::input::plan`] makes of it, as ticks of input at their offsets, and the held
//! input that turns each of them into the [`PlatformInput`] a platform would deliver, with its
//! pointers' positions and buttons and the keys pressed.
//!
//! Two players play what it lowers. The development agent's injection plays a script at a
//! window's frame boundaries, and what it leaves held belongs to the driver lease it went
//! through. [`host_input`] plays a sequence whole into the [`HostInput`] rows that a host with
//! no agent delivers on its own clock, and the rows a conformance table replays.
//!
//! The plan's bounds and refusals are the protocol's. Lowering refuses whole, before anything
//! plays, only what no window delivers: a key that is neither a W3C key name nor the text of
//! one, a composition caret outside its text. Whether a step fits what is held is known only as
//! it plays, since an earlier sequence may have left a contact down or a gesture under way, so
//! the held input refuses it there, at its tick: a pointer that goes down before it has moved, a
//! trackpad step outside a gesture, a scroll or a trackpad step of one source while another
//! source's gesture is under way.
//!
//! A trackpad source lowers into the two streams a platform reports a trackpad's fingers as
//! (ADR-0217 §4): a pinch or a rotation is a [`PanZoomEvent`] of the cumulative transform, and a
//! pan is a precise [`ScrollEvent`] with a phase, in pixels. Each stream starts at the first step
//! of its kind, so a gesture that only pans reports no pan-zoom, and both end where the gesture
//! does.
//!
//! A scroll or trackpad gesture under way (a trackpad gesture begun, the scroll gesture a wheel
//! opened with a phase and has not closed) belongs to the agent's device, and a window has
//! one (ADR-0410): a window keys a device's scroll and pan-zoom by the device, and every lowered
//! pointer is of [`DeviceId::AGENT`], so the device carries one such gesture at a time across
//! every source and lease, and a pointer's cancel, which withdraws the device's streams in the
//! window, takes the gesture back ahead of itself.

use std::collections::VecDeque;
use std::time::Duration;

use flui_foundation::geometry::Point;
use flui_platform::input::keyboard::{
    Code, Key, KeyEvent, KeyPress, KeyState, Modifiers, NamedKey,
};
use flui_platform::input::pointer::{
    ButtonChange, CancelReason, DeviceId, PanZoomEvent, PanZoomPhase, PanZoomTransform, PenTool,
    PointerButton, PointerButtons, PointerCancel, PointerEvent, PointerId, PointerKind,
    PointerMove, PointerPosition, PointerPress, PointerRelease, PointerRole, PointerSample,
    PointerSource, Pressure, ScrollDelta, ScrollEvent, ScrollPhase, ScrollPrecision, ScrollUnit,
};
use flui_platform::{EventTime, ImeEvent, PlatformInput};
use flui_protocol::{
    geometry::LogicalPoint, input::ActionSequence, input::ImeAction, input::PlanError,
    input::PlannedInput, input::PointerDevice, input::SourceKind, input::TimedInput,
    input::TrackpadAction, input::gestures,
};

use crate::HostInput;
use crate::recording_wire::{scroll_phase, scroll_precision};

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
    /// A window cannot deliver the input as asked. Refused whole: a key that is no W3C key name
    /// nor the text of one, a composition caret outside its text. Refused where it plays, by
    /// the held input: a pointer that goes down before it has moved anywhere, a source that
    /// changes its kind of pointer, a trackpad step outside a gesture or a gesture begun inside
    /// another, a pinch or a rotation that takes the cumulative transform out of range, a
    /// scroll or a trackpad step of one source while another source's gesture is under way.
    #[error("{reason}")]
    InvalidArgument {
        /// What the input breaks, for people.
        reason: &'static str,
    },
    /// A window does not take this kind of input: a source or an input
    /// this build does not know.
    #[error("{reason}")]
    NotSupported {
        /// Why, for people.
        reason: &'static str,
    },
    /// The sequence ends holding input: a pointer with a button pressed or its contact down, a
    /// scroll or trackpad gesture under way, or a key pressed. Only [`host_input`] refuses it,
    /// since only a driver lease keeps held input between two sequences.
    #[error(
        "the sequence ends holding {pointers} pointer(s), {gestures} scroll or trackpad \
         gesture(s) under way and {keys} key(s), and a host with no \
         driver lease keeps nothing that lets them go"
    )]
    LeftHeld {
        /// The pointers with a button pressed or their contact down.
        pointers: usize,
        /// The scroll or trackpad gestures under way: one at most, since the device carries one.
        gestures: usize,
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
/// Held input has one owner on each path (ADR-0400 §2): on the agent's, the driver lease keeps
/// what a sequence leaves held for the next one. A host with no agent has no lease, so a sequence
/// that ends holding a pointer's button, a contact, a key or a scroll or trackpad gesture under
/// way is refused here rather than played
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
/// [`LoweringError::NotSupported`] for a source this build does not know;
/// [`LoweringError::LeftHeld`] for one that ends holding input. Nothing of a refused sequence is
/// returned.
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
    let mut device = AgentDevice::default();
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
            held.step(
                &mut device,
                &script.sources,
                input,
                event_time(at)?,
                &mut Rows {
                    at,
                    rows: &mut rows,
                },
            )?;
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
    let gestures = usize::from(device.has_gesture());
    if pointers > 0 || gestures > 0 || !held.keys.is_empty() {
        return Err(LoweringError::LeftHeld {
            pointers,
            gestures,
            keys: held.keys.len(),
        });
    }
    Ok(rows)
}

/// Where a lowering puts the events it makes: the agent's batch as it is, a host's rows each
/// stamped with its offset. A sink of its own saves the host a buffer per sequence.
pub(crate) trait Events {
    /// `input` joins what was made, after everything made before it.
    fn push(&mut self, input: PlatformInput);
}

impl Events for Vec<PlatformInput> {
    fn push(&mut self, input: PlatformInput) {
        Vec::push(self, input);
    }
}

/// The rows of [`host_input`], taking each event at the offset of the step that makes it.
struct Rows<'a> {
    at: Duration,
    rows: &'a mut Vec<TimedHostInput>,
}

impl Events for Rows<'_> {
    fn push(&mut self, input: PlatformInput) {
        self.rows.push(TimedHostInput {
            at: self.at,
            input: HostInput::Platform(input),
        });
    }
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
        precision: ScrollPrecision,
        phase: Option<ScrollPhase>,
    },
    Key {
        state: KeyState,
        key: Key,
    },
    Ime(ImeEvent),
    Trackpad {
        source: usize,
        step: TrackpadStep,
    },
}

/// One step of a trackpad source's gesture.
pub(crate) enum TrackpadStep {
    /// The fingers come to rest at `at`.
    Begin { at: Point<f64> },
    /// The fingers pinch by the factor `scale` and turn by `rotation` radians, clockwise, since
    /// the step before.
    Zoom { scale: f64, rotation: f64 },
    /// The fingers scroll what is under them by `delta`.
    Pan { delta: ScrollDelta },
    /// The fingers lift.
    End,
}

/// `sequence` planned ([`flui_protocol::input::plan`]) and lowered into the input a window
/// takes.
///
/// # Errors
///
/// [`LoweringError::Plan`] for a sequence the plan refuses; [`LoweringError::InvalidArgument`]
/// for one whose keys or composition a window cannot deliver as asked;
/// [`LoweringError::NotSupported`] for a source or an input this build does not know.
pub(crate) fn lower(sequence: &ActionSequence) -> Result<Script, LoweringError> {
    let plan = flui_protocol::input::plan(sequence)?;
    let mut sources = Vec::new();
    // The script's source each planned source's inputs name, for a pointer, a wheel or a
    // trackpad.
    let mut pointer_of: Vec<Option<usize>> = Vec::with_capacity(plan.sources().len());
    for planned in plan.sources() {
        let kind = match planned.kind {
            SourceKind::Pointer(device) => Some(pointer_kind(device)?),
            SourceKind::Wheel => Some(PointerKind::Mouse),
            SourceKind::Trackpad => Some(PointerKind::Trackpad),
            SourceKind::Keys | SourceKind::Text | SourceKind::Ime => None,
            _ => return Err(unknown_action()),
        };
        pointer_of.push(kind.map(|kind| {
            sources.push(Source {
                name: planned
                    .id
                    .clone()
                    .expect("BUG: the plan names every pointer, wheel and trackpad source"),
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
    let source =
        || {
            pointer_of.get(timed.source).copied().flatten().expect(
                "BUG: a pointer input names a pointer, wheel or trackpad source of its plan",
            )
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
            precision,
            phase,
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
                precision: scroll_precision(*precision),
                phase: phase.map(scroll_phase),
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
        PlannedInput::Trackpad(action) => Input::Trackpad {
            source: source(),
            step: trackpad_step(action)?,
        },
        _ => return Err(unknown_action()),
    })
}

/// One trackpad action as the step of its gesture. A pan is the scroll its fingers ask for, in
/// the terms of a wheel's delta: what is under the fingers scrolls by it, in pixels.
fn trackpad_step(action: &TrackpadAction) -> Result<TrackpadStep, LoweringError> {
    Ok(match action {
        TrackpadAction::Begin { at } => TrackpadStep::Begin { at: point(*at) },
        TrackpadAction::Pinch { scale } => TrackpadStep::Zoom {
            scale: *scale,
            rotation: 0.0,
        },
        TrackpadAction::Rotate { degrees } => TrackpadStep::Zoom {
            scale: 1.0,
            rotation: degrees.to_radians(),
        },
        TrackpadAction::Pan { dx, dy } => TrackpadStep::Pan {
            delta: ScrollDelta::try_new(ScrollUnit::Pixels, *dx, *dy)
                .map_err(|_| invalid("a scroll delta is finite"))?,
        },
        TrackpadAction::End => TrackpadStep::End,
        // The plan makes a pause the time between two inputs, never an input.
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
            | Self::Scroll { source, .. }
            | Self::Trackpad { source, .. } => *source += offset,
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

/// The name the protocol gives `key`, the inverse of [`key_named`]: its W3C name, the text it
/// types, or `Dead`.
pub(crate) fn key_name(key: &Key) -> String {
    match key {
        Key::Character(text) => text.as_str().to_owned(),
        Key::Named(named) => named.as_str().to_owned(),
        Key::Dead(_) => "Dead".to_owned(),
        // A key a later platform release adds, which no sequence can name.
        _ => NamedKey::Unidentified.as_str().to_owned(),
    }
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
/// keys it pressed. The agent keeps one for each driver lease; [`host_input`] one for the
/// sequence it plays.
#[derive(Default)]
pub(crate) struct Held {
    /// Its contacts, by name. The one that went down latest is the last, so a release lets them
    /// go from the end.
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

/// The agent's one device in a window, [`DeviceId::AGENT`], which every lowered pointer is of:
/// the pointer ids it has handed out, and the scroll or trackpad gesture it has under way.
///
/// A window keeps one scroll latch and one pan-zoom session for a device, so the device carries
/// one such gesture at a time, whichever source began it and through whichever driver lease, and
/// a cancel of any of its pointers, which withdraws both in the window, takes the gesture back
/// ahead of itself (ADR-0410). The agent keeps one for each window, which its leases share;
/// [`host_input`] one for the sequence it plays.
///
/// The gesture is the device's side of it: what the device began and has not ended. A window
/// ends its own record of one without the device (a latch idle past its time, focus lost, a
/// pause), as it does under a platform's device whose fingers are still down, and the gesture
/// here stays under way until a step ends it or it is taken back.
#[derive(Default)]
pub(crate) struct AgentDevice {
    /// How many pointer ids it has handed out.
    pointers: u64,
    under_way: Option<UnderWay>,
}

/// A scroll or trackpad gesture the device began and has not ended.
struct UnderWay {
    /// The pointer of the source that began it, as its events name it.
    pointer: PointerSource,
    /// Where it began (a trackpad's) or last scrolled (a wheel's).
    at: PointerPosition,
    streams: Streams,
}

/// The streams of a gesture under way that the window was told of.
enum Streams {
    Trackpad(TrackpadGesture),
    /// The scroll gesture a wheel's phase opened, of the precision its scrolls carry.
    Wheel(ScrollPrecision),
}

/// A trackpad gesture under way: which of its two streams the window was told of.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
struct TrackpadGesture {
    /// The cumulative pinch and rotation, from the step that started the pan-zoom.
    zoom: Option<PanZoomTransform>,
    /// Whether the phased scroll began.
    panning: bool,
}

impl AgentDevice {
    /// Whether a scroll or trackpad gesture is under way.
    pub(crate) fn has_gesture(&self) -> bool {
        self.under_way.is_some()
    }

    /// Whether the gesture under way is one a contact of `held` began.
    pub(crate) fn gesture_is_of(&self, held: &Held) -> bool {
        self.under_way.as_ref().is_some_and(|under_way| {
            held.pointers
                .iter()
                .any(|contact| contact.id == under_way.pointer.id)
        })
    }

    /// Refuses a scroll or a trackpad step of the source whose pointer is `pointer` (`None`
    /// before its first use) while another source's gesture is under way: a second source's
    /// would replace the first's in the window with nothing said.
    fn free_for(&self, pointer: Option<PointerId>) -> Result<(), LoweringError> {
        match &self.under_way {
            Some(under_way) if Some(under_way.pointer.id) != pointer => Err(invalid(
                "the agent's device carries one scroll or trackpad gesture at a time",
            )),
            _ => Ok(()),
        }
    }

    /// The platform takes back the gesture under way, stamped `time`: each stream the window
    /// was told of is cancelled, into `out`, a trackpad gesture's pan-zoom and phased scroll or
    /// the scroll gesture a wheel's phase opened. Nothing when none is under way.
    pub(crate) fn take_back(&mut self, time: EventTime, out: &mut impl Events) {
        let Some(UnderWay {
            pointer,
            at,
            streams,
        }) = self.under_way.take()
        else {
            return;
        };
        let still = ScrollDelta::zero(ScrollUnit::Pixels);
        match streams {
            Streams::Trackpad(gesture) => {
                if gesture.zoom.is_some() {
                    out.push(pan_zoom(
                        pointer,
                        time,
                        at,
                        PanZoomPhase::Cancelled,
                        Modifiers::NONE,
                    ));
                }
                if gesture.panning {
                    out.push(phased_scroll(
                        pointer,
                        time,
                        at,
                        ScrollPhase::Cancelled,
                        still,
                        Modifiers::NONE,
                    ));
                }
            }
            Streams::Wheel(precision) => {
                out.push(PlatformInput::Pointer(PointerEvent::Scroll(
                    ScrollEvent::new(pointer, time, at, still)
                        .with_precision(precision)
                        .with_phase(ScrollPhase::Cancelled),
                )));
            }
        }
    }

    /// A wheel's scroll of `pointer` at `at` with `phase`, after its event was made: a phase
    /// that ends a scroll gesture (`Ended`, `Cancelled`, `MomentumEnded`) closes the one under
    /// way, any other opens one or goes on with it, and a scroll with no phase is no gesture.
    ///
    /// A wheel's phases are its device's report and are passed on as written, so a `Began`
    /// inside its own gesture restarts it in the window as a device's would; a trackpad's are
    /// made here ([`Self::trackpad`]), which is why that one keeps their order.
    fn scrolled(
        &mut self,
        pointer: PointerSource,
        at: PointerPosition,
        precision: ScrollPrecision,
        phase: Option<ScrollPhase>,
    ) {
        match phase {
            Some(ScrollPhase::Ended | ScrollPhase::Cancelled | ScrollPhase::MomentumEnded) => {
                self.under_way = None;
            }
            Some(_) => {
                self.under_way = Some(UnderWay {
                    pointer,
                    at,
                    streams: Streams::Wheel(precision),
                });
            }
            None => {
                if let Some(under_way) = &mut self.under_way {
                    under_way.at = at;
                }
            }
        }
    }

    /// The trackpad gesture under way, which [`Self::free_for`] has shown is `pointer`'s if any
    /// is, and the point it began at.
    fn trackpad_under_way(
        &mut self,
    ) -> Result<(&mut TrackpadGesture, PointerPosition), LoweringError> {
        match &mut self.under_way {
            Some(UnderWay {
                at,
                streams: Streams::Trackpad(gesture),
                ..
            }) => Ok((gesture, *at)),
            _ => Err(invalid(
                "a trackpad gesture begins before it pinches, rotates, pans or ends",
            )),
        }
    }

    /// One step of the gesture of the trackpad source whose pointer is `pointer`, at `time`, as
    /// the events it makes, into `out`. The first pinch or rotation starts the pan-zoom before
    /// its update, and the first pan begins the phased scroll with an event that scrolls nothing
    /// before its own; the end closes each stream the gesture started.
    ///
    /// # Errors
    ///
    /// [`LoweringError::InvalidArgument`] for a gesture begun inside another, a step with no
    /// gesture begun, a point that is not finite, and a pinch or a rotation that takes the
    /// cumulative scale out of the positive finite numbers or the cumulative rotation out of the
    /// finite ones; nothing is made and the gesture is as it was.
    fn trackpad(
        &mut self,
        pointer: PointerSource,
        step: TrackpadStep,
        time: EventTime,
        modifiers: Modifiers,
        out: &mut impl Events,
    ) -> Result<(), LoweringError> {
        let still = ScrollDelta::zero(ScrollUnit::Pixels);
        match step {
            TrackpadStep::Begin { at } => {
                if self.under_way.is_some() {
                    return Err(invalid("a trackpad gesture ends before the next begins"));
                }
                let at = PointerPosition::try_new(at).map_err(|_| invalid("a point is finite"))?;
                self.under_way = Some(UnderWay {
                    pointer,
                    at,
                    streams: Streams::Trackpad(TrackpadGesture::default()),
                });
            }
            TrackpadStep::Zoom { scale, rotation } => {
                let (gesture, position) = self.trackpad_under_way()?;
                let from = gesture.zoom.unwrap_or(PanZoomTransform::IDENTITY);
                let to =
                    PanZoomTransform::try_new(from.scale() * scale, from.rotation() + rotation)
                        .map_err(|_| {
                            invalid("a trackpad gesture's cumulative scale is positive and finite, and its rotation finite")
                        })?;
                if gesture.zoom.is_none() {
                    out.push(pan_zoom(
                        pointer,
                        time,
                        position,
                        PanZoomPhase::Start,
                        modifiers,
                    ));
                }
                gesture.zoom = Some(to);
                out.push(pan_zoom(
                    pointer,
                    time,
                    position,
                    PanZoomPhase::Update(to),
                    modifiers,
                ));
            }
            TrackpadStep::Pan { delta } => {
                let (gesture, position) = self.trackpad_under_way()?;
                if !gesture.panning {
                    gesture.panning = true;
                    out.push(phased_scroll(
                        pointer,
                        time,
                        position,
                        ScrollPhase::Began,
                        still,
                        modifiers,
                    ));
                }
                out.push(phased_scroll(
                    pointer,
                    time,
                    position,
                    ScrollPhase::Changed,
                    delta,
                    modifiers,
                ));
            }
            TrackpadStep::End => {
                let (gesture, position) = self.trackpad_under_way()?;
                let ended = *gesture;
                self.under_way = None;
                if ended.zoom.is_some() {
                    out.push(pan_zoom(
                        pointer,
                        time,
                        position,
                        PanZoomPhase::End,
                        modifiers,
                    ));
                }
                if ended.panning {
                    out.push(phased_scroll(
                        pointer,
                        time,
                        position,
                        ScrollPhase::Ended,
                        still,
                        modifiers,
                    ));
                }
            }
        }
        Ok(())
    }
}

/// One event of a trackpad gesture's pinch and rotation.
fn pan_zoom(
    pointer: PointerSource,
    time: EventTime,
    position: PointerPosition,
    phase: PanZoomPhase,
    modifiers: Modifiers,
) -> PlatformInput {
    PlatformInput::Pointer(PointerEvent::PanZoom(
        PanZoomEvent::new(pointer, time, position, phase).with_modifiers(modifiers),
    ))
}

/// One event of a trackpad gesture's pan: a precise scroll at `phase` of its gesture.
fn phased_scroll(
    pointer: PointerSource,
    time: EventTime,
    position: PointerPosition,
    phase: ScrollPhase,
    delta: ScrollDelta,
    modifiers: Modifiers,
) -> PlatformInput {
    PlatformInput::Pointer(PointerEvent::Scroll(
        ScrollEvent::new(pointer, time, position, delta)
            .with_precision(ScrollPrecision::Precise)
            .with_phase(phase)
            .with_modifiers(modifiers),
    ))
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
    /// The contact of `source`, made when it is first used, with the next pointer id `device`
    /// hands out.
    fn contact(
        &mut self,
        device: &mut AgentDevice,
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
        let next = device.pointers.checked_add(1).ok_or_else(exhausted)?;
        let id = INJECTED_POINTERS
            .checked_add(next)
            .and_then(|id| PointerId::try_from(id).ok())
            .ok_or_else(exhausted)?;
        device.pointers = next;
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

    /// The contact of `source` went down: it is the latest, so it goes last in
    /// [`Self::pointers`], and the contacts behind it keep their order.
    fn went_down(&mut self, source: &Source) {
        if let Some(at) = self
            .pointers
            .iter()
            .position(|contact| contact.source == source.name)
        {
            self.pointers[at..].rotate_left(1);
        }
    }

    /// The pointer of `source`, once the source was used.
    fn pointer_of(&self, source: &Source) -> Option<PointerId> {
        self.pointers
            .iter()
            .find(|contact| contact.source == source.name)
            .map(|contact| contact.id)
    }

    /// One input at `time`, of a script with `sources`, on `device`, as the events it makes, pushed
    /// into `out`:
    /// none for an input that changes nothing the window sees, two where a trackpad step starts
    /// or ends a stream, and before a pointer's cancel the cancel of each stream of the gesture the
    /// device has
    /// under way. The held state and the device's move on only when the input makes its events: an
    /// input that is refused leaves both as they were, so a source it named for the first time
    /// keeps neither its name nor a pointer id.
    ///
    /// # Errors
    ///
    /// [`LoweringError::InvalidArgument`] for an input the window cannot take where the held
    /// state is: a pointer that goes down before it has moved, a source that changes its kind of
    /// pointer, a point that is not finite, no pointer id left, a trackpad step outside a gesture
    /// or a gesture begun inside another, a cumulative pinch that leaves the positive finite
    /// scales, a scroll or a trackpad step of one source while another source's gesture is under
    /// way on the device.
    pub(crate) fn step(
        &mut self,
        device: &mut AgentDevice,
        sources: &[Source],
        input: Input,
        time: EventTime,
        out: &mut impl Events,
    ) -> Result<(), LoweringError> {
        let (contacts, pointers) = (self.pointers.len(), device.pointers);
        let taken = self.take(device, sources, input, time, out);
        if taken.is_err() {
            self.pointers.truncate(contacts);
            device.pointers = pointers;
        }
        taken
    }

    /// [`Self::step`], which undoes the contact this makes for a source first named by an input
    /// it then refuses.
    fn take(
        &mut self,
        device: &mut AgentDevice,
        sources: &[Source],
        input: Input,
        time: EventTime,
        out: &mut impl Events,
    ) -> Result<(), LoweringError> {
        let modifiers = modifiers_of(&self.keys);
        let made = match input {
            Input::Down {
                source,
                button,
                pressure,
            } => {
                let contact = self.contact(device, &sources[source])?;
                let at = contact
                    .at
                    .ok_or_else(|| invalid("a pointer goes down before it has moved"))?;
                if contact.buttons.contains(button) {
                    return Ok(());
                }
                let press = PointerPress::new(
                    contact.info(),
                    button,
                    contact.buttons,
                    sample(time, at, pressure)?,
                )
                .with_modifiers(modifiers);
                let goes_down = contact.buttons == PointerButtons::NONE;
                let event = if goes_down {
                    PointerEvent::Down(press)
                } else {
                    PointerEvent::ButtonChange(ButtonChange::Pressed(press))
                };
                contact.buttons = contact.buttons.with(button);
                if goes_down {
                    self.went_down(&sources[source]);
                }
                PlatformInput::Pointer(event)
            }
            Input::Up { source, button } => {
                let contact = self.contact(device, &sources[source])?;
                let (Some(at), true) = (contact.at, contact.buttons.contains(button)) else {
                    // Lifting a button that is up sends nothing.
                    return Ok(());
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
                let contact = self.contact(device, &sources[source])?;
                if contact.at == Some(to) {
                    return Ok(());
                }
                let sample = sample(time, to, pressure)?;
                contact.at = Some(to);
                // A touch contact that is up has no position the window sees.
                if contact.kind == PointerKind::Touch && contact.buttons == PointerButtons::NONE {
                    return Ok(());
                }
                PlatformInput::Pointer(PointerEvent::Move(
                    PointerMove::new(contact.info(), contact.buttons, sample)
                        .with_modifiers(modifiers),
                ))
            }
            Input::Cancel { source } => {
                let contact = self.contact(device, &sources[source])?;
                if contact.buttons == PointerButtons::NONE {
                    return Ok(());
                }
                contact.buttons = PointerButtons::NONE;
                let cancel = PlatformInput::Pointer(PointerEvent::Cancel(PointerCancel::new(
                    contact.info(),
                    time,
                    CancelReason::Platform,
                )));
                // A window withdraws a device's scroll and pan-zoom as one of its pointers is
                // cancelled, and every lowered pointer is of one device: the gesture under way
                // is taken back first, whichever source began it.
                device.take_back(time, out);
                cancel
            }
            Input::Scroll {
                source,
                at,
                delta,
                precision,
                phase,
            } => {
                device.free_for(self.pointer_of(&sources[source]))?;
                let contact = self.contact(device, &sources[source])?;
                let position =
                    PointerPosition::try_new(at).map_err(|_| invalid("a point is finite"))?;
                contact.at = Some(at);
                let pointer = contact.info();
                let mut scroll = ScrollEvent::new(pointer, time, position, delta)
                    .with_precision(precision)
                    .with_modifiers(modifiers);
                if let Some(phase) = phase {
                    scroll = scroll.with_phase(phase);
                }
                // One that opens a scroll gesture leaves it the device's until a phase closes
                // it, in this sequence or a later one.
                device.scrolled(pointer, position, precision, phase);
                PlatformInput::Pointer(PointerEvent::Scroll(scroll))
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
                    (KeyState::Up, None) => return Ok(()),
                };
                // A modifier's own event carries the modifiers as they are after it.
                PlatformInput::Keyboard(
                    KeyEvent::new(state, key, Code::Unidentified, time)
                        .with_modifiers(modifiers_of(&self.keys)),
                )
            }
            Input::Ime(event) => PlatformInput::Ime(event),
            Input::Trackpad { source, step } => {
                device.free_for(self.pointer_of(&sources[source]))?;
                let pointer = self.contact(device, &sources[source])?.info();
                return device.trackpad(pointer, step, time, modifiers, out);
            }
        };
        out.push(made);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use flui_platform::input::keyboard::NamedKey;

    use super::{key_name, key_named};

    /// `key_name` gives back the name `key_named` read, for every W3C key name, a dead key and
    /// the text a key types: `session.holds` lists a key as the sequence named it.
    #[test]
    fn key_name_is_the_inverse_of_key_named() {
        let names = NamedKey::ALL.iter().map(|named| named.as_str());
        for name in names.chain(["a", "A", "é", "1", " ", "Dead"]) {
            let key = key_named(name).unwrap_or_else(|error| panic!("{name}: {error:?}"));
            assert_eq!(key_name(&key), name, "{key:?}");
        }
    }
}
