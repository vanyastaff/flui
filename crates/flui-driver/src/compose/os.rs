//! A sequence sent through the session's OS lane, and what the app says it did.
//!
//! - **Refused before anything is touched.** What no lane sends, and what this one cannot, is
//!   refused before the desktop is locked, the window located or the run announced. A desktop
//!   another session holds is refused `busy`: nothing waits for it.
//! - **Looked at again, last of all.** Between the checks that aimed the act and its first event the
//!   driver locks the desktop, finds the window on it and, for a delta, reads its tree. An element
//!   whose point is no longer where they found it, the one a drag ends on included, is refused, not
//!   pressed where it was.
//! - **Answered by the app.** The app counts the input the platform delivers to its window, and the
//!   text it types however it comes: from keys, from an input method, or written into the field by
//!   the platform. The driver reads the counts, sends, and has the app hold its answer until each
//!   count grew by what was sent ([`Condition::Input`], [`Condition::Typed`]): nothing is polled,
//!   and a session that ran for an hour reads no more than one that just began. The act `ran` when
//!   all of it arrived; otherwise it `may_have_run`, and the answer says what did.
//! - **The reading asked for** is taken on a frame presented after the input arrived, against the
//!   tree the window had before it was sent.
//!
//! `ran` says that the counts grew as the act was to grow them, not that nothing was lost or whose
//! input it was. They name kinds, not senders: a click or a key that arrives while the app is still
//! being delivered the act counts as the act's, a person's and the late end of an earlier act alike.
//! The lane's guard ends the run at a person's input up to the last event sent; what an agent injects
//! is never counted. Every case where `ran` answers an act that lost a part is in the crate's
//! `ARCHITECTURE.md`.

use std::time::Duration;

use flui_protocol::act::{
    ActOutcome, ActionabilityCheck, ActionabilityParams, Effect, EffectKind, JournalSpan,
};
use flui_protocol::error::ErrorCode;
use flui_protocol::geometry::LogicalPoint;
use flui_protocol::input::{
    ActionSequence, ImeAction, InputCount, InputKind, InputPath, InputSource, Journal,
    JournalParams, PointerDevice,
    counting::{CountedKey, KeyCount, text_units},
};

use flui_protocol::method;
use flui_protocol::session::{Isolation, Placement, WindowParams};
use flui_protocol::snapshot::{
    DELTA_NODES, SNAPSHOT_NODES, Snapshot, SnapshotReading, TreeSnapshot,
};
use flui_protocol::tree::{ReadParams, ReadQuery, Tree, WindowId};
use flui_protocol::wait::{Condition, WaitEnd};

use super::{Aim, landing_point, wait_until};
use crate::driver::Driver;
use crate::error::{Error, Result};
use crate::lane::Lane;
use crate::os_input::{Announcement, OsDevice};
use crate::steps::{self, OsEvent};

/// How long the app has to be delivered input its OS accepted: a queue, not an animation.
const DELIVERED_WITHIN: Duration = Duration::from_secs(1);

/// How long the window has to present the frame a reading is taken on. A hidden window presents
/// none, and is read as it stands.
const PRESENTED_WITHIN: Duration = Duration::from_secs(1);

/// How far apart, in logical pixels, two readings of one point are the same point: rounding, as the
/// app's own `stable` check allows it.
const SAME_POINT: f64 = 1e-3;

/// Send `sequence` into `window` through the session's OS lane and answer what it did there, with
/// `snapshot`: see the [module docs](self). `aims` is where its pointer lands, in turn: none, for a
/// sequence that aims at nothing or whose caller took the checks off.
pub(super) fn perform(
    driver: &mut Driver,
    window: WindowId,
    aims: &[Aim],
    sequence: &ActionSequence,
    snapshot: Snapshot,
) -> Result<ActOutcome> {
    // The same admission `send_guarded` holds, asked before anything is locked or announced.
    run(driver, crate::lane::admit)??;
    let (isolation, composes, name) = driver
        .lane()
        .map(|lane| {
            let capabilities = lane.capabilities();
            (
                capabilities.isolation,
                capabilities.compositions,
                lane.name().to_owned(),
            )
        })
        .ok_or_else(no_lane)?;
    let admitted = steps::admit(sequence)?;
    let has = |wanted: fn(&InputSource) -> bool| sequence.sources.iter().any(wanted);
    if has(|source| matches!(source, InputSource::Ime { .. })) && !composes {
        return Err(crate::lane::no_composition(&name));
    }
    // A headless browser is the session's own: its input lands on no desktop another session's
    // could interleave with.
    if isolation != Isolation::HeadlessBrowser {
        driver.lock_os_input()?;
    }
    let placement: Placement =
        driver.agent::<method::WindowPlacement>(WindowParams::new(window), Duration::ZERO)?;
    let geometry = run(driver, move |lane| lane.locate_window(&placement))??;
    let events = steps::events_of(&admitted, &geometry)?;
    let announcement = match driver.scenario() {
        Some(scenario) if !scenario.devices().is_empty() => {
            Announcement::new(scenario.devices().to_vec(), scenario.duration(), isolation)
        }
        _ => Announcement::new(devices_of(&events), played(&events), isolation),
    };
    driver.announce_once(|| announcement.to_string());
    let expected = Expected::of(&events);
    let tree_before = match snapshot {
        Snapshot::Delta => Some(TreeSnapshot::new(window, tree(driver, window)?)),
        _ => None,
    };
    let before = counted(driver, window)?;
    if has(|source| {
        matches!(
            source,
            InputSource::Pointer { .. } | InputSource::Wheel { .. }
        )
    }) {
        for aim in aims {
            still_there(driver, aim)?;
        }
    }
    run(driver, move |lane| crate::lane::send_guarded(lane, &events))??;
    // The input went out: from here on, a failure to read what it did leaves its effect unknown,
    // never not run.
    let mut outcome = match arrived(driver, window, &expected, &before) {
        Ok(outcome) => outcome,
        Err(error) => ActOutcome::new(
            InputPath::Os,
            Effect::new(EffectKind::MayHaveRun).detail(format!(
                "the OS accepted the input, and the app could not be asked what arrived: {error}"
            )),
        ),
    };
    if snapshot != Snapshot::None {
        outcome.snapshot = reading(driver, window, snapshot, tree_before.as_ref()).ok();
        outcome.readback_failed = outcome.snapshot.is_none();
    }
    Ok(outcome)
}

fn no_lane() -> Error {
    Error::not_supported("os_input", "the session has no OS lane")
}

fn run<R: Send + 'static>(
    driver: &Driver,
    job: impl FnOnce(&mut dyn Lane) -> R + Send + 'static,
) -> Result<R> {
    driver.lane().ok_or_else(no_lane)?.run(job)
}

/// Refuses `aim` when a pointer would no longer reach its element at the point the checks found.
fn still_there(driver: &mut Driver, aim: &Aim) -> Result<()> {
    let Some(element) = aim.element else {
        return Ok(());
    };
    let now = driver
        .agent::<method::ElementActionability>(ActionabilityParams::new(element), Duration::ZERO)?;
    let moved = || {
        let there = landing_point(&now).is_some_and(|now| {
            (now.x - aim.point.x).abs() < SAME_POINT && (now.y - aim.point.y).abs() < SAME_POINT
        });
        (!there).then_some(ActionabilityCheck::Stable)
    };
    let Some(failed) = now.first_failed().or_else(moved) else {
        return Ok(());
    };
    let LogicalPoint { x, y } = aim.point;
    Err(Error::NotActionable {
        failed: Some(failed),
        message: format!(
            "{element} could be pressed at ({x}, {y}), and was not {} when the input was about to \
             go out",
            failed.name()
        ),
        covered_by: now.covered_by,
        effect: None,
        retry: ErrorCode::NotActionable.default_retry(),
    })
}

/// How much input the platform delivered to `window` so far, and no entry of its journal.
fn counted(driver: &mut Driver, window: WindowId) -> Result<Journal> {
    let mut params = JournalParams::new(window);
    params.max_entries = Some(0);
    driver.agent::<method::InputJournal>(params, Duration::ZERO)
}

/// What the input `expected` stands for did, by what `window` was delivered since `before`: waits
/// for all of it to arrive, at most [`DELIVERED_WITHIN`].
fn arrived(
    driver: &mut Driver,
    window: WindowId,
    expected: &Expected,
    before: &Journal,
) -> Result<ActOutcome> {
    let held = match expected.condition(before) {
        Some(condition) => {
            wait_until(driver, window, condition, DELIVERED_WITHIN)?.end == WaitEnd::Satisfied
        }
        None => false,
    };
    let after = match counted(driver, window) {
        Ok(after) => after,
        // The input closed its window, which counts no more: the wait saw it all arrive.
        Err(_) if held => return Ok(ActOutcome::new(InputPath::Os, Effect::new(EffectKind::Ran))),
        Err(error) => return Err(error),
    };
    // The last of it can arrive as the wait ends, so what the wait did not see is looked for once
    // more.
    let effect = if held || expected.arrived(before, &after) {
        Effect::new(EffectKind::Ran)
    } else {
        Effect::new(EffectKind::MayHaveRun).detail(expected.delivered(before, &after))
    };
    let mut outcome = ActOutcome::new(InputPath::Os, effect);
    outcome.observed = (after.last > before.last).then(|| JournalSpan {
        from: before.last + 1,
        to: after.last,
    });
    Ok(outcome)
}

/// What a sequence should have the app say it was delivered, by the rule the app counts by
/// ([`Journal::counts`], [`Journal::typed`]), and no more than every platform delivers:
///
/// - a press and a release of a pointer count one each, and those of a key what [`KeyCount`] says;
/// - a text counts the UTF-16 code units it types;
/// - scrolls count one together: a host hands the app the ones of one turn as one, so the app says
///   that scrolling arrived, not that all of it did;
/// - moves, pauses and the steps of a composition count nothing.
#[derive(Default)]
struct Expected {
    /// Of each kind, how many.
    counts: Vec<InputCount>,
    /// How much text, in UTF-16 code units, a line break as the one key that types it.
    typed: u64,
}

impl Expected {
    fn of(events: &[OsEvent]) -> Self {
        let mut expected = Self::default();
        // The keys held after the events counted so far.
        let mut held: Vec<&str> = Vec::new();
        for event in events {
            match event {
                OsEvent::PointerDown { .. } => expected.count(InputKind::PointerDown),
                OsEvent::PointerUp { .. } => expected.count(InputKind::PointerUp),
                // Pressed again while it is held, a key repeats, which the app does not count.
                OsEvent::KeyDown(key) if held.contains(&key.as_str()) => {}
                OsEvent::KeyDown(key) => {
                    let count =
                        KeyCount::of_press(CountedKey::of_protocol(key), is_shortcut(&held));
                    expected.key(InputKind::KeyDown, count);
                    held.push(key);
                }
                OsEvent::KeyUp(key) => {
                    held.retain(|held| *held != key.as_str());
                    let count =
                        KeyCount::of_release(CountedKey::of_protocol(key), is_shortcut(&held));
                    expected.key(InputKind::KeyUp, count);
                }
                OsEvent::Scroll { .. } => {
                    let scrolls = |count: &InputCount| count.kind == InputKind::Scroll;
                    if !expected.counts.iter().any(scrolls) {
                        expected.count(InputKind::Scroll);
                    }
                }
                OsEvent::Text(text) | OsEvent::Composition(ImeAction::Commit { text }) => {
                    expected.typed += text_units(&text.replace("\r\n", "\n"));
                }
                _ => {}
            }
        }
        expected
    }

    fn count(&mut self, kind: InputKind) {
        match self.counts.iter_mut().find(|count| count.kind == kind) {
            Some(count) => count.count += 1,
            None => self.counts.push(InputCount::new(kind, 1)),
        }
    }

    /// Counts one end of a key, `kind`, by the rule the app counts by.
    fn key(&mut self, kind: InputKind, count: KeyCount) {
        match count {
            KeyCount::Key => self.count(kind),
            KeyCount::Text(units) => self.typed += units,
            _ => {}
        }
    }

    /// The condition that holds once a window that had been delivered `before` was delivered all
    /// of it too; `None` for a sequence that delivers nothing the app counts.
    fn condition(&self, before: &Journal) -> Option<Condition> {
        let mut all: Vec<Condition> = self
            .counts
            .iter()
            .map(|new| {
                let count = before.count(new.kind).saturating_add(new.count);
                Condition::Input(InputCount::new(new.kind, count))
            })
            .collect();
        if self.typed > 0 {
            all.push(Condition::Typed(before.typed.saturating_add(self.typed)));
        }
        (!all.is_empty()).then_some(Condition::All(all))
    }

    /// Whether a window that counted `before`, and `after` it was sent, was delivered all of it.
    fn arrived(&self, before: &Journal, after: &Journal) -> bool {
        let expects = self.typed > 0 || !self.counts.is_empty();
        expects
            && typed_since(before, after) >= self.typed
            && self
                .counts
                .iter()
                .all(|count| grew(before, after, count.kind) >= count.count)
    }

    /// What of it a window that counted `before`, and `after` it was sent, was delivered.
    fn delivered(&self, before: &Journal, after: &Journal) -> String {
        let mut arrived: Vec<String> = self
            .counts
            .iter()
            .map(|sent| {
                let grown = grew(before, after, sent.kind).min(sent.count);
                format!("{grown} of {} {}", sent.count, sent.kind.name())
            })
            .collect();
        if self.typed > 0 {
            let typed = typed_since(before, after).min(self.typed);
            arrived.push(format!(
                "{typed} of {} UTF-16 code units of text",
                self.typed
            ));
        }
        if arrived.is_empty() {
            return "the OS accepted the input, which holds nothing the app counts: moves, \
                    modifiers, or the steps of a composition"
                .to_owned();
        }
        format!(
            "the OS accepted the input, and the app was delivered {}",
            arrived.join(", ")
        )
    }
}

/// Whether a key pressed or let go with `held` is a shortcut, not text, as the app reads the
/// modifiers it is delivered with (`flui_platform`'s `Modifiers::is_command`).
fn is_shortcut(held: &[&str]) -> bool {
    let holds = |key| held.contains(&key);
    holds("Meta") || (holds("Control") && !holds("Alt") && !holds("AltGraph"))
}

/// How many more inputs of `kind` a window had been delivered `after` than `before`.
fn grew(before: &Journal, after: &Journal, kind: InputKind) -> u64 {
    after.count(kind).saturating_sub(before.count(kind))
}

/// How much more text had been typed into a window `after` than `before`.
const fn typed_since(before: &Journal, after: &Journal) -> u64 {
    after.typed.saturating_sub(before.typed)
}

/// What `snapshot` reads of `window` once it presented a frame: a delta against `before`, or the
/// whole tree.
fn reading(
    driver: &mut Driver,
    window: WindowId,
    snapshot: Snapshot,
    before: Option<&TreeSnapshot>,
) -> Result<SnapshotReading> {
    wait_until(driver, window, Condition::Frames(1), PRESENTED_WITHIN)?;
    let now = tree(driver, window)?;
    Ok(match (snapshot, before) {
        (Snapshot::Delta, Some(before)) => {
            let now = TreeSnapshot::new(window, now);
            SnapshotReading::Delta(before.delta_to(&now, false, DELTA_NODES))
        }
        _ => SnapshotReading::Full(now),
    })
}

/// `window`'s tree, as an action's own reading takes it.
fn tree(driver: &mut Driver, window: WindowId) -> Result<Tree> {
    let query = ReadQuery::new().max_nodes(SNAPSHOT_NODES);
    driver.agent::<method::WindowSnapshot>(ReadParams::new(window).query(query), Duration::ZERO)
}

/// How long sending `events` takes: the sum of their pauses, which end at the plan's end.
fn played(events: &[OsEvent]) -> Duration {
    events
        .iter()
        .filter_map(|event| match event {
            OsEvent::Pause(pause) => Some(*pause),
            _ => None,
        })
        .fold(Duration::ZERO, Duration::saturating_add)
}

fn devices_of(events: &[OsEvent]) -> Vec<OsDevice> {
    let mut devices = Vec::new();
    for event in events {
        let device = match event {
            OsEvent::PointerMove { device, .. }
            | OsEvent::PointerDown { device, .. }
            | OsEvent::PointerUp { device, .. } => match device {
                PointerDevice::Touch => OsDevice::Touch,
                PointerDevice::Pen => OsDevice::Pen,
                _ => OsDevice::Mouse,
            },
            OsEvent::Scroll { .. } => OsDevice::Mouse,
            OsEvent::KeyDown(_)
            | OsEvent::KeyUp(_)
            | OsEvent::Text(_)
            | OsEvent::Composition(_) => OsDevice::Keyboard,
            _ => continue,
        };
        if !devices.contains(&device) {
            devices.push(device);
        }
    }
    devices
}
