//! What an agent asks an element to do and what it answers: the semantics action, the
//! [`Effect`] an action had, and the [`Actionability`] facts checked before pointer input.

use crate::arguments::{ArgumentValues, CommandCall};
use crate::geometry::{LogicalPoint, LogicalRect};
use crate::input::{GestureOptions, InputPath};
use crate::locator::Target;
use crate::snapshot::{Snapshot, SnapshotReading};
use crate::trail::Trail;
use crate::tree::{ElementId, ElementRef, TreeRevision};
use crate::wire::ActionName;

/// One action on one element: a tool the node advertised in its `actions`,
/// addressed by its handle.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(deny_unknown_fields)
)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ActionRequest {
    /// The element to act on.
    pub element: ElementId,
    /// What to do, one of the element's advertised actions.
    pub action: ActionName,
    /// The new value, for `set_value`.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub value: Option<String>,
    /// The label of the command to do, for `command`: one of the element's `commands`, as it is written
    /// there. Of two with one label neither is done.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub command: Option<String>,
    /// The arguments, for an operation the element lists among its `forms`.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "ArgumentValues::is_empty")
    )]
    pub arguments: ArgumentValues,
}

impl ActionRequest {
    /// `action` on `element`, with no value.
    #[must_use]
    pub fn new(element: ElementId, action: ActionName) -> Self {
        Self {
            element,
            action,
            value: None,
            command: None,
            arguments: ArgumentValues::new(),
        }
    }

    /// The command of `element` labelled `command`.
    #[must_use]
    pub fn command(element: ElementId, command: impl Into<CommandCall>) -> Self {
        let CommandCall { label, arguments } = command.into();
        Self {
            command: Some(label),
            arguments,
            ..Self::new(element, ActionName::Command)
        }
    }

    /// `set_value` on `element`, to `value`.
    #[must_use]
    pub fn set_value(element: ElementId, value: impl Into<String>) -> Self {
        Self {
            value: Some(value.into()),
            ..Self::new(element, ActionName::SetValue)
        }
    }

    /// The action, with `arguments` for the fields it lets be set.
    #[must_use]
    pub fn arguments(mut self, arguments: ArgumentValues) -> Self {
        self.arguments = arguments;
        self
    }
}

vocabulary! {
    /// How much of an action reached the app (ADR-0080 "Errors", R13).
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    #[cfg_attr(
        feature = "serde",
        derive(serde::Serialize, serde::Deserialize),
        serde(rename_all = "snake_case")
    )]
    #[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
    pub enum EffectKind {
        /// It ran: for `os` input, the app's input journal observed the events.
        Ran => "ran",
        /// It may have run: read the tree for its effect rather than acting again.
        MayHaveRun => "may_have_run",
        /// Part of it went out; `sent` of `total` units.
        Partial => "partial",
        /// Something else ran as a side effect, such as focus moving first.
        Incidental => "incidental",
        /// It was asked for and not done: what it stands for was off, had nowhere left to go or was gone by
        /// then. Read the tree for the reason: the same call is answered so until that changes.
        Declined => "declined",
    }
}

vocabulary! {
    /// What a partial effect counts.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    #[cfg_attr(
        feature = "serde",
        derive(serde::Serialize, serde::Deserialize),
        serde(rename_all = "snake_case")
    )]
    #[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
    pub enum EffectUnit {
        /// Input events.
        Event => "event",
        /// Ticks of an action sequence.
        Tick => "tick",
        /// Characters of typed text.
        Character => "character",
        /// Key chords.
        Chord => "chord",
    }
}

/// ADR-0080's effect object: `{kind, detail?, sent?, total?, unit?}`.
///
/// A count outranks an inner effect: `partial` carries the next unit's own kind in `detail`.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct Effect {
    /// How much reached the app.
    pub kind: EffectKind,
    /// What went out, for people.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub detail: Option<String>,
    /// Units sent, for `partial`.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub sent: Option<u32>,
    /// Units in the action, for `partial`.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub total: Option<u32>,
    /// What the units are, for `partial`.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub unit: Option<EffectUnit>,
}

impl Effect {
    /// An effect of `kind` with nothing more to say.
    #[must_use]
    pub const fn new(kind: EffectKind) -> Self {
        Self {
            kind,
            detail: None,
            sent: None,
            total: None,
            unit: None,
        }
    }

    /// `sent` of `total` units went out.
    #[must_use]
    pub const fn partial(sent: u32, total: u32, unit: EffectUnit) -> Self {
        Self {
            kind: EffectKind::Partial,
            detail: None,
            sent: Some(sent),
            total: Some(total),
            unit: Some(unit),
        }
    }

    /// The effect, saying what went out.
    #[must_use]
    pub fn detail(mut self, detail: impl Into<String>) -> Self {
        self.detail = Some(detail.into());
        self
    }
}

/// `element.perform_action`: one semantics action on one element (the `semantic` input path).
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(deny_unknown_fields)
)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ActParams {
    /// The element; a point is refused, since a semantics action has no position.
    pub target: Target,
    /// What to do, one of the element's advertised actions.
    pub action: ActionName,
    /// The new value, for `set_value`.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub value: Option<String>,
    /// The label of the command to do, for `command`: one of the element's `commands`, as it is written
    /// there. Of two with one label neither is done.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub command: Option<String>,
    /// The arguments, for an operation the element lists among its `forms`.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "ArgumentValues::is_empty")
    )]
    pub arguments: ArgumentValues,
    /// How long the element may take to appear, in milliseconds; 5000 when absent.
    // An element that is there is asked at once, whether or not it is actionable, as an assistive
    // technology asks it; at most 24 hours, as for a gesture.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub timeout_ms: Option<u64>,
    /// What to read back once the action settled.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "crate::skip::is_default")
    )]
    pub snapshot: Snapshot,
}

impl ActParams {
    /// `action` on `target`, reading nothing back.
    #[must_use]
    pub fn new(target: impl Into<Target>, action: ActionName) -> Self {
        Self {
            target: target.into(),
            action,
            value: None,
            command: None,
            arguments: ArgumentValues::new(),
            timeout_ms: None,
            snapshot: Snapshot::None,
        }
    }

    /// `set_value` on `target`, to `value`.
    #[must_use]
    pub fn set_value(target: impl Into<Target>, value: impl Into<String>) -> Self {
        Self {
            value: Some(value.into()),
            ..Self::new(target, ActionName::SetValue)
        }
    }

    /// Do the command of `target` labelled `command`, one of those it lists as its [`commands`](crate::tree::Node::commands).
    #[must_use]
    pub fn command(target: impl Into<Target>, command: impl Into<CommandCall>) -> Self {
        let CommandCall { label, arguments } = command.into();
        Self {
            command: Some(label),
            arguments,
            ..Self::new(target, ActionName::Command)
        }
    }

    /// The action, with `arguments` for the fields it lets be set.
    #[must_use]
    pub fn arguments(mut self, arguments: ArgumentValues) -> Self {
        self.arguments = arguments;
        self
    }

    /// Wait for the element at most `ms` milliseconds.
    #[must_use]
    pub fn timeout_ms(mut self, ms: u64) -> Self {
        self.timeout_ms = Some(ms);
        self
    }

    /// Read `snapshot` back.
    #[must_use]
    pub fn snapshot(mut self, snapshot: Snapshot) -> Self {
        self.snapshot = snapshot;
        self
    }

    /// How long the window waits for a locator to match, in milliseconds: the timeout named, at most
    /// [`GestureOptions::MAX_TIMEOUT_MS`], or [`GestureOptions::DEFAULT_TIMEOUT_MS`].
    #[must_use]
    pub fn effective_timeout_ms(&self) -> u64 {
        self.timeout_ms
            .map_or(GestureOptions::DEFAULT_TIMEOUT_MS, |ms| {
                ms.min(GestureOptions::MAX_TIMEOUT_MS)
            })
    }

    /// What is asked of `element`, which the target turned out to be.
    #[must_use]
    pub fn request(self, element: ElementId) -> ActionRequest {
        // Every field is named, so that a new one is not left behind here.
        let Self {
            target: _,
            action,
            value,
            command,
            arguments,
            timeout_ms: _,
            snapshot: _,
        } = self;
        ActionRequest {
            element,
            action,
            value,
            command,
            arguments,
        }
    }
}

/// A range of input-journal sequence numbers, `from..=to`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
pub struct JournalSpan {
    /// The first entry.
    pub from: u64,
    /// The last entry.
    pub to: u64,
}

/// What an action answers: the path it took, how much ran, and the reading asked for.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ActOutcome {
    /// The input path the action took.
    pub via: InputPath,
    /// How much of it reached the app.
    pub effect: Effect,
    /// The element acted on, once a locator was resolved.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub element: Option<ElementRef>,
    /// What the element that held the keyboard focus publishes as its value after an act that typed
    /// into its target (`element.type_text`, `element.press_keys`), as the tree says it: the text
    /// typed, or what the field made of it. Absent where it publishes none, as a password field
    /// does not, once it has left the window, and over the `os` path; `readback_failed` says that
    /// it could not be read.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub value: Option<String>,
    /// The input-journal entries the action produced.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub observed: Option<JournalSpan>,
    /// The reading asked for.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub snapshot: Option<SnapshotReading>,
    /// The action ran but the tree could not be read back afterwards for the `snapshot` or the
    /// `value` it owed (ADR-0080): a success.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "std::ops::Not::not")
    )]
    pub readback_failed: bool,
    /// The application's code that ran in the window, or in none, from the act's first input to
    /// this answer; absent when nothing records it, as over the operating system's input.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub trail: Option<Trail>,
}

impl ActOutcome {
    /// An action through `via` with `effect`, and nothing else to report.
    #[must_use]
    pub const fn new(via: InputPath, effect: Effect) -> Self {
        Self {
            via,
            effect,
            element: None,
            value: None,
            observed: None,
            snapshot: None,
            readback_failed: false,
            trail: None,
        }
    }
}

vocabulary! {
    /// One check of actionability (ADR-0238 §6), in the order the driver applies them.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    #[cfg_attr(
        feature = "serde",
        derive(serde::Serialize, serde::Deserialize),
        serde(rename_all = "snake_case")
    )]
    #[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
    pub enum ActionabilityCheck {
        /// The element is in the published tree.
        Attached => "attached",
        /// Non-empty, inside the window's visible region and every clipping ancestor,
        /// where a pointer reaches it: for an element reached only on parts of its
        /// bounds (a link that wraps), one of those parts is.
        Visible => "visible",
        /// The same bounds as on the previous frame.
        Stable => "stable",
        /// Neither it nor an ancestor is disabled.
        Enabled => "enabled",
        /// The app's hit-test at the action point reaches it.
        Receives => "receives",
        /// The window's keyboard focus is on it, on an element under it or on the field it is part
        /// of. Asked by an act that types, once it gave the element the focus.
        Focused => "focused",
        /// No dialog is open over the window: it takes no act until its question is answered
        /// (`window.dialog`).
        Unblocked => "unblocked",
        /// The field that holds the focus takes text. Asked by `element.type_text`.
        Editable => "editable",
    }
}

/// `element.actionability`: the facts about one element, all from one frame.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(deny_unknown_fields)
)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ActionabilityParams {
    /// The element.
    pub element: ElementRef,
    /// Where the action would land; the centre of the element's visible part when absent.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub point: Option<LogicalPoint>,
}

impl ActionabilityParams {
    /// The facts about `element` at its centre.
    #[must_use]
    pub const fn new(element: ElementRef) -> Self {
        Self {
            element,
            point: None,
        }
    }
}

/// Where a window's keyboard focus is, seen from an element. A key goes to the node that holds the
/// focus, so it reaches the element from the first two places.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[expect(
    clippy::exhaustive_enums,
    reason = "a node is on the element or under it, above it, or neither: there is no fourth place"
)]
pub enum FocusPlace {
    /// On the element, or on one under it.
    Within,
    /// On one the element lies under: a field, where the element is the text it shows.
    Around,
    /// On neither, or on nothing the tree shows.
    Elsewhere,
}

impl FocusPlace {
    /// Whether the focused node and the element are on one line, so a key reaches the element or
    /// the control it is part of.
    #[must_use]
    pub const fn is_on_line(self) -> bool {
        !matches!(self, Self::Elsewhere)
    }
}

/// What `element.actionability` answers.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct Actionability {
    /// The element is in the published tree; the other facts are false when it is not.
    pub attached: bool,
    /// Its bounds in the window's surface.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub rect: Option<LogicalRect>,
    /// Non-empty and inside the window's visible region and every clipping ancestor,
    /// where a pointer reaches it: for an element reached only on parts of its
    /// bounds (a link that wraps), one of those parts is.
    pub visible: bool,
    /// The same bounds as on the previous frame.
    pub stable: bool,
    /// Neither it nor an ancestor is disabled.
    pub enabled: bool,
    /// The hit-test at `point` reaches it or a node under it.
    pub receives: bool,
    /// The point the hit-test used.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub point: Option<LogicalPoint>,
    /// What the hit-test reached instead, as its outline line, when it does not receive.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub covered_by: Option<String>,
    /// Where the window's keyboard focus is, seen from it. `None` when it is not attached, and
    /// while a move of the focus is not in the tree yet: the next frame says.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub focus: Option<FocusPlace>,
    /// The focus is on it, under it or on the field it is part of, and what holds the focus takes
    /// text.
    #[cfg_attr(feature = "serde", serde(default))]
    pub editable: bool,
    /// The revision the facts were read on.
    pub revision: TreeRevision,
}

impl Actionability {
    /// The facts of an element at `revision` with none of them holding yet: `attached` as given,
    /// and no bounds, point or cover.
    #[must_use]
    pub const fn new(attached: bool, revision: TreeRevision) -> Self {
        Self {
            attached,
            rect: None,
            visible: false,
            stable: false,
            enabled: false,
            receives: false,
            point: None,
            covered_by: None,
            focus: None,
            editable: false,
            revision,
        }
    }

    /// The first check a pointer's act asks that fails, in the driver's order; `None` when the
    /// element is actionable. The focus is no part of it: only an act that types asks for that.
    #[must_use]
    pub fn first_failed(&self) -> Option<ActionabilityCheck> {
        [
            (self.attached, ActionabilityCheck::Attached),
            (self.visible, ActionabilityCheck::Visible),
            (self.stable, ActionabilityCheck::Stable),
            (self.enabled, ActionabilityCheck::Enabled),
            (self.receives, ActionabilityCheck::Receives),
        ]
        .into_iter()
        .find_map(|(holds, check)| (!holds).then_some(check))
    }
}
