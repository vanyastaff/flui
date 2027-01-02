//! The version of the agent-protocol schema, independent of this crate's own
//! version, of AccessKit's and of the MCP SDK's (ADR-0095 §1).
//!
//! # The rule
//!
//! - Any change to what the schema describes bumps [`PROTOCOL_VERSION`]'s
//!   `minor` and publishes the new schema as a golden file beside the old
//!   ones (`tests/schema/protocol-<version>.json`). The `wire_schema` test
//!   refuses a schema that differs from its version's golden file.
//! - An additive change in ADR-0080's sense (a new optional field, tool, role,
//!   action or error code) needs nothing more: the same test checks that every
//!   published schema is a subset of the next one. A reader built on an older
//!   schema still reads the newer reply: an unknown field is ignored, an
//!   unknown role reads as [`Role::Unknown`](crate::wire::Role::Unknown), an
//!   unknown action name is dropped from a node's `actions`, and an unknown
//!   error code reads as [`ErrorCode::Platform`](crate::error::ErrorCode::Platform).
//! - A change that is not additive (a field renamed or removed, a name
//!   respelled, an optional field made required, an existing field given a
//!   new meaning, or a variant or value added to a union whose reader has no
//!   fallback for it and refuses it whole: a new native recording row, a new
//!   close answer) is listed in
//!   [`BREAKING`] with the ADR that decided it, the names it respelled or removed and the
//!   fields of an existing type it made required in their place; the
//!   test lets those, and nothing else, go. A union is open to a new
//!   value or variant exactly when its reader reads an unknown one as a
//!   fallback (a role, an action name, an error code, above, and a tree
//!   diagnostic), whatever the union's shape: a string `enum`, a `oneOf` of
//!   constants, or an internally, adjacently or externally tagged union. The
//!   `wire_schema` test lists those unions by name with their readers, and the
//!   published versions that added one before the test could see it
//!   (ADR-0342).
//!   After 1.0 it also bumps `major`, and that ADR supersedes ADR-0080. The
//!   test sees only the schema's shape, so a new meaning is caught in review:
//!   it goes under a new name instead, as `surface_rect` did beside `rect`.
//!
//! # Negotiation
//!
//! Because of that rule an app serves every older client of its `major` that no break
//! separates from it ([`ProtocolVersion::serves`]), and answers the hello with its own version
//! and capabilities. Only a client newer than the app, or one across a break, is refused
//! `version`.

use std::fmt;
use std::str::FromStr;

/// A version of the agent-protocol schema: `major.minor`, spelled `"0.1"`.
///
/// Ordered by `major`, then `minor`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ProtocolVersion {
    /// Bumped by a change that is not additive, after 1.0.
    pub major: u16,
    /// Bumped by every change to the schema.
    pub minor: u16,
}

impl ProtocolVersion {
    /// The version `major.minor`.
    #[must_use]
    pub const fn new(major: u16, minor: u16) -> Self {
        Self { major, minor }
    }

    /// Whether an app speaking `self` serves a client that says hello in `client`: the same
    /// `major`, a `minor` no newer than the app's, and no [`BREAKING`] version after the
    /// client's up to the app's. Every reply then reads in the client, which ignores what its
    /// schema does not know; the hello's capabilities say which methods the app answers.
    ///
    /// A client newer than the app is refused `version`, with the app's version, and may say
    /// hello again in that version if it still speaks it: the app cannot know what a newer
    /// client's requests mean.
    #[must_use]
    pub fn serves(self, client: Self) -> bool {
        client.major == self.major
            && client <= self
            && !BREAKING
                .iter()
                .any(|broke| client < broke.version && broke.version <= self)
    }
}

/// The schema this build of the crate speaks.
pub const PROTOCOL_VERSION: ProtocolVersion = ProtocolVersion::new(0, 111);

/// A published version that is not additive to the one before it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Break {
    /// The version that broke.
    pub version: ProtocolVersion,
    /// The ADR that decided the break.
    pub adr: &'static str,
    /// The names it respelled, old then new.
    pub renamed: &'static [(&'static str, &'static str)],
    /// The schema paths it removed, each in full (`/$defs/KeyEvent/properties/repeat`): a
    /// property, a tagged variant or a definition, and everything under it. Nothing but these,
    /// `renamed` and `required` may differ from the version before.
    pub removed: &'static [&'static str],
    /// The fields of an existing type it made required, each in full
    /// (`/$defs/Display/required/extent`): what stands in for a field it removed, which an
    /// older reader never wrote.
    pub required: &'static [&'static str],
}

/// The versions that are not additive to the one before it, by their schema or by a value
/// given a new meaning, each with the ADR that decided the break and exactly what it renamed.
pub const BREAKING: &[Break] = &[
    Break {
        version: ProtocolVersion::new(0, 5),
        adr: "ADR-0238",
        // The ADR-0095 endpoint's operations, now methods of the one table (`crate::method`).
        renamed: &[
            ("windows", "windows.list"),
            ("read", "semantics.read"),
            ("act", "semantics.act"),
            ("motion", "motion.set"),
        ],
        removed: &[],
        required: &[],
    },
    Break {
        version: ProtocolVersion::new(0, 11),
        adr: "ADR-0304",
        // A layer's handle names a retained boundary by slot, generation and lineage
        // (`l4.2:3@7`), where it named a node of a frame's flattened tree (`l4.37`): no name
        // is respelled, the handle has a new meaning, so an older client cannot read it.
        renamed: &[],
        removed: &[],
        required: &[],
    },
    Break {
        version: ProtocolVersion::new(0, 14),
        adr: "ADR-0342",
        // The native recording's rows gain `store_focus`, `store_lock`, `close_request`,
        // `closed` and `cut`: a `record_native` event carrying one does not read in an older
        // client, which refuses the unknown row, so an app speaking 0.14 refuses older clients.
        renamed: &[],
        removed: &[],
        required: &[],
    },
    Break {
        version: ProtocolVersion::new(0, 15),
        adr: "ADR-0341",
        // A recorded capability can be absent as `withdrawn`, the absence of a window that
        // withdrew its capabilities: an older client refuses the unknown value, so an app
        // speaking 0.15 refuses older clients.
        renamed: &[],
        removed: &[],
        required: &[],
    },
    Break {
        version: ProtocolVersion::new(0, 16),
        adr: "ADR-0346",
        // A recorded key's state says whether it repeated or has no release, so its `repeat`
        // and `unreleased` flags went; the pointer revision and the pen squeeze, which no host
        // produced, left the input vocabulary; a recorded key may be `dead` and a key state
        // `repeat` or `unpaired`.
        renamed: &[],
        removed: &[
            "/$defs/KeyEvent/properties/repeat",
            "/$defs/KeyEvent/properties/unreleased",
            "/$defs/PointerEvent/oneOf/revise=revise",
            "/$defs/PointerEvent/oneOf/pen_squeeze=pen_squeeze",
            "/$defs/SqueezePhase",
        ],
        required: &[],
    },
    Break {
        version: ProtocolVersion::new(0, 21),
        adr: "ADR-0358",
        // Fingers resting on a touchpad are a phased `touchpad_hold`, which replaces the
        // `scroll_inertia_cancel` signal; a touchpad swipe is a `touchpad_swipe`; recorded
        // capabilities say whether either reaches the window.
        renamed: &[],
        removed: &["/$defs/PointerEvent/oneOf/scroll_inertia_cancel=scroll_inertia_cancel"],
        required: &[],
    },
    Break {
        version: ProtocolVersion::new(0, 24),
        adr: "ADR-0354",
        // A recorded pointer event may be a locked pointer's `raw_motion`: a `record` event
        // carrying one does not read in an older client, which refuses the unknown variant, so
        // an app speaking 0.24 refuses older clients.
        renamed: &[],
        removed: &[],
        required: &[],
    },
    Break {
        version: ProtocolVersion::new(0, 25),
        adr: "ADR-0364",
        // A recorded window position names the display it is measured on, in that display's
        // logical pixels from its corner, where it was a point in a global space; a recorded
        // display carries its arrangement origin, its logical extent and its usable area in its
        // own logical pixels, where it carried device-pixel bounds whose unit changed with the
        // platform.
        renamed: &[],
        removed: &[
            "/$defs/Display/properties/bounds",
            "/$defs/Display/properties/usable_bounds",
            "/$defs/WindowGeometry/properties/position",
        ],
        required: &[
            "/$defs/Display/required/origin",
            "/$defs/Display/required/extent",
            "/$defs/Display/required/usable",
        ],
    },
    Break {
        version: ProtocolVersion::new(0, 26),
        adr: "ADR-0368",
        // An unsettled cause names only what the runtime reads: the scheduler keeps no
        // transient callbacks, the runtime never sees an image load, and with those two gone no
        // cause has a count.
        renamed: &[],
        removed: &[
            "/$defs/UnsettledReason/oneOf/*/const=transient_callbacks",
            "/$defs/UnsettledReason/oneOf/*/const=image_loads",
            "/$defs/UnsettledCause/properties/count",
        ],
        required: &[],
    },
    Break {
        version: ProtocolVersion::new(0, 32),
        adr: "ADR-0400",
        // Settledness has one owner, the host that runs the turns: a cause may be the host's or a
        // ticker's, and says what discharges it, so `UnsettledReason` gains values and a cause
        // requires its `cleared_by`; the vocabulary grows for one `Tester` (a root locator, the
        // visible and description expectations, a virtual pointer, the contrast rule, a
        // window's platform); a wait ends satisfied, unsatisfied or idle, so `WaitOutcome`'s
        // `satisfied` gives way to a required `end`; an app speaking 0.32 refuses older clients,
        // which would refuse the new values.
        renamed: &[],
        removed: &["/$defs/WaitOutcome/properties/satisfied"],
        required: &[
            "/$defs/UnsettledCause/required/cleared_by",
            "/$defs/WaitOutcome/required/end",
        ],
    },
    Break {
        version: ProtocolVersion::new(0, 34),
        adr: "ADR-0401",
        // A reload whose build is the one the app runs is `unchanged`, a value `ReloadReply` had
        // no fallback for: an older client would refuse the whole report.
        renamed: &[],
        removed: &[],
        required: &[],
    },
    Break {
        version: ProtocolVersion::new(0, 36),
        adr: "ADR-0393",
        // The app reports what its process did with each build as the `reload` event: `EventName`
        // and `Event` gain a value an older client has no fallback for, and would refuse a
        // subscription's line or a filter naming it whole.
        renamed: &[],
        removed: &[],
        required: &[],
    },
    Break {
        version: ProtocolVersion::new(0, 41),
        adr: "ADR-0403",
        // A window's log reaches its agent as the `window.log_entry_added` event: `EventName` and
        // `Event` gain a value an older client has no fallback for, and would refuse a
        // subscription's line or a filter naming it whole.
        renamed: &[],
        removed: &[],
        required: &[],
    },
    Break {
        version: ProtocolVersion::new(0, 43),
        adr: "ADR-0403",
        // Every method is named `group.member` in a closed table of groups, and every event is
        // named as a method is: 20 methods and 9 events respelled, the types that carried the
        // old names republished under the new ones, `EventFilter`'s `kind` named `event`, a
        // window's `opened` flag split into two events, and the count of matches a locator left
        // out named `omitted`. An app speaking 0.43 refuses older clients, which would call
        // names it no longer serves.
        renamed: &[
            ("audit.a11y", "audit.accessibility"),
            ("build.report", "overlay.show_build_status"),
            ("capture.presented", "window.screenshot"),
            ("capture.rendered", "window.rendered_screenshot"),
            ("element.scroll_until", "element.scroll_until_visible"),
            ("input.perform", "input.perform_actions"),
            ("input.release", "input.release_actions"),
            ("inspect.layers", "inspect.layer_tree"),
            ("inspect.render", "inspect.render_tree"),
            ("inspect.widgets", "inspect.widget_tree"),
            ("motion.set", "clock.set"),
            ("record.start", "recording.start"),
            ("record.stop", "recording.stop"),
            ("run.reload", "app.reload"),
            ("semantics.act", "element.perform_action"),
            ("semantics.announcements", "window.announcements"),
            ("semantics.locate", "element.locate"),
            ("semantics.read", "window.snapshot"),
            ("session.launch", "app.launch"),
            ("windows.list", "window.list"),
        ],
        removed: &[
            // Definitions and top-level types published under the names their types had.
            "/$defs/MotionParams",
            "/$defs/MotionRequest",
            "/$defs/MotionState",
            "/MotionRequest",
            "/MotionState",
            "/$defs/BuildReportParams",
            "/$defs/CaptureParams",
            "/$defs/CaptureMeta",
            "/$defs/WindowList",
            "/$defs/EventKind",
            "/$defs/ScrollUntilParams",
            // The nine event names of ADR-0403 §5, each a variant of `Event` tagged by `event`.
            "/$defs/Event/oneOf/event=frame",
            "/$defs/Event/oneOf/event=input",
            "/$defs/Event/oneOf/event=semantics",
            "/$defs/Event/oneOf/event=window",
            "/$defs/Event/oneOf/event=announcement",
            "/$defs/Event/oneOf/event=gap",
            "/$defs/Event/oneOf/event=record",
            "/$defs/Event/oneOf/event=record_native",
            "/$defs/Event/oneOf/event=reload",
            // Fields.
            "/$defs/EventFilter/properties/kind",
            "/$defs/WindowEvent/properties/opened",
            "/$defs/Matches/properties/truncated",
        ],
        required: &["/$defs/EventFilter/required/event"],
    },
    Break {
        version: ProtocolVersion::new(0, 44),
        adr: "ADR-0445",
        // A window's native recording journals the keys it delivered: `NativeRow` gains the
        // `key` row, which an older client refuses as an unknown variant (ADR-0215 §3), failing
        // the native line that carries it.
        renamed: &[],
        removed: &[],
        required: &[],
    },
    Break {
        version: ProtocolVersion::new(0, 45),
        adr: "ADR-0421",
        // A recording is one hold of one window's lease, so its start answers and its stop names
        // that window, and a subscription answers the window it selects. An app speaking 0.45
        // refuses older clients, whose stop would name no window.
        renamed: &[],
        removed: &[],
        required: &[
            "/$defs/Recording/required/window",
            "/$defs/RecordStopParams/required/window",
        ],
    },
    Break {
        version: ProtocolVersion::new(0, 56),
        adr: "ADR-0421",
        // The answer to a hello names the run of the app it came from, by the epoch a request may
        // carry and the count its supervisor gave it. An app speaking 0.56 refuses older clients,
        // which would keep a handle across a restart with nothing to tell the two runs apart. The
        // number of a recording or a subscription is 1 to 2^32 - 1, where it was any `u64`: one
        // outside it is `invalid_argument` now, where it named no hold before.
        renamed: &[],
        removed: &[],
        required: &[
            "/$defs/HelloReply/required/epoch",
            "/$defs/HelloReply/required/run_tag",
        ],
    },
    Break {
        version: ProtocolVersion::new(0, 58),
        adr: "ADR-0400",
        // `element.type_text` puts its text in place of what the field holds, where it committed it
        // at the caret, and `not_actionable` may name `focused` or `editable`, values an older
        // client has no fallback for. An app speaking 0.58 refuses older clients, whose text would
        // take the place of what they meant to add to.
        renamed: &[],
        removed: &[],
        required: &[],
    },
    Break {
        version: ProtocolVersion::new(0, 62),
        adr: "ADR-0238",
        // A wait may name how much input its window was delivered and how much text it was typed:
        // `Condition` gains `input` and `typed`, which an app before 0.62 refuses as unknown
        // variants, and a driver asks for them once its input has gone out. A driver speaking 0.62
        // refuses such an app before it sends any.
        renamed: &[],
        removed: &[],
        required: &[],
    },
    Break {
        version: ProtocolVersion::new(0, 63),
        adr: "ADR-0502",
        // A run of the app has one name, its epoch: the count its supervisor gave it told apart only
        // what one supervisor started. An app speaking 0.63 refuses older clients, which cannot read a
        // hello without the count and read an entry of the trail by its number. An entry is a handle
        // now, `t47`: the trail is the one journal no window stands beside to say the run.
        renamed: &[],
        removed: &[
            "/$defs/HelloReply/properties/run_tag",
            "/$defs/RunTag",
            "/$defs/TrailEntry/properties/seq",
        ],
        required: &["/$defs/TrailEntry/required/id"],
    },
    Break {
        version: ProtocolVersion::new(0, 65),
        adr: "ADR-0238",
        // A handle is written as the place of its window or element and, where that is not the first
        // to stand there, which one it is: `e12`, `e12.3`. An app speaking 0.65 refuses older
        // clients, whose `e4294967307` is no handle.
        renamed: &[],
        removed: &[],
        required: &[],
    },
    Break {
        version: ProtocolVersion::new(0, 66),
        adr: "ADR-0403",
        // A tree, of a window or an inspected one, is a list whose nodes say how deep each stands,
        // where a node held its children: JSON nested as deep as the interface is more than a
        // reader follows. The nodes of an inspected tree are handles (ADR-0502), a layer's
        // `l7:4.2:3`, its scene first, where it was `l4.2:3@7`, and a link's value holds one as its
        // `node`. A refusal may name one, as the kind `inspect_node`. A key an action or a chord names
        // is no longer a control character, nor more than 128 bytes. An app speaking 0.66 refuses
        // older clients, which look for the roots.
        renamed: &[],
        removed: &[
            "/Tree/properties/roots",
            "/Tree/properties/count",
            "/Tree/$defs/Node",
            "/Node/properties/children",
            "/$defs/Tree/properties/roots",
            "/$defs/Tree/properties/count",
            "/$defs/Node/properties/children",
            "/$defs/InspectReading/properties/roots",
            "/$defs/InspectReading/properties/count",
            "/$defs/InspectNode",
        ],
        required: &[
            "/Tree/required/nodes",
            "/$defs/Tree/required/nodes",
            "/$defs/InspectReading/required/nodes",
            "/$defs/InspectValue/oneOf/type=link/properties/value/required/node",
        ],
    },
    Break {
        version: ProtocolVersion::new(0, 67),
        adr: "ADR-0403",
        // The platform whose conventions a window's widgets follow is part of its environment
        // (`window.environment`), beside the preferences they follow, where the window's placement
        // said it: an app speaking 0.67 refuses older clients, which read it there.
        renamed: &[],
        removed: &["/$defs/Placement/properties/platform"],
        required: &[],
    },
    Break {
        version: ProtocolVersion::new(0, 74),
        adr: "ADR-0080",
        // An act the element was asked for and did not do answers the effect `declined`, where it
        // answered `ran`: an older client reads no other effect than those it knows, so an app
        // speaking 0.74 refuses it.
        renamed: &[],
        removed: &[],
        required: &[],
    },
    Break {
        version: ProtocolVersion::new(0, 85),
        adr: "ADR-0558",
        // A window says which dialog it has open, and its driver may answer it. The vocabularies of what
        // a row leaves, of what a person grants and of the events gain a value each reads alone
        // (`dialog`, `files`, `window.dialog_opened`, `window.dialog_closed`), as a condition does: an app
        // speaking 0.85 refuses older clients, which know none of them.
        renamed: &[],
        removed: &[],
        required: &["/$defs/WindowHolds/required/dialogs"],
    },
    Break {
        version: ProtocolVersion::new(0, 86),
        adr: "ADR-0238",
        // One method runs every rule over a window's screen, those of layout among them, and the app
        // answers it.
        renamed: &[("audit.accessibility", "audit.screen")],
        removed: &[],
        required: &[],
    },
    Break {
        version: ProtocolVersion::new(0, 89),
        adr: "ADR-0238",
        // The vocabulary of what an audit judges gains a value a client reads alone (`no_keyboard`): an
        // app speaking 0.89 refuses older clients, which do not know it.
        renamed: &[],
        removed: &[],
        required: &[],
    },
    Break {
        version: ProtocolVersion::new(0, 90),
        adr: "ADR-0403",
        // A hook that draws scenes is installed apart from the one that reloads code. The vocabulary of
        // the hooks an application is configured with gains a value a client reads alone
        // (`dev_scene`): an app speaking 0.90 refuses older clients, which do not know it.
        renamed: &[],
        removed: &[],
        required: &[],
    },
    Break {
        version: ProtocolVersion::new(0, 93),
        adr: "ADR-0238",
        // The vocabulary of what an audit judges gains a value a client reads alone (`off_centre`): an
        // app speaking 0.93 refuses older clients, which do not know it.
        renamed: &[],
        removed: &[],
        required: &[],
    },
    Break {
        version: ProtocolVersion::new(0, 99),
        adr: "ADR-0596",
        // A rule no app ever ran leaves the vocabulary of what an audit judges: whether two ways do the same
        // is a test's to say, which knows the model.
        renamed: &[],
        removed: &["/$defs/AuditRule/oneOf/*/const=alternative_differs"],
        required: &[],
    },
    Break {
        version: ProtocolVersion::new(0, 101),
        adr: "ADR-0605",
        // The kinds of hold gain a value a client reads alone (`emulation`): an app speaking 0.101 refuses
        // older clients, which do not know it. The preferences of `window.environment` say what the window
        // was told, by its host or, where `emulated` stands, by its driver.
        renamed: &[],
        removed: &[],
        required: &[],
    },
    Break {
        version: ProtocolVersion::new(0, 103),
        adr: "ADR-0610",
        // What a person grants gains a value a client reads alone (`references`): an app speaking 0.103
        // refuses older clients, which do not know it.
        renamed: &[],
        removed: &[],
        required: &[],
    },
    Break {
        version: ProtocolVersion::new(0, 104),
        adr: "ADR-0421",
        // The lines an app writes gain one a client reads alone (`queued`): an app speaking 0.104 refuses
        // older clients, which do not know it.
        renamed: &[],
        removed: &[],
        required: &[],
    },
    Break {
        version: ProtocolVersion::new(0, 105),
        adr: "ADR-0603",
        // The kinds of work of a time line gain two values a client reads alone (`semantics`, `scene`): an
        // app speaking 0.105 refuses older clients, which do not know them. From here on a kind a client
        // does not know reads as `unknown`, so the next one is no break.
        renamed: &[],
        removed: &[],
        required: &[],
    },
    Break {
        version: ProtocolVersion::new(0, 108),
        adr: "ADR-0238",
        // The vocabulary of what an audit judges gains values a client reads alone (`same_name`, `covered`,
        // `near_miss`): an app speaking 0.108 refuses older clients, which do not know them.
        renamed: &[],
        removed: &[],
        required: &[],
    },
    Break {
        version: ProtocolVersion::new(0, 109),
        adr: "ADR-0238",
        // A check (`app.check`) tells its defects as an exploration does (`ScreenDefect`), each with the
        // element and the steps to it in place of the number of the step after which it first showed.
        renamed: &[],
        removed: &["/$defs/CheckedDefect"],
        required: &[],
    },
];

impl fmt::Display for ProtocolVersion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}", self.major, self.minor)
    }
}

/// Why a string is not a protocol version.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParseVersionError(String);

impl fmt::Display for ParseVersionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "`{}` is not a protocol version; expected `<major>.<minor>`, such as `0.1`",
            self.0
        )
    }
}

impl std::error::Error for ParseVersionError {}

/// One decimal component with no sign and no leading zero, so each version
/// has exactly one spelling.
pub(crate) fn canonical_decimal<T: FromStr>(text: &str) -> Option<T> {
    let digits_only = !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit());
    let no_leading_zero = text == "0" || !text.starts_with('0');
    (digits_only && no_leading_zero)
        .then(|| text.parse().ok())
        .flatten()
}

impl FromStr for ProtocolVersion {
    type Err = ParseVersionError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let refuse = || ParseVersionError(text.to_owned());
        let (major, minor) = text.split_once('.').ok_or_else(refuse)?;
        Ok(Self {
            major: canonical_decimal(major).ok_or_else(refuse)?,
            minor: canonical_decimal(minor).ok_or_else(refuse)?,
        })
    }
}

#[cfg(feature = "serde")]
impl serde::Serialize for ProtocolVersion {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(self)
    }
}

#[cfg(feature = "serde")]
impl<'de> serde::Deserialize<'de> for ProtocolVersion {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let text = <std::borrow::Cow<'de, str>>::deserialize(d)?;
        text.parse().map_err(serde::de::Error::custom)
    }
}

#[cfg(feature = "schemars")]
impl schemars::JsonSchema for ProtocolVersion {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "ProtocolVersion".into()
    }

    fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schemars::json_schema!({
            "description": "The agent-protocol schema version, `<major>.<minor>`",
            "type": "string",
            "pattern": "^(0|[1-9][0-9]*)\\.(0|[1-9][0-9]*)$"
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_version_is_spelled_major_dot_minor_and_parses_back() {
        assert_eq!(ProtocolVersion::new(0, 43).to_string(), "0.43");
        assert_eq!("0.43".parse(), Ok(ProtocolVersion::new(0, 43)));
        assert_eq!("0.1".parse(), Ok(ProtocolVersion::new(0, 1)));
        assert_eq!("12.30".parse(), Ok(ProtocolVersion::new(12, 30)));
        for refused in ["", "1", "0.01", "+0.1", "0.1.2", "0.x", " 0.1", "00.1"] {
            assert!(
                refused.parse::<ProtocolVersion>().is_err(),
                "`{refused}` must not parse"
            );
        }
    }

    #[test]
    fn versions_order_by_major_then_minor() {
        assert!(ProtocolVersion::new(0, 9) < ProtocolVersion::new(0, 10));
        assert!(ProtocolVersion::new(0, 99) < ProtocolVersion::new(0, 100));
        assert!(ProtocolVersion::new(0, 10) < ProtocolVersion::new(1, 0));
    }

    #[cfg(feature = "serde")]
    #[test]
    fn a_version_serializes_as_its_string() {
        assert_eq!(
            serde_json::to_value(ProtocolVersion::new(0, 43)).ok(),
            Some(serde_json::json!("0.43"))
        );
        assert_eq!(
            serde_json::from_value::<ProtocolVersion>(serde_json::json!("0.43")).ok(),
            Some(ProtocolVersion::new(0, 43))
        );
        assert!(serde_json::from_value::<ProtocolVersion>(serde_json::json!(0.1)).is_err());
    }
}
