//! What must hold after every step of an exploration, and what is found when it does not.

use std::collections::BTreeSet;
use std::fmt;

use flui_protocol::act::ActionabilityCheck;
use flui_protocol::error::{HandleKind, Retry};
use flui_protocol::log::{LogEntry, LogEntryKind};
use flui_protocol::session::Holds;
use flui_protocol::tree::{ElementId, Tree};

use super::screen::without_digits;
use crate::driver::Driver;
use crate::error::{AwaitedCondition, Error};

/// What an exploration found wrong after a step.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum Violation {
    /// The app contained a failure and logged it: a panic in a view, a callback, a frame or a paint,
    /// a layout refused. A window's log goes with the window, so what the app logs there in the step that
    /// closes it is not seen.
    Failed {
        /// What the app logged.
        entry: LogEntry,
        /// Where the application's handler that ran last before it was given, `file:line:column`. Told for
        /// a failure whose entry names no place of its own, as a callback's, by an app that says what
        /// code runs (`app.trail`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        handler: Option<String>,
    },
    /// The app ended, by a panic nothing contained, a crash or an exit with a code other than 0.
    Ended {
        /// Its exit code, when the operating system reported one.
        exit: Option<i32>,
        /// What the driver saw.
        message: String,
    },
    /// The app stopped answering, or what answers for it says that its window takes nothing any more.
    Unresponsive {
        /// What was asked and how long the driver waited.
        message: String,
    },
    /// Input is still held once the window has settled: a contact down, a key pressed or a gesture
    /// under way that nothing will end.
    Held {
        /// The sources of the contacts down and the buttons pressed.
        pointers: Vec<String>,
        /// The keys pressed.
        keys: Vec<String>,
        /// Whether a scroll or trackpad gesture is under way.
        gesture: bool,
    },
    /// The tree the window publishes contradicts itself.
    BrokenTree {
        /// How.
        message: String,
    },
    /// An enabled element that says it can be pressed, in plain view, where a pointer reaches nothing.
    OutOfReach {
        /// The element, as the step looks for it.
        element: String,
    },
    /// A condition of the test's own ([`Explore::holds`](super::Explore::holds)) does not hold.
    Broken {
        /// The condition's name.
        name: String,
        /// What it said.
        message: String,
    },
}

impl Violation {
    /// Whether `other` is the same thing gone wrong, in another run of the app. A failure is told by its
    /// kind, its place or the handler that ran before it, and its message, less the numbers and the data
    /// the message quotes; an app that ended by its exit code alone, for what it said last is not known of
    /// every app; a control out of reach by its locator, less the numbers, since the rows of a
    /// list are one thing.
    #[must_use]
    pub fn is_like(&self, other: &Self) -> bool {
        self.signature() == other.signature()
    }

    /// What tells it from another: its kind, and what was said without the run's own numbers.
    fn signature(&self) -> (&'static str, String) {
        match self {
            Self::Failed { entry, handler } => {
                // The view that failed; those around it are how it was reached.
                let path = entry.path.as_deref().and_then(|path| path.lines().next());
                let said = [entry.site.as_deref(), path, entry.message.as_deref()];
                let said = said.map(Option::unwrap_or_default).join("\n");
                let handler = handler.as_deref().unwrap_or_default();
                (entry.kind.name(), format!("{handler}\n{}", alike(&said)))
            }
            Self::Ended { exit, .. } => ("ended", format!("{exit:?}")),
            Self::Unresponsive { .. } => ("unresponsive", String::new()),
            Self::Held {
                pointers,
                keys,
                gesture,
            } => {
                let kinds = [!pointers.is_empty(), !keys.is_empty(), *gesture];
                ("held", format!("{kinds:?}"))
            }
            Self::BrokenTree { .. } => ("broken_tree", String::new()),
            Self::OutOfReach { element } => ("out_of_reach", without_digits(element)),
            Self::Broken { name, .. } => ("broken", name.clone()),
        }
    }
}

/// `said` without what differs between two runs of one failure: its numbers, and what it quotes of the
/// app's data. `inside '👨' (bytes 0..4)` and `inside 'ש' (bytes 0..2)` read alike.
fn alike(said: &str) -> String {
    let mut plain = String::with_capacity(said.len());
    let mut rest = said;
    while let Some(at) = rest.find(['\'', '"', '`']) {
        let (before, quoted) = rest.split_at(at);
        plain.push_str(before);
        // The mark in `can't` opens nothing.
        let opens = !before.ends_with(char::is_alphanumeric);
        let mark = &quoted[..1];
        let inside = &quoted[1..];
        plain.push_str(mark);
        rest = match inside.find(mark).filter(|_| opens) {
            Some(end) => {
                plain.push_str(mark);
                &inside[end + 1..]
            }
            None => inside,
        };
    }
    plain.push_str(rest);
    without_digits(&plain)
}

impl fmt::Display for Violation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Failed { entry, .. } => {
                f.write_str(entry.kind.name())?;
                if let Some(site) = &entry.site {
                    write!(f, " in {site}")?;
                }
                if let Some(message) = &entry.message {
                    write!(f, ": {message}")?;
                }
                if let Some(path) = &entry.path {
                    write!(f, " ({})", path.lines().next().unwrap_or_default())?;
                }
                Ok(())
            }
            Self::Ended { exit, message } => {
                f.write_str("the app ended")?;
                if let Some(exit) = exit {
                    write!(f, " with exit code {exit}")?;
                }
                write!(f, ": {message}")
            }
            Self::Unresponsive { message } => write!(f, "the app stopped answering: {message}"),
            Self::Held {
                pointers,
                keys,
                gesture,
            } => {
                f.write_str("input is still held:")?;
                for pointer in pointers {
                    write!(f, " pointer {pointer:?}")?;
                }
                for key in keys {
                    write!(f, " key {key:?}")?;
                }
                if *gesture {
                    f.write_str(" a scroll gesture")?;
                }
                Ok(())
            }
            Self::BrokenTree { message } => write!(f, "the tree contradicts itself: {message}"),
            Self::OutOfReach { element } => write!(f, "a control no pointer reaches: {element}"),
            Self::Broken { name, message } => write!(f, "{name}: {message}"),
        }
    }
}

/// What an error of a step says.
#[derive(Debug)]
pub(super) enum StepRefusal {
    /// The step could not be taken on this screen: its element is not there, or refuses it.
    Missed,
    /// Its element is there, in plain view and enabled, and a pointer aimed at it reaches nothing.
    FellThrough,
    /// The app ended as an app does: its last window closed, or it exited with code 0. Or it asks a
    /// person something in a dialog, which the exploration does not answer.
    Left,
    /// Something is wrong with the app.
    Wrong(Violation),
    /// The app's agent answers, and says that the window did not take the call in its time: a step may
    /// have waited for what never came, and a window that takes no read hangs.
    Late(String),
    /// The app, or what stands between, could not be asked now; soon it can.
    Busy(Error),
    /// Something is wrong with the exploration: the lane, the connection, a refusal of the call.
    Broke(Error),
}

/// What `error`, answered to a step, says of the app `driver` talks to.
pub(super) fn refused(error: Error, driver: &mut Driver) -> StepRefusal {
    let error = driver.came_of(error);
    match error {
        Error::Gone {
            kind: Some(HandleKind::Process),
            exit,
            message,
            ..
        } => {
            if exit == Some(0) {
                StepRefusal::Left
            } else {
                StepRefusal::Wrong(Violation::Ended { exit, message })
            }
        }
        // Or a dialog is over the window: a person answers it, and the steps end there.
        Error::ShuttingDown { .. }
        | Error::NotActionable {
            failed: Some(ActionabilityCheck::Unblocked),
            ..
        } => StepRefusal::Left,
        Error::Timeout {
            awaited: AwaitedCondition::App,
            message,
            ..
        } => StepRefusal::Late(message),
        Error::Timeout {
            awaited: AwaitedCondition::Agent,
            message,
            ..
        } => StepRefusal::Wrong(Violation::Unresponsive { message }),
        // It is attached, shown and enabled, and the press falls through it.
        Error::NotActionable {
            failed: Some(ActionabilityCheck::Receives),
            covered_by: None,
            ..
        } => StepRefusal::FellThrough,
        Error::NotFound { .. }
        | Error::Gone { .. }
        | Error::Disabled { .. }
        | Error::ActionUnsupported { .. }
        | Error::Declined { .. }
        | Error::FocusElsewhere { .. }
        | Error::OutsideTarget { .. }
        | Error::Ambiguous { .. }
        // An earlier step's input is still held: whether that is so when the window has settled is looked
        // at then.
        | Error::InputHeld { .. }
        | Error::NotActionable { .. }
        | Error::Stale { .. }
        // The app contained a failure of its own code in the call and logged it, where it is read.
        | Error::Platform { .. } => StepRefusal::Missed,
        error if error.retry() == Retry::Soon => StepRefusal::Busy(error),
        error => StepRefusal::Broke(error),
    }
}

/// The first failure of `entries` an app is to answer for: a GPU that was lost is not one.
/// `handler` is where the last handler was given that ran before.
pub(super) fn failure(entries: Vec<LogEntry>, handler: Option<String>) -> Option<Violation> {
    entries
        .into_iter()
        .find(|entry| entry.kind != LogEntryKind::DeviceLost)
        .map(|entry| Violation::Failed {
            handler: handler.filter(|_| entry.site.is_none() && entry.path.is_none()),
            entry,
        })
}

/// How `tree` contradicts itself: an element published twice.
pub(super) fn contradiction(tree: &Tree) -> Option<Violation> {
    let mut seen: BTreeSet<ElementId> = BTreeSet::new();
    let twice = tree
        .nodes
        .iter()
        .map(|place| place.node().id)
        .find(|id| !seen.insert(*id))?;
    Some(Violation::BrokenTree {
        message: format!("{twice} is in it twice"),
    })
}

/// What `holds` says is still held once every window has settled.
pub(super) fn still_held(holds: Holds) -> Option<Violation> {
    holds.windows.into_iter().find_map(|held| {
        let is_held = !held.pointers.is_empty() || !held.keys.is_empty() || held.gesture;
        is_held.then_some(Violation::Held {
            pointers: held.pointers,
            keys: held.keys,
            gesture: held.gesture,
        })
    })
}

#[cfg(test)]
mod tests {
    use super::alike;

    /// Two messages of one failure read alike whatever they quote and count, and two failures do not.
    #[test]
    fn a_message_is_told_by_its_own_words() {
        for (one, other, are_alike) in [
            ("inside 'a' (bytes 0..4)", "inside 'ש' (bytes 12..14)", true),
            (
                "left: \"x\"\n right: \"y\"",
                "left: \"\"\n right: \"z z\"",
                true,
            ),
            ("no route `/home`", "no route `/a/b`", true),
            ("it can't leave at 3", "it can't leave at 12", true),
            ("it can't leave", "it can't stay", false),
            ("it's \"a\" gone", "it's \"b\" kept", false),
            ("an open 'quote of a", "an open 'quote of b", false),
        ] {
            assert_eq!(alike(one) == alike(other), are_alike, "{one:?} {other:?}");
        }
    }
}
