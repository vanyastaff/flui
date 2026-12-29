//! The input recording schema (ADR-0215 §2): the [`HostInput`] stream a UI runtime applied, the
//! gesture arena decisions and deadlines it ran, and the system preferences in effect, written
//! as JSON Lines.
//!
//! A recording is one [`Header`] object, then one [`Row`] object per row. The header names the
//! format's major version under [`VERSION_KEY`]; a reader skips unknown fields within one
//! version, and an unknown variant is a refusal, never a skipped row.
//!
//! The runtime's event vocabulary carries no serde, so it is not frozen as a wire format: these
//! types mirror it with pinned spellings, and `flui-runtime` converts between the two. This
//! module only declares the rows, so a reader that never links the runtime reads a recording
//! without it. The preference values are the schema of
//! [`native_recording`](crate::native_recording), so the two recordings never spell a
//! preference differently.
//!
//! The format is versioned by [`FORMAT_VERSION`], apart from
//! [`PROTOCOL_VERSION`](crate::version::PROTOCOL_VERSION).
//!
//! With the `serde` feature its types read and write the recording; without it they are the
//! plain data the driver agent's `recording.row` event carries.

/// The input recording format's major version. It changes only with an incompatible change;
/// unknown fields are skipped within one version.
pub const FORMAT_VERSION: u32 = 7;

/// The header field that names the format and its major version.
pub const VERSION_KEY: &str = "flui_recording";

/// The text a redacted row carries in place of the original.
pub const REDACTED: &str = "\u{fffd}";

/// Which clock the recorded times count on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[expect(
    clippy::exhaustive_enums,
    reason = "a pinned mirror of the runtime's vocabulary, converted arm by arm: a new variant is a format version, and a `_` arm would drop recorded input"
)]
pub enum Clock {
    /// A virtual clock a test advanced; times count from its start.
    #[cfg_attr(feature = "serde", serde(rename = "virtual"))]
    Virtual,
    /// The process's monotonic event timeline.
    #[cfg_attr(feature = "serde", serde(rename = "monotonic"))]
    Monotonic,
}

/// A recording's first line: the format version, the clock, the windows and devices, and the
/// system-preference revision in effect.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
pub struct Header {
    /// The format's major version, under the [`VERSION_KEY`] field.
    pub flui_recording: u32,
    /// The clock the times count on.
    pub clock: Clock,
    /// The windows the recording addresses.
    #[cfg_attr(feature = "serde", serde(default))]
    pub windows: Vec<Window>,
    /// The pointer devices the recording saw.
    #[cfg_attr(feature = "serde", serde(default))]
    pub devices: Vec<Device>,
    /// The preference revision in effect when recording began, with its values.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub preferences: Option<Preferences>,
    /// Whether the recording keeps text.
    #[cfg_attr(feature = "serde", serde(default))]
    pub keep_text: bool,
}

/// A window in the header: its id, its starting scale and the gesture values its contacts were
/// admitted with.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
pub struct Window {
    /// The window's id.
    pub window: u64,
    /// Device pixels per logical pixel, possibly fractional.
    pub scale_factor: f64,
    /// The window's title, when known; redacted unless text is kept.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub title: Option<String>,
    /// The gesture values per pointer kind, when the recorder knew them.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub gestures: Option<Vec<Profile>>,
}

/// One recorded row.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[expect(
    clippy::exhaustive_enums,
    reason = "a pinned mirror of the runtime's vocabulary, converted arm by arm: a new variant is a format version, and a `_` arm would drop recorded input"
)]
pub enum Row {
    /// An input a window applied.
    #[cfg_attr(feature = "serde", serde(rename = "input"))]
    Input(InputRow),
    /// A gesture arena decision.
    #[cfg_attr(feature = "serde", serde(rename = "decision"))]
    Decision(Decision),
    /// A gesture arena deadline.
    #[cfg_attr(feature = "serde", serde(rename = "deadline"))]
    Deadline(Deadline),
    /// A system-preferences revision.
    #[cfg_attr(feature = "serde", serde(rename = "preferences"))]
    Preferences(Preferences),
    /// Rows the tap lost.
    #[cfg_attr(feature = "serde", serde(rename = "gap"))]
    Gap {
        /// How many rows were lost.
        rows: u64,
    },
    /// The end of the recording.
    #[cfg_attr(feature = "serde", serde(rename = "end"))]
    End {
        /// How many rows the tap lost in all.
        lost_rows: u64,
    },
}

/// One recorded input: what a window applied, when, and how its dispatch answered.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
pub struct InputRow {
    /// The window's id.
    pub window: u64,
    /// The event time, in nanoseconds.
    pub t: u64,
    /// When the runtime received the input, in nanoseconds.
    pub arrival: u64,
    /// The input.
    pub input: HostInput,
    /// How the window's dispatch answered the input.
    pub outcome: Outcome,
    /// The embedded surface the input addressed; absent for the window's own and a popup's.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub embedded_surface: Option<u64>,
    /// The popup of the window whose surface the input addressed, by its id; absent for any other
    /// surface, and never beside `embedded_surface`.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub popup: Option<u64>,
    /// The input sequence dispatch placed the input in.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub sequence: Option<u64>,
    /// Text in the payload was replaced before writing (ADR-0215 §5).
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "std::ops::Not::not")
    )]
    pub redacted: bool,
}

/// How a window's dispatch answered an input.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[expect(
    clippy::exhaustive_enums,
    reason = "a pinned mirror of the runtime's vocabulary, converted arm by arm: a new variant is a format version, and a `_` arm would drop recorded input"
)]
pub enum Outcome {
    /// The `handled` outcome.
    #[cfg_attr(feature = "serde", serde(rename = "handled"))]
    Handled,
    /// The `unhandled` outcome.
    #[cfg_attr(feature = "serde", serde(rename = "unhandled"))]
    Unhandled,
    /// The `queued` outcome.
    #[cfg_attr(feature = "serde", serde(rename = "queued"))]
    Queued,
}

/// A gesture arena's decision on one member.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
pub struct Decision {
    /// The window's id.
    pub window: u64,
    /// The pointer's id.
    pub pointer: u64,
    /// The event time, in nanoseconds.
    pub t: u64,
    /// The input sequence dispatch placed it in, when it was in one.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub sequence: Option<u64>,
    /// Whether the member was accepted or rejected.
    pub disposition: Disposition,
    /// The member's number in the recording, its identity.
    pub member: u64,
    /// The member's type name, an annotation for readers.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "String::is_empty")
    )]
    pub member_type: String,
}

/// A gesture arena deadline that fired on one member.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
pub struct Deadline {
    /// The window's id.
    pub window: u64,
    /// The pointer's id, when the deadline belongs to one.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub pointer: Option<u64>,
    /// The input sequence dispatch placed it in, when it was in one.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub sequence: Option<u64>,
    /// The event time, in nanoseconds.
    pub t: u64,
    /// The member's number in the recording, its identity.
    pub member: u64,
    /// The member's type name, an annotation for readers.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "String::is_empty")
    )]
    pub member_type: String,
}

/// A gesture arena's verdict on a member.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[expect(
    clippy::exhaustive_enums,
    reason = "a pinned mirror of the runtime's vocabulary, converted arm by arm: a new variant is a format version, and a `_` arm would drop recorded input"
)]
pub enum Disposition {
    /// The `accepted` gesture disposition.
    #[cfg_attr(feature = "serde", serde(rename = "accepted"))]
    Accepted,
    /// The `rejected` gesture disposition.
    #[cfg_attr(feature = "serde", serde(rename = "rejected"))]
    Rejected,
}

/// The input a window applied.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[expect(
    clippy::exhaustive_enums,
    reason = "a pinned mirror of the runtime's vocabulary, converted arm by arm: a new variant is a format version, and a `_` arm would drop recorded input"
)]
pub enum HostInput {
    /// An event the platform delivered.
    #[cfg_attr(feature = "serde", serde(rename = "platform"))]
    Platform(PlatformInput),
    /// A window's observation of itself.
    #[cfg_attr(feature = "serde", serde(rename = "window"))]
    Window(WindowObservation),
    /// A frame's vsync.
    #[cfg_attr(feature = "serde", serde(rename = "frame"))]
    Frame {
        /// The vsync time, in nanoseconds.
        vsync: u64,
        /// The present time the frame was scheduled for, in nanoseconds.
        #[cfg_attr(
            feature = "serde",
            serde(default, skip_serializing_if = "Option::is_none")
        )]
        target_present: Option<u64>,
        /// The time to the window's next frame where its host shows one for more than a refresh,
        /// in nanoseconds.
        #[cfg_attr(
            feature = "serde",
            serde(default, skip_serializing_if = "Option::is_none")
        )]
        interval_ns: Option<u64>,
        /// The earlier frame that reached the screen, when reported.
        #[cfg_attr(
            feature = "serde",
            serde(default, skip_serializing_if = "Option::is_none")
        )]
        presented: Option<FramePresented>,
    },
    /// An assistive technology's action request.
    #[cfg_attr(feature = "serde", serde(rename = "accessibility"))]
    Accessibility(ActionRequest),
    /// The screen reader's cursor: the node id it moved to, or none off the tree.
    #[cfg_attr(feature = "serde", serde(rename = "assistive_focus"))]
    AssistiveFocus(Option<u64>),
}

/// A frame's report that an earlier frame reached the screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
pub struct FramePresented {
    /// When the frame reached the screen, in nanoseconds.
    pub at: u64,
    /// The display's refresh period, in nanoseconds, when known.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub refresh: Option<u64>,
    /// The frame shown, within the presentation the row is addressed to. A recording made
    /// before reports named their frame has none, and its report reads as no report.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub frame: Option<ShownFrameId>,
}

/// Which frame of its presentation a presentation report names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
pub struct ShownFrameId {
    /// The frame's epoch within the presentation's runtime.
    pub epoch: u64,
    /// The surface generation the frame was drawn for.
    pub surface: u64,
}

/// An event the platform delivered.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[expect(
    clippy::exhaustive_enums,
    reason = "a pinned mirror of the runtime's vocabulary, converted arm by arm: a new variant is a format version, and a `_` arm would drop recorded input"
)]
pub enum PlatformInput {
    /// A pointer event.
    #[cfg_attr(feature = "serde", serde(rename = "pointer"))]
    Pointer(PointerEvent),
    /// Pointer events delivered together.
    #[cfg_attr(feature = "serde", serde(rename = "pointer_frame"))]
    PointerFrame(Vec<PointerEvent>),
    /// A keyboard event.
    #[cfg_attr(feature = "serde", serde(rename = "keyboard"))]
    Keyboard(KeyEvent),
    /// An input method editor event.
    #[cfg_attr(feature = "serde", serde(rename = "ime"))]
    Ime(ImeEvent),
    /// A drag-and-drop event.
    #[cfg_attr(feature = "serde", serde(rename = "drag_drop"))]
    DragDrop(DragDrop),
    /// A change of the input capabilities.
    #[cfg_attr(feature = "serde", serde(rename = "capabilities"))]
    Capabilities(Capabilities),
}

/// A pointer's kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[expect(
    clippy::exhaustive_enums,
    reason = "a pinned mirror of the runtime's vocabulary, converted arm by arm: a new variant is a format version, and a `_` arm would drop recorded input"
)]
pub enum PointerKind {
    /// The `mouse` pointer kind.
    #[cfg_attr(feature = "serde", serde(rename = "mouse"))]
    Mouse,
    /// The `touch` pointer kind.
    #[cfg_attr(feature = "serde", serde(rename = "touch"))]
    Touch,
    /// The `pen` pointer kind.
    #[cfg_attr(feature = "serde", serde(rename = "pen"))]
    Pen,
    /// The `eraser` pointer kind.
    #[cfg_attr(feature = "serde", serde(rename = "eraser"))]
    Eraser,
    /// The `trackpad` pointer kind.
    #[cfg_attr(feature = "serde", serde(rename = "trackpad"))]
    Trackpad,
    /// The `virtual` pointer kind.
    #[cfg_attr(feature = "serde", serde(rename = "virtual"))]
    Virtual,
    /// The `unknown` pointer kind.
    #[cfg_attr(feature = "serde", serde(rename = "unknown"))]
    Unknown,
}

/// The pointer an event belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
// The schema keeps the definition name it published as `PointerInfo`: renaming a definition is a
// break, and the bytes on the wire are the same.
#[cfg_attr(
    feature = "schemars",
    derive(schemars::JsonSchema),
    schemars(rename = "PointerInfo")
)]
pub struct PointerSource {
    /// The pointer's id.
    pub id: u64,
    /// The device that produced it, when known.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub device: Option<u64>,
    /// Its kind.
    pub kind: PointerKind,
    /// Whether it is the primary pointer of its kind.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "std::ops::Not::not")
    )]
    pub primary: bool,
}

/// One sampled pointer state.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
pub struct Sample {
    /// The event time, in nanoseconds.
    pub t: u64,
    /// The x coordinate, in logical pixels.
    pub x: f64,
    /// The y coordinate, in logical pixels.
    pub y: f64,
    /// The pressure, when the device reports it.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub pressure: Option<f32>,
    /// The tangential pressure, when the device reports it.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub tangential_pressure: Option<f32>,
    /// The pen's altitude angle, when reported.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub altitude: Option<f64>,
    /// The pen's azimuth angle, when reported.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub azimuth: Option<f64>,
    /// The pen's twist, when reported.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub twist: Option<f64>,
    /// The distance above the surface, when reported.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub hover_distance: Option<f32>,
    /// The contact's width and height, when reported.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub contact_size: Option<[f64; 2]>,
}

/// A pointer button press or release.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
pub struct ButtonEvent {
    /// The pointer the event belongs to.
    pub pointer: PointerSource,
    /// The button that changed, by number.
    pub button: u8,
    /// Every button held after the change, by number.
    pub buttons: Vec<u8>,
    /// The held modifiers, by name.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Vec::is_empty")
    )]
    pub modifiers: Vec<String>,
    /// The click count, when the platform reports one.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub click_count: Option<u8>,
    /// A press that brought its window forward (the host's first-click mark); never set on
    /// a release.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "std::ops::Not::not")
    )]
    pub first_click: bool,
    /// The pointer's sample at the change.
    pub sample: Sample,
}

/// A pointer signal: an enter or a leave.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
pub struct Signal {
    /// The pointer the event belongs to.
    pub pointer: PointerSource,
    /// The event time, in nanoseconds.
    pub t: u64,
    /// The pointer's position as x, y, when known.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub position: Option<[f64; 2]>,
}

/// Why a pointer was cancelled.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[expect(
    clippy::exhaustive_enums,
    reason = "a pinned mirror of the runtime's vocabulary, converted arm by arm: a new variant is a format version, and a `_` arm would drop recorded input"
)]
pub enum CancelReason {
    /// The `platform` cancellation reason.
    #[cfg_attr(feature = "serde", serde(rename = "platform"))]
    Platform,
    /// The `capture_lost` cancellation reason.
    #[cfg_attr(feature = "serde", serde(rename = "capture_lost"))]
    CaptureLost,
    /// The `focus_lost` cancellation reason.
    #[cfg_attr(feature = "serde", serde(rename = "focus_lost"))]
    FocusLost,
    /// The `device_removed` cancellation reason.
    #[cfg_attr(feature = "serde", serde(rename = "device_removed"))]
    DeviceRemoved,
    /// The `invalid_input` cancellation reason.
    #[cfg_attr(feature = "serde", serde(rename = "invalid_input"))]
    InvalidInput,
    /// The `claimed` cancellation reason.
    #[cfg_attr(feature = "serde", serde(rename = "claimed"))]
    Claimed,
    /// The `superseded` cancellation reason.
    #[cfg_attr(feature = "serde", serde(rename = "superseded"))]
    Superseded,
}

/// The unit of a scroll delta.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(
    feature = "schemars",
    derive(schemars::JsonSchema),
    schemars(rename = "InputRecordingScrollUnit")
)]
#[expect(
    clippy::exhaustive_enums,
    reason = "a pinned mirror of the runtime's vocabulary, converted arm by arm: a new variant is a format version, and a `_` arm would drop recorded input"
)]
pub enum ScrollUnit {
    /// The `lines` scroll unit.
    #[cfg_attr(feature = "serde", serde(rename = "lines"))]
    Lines,
    /// The `pixels` scroll unit.
    #[cfg_attr(feature = "serde", serde(rename = "pixels"))]
    Pixels,
    /// The `pages` scroll unit.
    #[cfg_attr(feature = "serde", serde(rename = "pages"))]
    Pages,
    /// The `detents` scroll unit.
    #[cfg_attr(feature = "serde", serde(rename = "detents"))]
    Detents,
}

/// How precisely a scroll device reports.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[expect(
    clippy::exhaustive_enums,
    reason = "a pinned mirror of the runtime's vocabulary, converted arm by arm: a new variant is a format version, and a `_` arm would drop recorded input"
)]
pub enum ScrollPrecision {
    /// The `unknown` scroll precision.
    #[default]
    #[cfg_attr(feature = "serde", serde(rename = "unknown"))]
    Unknown,
    /// The `notched` scroll precision.
    #[cfg_attr(feature = "serde", serde(rename = "notched"))]
    Notched,
    /// The `precise` scroll precision.
    #[cfg_attr(feature = "serde", serde(rename = "precise"))]
    Precise,
}

/// A scroll gesture's phase.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[expect(
    clippy::exhaustive_enums,
    reason = "a pinned mirror of the runtime's vocabulary, converted arm by arm: a new variant is a format version, and a `_` arm would drop recorded input"
)]
pub enum ScrollPhase {
    /// The `began` scroll phase.
    #[cfg_attr(feature = "serde", serde(rename = "began"))]
    Began,
    /// The `changed` scroll phase.
    #[cfg_attr(feature = "serde", serde(rename = "changed"))]
    Changed,
    /// The `ended` scroll phase.
    #[cfg_attr(feature = "serde", serde(rename = "ended"))]
    Ended,
    /// The `cancelled` scroll phase.
    #[cfg_attr(feature = "serde", serde(rename = "cancelled"))]
    Cancelled,
    /// The `momentum_began` scroll phase.
    #[cfg_attr(feature = "serde", serde(rename = "momentum_began"))]
    MomentumBegan,
    /// The `momentum_changed` scroll phase.
    #[cfg_attr(feature = "serde", serde(rename = "momentum_changed"))]
    MomentumChanged,
    /// The `momentum_ended` scroll phase.
    #[cfg_attr(feature = "serde", serde(rename = "momentum_ended"))]
    MomentumEnded,
}

/// A scroll event.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
pub struct Scroll {
    /// The pointer the event belongs to.
    pub pointer: PointerSource,
    /// The event time, in nanoseconds.
    pub t: u64,
    /// The x coordinate, in logical pixels.
    pub x: f64,
    /// The y coordinate, in logical pixels.
    pub y: f64,
    /// The unit of `dx` and `dy`.
    pub unit: ScrollUnit,
    /// The horizontal delta.
    pub dx: f64,
    /// The vertical delta.
    pub dy: f64,
    /// How precisely the device reports.
    pub precision: ScrollPrecision,
    /// The scroll gesture's phase, when the device reports one.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub phase: Option<ScrollPhase>,
    /// Whether the platform reversed the device's direction, when it says.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub inversion: Option<ScrollInversion>,
    /// The held modifiers, by name.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Vec::is_empty")
    )]
    pub modifiers: Vec<String>,
}

/// Whether a scroll's delta is the device's or the reverse of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[expect(
    clippy::exhaustive_enums,
    reason = "a pinned mirror of the runtime's vocabulary, converted arm by arm: a new variant is a format version, and a `_` arm would drop recorded input"
)]
pub enum ScrollInversion {
    /// The `from_device` direction.
    #[cfg_attr(feature = "serde", serde(rename = "from_device"))]
    FromDevice,
    /// The `inverted_from_device` direction (natural scrolling).
    #[cfg_attr(feature = "serde", serde(rename = "inverted_from_device"))]
    InvertedFromDevice,
}

/// A trackpad pan-zoom gesture's phase.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[expect(
    clippy::exhaustive_enums,
    reason = "a pinned mirror of the runtime's vocabulary, converted arm by arm: a new variant is a format version, and a `_` arm would drop recorded input"
)]
pub enum PanZoomPhase {
    /// The gesture started.
    #[cfg_attr(feature = "serde", serde(rename = "start"))]
    Start,
    /// The gesture moved to this transform.
    #[cfg_attr(feature = "serde", serde(rename = "update"))]
    Update {
        /// The accumulated scale.
        scale: f64,
        /// The accumulated rotation.
        rotation: f64,
    },
    /// The gesture ended.
    #[cfg_attr(feature = "serde", serde(rename = "end"))]
    End,
    /// The gesture was cancelled.
    #[cfg_attr(feature = "serde", serde(rename = "cancelled"))]
    Cancelled,
}

/// Where fingers resting on a touchpad are.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[expect(
    clippy::exhaustive_enums,
    reason = "a pinned mirror of the runtime's vocabulary, converted arm by arm: a new variant is a format version, and a `_` arm would drop recorded input"
)]
pub enum TouchpadHoldPhase {
    /// The fingers came to rest.
    #[cfg_attr(feature = "serde", serde(rename = "begin"))]
    Begin,
    /// The fingers lifted without moving.
    #[cfg_attr(feature = "serde", serde(rename = "end"))]
    End,
    /// The fingers started a gesture, or the platform took the hold back.
    #[cfg_attr(feature = "serde", serde(rename = "cancelled"))]
    Cancelled,
}

/// Fingers resting on a touchpad.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
pub struct TouchpadHold {
    /// The pointer the event belongs to.
    pub pointer: PointerSource,
    /// The event time, in nanoseconds.
    pub t: u64,
    /// The x coordinate, in logical pixels.
    pub x: f64,
    /// The y coordinate, in logical pixels.
    pub y: f64,
    /// Where the hold is.
    pub phase: TouchpadHoldPhase,
    /// The held modifiers, by name.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Vec::is_empty")
    )]
    pub modifiers: Vec<String>,
}

/// A touchpad swipe's phase.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[expect(
    clippy::exhaustive_enums,
    reason = "a pinned mirror of the runtime's vocabulary, converted arm by arm: a new variant is a format version, and a `_` arm would drop recorded input"
)]
pub enum TouchpadSwipePhase {
    /// The swipe started.
    #[cfg_attr(feature = "serde", serde(rename = "start"))]
    Start,
    /// The fingers travelled this far since the start, in logical pixels.
    #[cfg_attr(feature = "serde", serde(rename = "update"))]
    Update {
        /// The horizontal travel.
        dx: f64,
        /// The vertical travel.
        dy: f64,
    },
    /// The swipe ended.
    #[cfg_attr(feature = "serde", serde(rename = "end"))]
    End,
    /// The swipe was cancelled.
    #[cfg_attr(feature = "serde", serde(rename = "cancelled"))]
    Cancelled,
}

/// A swipe of three fingers or more across a touchpad.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
pub struct TouchpadSwipe {
    /// The pointer the event belongs to.
    pub pointer: PointerSource,
    /// The event time, in nanoseconds.
    pub t: u64,
    /// The x coordinate where the pointer rests, in logical pixels.
    pub x: f64,
    /// The y coordinate where the pointer rests, in logical pixels.
    pub y: f64,
    /// How many fingers swipe, at least one.
    pub fingers: u8,
    /// Where the swipe is.
    pub phase: TouchpadSwipePhase,
    /// The held modifiers, by name.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Vec::is_empty")
    )]
    pub modifiers: Vec<String>,
}

/// A trackpad smart-zoom event.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
pub struct SmartZoom {
    /// The pointer the event belongs to.
    pub pointer: PointerSource,
    /// The event time, in nanoseconds.
    pub t: u64,
    /// The x coordinate, in logical pixels.
    pub x: f64,
    /// The y coordinate, in logical pixels.
    pub y: f64,
    /// The held modifiers, by name.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Vec::is_empty")
    )]
    pub modifiers: Vec<String>,
}

/// A locked pointer's motion.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
pub struct RawMotion {
    /// The pointer the event belongs to.
    pub pointer: PointerSource,
    /// The event time, in nanoseconds.
    pub t: u64,
    /// Where the locked pointer rests, in logical pixels, when the platform says.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub at: Option<[f64; 2]>,
    /// The motion to the right.
    pub dx: f64,
    /// The motion down.
    pub dy: f64,
    /// Whether the motion is before the system's pointer acceleration.
    pub unaccelerated: bool,
}

/// A trackpad pan-zoom event.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
pub struct PanZoom {
    /// The pointer the event belongs to.
    pub pointer: PointerSource,
    /// The event time, in nanoseconds.
    pub t: u64,
    /// The x coordinate, in logical pixels.
    pub x: f64,
    /// The y coordinate, in logical pixels.
    pub y: f64,
    /// The gesture's phase.
    pub phase: PanZoomPhase,
    /// The held modifiers, by name.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Vec::is_empty")
    )]
    pub modifiers: Vec<String>,
}

/// A pointer device appearing or disappearing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
pub struct DeviceChange {
    /// The device's id.
    pub device: u64,
    /// The device's kind.
    pub kind: PointerKind,
    /// The event time, in nanoseconds.
    pub t: u64,
}

/// A pointer event.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[expect(
    clippy::exhaustive_enums,
    reason = "a pinned mirror of the runtime's vocabulary, converted arm by arm: a new variant is a format version, and a `_` arm would drop recorded input"
)]
pub enum PointerEvent {
    /// A pointer made contact.
    #[cfg_attr(feature = "serde", serde(rename = "down"))]
    Down(ButtonEvent),
    /// A button was pressed while the pointer was down.
    #[cfg_attr(feature = "serde", serde(rename = "button_pressed"))]
    ButtonPressed(ButtonEvent),
    /// A button was released while the pointer stayed down.
    #[cfg_attr(feature = "serde", serde(rename = "button_released"))]
    ButtonReleased(ButtonEvent),
    /// A pointer lost contact.
    #[cfg_attr(feature = "serde", serde(rename = "up"))]
    Up(ButtonEvent),
    /// A pointer moved.
    #[cfg_attr(feature = "serde", serde(rename = "move"))]
    Move {
        /// The pointer that moved.
        pointer: PointerSource,
        /// Every button held, by number.
        buttons: Vec<u8>,
        /// The held modifiers, by name.
        #[cfg_attr(
            feature = "serde",
            serde(default, skip_serializing_if = "Vec::is_empty")
        )]
        modifiers: Vec<String>,
        /// The pointer's current sample.
        current: Sample,
        /// The samples coalesced into this event.
        #[cfg_attr(
            feature = "serde",
            serde(default, skip_serializing_if = "Vec::is_empty")
        )]
        coalesced: Vec<Sample>,
        /// The samples predicted past this event.
        #[cfg_attr(
            feature = "serde",
            serde(default, skip_serializing_if = "Vec::is_empty")
        )]
        predicted: Vec<Sample>,
    },
    /// A pointer was cancelled.
    #[cfg_attr(feature = "serde", serde(rename = "cancel"))]
    Cancel {
        /// The pointer the event belongs to.
        pointer: PointerSource,
        /// The event time, in nanoseconds.
        t: u64,
        /// Why the pointer was cancelled.
        reason: CancelReason,
    },
    /// A pointer entered the window.
    #[cfg_attr(feature = "serde", serde(rename = "enter"))]
    Enter(Signal),
    /// A pointer left the window.
    #[cfg_attr(feature = "serde", serde(rename = "leave"))]
    Leave(Signal),
    /// A scroll.
    #[cfg_attr(feature = "serde", serde(rename = "scroll"))]
    Scroll(Scroll),
    /// Fingers resting on a touchpad.
    #[cfg_attr(feature = "serde", serde(rename = "touchpad_hold"))]
    TouchpadHold(TouchpadHold),
    /// A trackpad pan-zoom gesture.
    #[cfg_attr(feature = "serde", serde(rename = "pan_zoom"))]
    PanZoom(PanZoom),
    /// A swipe of three fingers or more across a touchpad.
    #[cfg_attr(feature = "serde", serde(rename = "touchpad_swipe"))]
    TouchpadSwipe(TouchpadSwipe),
    /// A trackpad smart-zoom.
    #[cfg_attr(feature = "serde", serde(rename = "smart_zoom"))]
    SmartZoom(SmartZoom),
    /// A locked pointer's motion.
    #[cfg_attr(feature = "serde", serde(rename = "raw_motion"))]
    RawMotion(RawMotion),
    /// A pointer device appeared.
    #[cfg_attr(feature = "serde", serde(rename = "device_added"))]
    DeviceAdded(DeviceChange),
    /// A pointer device disappeared.
    #[cfg_attr(feature = "serde", serde(rename = "device_removed"))]
    DeviceRemoved(DeviceChange),
}

/// A logical key: its text, or its W3C name.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[expect(
    clippy::exhaustive_enums,
    reason = "a pinned mirror of the runtime's vocabulary, converted arm by arm: a new variant is a format version, and a `_` arm would drop recorded input"
)]
pub enum Key {
    /// A character key; its text.
    #[cfg_attr(feature = "serde", serde(rename = "character"))]
    Character(String),
    /// A named key; its W3C name.
    #[cfg_attr(feature = "serde", serde(rename = "named"))]
    Named(String),
    /// A dead key; the accent it leaves pending, when the platform says.
    #[cfg_attr(feature = "serde", serde(rename = "dead"))]
    Dead(Option<char>),
}

/// Whether a key went down, repeated or came up.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[expect(
    clippy::exhaustive_enums,
    reason = "a pinned mirror of the runtime's vocabulary, converted arm by arm: a new variant is a format version, and a `_` arm would drop recorded input"
)]
pub enum KeyState {
    /// The `down` key state: a first press.
    #[cfg_attr(feature = "serde", serde(rename = "down"))]
    Down,
    /// The `repeat` key state: an auto-repeat of a held key.
    #[cfg_attr(feature = "serde", serde(rename = "repeat"))]
    Repeat,
    /// The `unpaired` key state: a key-down no repeat or release follows.
    #[cfg_attr(feature = "serde", serde(rename = "unpaired"))]
    Unpaired,
    /// The `up` key state.
    #[cfg_attr(feature = "serde", serde(rename = "up"))]
    Up,
}

/// Where on the keyboard a key sits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[expect(
    clippy::exhaustive_enums,
    reason = "a pinned mirror of the runtime's vocabulary, converted arm by arm: a new variant is a format version, and a `_` arm would drop recorded input"
)]
pub enum Location {
    /// The `standard` key location.
    #[cfg_attr(feature = "serde", serde(rename = "standard"))]
    Standard,
    /// The `left` key location.
    #[cfg_attr(feature = "serde", serde(rename = "left"))]
    Left,
    /// The `right` key location.
    #[cfg_attr(feature = "serde", serde(rename = "right"))]
    Right,
    /// The `numpad` key location.
    #[cfg_attr(feature = "serde", serde(rename = "numpad"))]
    Numpad,
}

/// A keyboard event.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
pub struct KeyEvent {
    /// Whether the key went down, repeated or came up.
    pub state: KeyState,
    /// The logical key.
    pub key: Key,
    /// The physical key, by its W3C code.
    pub code: String,
    /// Where on the keyboard the key sits.
    pub location: Location,
    /// The held modifiers, by name.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Vec::is_empty")
    )]
    pub modifiers: Vec<String>,
    /// Whether an input method composition was active.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "std::ops::Not::not")
    )]
    pub composing: bool,
    /// The event time, in nanoseconds.
    pub t: u64,
}

/// An input method editor event.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[expect(
    clippy::exhaustive_enums,
    reason = "a pinned mirror of the runtime's vocabulary, converted arm by arm: a new variant is a format version, and a `_` arm would drop recorded input"
)]
pub enum ImeEvent {
    /// The input method was enabled.
    #[cfg_attr(feature = "serde", serde(rename = "enabled"))]
    Enabled,
    /// Composition text changed.
    #[cfg_attr(feature = "serde", serde(rename = "preedit"))]
    Preedit {
        /// The composition text.
        text: String,
        /// The cursor's start and end in the text, when shown.
        #[cfg_attr(
            feature = "serde",
            serde(default, skip_serializing_if = "Option::is_none")
        )]
        cursor: Option<(usize, usize)>,
    },
    /// Text was committed.
    #[cfg_attr(feature = "serde", serde(rename = "commit"))]
    Commit(String),
    /// The input method was disabled.
    #[cfg_attr(feature = "serde", serde(rename = "disabled"))]
    Disabled,
}

/// A data transfer's id: its slot and generation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
pub struct TransferId {
    /// The slot's index.
    pub index: u32,
    /// The slot's generation, never zero.
    pub generation: u32,
}

/// The format of one representation of a data transfer.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[expect(
    clippy::exhaustive_enums,
    reason = "a pinned mirror of the runtime's vocabulary, converted arm by arm: a new variant is a format version, and a `_` arm would drop recorded input"
)]
pub enum TransferFormat {
    /// Plain text.
    #[cfg_attr(feature = "serde", serde(rename = "text"))]
    Text,
    /// HTML.
    #[cfg_attr(feature = "serde", serde(rename = "html"))]
    Html,
    /// A list of URIs.
    #[cfg_attr(feature = "serde", serde(rename = "uri_list"))]
    UriList,
    /// An image of this MIME type.
    #[cfg_attr(feature = "serde", serde(rename = "image"))]
    Image {
        /// The image's MIME type.
        mime: String,
    },
    /// A custom format of this MIME type.
    #[cfg_attr(feature = "serde", serde(rename = "custom"))]
    Custom {
        /// The format's MIME type.
        mime: String,
    },
}

/// One representation a data transfer offers.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
pub struct Representation {
    /// The representation's format.
    pub format: TransferFormat,
    /// The length the source declared, in bytes, when it did.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub declared_len: Option<u64>,
}

/// A drag-and-drop event.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[expect(
    clippy::exhaustive_enums,
    reason = "a pinned mirror of the runtime's vocabulary, converted arm by arm: a new variant is a format version, and a `_` arm would drop recorded input"
)]
pub enum DragDrop {
    /// A drag entered the window.
    #[cfg_attr(feature = "serde", serde(rename = "entered"))]
    Entered {
        /// The transfer's id.
        id: TransferId,
        /// The representations the offer lists.
        representations: Vec<Representation>,
        /// The allowed drop actions, as a bit set.
        allowed: u8,
        /// The pointer's position as x, y, in logical pixels, when known.
        #[cfg_attr(
            feature = "serde",
            serde(default, skip_serializing_if = "Option::is_none")
        )]
        position: Option<[f64; 2]>,
    },
    /// A drag moved over the window.
    #[cfg_attr(feature = "serde", serde(rename = "moved"))]
    Moved {
        /// The transfer's id.
        id: TransferId,
        /// The allowed drop actions, as a bit set.
        allowed: u8,
        /// The pointer's position as x, y, in logical pixels.
        position: [f64; 2],
    },
    /// A drag was dropped on the window.
    #[cfg_attr(feature = "serde", serde(rename = "dropped"))]
    Dropped {
        /// The transfer's id.
        id: TransferId,
        /// The chosen drop action, as a bit set.
        action: u8,
        /// The pointer's position as x, y, in logical pixels, when known.
        #[cfg_attr(
            feature = "serde",
            serde(default, skip_serializing_if = "Option::is_none")
        )]
        position: Option<[f64; 2]>,
    },
    /// A drag left the window.
    #[cfg_attr(feature = "serde", serde(rename = "exited"))]
    Exited {
        /// The transfer's id.
        id: TransferId,
    },
}

/// How a platform provides a capability.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[expect(
    clippy::exhaustive_enums,
    reason = "a pinned mirror of the runtime's vocabulary, converted arm by arm: a new variant is a format version, and a `_` arm would drop recorded input"
)]
pub enum Availability {
    /// The `native` availability.
    #[cfg_attr(feature = "serde", serde(rename = "native"))]
    Native,
    /// The `emulated` availability.
    #[cfg_attr(feature = "serde", serde(rename = "emulated"))]
    Emulated,
    /// The `unavailable` availability: what a capability a writer leaves out
    /// reads as.
    #[cfg_attr(feature = "serde", serde(rename = "unavailable"))]
    #[default]
    Unavailable,
}

/// What the platform's input stack provides.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(
    feature = "schemars",
    derive(schemars::JsonSchema),
    schemars(rename = "InputRecordingCapabilities")
)]
pub struct Capabilities {
    /// Pen support.
    pub pen: Availability,
    /// Precise scrolling.
    pub precise_scroll: Availability,
    /// Trackpad gestures.
    pub trackpad_gestures: Availability,
    /// Fingers resting on a touchpad.
    #[cfg_attr(feature = "serde", serde(default))]
    pub touchpad_hold: Availability,
    /// Touchpad swipes of three fingers or more.
    #[cfg_attr(feature = "serde", serde(default))]
    pub touchpad_swipe: Availability,
    /// System gesture exclusion regions.
    pub system_gesture_exclusion: Availability,
    /// Window move regions.
    pub window_move: Availability,
    /// Window resize regions.
    pub window_resize: Availability,
    /// Caption button regions.
    pub caption_buttons: Availability,
    /// First-click regions: where the host delivers the click that activates a window.
    #[cfg_attr(feature = "serde", serde(default))]
    pub first_click: Availability,
    /// The parts of native views.
    #[cfg_attr(feature = "serde", serde(default))]
    pub native_views: Availability,
    /// Outgoing drags.
    pub outgoing_drag: Availability,
    /// The pointer kinds present.
    pub present: Vec<PointerKind>,
}

/// A window's execution state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[expect(
    clippy::exhaustive_enums,
    reason = "a pinned mirror of the runtime's vocabulary, converted arm by arm: a new variant is a format version, and a `_` arm would drop recorded input"
)]
pub enum Execution {
    /// The `running` execution state.
    #[cfg_attr(feature = "serde", serde(rename = "running"))]
    Running,
    /// The `suspended` execution state.
    #[cfg_attr(feature = "serde", serde(rename = "suspended"))]
    Suspended,
    /// The `detached` execution state.
    #[cfg_attr(feature = "serde", serde(rename = "detached"))]
    Detached,
}

/// What a window reported about itself.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[expect(
    clippy::exhaustive_enums,
    reason = "a pinned mirror of the runtime's vocabulary, converted arm by arm: a new variant is a format version, and a `_` arm would drop recorded input"
)]
pub enum WindowObservation {
    #[cfg_attr(feature = "serde", serde(rename = "metrics"))]
    /// The drawable area in device pixels and its pixel ratio.
    Metrics {
        /// The drawable width, in device pixels.
        width: i32,
        /// The drawable height, in device pixels.
        height: i32,
        /// Device pixels per logical pixel.
        scale_factor: f64,
    },
    /// Whether the window has focus.
    #[cfg_attr(feature = "serde", serde(rename = "focus"))]
    Focus(bool),
    /// Whether the window is visible.
    #[cfg_attr(feature = "serde", serde(rename = "visibility"))]
    Visibility(bool),
    /// The window's execution state.
    #[cfg_attr(feature = "serde", serde(rename = "execution"))]
    Execution(Execution),
    /// The window's execution state, focus and visibility together.
    #[cfg_attr(feature = "serde", serde(rename = "snapshot"))]
    Snapshot {
        /// The execution state.
        execution: Execution,
        /// Whether the window has focus.
        focused: bool,
        /// Whether the window is visible.
        visible: bool,
    },
    /// Whether a pointer is inside the window.
    #[cfg_attr(feature = "serde", serde(rename = "hover"))]
    Hover(bool),
    /// The window moved.
    #[cfg_attr(feature = "serde", serde(rename = "moved"))]
    Moved,
    #[cfg_attr(feature = "serde", serde(rename = "insets"))]
    /// What covers the window: the safe area, the keyboard and the system
    /// gesture regions, in logical pixels as top, right, bottom, left.
    Insets {
        /// The safe area, as top, right, bottom, left.
        safe_area: [f64; 4],
        /// The keyboard's inset; absent for a hidden keyboard at rest.
        #[cfg_attr(
            feature = "serde",
            serde(default, skip_serializing_if = "Option::is_none")
        )]
        keyboard: Option<Box<crate::native_recording::KeyboardInset>>,
        /// The system gesture regions, as top, right, bottom, left.
        #[cfg_attr(feature = "serde", serde(default))]
        system_gestures: [f64; 4],
    },
    /// The system appearance.
    #[cfg_attr(feature = "serde", serde(rename = "brightness"))]
    Brightness(Brightness),
}

/// The system's light or dark appearance.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[expect(
    clippy::exhaustive_enums,
    reason = "a pinned mirror of the runtime's vocabulary, converted arm by arm: a new variant is a format version, and a `_` arm would drop recorded input"
)]
pub enum Brightness {
    /// The `light` appearance.
    #[cfg_attr(feature = "serde", serde(rename = "light"))]
    Light,
    /// The `dark` appearance.
    #[cfg_attr(feature = "serde", serde(rename = "dark"))]
    Dark,
}

/// Where a scroll-into-view action places its target.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[expect(
    clippy::exhaustive_enums,
    reason = "a pinned mirror of the runtime's vocabulary, converted arm by arm: a new variant is a format version, and a `_` arm would drop recorded input"
)]
pub enum ScrollHint {
    /// The `top_left` scroll hint.
    #[cfg_attr(feature = "serde", serde(rename = "top_left"))]
    TopLeft,
    /// The `bottom_right` scroll hint.
    #[cfg_attr(feature = "serde", serde(rename = "bottom_right"))]
    BottomRight,
    /// The `top_edge` scroll hint.
    #[cfg_attr(feature = "serde", serde(rename = "top_edge"))]
    TopEdge,
    /// The `bottom_edge` scroll hint.
    #[cfg_attr(feature = "serde", serde(rename = "bottom_edge"))]
    BottomEdge,
    /// The `left_edge` scroll hint.
    #[cfg_attr(feature = "serde", serde(rename = "left_edge"))]
    LeftEdge,
    /// The `right_edge` scroll hint.
    #[cfg_attr(feature = "serde", serde(rename = "right_edge"))]
    RightEdge,
}

/// A position in a node's text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
pub struct TextPosition {
    /// The node's id.
    pub node: u64,
    /// The character's index in the node's text.
    pub character_index: usize,
}

/// The payload of an assistive action request.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[expect(
    clippy::exhaustive_enums,
    reason = "a pinned mirror of the runtime's vocabulary, converted arm by arm: a new variant is a format version, and a `_` arm would drop recorded input"
)]
pub enum ActionData {
    /// A custom action's id.
    #[cfg_attr(feature = "serde", serde(rename = "custom_action"))]
    CustomAction(i32),
    /// A text value to set.
    #[cfg_attr(feature = "serde", serde(rename = "value"))]
    Value(String),
    /// A numeric value to set.
    #[cfg_attr(feature = "serde", serde(rename = "numeric_value"))]
    NumericValue(f64),
    /// The unit of a scroll action.
    #[cfg_attr(feature = "serde", serde(rename = "scroll_unit"))]
    ScrollUnit(AxScrollUnit),
    /// Where to place the target.
    #[cfg_attr(feature = "serde", serde(rename = "scroll_hint"))]
    ScrollHint(ScrollHint),
    /// The point to scroll to, as x, y.
    #[cfg_attr(feature = "serde", serde(rename = "scroll_to_point"))]
    ScrollToPoint([f64; 2]),
    /// The scroll offset to set, as x, y.
    #[cfg_attr(feature = "serde", serde(rename = "set_scroll_offset"))]
    SetScrollOffset([f64; 2]),
    /// The text selection to set.
    #[cfg_attr(feature = "serde", serde(rename = "set_text_selection"))]
    SetTextSelection {
        /// Where the selection starts.
        anchor: TextPosition,
        /// Where the selection ends.
        focus: TextPosition,
    },
}

/// The unit of an assistive scroll action.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[expect(
    clippy::exhaustive_enums,
    reason = "a pinned mirror of the runtime's vocabulary, converted arm by arm: a new variant is a format version, and a `_` arm would drop recorded input"
)]
pub enum AxScrollUnit {
    /// The `item` assistive scroll unit.
    #[cfg_attr(feature = "serde", serde(rename = "item"))]
    Item,
    /// The `page` assistive scroll unit.
    #[cfg_attr(feature = "serde", serde(rename = "page"))]
    Page,
}

/// An assistive technology's action request.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
pub struct ActionRequest {
    /// The action, by its pinned spelling.
    pub action: String,
    /// The target tree's UUID, as 32 lowercase hex digits.
    pub tree: String,
    /// The target node's id.
    pub node: u64,
    /// The action's payload, when it has one.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub data: Option<ActionData>,
}

/// A preferences row: its revision beside the preferences, in the schema a
/// native recording's `preferences` row shares (`flui-protocol`), so the two
/// never spell a preference differently.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
pub struct Preferences {
    /// The preferences' revision.
    pub revision: u64,
    /// The preferences, flattened into the row's object.
    #[cfg_attr(feature = "serde", serde(flatten))]
    pub values: crate::native_recording::Preferences,
}

/// A device in the header.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
pub struct Device {
    /// The device's id.
    pub device: u64,
    /// The device's kind.
    pub kind: PointerKind,
    /// The device's name, when known; redacted unless text is kept.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub name: Option<String>,
}

/// One pointer kind's gesture values in a window's header entry.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
pub struct Profile {
    /// The pointer kind the values belong to.
    pub kind: PointerKind,
    /// The kind's gesture values.
    pub values: GestureValues,
}

/// One pointer kind's resolved gesture values.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
pub struct GestureValues {
    /// Touch slop.
    pub touch_slop: f64,
    /// Pan slop.
    pub pan_slop: f64,
    /// Vertical pan slop.
    pub pan_slop_vertical: f64,
    /// Horizontal pan slop.
    pub pan_slop_horizontal: f64,
    /// Scale slop.
    pub scale_slop: f64,
    /// Double-tap slop.
    pub double_tap_slop: f64,
    /// Double-tap timeout, in nanoseconds.
    pub double_tap_timeout_ns: u64,
    /// Long-press timeout, in nanoseconds.
    pub long_press_timeout_ns: u64,
    /// Minimum fling velocity.
    pub min_fling_velocity: f64,
    /// Maximum fling velocity.
    pub max_fling_velocity: f64,
    /// How fling velocity is estimated.
    pub velocity_estimator: VelocityEstimator,
    /// The position smoothing tuning, when smoothing is on.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub position_smoothing: Option<Smoothing>,
    /// Minimum target size.
    pub min_target: f64,
    /// Spring-loading delay, in nanoseconds.
    pub spring_loading_delay_ns: u64,
    /// Swipe edge width.
    pub swipe_edge_width: f64,
    /// Where a scroll's remainder is handed off.
    pub remainder_handoff: RemainderHandoff,
    /// How long a contactless latch idles before it releases, in nanoseconds.
    pub contactless_latch_idle_ns: u64,
    /// How long a phased latch idles before it releases, in nanoseconds.
    pub phased_latch_idle_ns: u64,
    /// The longest a gesture may wait to resolve, in nanoseconds.
    pub max_resolution_delay_ns: u64,
    /// The haptic frame deadline factor, never zero.
    pub haptic_frame_deadline_factor: u32,
}

/// How fling velocity is estimated.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[expect(
    clippy::exhaustive_enums,
    reason = "a pinned mirror of the runtime's vocabulary, converted arm by arm: a new variant is a format version, and a `_` arm would drop recorded input"
)]
pub enum VelocityEstimator {
    /// The `least_squares` velocity estimator.
    #[cfg_attr(feature = "serde", serde(rename = "least_squares"))]
    LeastSquares,
    /// The `impulse` velocity estimator.
    #[cfg_attr(feature = "serde", serde(rename = "impulse"))]
    Impulse,
    /// The `ios` velocity estimator.
    #[cfg_attr(feature = "serde", serde(rename = "ios"))]
    Ios,
    /// The `macos` velocity estimator.
    #[cfg_attr(feature = "serde", serde(rename = "macos"))]
    Macos,
}

/// Where a scroll's remainder is handed off.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[expect(
    clippy::exhaustive_enums,
    reason = "a pinned mirror of the runtime's vocabulary, converted arm by arm: a new variant is a format version, and a `_` arm would drop recorded input"
)]
pub enum RemainderHandoff {
    /// The `next_sequence` remainder handoff.
    #[cfg_attr(feature = "serde", serde(rename = "next_sequence"))]
    NextSequence,
    /// The `at_edge_within_sequence` remainder handoff.
    #[cfg_attr(feature = "serde", serde(rename = "at_edge_within_sequence"))]
    AtEdgeWithinSequence,
}

/// The tuning of the position smoothing filter.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
pub struct Smoothing {
    /// The minimum cutoff frequency.
    pub min_cutoff: f64,
    /// The speed coefficient.
    pub beta: f64,
    /// The derivative cutoff frequency.
    pub d_cutoff: f64,
}

impl Row {
    /// Replace every text-carrying payload with a placeholder and mark the row redacted when
    /// anything was replaced.
    pub fn redact(&mut self) {
        if let Self::Input(row) = self
            && row.input.redact()
        {
            row.redacted = true;
        }
    }

    /// Whether the row lost text when it was written.
    #[must_use]
    pub fn is_redacted(&self) -> bool {
        matches!(self, Self::Input(row) if row.redacted)
    }
}

impl HostInput {
    fn redact(&mut self) -> bool {
        match self {
            Self::Platform(input) => input.redact(),
            Self::Accessibility(request) => request.redact(),
            Self::Window(_) | Self::Frame { .. } | Self::AssistiveFocus(_) => false,
        }
    }
}

impl PlatformInput {
    fn redact(&mut self) -> bool {
        match self {
            Self::Keyboard(event) => event.redact(),
            Self::Ime(event) => event.redact(),
            Self::Pointer(_)
            | Self::PointerFrame(_)
            | Self::DragDrop(_)
            | Self::Capabilities(_) => false,
        }
    }
}

impl KeyEvent {
    /// Replace what the key typed: a character's text, a dead key's accent, and the physical
    /// key and location that spell them under a known layout. A key an input method consumes
    /// (`Process`) or the platform could not name (`Unidentified`) types through its physical
    /// key alone, so it loses that key and location too. Any other named key, the modifiers
    /// and the time stay, since they type no text.
    fn redact(&mut self) -> bool {
        let typed = self.key.redact();
        if typed {
            "Unidentified".clone_into(&mut self.code);
            self.location = Location::Standard;
        }
        typed
    }
}

impl Key {
    fn redact(&mut self) -> bool {
        match self {
            Self::Character(text) => {
                REDACTED.clone_into(text);
                true
            }
            Self::Dead(accent) => {
                *accent = None;
                true
            }
            Self::Named(name) => matches!(name.as_str(), "Process" | "Unidentified"),
        }
    }
}

impl ImeEvent {
    fn redact(&mut self) -> bool {
        match self {
            Self::Preedit { text, cursor } => {
                let had_text = !text.is_empty();
                if had_text {
                    REDACTED.clone_into(text);
                    // The cursor indexed the original text.
                    *cursor = cursor.map(|_| (0, REDACTED.len()));
                }
                had_text
            }
            Self::Commit(text) => {
                REDACTED.clone_into(text);
                true
            }
            Self::Enabled | Self::Disabled => false,
        }
    }
}

impl ActionRequest {
    fn redact(&mut self) -> bool {
        match &mut self.data {
            Some(ActionData::Value(text)) => {
                REDACTED.clone_into(text);
                true
            }
            _ => false,
        }
    }
}
