//! Input (ADR-0238 §5): the path an action takes, the per-device action sequence in WebDriver
//! BiDi's `input.performActions` shape, the gestures composed from it, and the input journal
//! that observes what was delivered.
//!
//! Positions are logical pixels in the window's surface ([`LogicalPoint`]). Ticks align the
//! sources: every source's n-th action shares tick n, and a `pause` keeps a source in step
//! while another acts.

use std::time::Duration;

pub mod counting;
pub mod gestures;
mod planning;

pub use planning::{
    MAX_COORDINATE, MAX_INPUTS, MAX_SOURCES, MAX_SPAN, MAX_STEPS, MAX_TICKS, Plan, PlanError,
    PlannedInput, PlannedSource, STEP, SourceKind, TimedInput, plan,
};

use crate::act::JournalSpan;
use crate::geometry::LogicalPoint;
pub use crate::input_recording::{ScrollPhase, ScrollPrecision};
use crate::locator::{Locator, Target};
use crate::snapshot::Snapshot;
use crate::tree::WindowId;

vocabulary! {
    /// Which way input reaches the app.
    #[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
    #[cfg_attr(
        feature = "serde",
        derive(serde::Serialize, serde::Deserialize),
        serde(rename_all = "snake_case")
    )]
    #[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
    pub enum InputPath {
        /// A semantics action, with no pointer or key.
        Semantic => "semantic",
        /// Platform input injected into the app's own input path, which recognizers, input
        /// taps and recordings see as native input. The default on every target.
        #[default]
        Synthetic => "synthetic",
        /// Real OS input through the target's lane: opt-in, announced and guarded.
        Os => "os",
    }
}

/// Which input path to take, and whether another is acceptable.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct InputPolicy {
    /// The path tried first.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "crate::skip::is_default")
    )]
    pub prefer: InputPath,
    /// Refuse any other path instead of falling back to it.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "std::ops::Not::not")
    )]
    pub require: bool,
}

impl InputPolicy {
    /// Prefer `path`, falling back when the target cannot take it.
    #[must_use]
    pub const fn prefer(path: InputPath) -> Self {
        Self {
            prefer: path,
            require: false,
        }
    }

    /// `path` only.
    #[must_use]
    pub const fn require(path: InputPath) -> Self {
        Self {
            prefer: path,
            require: true,
        }
    }
}

vocabulary! {
    /// What kind of pointer a source is.
    #[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
    #[cfg_attr(
        feature = "serde",
        derive(serde::Serialize, serde::Deserialize),
        serde(rename_all = "snake_case")
    )]
    #[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
    pub enum PointerDevice {
        /// A mouse.
        #[default]
        Mouse => "mouse",
        /// A touch contact.
        Touch => "touch",
        /// A pen or stylus.
        Pen => "pen",
        /// A pointer with no physical contact: a gamepad-driven cursor, a dwell or switch device,
        /// UI automation. It hovers, presses and releases as a mouse does, and routing treats
        /// every contactless pointer alike (ADR-0216 §3).
        Virtual => "virtual",
    }
}

vocabulary! {
    /// A pointer button.
    #[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
    #[cfg_attr(
        feature = "serde",
        derive(serde::Serialize, serde::Deserialize),
        serde(rename_all = "snake_case")
    )]
    #[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
    pub enum PointerButton {
        /// The main button: left, the contact itself, the pen tip.
        #[default]
        Primary => "primary",
        /// The context button: right, the pen barrel.
        Secondary => "secondary",
        /// The middle button.
        Middle => "middle",
        /// The back button.
        Back => "back",
        /// The forward button.
        Forward => "forward",
    }
}

/// One tick of a pointer source.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(tag = "type", rename_all = "snake_case")
)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub enum PointerAction {
    /// Press a button, or put the contact down, where the pointer is.
    Down {
        /// The button.
        #[cfg_attr(
            feature = "serde",
            serde(default, skip_serializing_if = "crate::skip::is_default")
        )]
        button: PointerButton,
        /// Pen or touch pressure, `0.0..=1.0`.
        #[cfg_attr(
            feature = "serde",
            serde(default, skip_serializing_if = "Option::is_none")
        )]
        pressure: Option<f64>,
    },
    /// Release a button, or lift the contact.
    Up {
        /// The button.
        #[cfg_attr(
            feature = "serde",
            serde(default, skip_serializing_if = "crate::skip::is_default")
        )]
        button: PointerButton,
    },
    /// Move to a point in one step. An OS lane never interpolates (ADR-0238 §11); a synthetic
    /// move over `duration_ms` is spread over the frames of that span.
    Move {
        /// Where to.
        to: LogicalPoint,
        /// Over how long.
        #[cfg_attr(
            feature = "serde",
            serde(default, skip_serializing_if = "crate::skip::is_default")
        )]
        duration_ms: u64,
        /// Pen or touch pressure, `0.0..=1.0`.
        #[cfg_attr(
            feature = "serde",
            serde(default, skip_serializing_if = "Option::is_none")
        )]
        pressure: Option<f64>,
    },
    /// Cancel the contact: the platform took it away.
    Cancel,
    /// Do nothing for this tick, for `duration_ms`.
    Pause {
        /// How long.
        #[cfg_attr(
            feature = "serde",
            serde(default, skip_serializing_if = "crate::skip::is_default")
        )]
        duration_ms: u64,
    },
}

vocabulary! {
    /// What a wheel delta counts.
    #[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
    #[cfg_attr(
        feature = "serde",
        derive(serde::Serialize, serde::Deserialize),
        serde(rename_all = "snake_case")
    )]
    #[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
    pub enum ScrollUnit {
        /// Logical pixels.
        #[default]
        Pixel => "pixel",
        /// Lines, as a wheel notch counts.
        Line => "line",
    }
}

/// One tick of a wheel source.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(tag = "type", rename_all = "snake_case")
)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub enum WheelAction {
    /// Scroll at a point.
    Scroll {
        /// Where the wheel is.
        at: LogicalPoint,
        /// Rightwards.
        #[cfg_attr(
            feature = "serde",
            serde(default, skip_serializing_if = "crate::skip::is_default")
        )]
        delta_x: f64,
        /// Downwards.
        #[cfg_attr(
            feature = "serde",
            serde(default, skip_serializing_if = "crate::skip::is_default")
        )]
        delta_y: f64,
        /// What the deltas count.
        #[cfg_attr(
            feature = "serde",
            serde(default, skip_serializing_if = "crate::skip::is_default")
        )]
        unit: ScrollUnit,
        /// Whether the device scrolls in notches or continuously.
        #[cfg_attr(
            feature = "serde",
            serde(default, skip_serializing_if = "crate::skip::is_default")
        )]
        precision: ScrollPrecision,
        /// Where the scroll sits in a scroll gesture; absent for a wheel tick outside one. A
        /// phase that opens a gesture leaves it held by the window's driver lease, as a contact
        /// down is, until [`ScrollPhase::Ended`], [`ScrollPhase::Cancelled`] or
        /// [`ScrollPhase::MomentumEnded`] closes it.
        #[cfg_attr(
            feature = "serde",
            serde(default, skip_serializing_if = "Option::is_none")
        )]
        phase: Option<ScrollPhase>,
    },
    /// Do nothing for this tick, for `duration_ms`.
    Pause {
        /// How long.
        #[cfg_attr(
            feature = "serde",
            serde(default, skip_serializing_if = "crate::skip::is_default")
        )]
        duration_ms: u64,
    },
}

/// One tick of a key source. A key is named in the platform input vocabulary's spelling
/// (`"Enter"`, `"Control"`, `"a"`).
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(tag = "type", rename_all = "snake_case")
)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub enum KeyAction {
    /// Press a key. Pressing a key the source already holds repeats it, as WebDriver dispatches
    /// a second `keyDown`: the app hears a repeat. A lane that can send none refuses the sequence before its
    /// first event; a second press of a modifier may be sent as a change that changes nothing.
    Down {
        /// The key.
        key: String,
    },
    /// Release a key.
    Up {
        /// The key.
        key: String,
    },
    /// Do nothing for this tick, for `duration_ms`.
    Pause {
        /// How long.
        #[cfg_attr(
            feature = "serde",
            serde(default, skip_serializing_if = "crate::skip::is_default")
        )]
        duration_ms: u64,
    },
}

/// One step of an input-method composition.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(tag = "type", rename_all = "snake_case")
)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub enum ImeAction {
    /// Show `text` as the composition, the caret at `cursor` characters (its end when absent),
    /// or no caret when `caret_hidden`.
    SetComposition {
        /// The text being composed.
        text: String,
        /// Where the caret is, in characters.
        #[cfg_attr(
            feature = "serde",
            serde(default, skip_serializing_if = "Option::is_none")
        )]
        cursor: Option<u32>,
        /// The input method shows no caret in the composition, as one that reports no cursor
        /// does while it converts; the caret is at the composition's end. A hidden caret has
        /// no `cursor`.
        #[cfg_attr(
            feature = "serde",
            serde(default, skip_serializing_if = "crate::skip::is_default")
        )]
        caret_hidden: bool,
    },
    /// End the composition by committing `text`.
    Commit {
        /// The committed text.
        text: String,
    },
    /// End the composition without committing.
    Cancel,
}

/// One tick of a trackpad gesture source.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(tag = "type", rename_all = "snake_case")
)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub enum TrackpadAction {
    /// Start a gesture at a point.
    Begin {
        /// Where the pointer is.
        at: LogicalPoint,
    },
    /// Scale by this factor since the last step.
    Pinch {
        /// Above 1 zooms in.
        scale: f64,
    },
    /// Rotate by this many degrees since the last step, clockwise.
    Rotate {
        /// Degrees.
        degrees: f64,
    },
    /// Pan by this much since the last step, as the scroll the fingers ask for: what is under
    /// them scrolls by the delta as a wheel's delta scrolls it, in logical pixels.
    Pan {
        /// Rightwards.
        dx: f64,
        /// Downwards.
        dy: f64,
    },
    /// End the gesture.
    End,
    /// Do nothing for this tick, for `duration_ms`.
    Pause {
        /// How long.
        #[cfg_attr(
            feature = "serde",
            serde(default, skip_serializing_if = "crate::skip::is_default")
        )]
        duration_ms: u64,
    },
}

/// One device's actions, tick by tick.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(tag = "type", rename_all = "snake_case")
)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub enum InputSource {
    /// A mouse, touch contact or pen.
    Pointer {
        /// The source's name, unique in the sequence; one id is one contact.
        id: String,
        /// What kind of pointer.
        #[cfg_attr(
            feature = "serde",
            serde(default, skip_serializing_if = "crate::skip::is_default")
        )]
        device: PointerDevice,
        /// Its ticks.
        actions: Vec<PointerAction>,
    },
    /// A scroll wheel.
    Wheel {
        /// The source's name.
        id: String,
        /// Its ticks.
        actions: Vec<WheelAction>,
    },
    /// A keyboard.
    Keys {
        /// The source's name.
        id: String,
        /// Its ticks.
        actions: Vec<KeyAction>,
    },
    /// Committed text, with no keys: one tick.
    Text {
        /// The text.
        text: String,
    },
    /// An input-method composition, one step per tick.
    Ime {
        /// Its steps.
        actions: Vec<ImeAction>,
    },
    /// A trackpad's pinch, rotate and pan phases.
    Trackpad {
        /// The source's name.
        id: String,
        /// Its ticks.
        actions: Vec<TrackpadAction>,
    },
}

/// Input from several devices, aligned by tick.
#[derive(Debug, Clone, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ActionSequence {
    /// The devices, each with its ticks.
    pub sources: Vec<InputSource>,
}

impl ActionSequence {
    /// `sources`, aligned by tick.
    #[must_use]
    pub fn new(sources: Vec<InputSource>) -> Self {
        Self { sources }
    }

    /// How many ticks the sequence plays: its longest source's.
    #[must_use]
    pub fn ticks(&self) -> usize {
        self.sources
            .iter()
            .map(InputSource::ticks)
            .max()
            .unwrap_or(0)
    }

    /// How long the durations the sequence names last: the ticks one after another, each as long
    /// as its longest pause or move. Saturates at [`Duration::MAX`]. Linear in the number of
    /// actions, however many sources the ticks are spread over.
    ///
    /// A [`plan`] lays each move that names no duration over one [`STEP`], so its [`Plan::span`]
    /// is never less than this; a window plays a tick at a frame, so it plays the sequence within
    /// [`Self::plays_within`].
    #[must_use]
    pub fn span(&self) -> Duration {
        let mut lasts = vec![Duration::ZERO; self.ticks()];
        for source in &self.sources {
            source.lasting(&mut lasts);
        }
        lasts
            .into_iter()
            .fold(Duration::ZERO, Duration::saturating_add)
    }

    /// How long a window at 60 Hz takes to play the sequence: its span, and a frame ([`STEP`])
    /// for each tick, since a window plays a tick at a frame and a tick that names no duration
    /// still takes one. What a server bounding an injection's reply adds; what a slower cadence
    /// takes past it comes out of the reply's own timeout. Saturates at [`Duration::MAX`].
    #[must_use]
    pub fn plays_within(&self) -> Duration {
        let ticks = u32::try_from(self.ticks()).unwrap_or(u32::MAX);
        self.span().saturating_add(STEP.saturating_mul(ticks))
    }
}

impl InputSource {
    /// How many ticks the source has: one per action, and one for committed text.
    fn ticks(&self) -> usize {
        match self {
            Self::Pointer { actions, .. } => actions.len(),
            Self::Wheel { actions, .. } => actions.len(),
            Self::Keys { actions, .. } => actions.len(),
            Self::Text { .. } => 1,
            Self::Ime { actions } => actions.len(),
            Self::Trackpad { actions, .. } => actions.len(),
        }
    }

    /// Raise each tick's entry of `lasts` to the duration of the source's action at that tick:
    /// a pause's or a move's.
    fn lasting(&self, lasts: &mut [Duration]) {
        fn note(lasts: &mut [Duration], tick: usize, duration_ms: u64) {
            if let Some(lasting) = lasts.get_mut(tick) {
                *lasting = (*lasting).max(Duration::from_millis(duration_ms));
            }
        }
        match self {
            Self::Pointer { actions, .. } => {
                for (tick, action) in actions.iter().enumerate() {
                    if let PointerAction::Move { duration_ms, .. }
                    | PointerAction::Pause { duration_ms } = action
                    {
                        note(lasts, tick, *duration_ms);
                    }
                }
            }
            Self::Wheel { actions, .. } => {
                for (tick, action) in actions.iter().enumerate() {
                    if let WheelAction::Pause { duration_ms } = action {
                        note(lasts, tick, *duration_ms);
                    }
                }
            }
            Self::Keys { actions, .. } => {
                for (tick, action) in actions.iter().enumerate() {
                    if let KeyAction::Pause { duration_ms } = action {
                        note(lasts, tick, *duration_ms);
                    }
                }
            }
            Self::Trackpad { actions, .. } => {
                for (tick, action) in actions.iter().enumerate() {
                    if let TrackpadAction::Pause { duration_ms } = action {
                        note(lasts, tick, *duration_ms);
                    }
                }
            }
            Self::Text { .. } | Self::Ime { .. } => {}
        }
    }
}

/// `input.inject` (synthetic, in the app) and `input.perform_actions` (the driver chooses the path).
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(deny_unknown_fields)
)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct InputParams {
    /// The window that takes the input.
    pub window: WindowId,
    /// The input.
    pub actions: ActionSequence,
    /// Which path, for `input.perform_actions`; the session's preference when absent. `input.inject` is
    /// always synthetic.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub via: Option<InputPolicy>,
    /// What to read back once the input settled.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "crate::skip::is_default")
    )]
    pub snapshot: Snapshot,
}

impl InputParams {
    /// `actions` into `window`, by the session's preferred path.
    #[must_use]
    pub fn new(window: WindowId, actions: ActionSequence) -> Self {
        Self {
            window,
            actions,
            via: None,
            snapshot: Snapshot::None,
        }
    }
}

/// How a gesture is performed; every field has the session's default.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
#[cfg_attr(
    feature = "schemars",
    derive(schemars::JsonSchema),
    schemars(deny_unknown_fields)
)]
#[non_exhaustive]
pub struct GestureOptions {
    /// Which input path. A caller of the driver names it, or leaves it to the session's policy;
    /// the driver chooses the path from both, and what it hands the app's agent carries that
    /// path, required when the call or the session requires it. The agent knows no session: it
    /// plays the path this names, falls back to the gesture's other path unless this requires
    /// one, refuses `os`, which the driver composes with its lane, and takes synthetic input when
    /// it is absent.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub via: Option<InputPolicy>,
    /// Skip every actionability check except `attached`, and for an act that types `focused` and
    /// `editable`, without which its input would go elsewhere or be lost.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "std::ops::Not::not")
    )]
    pub force: bool,
    /// How long locating and actionability may take, in milliseconds; 5000 when absent and at
    /// most 24 hours ([`Self::named_timeout_ms`]). A window that serves the gesture holds the act
    /// this long at most, then plays it, and the conversation counts both in the reply's deadline
    /// (ADR-0288 §4); the driver composing a gesture on the `os` path locates and checks
    /// actionability for this long.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub timeout_ms: Option<u64>,
    /// What to read back once the gesture settled.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "crate::skip::is_default")
    )]
    pub snapshot: Snapshot,
}

impl GestureOptions {
    /// How long an act holds out for actionability when it names no timeout, in milliseconds.
    pub const DEFAULT_TIMEOUT_MS: u64 = 5_000;

    /// The longest an act holds out, in milliseconds (24 hours), as a wait does: a longer timeout
    /// is this long.
    pub const MAX_TIMEOUT_MS: u64 = 24 * 60 * 60 * 1_000;

    /// By `via`'s path.
    #[must_use]
    pub fn via(mut self, via: InputPolicy) -> Self {
        self.via = Some(via);
        self
    }

    /// Every actionability check but `attached` skipped.
    #[must_use]
    pub fn forced(mut self) -> Self {
        self.force = true;
        self
    }

    /// Locating and actionability given at most `ms` milliseconds.
    #[must_use]
    pub fn timeout_ms(mut self, ms: u64) -> Self {
        self.timeout_ms = Some(ms);
        self
    }

    /// `snapshot` read back.
    #[must_use]
    pub fn snapshot(mut self, snapshot: Snapshot) -> Self {
        self.snapshot = snapshot;
        self
    }

    /// The timeout the act names, in milliseconds, at most [`Self::MAX_TIMEOUT_MS`]; `None` when
    /// it names none, for the caller's own default.
    #[must_use]
    pub fn named_timeout_ms(&self) -> Option<u64> {
        self.timeout_ms.map(|ms| ms.min(Self::MAX_TIMEOUT_MS))
    }

    /// How long the window may hold the act, in milliseconds: the timeout named, at most
    /// [`Self::MAX_TIMEOUT_MS`], or [`Self::DEFAULT_TIMEOUT_MS`].
    #[must_use]
    pub fn effective_timeout_ms(&self) -> u64 {
        self.named_timeout_ms().unwrap_or(Self::DEFAULT_TIMEOUT_MS)
    }
}

/// Rejects unknown fields even when [`GestureOptions`] is deserialized through
/// `#[serde(flatten)]` (where serde's derived `deny_unknown_fields` is skipped
/// by `FlatMapDeserializer`).
#[cfg(feature = "serde")]
impl<'de> serde::Deserialize<'de> for GestureOptions {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Visitor;

        impl<'de> serde::de::Visitor<'de> for Visitor {
            type Value = GestureOptions;

            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("gesture options")
            }

            fn visit_map<A: serde::de::MapAccess<'de>>(
                self,
                mut map: A,
            ) -> Result<Self::Value, A::Error> {
                const FIELDS: &[&str] = &["via", "force", "timeout_ms", "snapshot"];
                let mut via: Option<Option<InputPolicy>> = None;
                let mut force: Option<bool> = None;
                let mut timeout_ms: Option<Option<u64>> = None;
                let mut snapshot: Option<Snapshot> = None;

                while let Some(key) = map.next_key::<std::borrow::Cow<'de, str>>()? {
                    match key.as_ref() {
                        "via" => {
                            if via.is_some() {
                                return Err(serde::de::Error::duplicate_field("via"));
                            }
                            via = Some(map.next_value()?);
                        }
                        "force" => {
                            if force.is_some() {
                                return Err(serde::de::Error::duplicate_field("force"));
                            }
                            force = Some(map.next_value()?);
                        }
                        "timeout_ms" => {
                            if timeout_ms.is_some() {
                                return Err(serde::de::Error::duplicate_field("timeout_ms"));
                            }
                            timeout_ms = Some(map.next_value()?);
                        }
                        "snapshot" => {
                            if snapshot.is_some() {
                                return Err(serde::de::Error::duplicate_field("snapshot"));
                            }
                            snapshot = Some(map.next_value()?);
                        }
                        other => return Err(serde::de::Error::unknown_field(other, FIELDS)),
                    }
                }

                Ok(GestureOptions {
                    via: via.flatten(),
                    force: force.unwrap_or(false),
                    timeout_ms: timeout_ms.flatten(),
                    snapshot: snapshot.unwrap_or_default(),
                })
            }
        }

        deserializer.deserialize_map(Visitor)
    }
}

/// `element.tap` and `element.double_tap`.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(
    feature = "schemars",
    derive(schemars::JsonSchema),
    schemars(deny_unknown_fields)
)]
#[non_exhaustive]
pub struct TapParams {
    /// What to tap.
    pub target: Target,
    /// Which button.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "crate::skip::is_default")
    )]
    pub button: PointerButton,
    /// How.
    #[cfg_attr(feature = "serde", serde(flatten))]
    pub options: GestureOptions,
}

impl TapParams {
    /// A primary tap on `target`.
    #[must_use]
    pub fn new(target: impl Into<Target>) -> Self {
        Self {
            target: target.into(),
            button: PointerButton::Primary,
            options: GestureOptions::default(),
        }
    }
}

/// `element.long_press`.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(
    feature = "schemars",
    derive(schemars::JsonSchema),
    schemars(deny_unknown_fields)
)]
#[non_exhaustive]
pub struct LongPressParams {
    /// What to press.
    pub target: Target,
    /// How long to hold, in milliseconds; the platform's long-press delay and a margin when
    /// absent.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub duration_ms: Option<u64>,
    /// How.
    #[cfg_attr(feature = "serde", serde(flatten))]
    pub options: GestureOptions,
}

impl LongPressParams {
    /// A long press on `target`, held for the platform's long-press delay and a margin.
    #[must_use]
    pub fn new(target: impl Into<Target>) -> Self {
        Self {
            target: target.into(),
            duration_ms: None,
            options: GestureOptions::default(),
        }
    }

    /// The same press, held for `duration`.
    #[must_use]
    pub fn held_for(mut self, duration: Duration) -> Self {
        self.duration_ms = Some(u64::try_from(duration.as_millis()).unwrap_or(u64::MAX));
        self
    }
}

/// `element.drag_to`.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(
    feature = "schemars",
    derive(schemars::JsonSchema),
    schemars(deny_unknown_fields)
)]
#[non_exhaustive]
pub struct DragParams {
    /// What to pick up.
    pub target: Target,
    /// Where to drop it.
    pub to: Target,
    /// How.
    #[cfg_attr(feature = "serde", serde(flatten))]
    pub options: GestureOptions,
}

impl DragParams {
    /// Pick `target` up and drop it on `to`.
    #[must_use]
    pub fn new(target: impl Into<Target>, to: impl Into<Target>) -> Self {
        Self {
            target: target.into(),
            to: to.into(),
            options: GestureOptions::default(),
        }
    }
}

vocabulary! {
    /// A direction on screen.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    #[cfg_attr(
        feature = "serde",
        derive(serde::Serialize, serde::Deserialize),
        serde(rename_all = "snake_case")
    )]
    #[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
    pub enum Direction {
        /// Upwards.
        Up => "up",
        /// Downwards.
        Down => "down",
        /// Leftwards.
        Left => "left",
        /// Rightwards.
        Right => "right",
    }
}

/// `element.swipe` and `element.fling`: a stroke from the target in a direction.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(
    feature = "schemars",
    derive(schemars::JsonSchema),
    schemars(deny_unknown_fields)
)]
#[non_exhaustive]
pub struct SwipeParams {
    /// Where the stroke starts.
    pub target: Target,
    /// Which way it goes.
    pub direction: Direction,
    /// How far, in logical pixels; most of the target's extent along `direction` when absent.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub distance: Option<f64>,
    /// How fast it ends, in logical pixels a second; a fling ends above the platform's fling
    /// velocity, a swipe below it, when absent.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub velocity: Option<f64>,
    /// How.
    #[cfg_attr(feature = "serde", serde(flatten))]
    pub options: GestureOptions,
}

impl SwipeParams {
    /// A stroke from `target` towards `direction`, its distance and velocity the defaults.
    #[must_use]
    pub fn new(target: impl Into<Target>, direction: Direction) -> Self {
        Self {
            target: target.into(),
            direction,
            distance: None,
            velocity: None,
            options: GestureOptions::default(),
        }
    }
}

/// `element.pinch`: two contacts around the target's centre.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(
    feature = "schemars",
    derive(schemars::JsonSchema),
    schemars(deny_unknown_fields)
)]
#[non_exhaustive]
pub struct PinchParams {
    /// What to pinch.
    pub target: Target,
    /// The final scale: above 1 spreads the contacts, below 1 closes them.
    pub scale: f64,
    /// How.
    #[cfg_attr(feature = "serde", serde(flatten))]
    pub options: GestureOptions,
}

impl PinchParams {
    /// Two contacts around the centre of `target`, to `scale`.
    #[must_use]
    pub fn new(target: impl Into<Target>, scale: f64) -> Self {
        Self {
            target: target.into(),
            scale,
            options: GestureOptions::default(),
        }
    }
}

/// `element.scroll_into_view`: scroll each scrollable ancestor until the target is visible.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(
    feature = "schemars",
    derive(schemars::JsonSchema),
    schemars(deny_unknown_fields)
)]
#[non_exhaustive]
pub struct ScrollIntoViewParams {
    /// What to bring into view; a point is refused.
    pub target: Target,
    /// How.
    #[cfg_attr(feature = "serde", serde(flatten))]
    pub options: GestureOptions,
}

impl ScrollIntoViewParams {
    /// Bring `target` into view.
    #[must_use]
    pub fn new(target: impl Into<Target>) -> Self {
        Self {
            target: target.into(),
            options: GestureOptions::default(),
        }
    }
}

/// `element.scroll_until_visible`: scroll a scrollable a viewport at a time, at frame boundaries, until a
/// locator resolves inside it or its scroll extent ends (Flutter's `scrollUntilVisible`).
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(
    feature = "schemars",
    derive(schemars::JsonSchema),
    schemars(deny_unknown_fields)
)]
#[non_exhaustive]
pub struct ScrollUntilVisibleParams {
    /// The scrollable; a point is refused.
    pub target: Target,
    /// What to scroll to: the element it names must resolve, strictly, under the scrollable.
    pub until: Locator,
    /// Which way to look for it, and the only one. When absent the agent goes the ways in which what scrolls
    /// in the target hides something, then those in which what is around it cuts it off: down a list and up a
    /// reversed one, then back where it did not stand at its start. Where all of the target shows it scrolls
    /// nothing. Where nothing there says that it scrolls, it goes down and then right. Two cases need more
    /// said: a row that scrolls across a page is gone along only where the search ends over it, so aim at the
    /// row; and a target in a scroll view that moves its content itself needs the direction.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub direction: Option<Direction>,
    /// How.
    #[cfg_attr(feature = "serde", serde(flatten))]
    pub options: GestureOptions,
}

impl ScrollUntilVisibleParams {
    /// Scroll `target` until `until` resolves inside it.
    #[must_use]
    pub fn new(target: impl Into<Target>, until: Locator) -> Self {
        Self {
            target: target.into(),
            until,
            direction: None,
            options: GestureOptions::default(),
        }
    }
}

vocabulary! {
    /// What `element.type_text` does with the text its field already holds.
    #[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
    #[cfg_attr(
        feature = "serde",
        derive(serde::Serialize, serde::Deserialize),
        serde(rename_all = "snake_case")
    )]
    #[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
    pub enum TypeMode {
        /// The text takes the place of all the field holds, so the call made twice leaves the
        /// field as the call made once does. An empty text clears the field.
        #[default]
        Replace => "replace",
        /// The text goes in at the caret, over what is selected: after `element.press_keys` moved
        /// the caret, or to type on.
        Insert => "insert",
    }
}

/// `element.type_text`: give the target the keyboard focus, then commit text into the field that
/// holds it.
///
/// The text goes out once the focus is on the target, on an element under it or on the field the
/// target is part of, and that field takes text; `not_actionable` names `focused` or `editable`
/// when it never does. The answer's `value` is what the field holds then.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(
    feature = "schemars",
    derive(schemars::JsonSchema),
    schemars(deny_unknown_fields)
)]
#[non_exhaustive]
pub struct TypeTextParams {
    /// The text field.
    pub target: Target,
    /// The text.
    pub text: String,
    /// What becomes of the text the field already holds; `replace` when absent.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "crate::skip::is_default")
    )]
    pub mode: TypeMode,
    /// How.
    #[cfg_attr(feature = "serde", serde(flatten))]
    pub options: GestureOptions,
}

impl TypeTextParams {
    /// Put `text` in place of what `target` holds.
    #[must_use]
    pub fn new(target: impl Into<Target>, text: impl Into<String>) -> Self {
        Self {
            target: target.into(),
            text: text.into(),
            mode: TypeMode::Replace,
            options: GestureOptions::default(),
        }
    }

    /// The same call with `mode`.
    #[must_use]
    pub fn mode(mut self, mode: TypeMode) -> Self {
        self.mode = mode;
        self
    }
}

/// `element.press_keys`: press chords in turn. A chord is its keys joined by `+`, each a W3C key
/// name or the text the key types (`"Control+a"`, `"Enter"`); a `+` where a key stands is the plus
/// key (`"+"`, `"Control++"`), and a key name has no space around it (`" "` is the space key).
/// [`gestures::chord_keys`] is the one reading.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(
    feature = "schemars",
    derive(schemars::JsonSchema),
    schemars(deny_unknown_fields)
)]
#[non_exhaustive]
pub struct PressKeysParams {
    /// What to focus first; the focused element of the window when absent.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub target: Option<Target>,
    /// The window, when there is no target.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub window: Option<WindowId>,
    /// The chords, in order.
    pub keys: Vec<String>,
    /// How.
    #[cfg_attr(feature = "serde", serde(flatten))]
    pub options: GestureOptions,
}

impl PressKeysParams {
    /// Press `keys` in turn to the focused element of `window`.
    #[must_use]
    pub fn new(window: WindowId, keys: Vec<String>) -> Self {
        Self {
            target: None,
            window: Some(window),
            keys,
            options: GestureOptions::default(),
        }
    }

    /// Give `target` the focus, then press `keys` in turn.
    #[must_use]
    pub fn on(
        target: impl Into<Target>,
        keys: impl IntoIterator<Item = impl Into<String>>,
    ) -> Self {
        Self {
            target: Some(target.into()),
            window: None,
            keys: keys.into_iter().map(Into::into).collect(),
            options: GestureOptions::default(),
        }
    }
}

macro_rules! takes_options {
    ($($params:ty),+ $(,)?) => {$(
        impl $params {
            /// The same act, done as `options` say.
            #[must_use]
            pub fn options(mut self, options: GestureOptions) -> Self {
                self.options = options;
                self
            }
        }
    )+};
}

takes_options!(
    DragParams,
    LongPressParams,
    PinchParams,
    PressKeysParams,
    ScrollIntoViewParams,
    ScrollUntilVisibleParams,
    SwipeParams,
    TapParams,
    TypeTextParams,
);

vocabulary! {
    /// What kind of device delivered a journal entry.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    #[cfg_attr(
        feature = "serde",
        derive(serde::Serialize, serde::Deserialize),
        serde(rename_all = "snake_case")
    )]
    #[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
    pub enum DeviceClass {
        /// A mouse.
        Mouse => "mouse",
        /// A touch contact.
        Touch => "touch",
        /// A pen.
        Pen => "pen",
        /// A trackpad gesture.
        Trackpad => "trackpad",
        /// A keyboard.
        Keyboard => "keyboard",
        /// An input method.
        Ime => "ime",
        /// A pointer of another kind: one with no physical contact, or one the platform did
        /// not name.
        Other => "other",
    }
}

vocabulary! {
    /// What a journal entry delivered.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    #[cfg_attr(
        feature = "serde",
        derive(serde::Serialize, serde::Deserialize),
        serde(rename_all = "snake_case")
    )]
    #[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
    pub enum InputKind {
        /// A button press or contact down.
        PointerDown => "pointer_down",
        /// A pointer move.
        PointerMove => "pointer_move",
        /// A button release or contact up.
        PointerUp => "pointer_up",
        /// A contact the platform cancelled.
        PointerCancel => "pointer_cancel",
        /// A wheel or trackpad scroll.
        Scroll => "scroll",
        /// A trackpad pinch, rotate or pan step.
        Gesture => "gesture",
        /// A key press.
        KeyDown => "key_down",
        /// A key release.
        KeyUp => "key_up",
        /// Committed text.
        Text => "text",
        /// An input-method composition step.
        Composition => "composition",
    }
}

/// One delivered input in a window's journal.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct JournalEntry {
    /// Its place in the window's journal, from 1.
    pub seq: u64,
    /// What delivered it.
    pub device: DeviceClass,
    /// What it was.
    pub kind: InputKind,
    /// Where, for pointer input.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub at: Option<LogicalPoint>,
    /// When, in microseconds of the runtime's clock.
    pub time_us: u64,
    /// Whether an agent injected it. What an operating-system lane sends is the platform's input,
    /// as a person's is.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "std::ops::Not::not")
    )]
    pub injected: bool,
}

impl JournalEntry {
    /// Entry `seq`: `kind` from a `device`, at `time_us`, delivered natively and with no
    /// position.
    #[must_use]
    pub const fn new(seq: u64, device: DeviceClass, kind: InputKind, time_us: u64) -> Self {
        Self {
            seq,
            device,
            kind,
            at: None,
            time_us,
            injected: false,
        }
    }

    /// The same entry, delivered at `at`.
    #[must_use]
    pub const fn with_position(mut self, at: LogicalPoint) -> Self {
        self.at = Some(at);
        self
    }

    /// The same entry, injected by an agent when `injected`.
    #[must_use]
    pub const fn with_injected(mut self, injected: bool) -> Self {
        self.injected = injected;
        self
    }
}

/// `input.journal`: the entries after `since`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(deny_unknown_fields)
)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct JournalParams {
    /// The window.
    pub window: WindowId,
    /// Entries after this sequence number; every entry still held when absent.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub since: Option<u64>,
    /// Entries to answer at most.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub max_entries: Option<u32>,
}

impl JournalParams {
    /// Every entry `window`'s journal still holds.
    #[must_use]
    pub const fn new(window: WindowId) -> Self {
        Self {
            window,
            since: None,
            max_entries: None,
        }
    }
}

/// A number of inputs of one kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct InputCount {
    /// What they were.
    pub kind: InputKind,
    /// How many.
    pub count: u64,
}

impl InputCount {
    /// `count` inputs of `kind`.
    #[must_use]
    pub const fn new(kind: InputKind, count: u64) -> Self {
        Self { kind, count }
    }
}

/// What `input.journal` answers.
#[derive(Debug, Clone, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct Journal {
    /// The entries, oldest first.
    pub entries: Vec<JournalEntry>,
    /// The span they cover, when there are any.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub span: Option<JournalSpan>,
    /// The number the window's last entry took, whether or not it is answered here; 0 before the
    /// first.
    #[cfg_attr(feature = "serde", serde(default))]
    pub last: u64,
    /// How many inputs of each kind the platform has delivered to the window, whether or not their
    /// entries are answered here or still held; a kind it never delivered is left out, and so is
    /// what an agent injected. They say the same of one act on every platform, so a key that types
    /// is counted by its text ([`Self::typed`]) and not as a press, and what only some platforms
    /// deliver of a key is not counted ([`KeyCount`](counting::KeyCount)): a modifier, the release
    /// of a letter or of a shortcut; nor is a repeat, but for the text macOS writes into a field for
    /// it, or a key an input method composes with. A read with `max_entries` 0 answers the counts and
    /// [`Self::last`] alone: where what comes next starts.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Vec::is_empty")
    )]
    pub counts: Vec<InputCount>,
    /// How much text the platform has typed into the window, in UTF-16 code units: by keys, Enter
    /// typing a line break and Tab a tab, by what an input method commits, or written into the
    /// focused field itself, for which the window is delivered no input.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "crate::skip::is_default")
    )]
    pub typed: u64,
    /// Entries after `since` the bounded journal no longer holds.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "crate::skip::is_default")
    )]
    pub dropped: u64,
}

impl Journal {
    /// `entries`, oldest first, after `dropped` the journal no longer holds; the span runs from
    /// the first entry to the last.
    #[must_use]
    pub fn new(entries: Vec<JournalEntry>, dropped: u64) -> Self {
        let span = entries
            .first()
            .zip(entries.last())
            .map(|(first, last)| JournalSpan {
                from: first.seq,
                to: last.seq,
            });
        Self {
            last: entries.last().map_or(0, |entry| entry.seq),
            entries,
            span,
            dropped,
            counts: Vec::new(),
            typed: 0,
        }
    }

    /// The same answer of a journal whose last entry took the number `last`, of a window the
    /// platform has delivered `counts` of input to and typed `typed` UTF-16 code units into.
    #[must_use]
    pub fn so_far(mut self, last: u64, counts: Vec<InputCount>, typed: u64) -> Self {
        self.last = last;
        self.counts = counts;
        self.typed = typed;
        self
    }

    /// How many inputs of `kind` the platform has delivered to the window.
    #[must_use]
    pub fn count(&self, kind: InputKind) -> u64 {
        self.counts
            .iter()
            .find(|counted| counted.kind == kind)
            .map_or(0, |counted| counted.count)
    }
}

/// What `input.release_actions` answers: the contacts, gestures and keys the agent had held and let go.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
// The name in the published schema, which a client may have read already.
#[cfg_attr(feature = "schemars", schemars(rename = "Released"))]
pub struct ReleasedInput {
    /// Pointer contacts cancelled.
    pub pointers: u32,
    /// Scroll or trackpad gestures taken back: one at most, since the agent's device carries one
    /// at a time.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "crate::skip::is_default")
    )]
    pub gestures: u32,
    /// Keys released.
    pub keys: u32,
}
