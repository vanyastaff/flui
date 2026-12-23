//! The application's code that ran (`app.trail`, and the `trail` of an act's answer; ADR-0496).
//!
//! An act's `effect` says how much of its input reached the window, and nothing of what the
//! application did with it: a tap on a label nobody handles `ran` as well as one on a button. The
//! trail says it: the handlers the widgets called, whether a key was taken, the signals written,
//! the views built again for a cause of their own, and the marks a developer or an agent put in
//! the code (`mark!`), each with its place in the source.
//!
//! It is one bounded journal for the application, all its windows and threads, numbered from 1.
//! An act answers the part from its first input to its answer: what ran in that time, in its
//! window or in none, whether or not the act caused it.

use crate::overlay::SourceLocation;
use crate::tree::WindowId;

vocabulary! {
    /// What an entry of a trail records.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    #[cfg_attr(
        feature = "serde",
        derive(serde::Serialize, serde::Deserialize),
        serde(rename_all = "snake_case")
    )]
    #[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
    pub enum TrailKind {
        /// A callback given to a widget was called, or a closure the application opened a write
        /// with: `name` is the function it is written in, `at` where it was given.
        Handler => "handler",
        /// A key other than a modifier went down: `taken` says whether anyone took it.
        Key => "key",
        /// A signal took a value at `at`; `readers` views build again for it.
        Write => "write",
        /// The view `name` was built again for a cause of its own, not because its parent was.
        Build => "build",
        /// A `mark!` at `at` ran, saying `text`.
        Mark => "mark",
        /// An entry this reader's protocol version does not name.
        #[cfg_attr(feature = "serde", serde(other))]
        Unknown => "unknown",
    }
}

/// One entry of a trail, or several alike as one.
///
/// `{"seq": 7, "kind": "write", "at": {"file": "src/lib.rs", "line": 46, "column": 26},
/// "readers": 1}`.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct TrailEntry {
    /// The entry's number in the application's trail, from 1; of several alike, the last one's.
    pub seq: u64,
    /// What it records.
    pub kind: TrailKind,
    /// How many alike it stands for; 1 when absent.
    #[cfg_attr(
        feature = "serde",
        serde(default = "once", skip_serializing_if = "is_once")
    )]
    pub times: u64,
    /// The window it ran in, when one is known: a mark names none, and an act's answer, which is
    /// of the act's window, leaves it out.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub window: Option<WindowId>,
    /// Where in the source.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub at: Option<SourceLocation>,
    /// The function a handler is written in, or the view built.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub name: Option<String>,
    /// Whether anyone took the key.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub taken: Option<bool>,
    /// How many views read the signal written.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub readers: Option<u64>,
    /// What a mark says.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub text: Option<String>,
    /// Whether the code is the framework's own: only `include_framework` asks for those.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "crate::skip::is_default")
    )]
    pub framework: bool,
}

#[cfg(feature = "serde")]
const fn once() -> u64 {
    1
}

#[cfg(feature = "serde")]
#[expect(
    clippy::trivially_copy_pass_by_ref,
    reason = "serde calls it with a reference to the field"
)]
const fn is_once(times: &u64) -> bool {
    *times == 1
}

impl TrailEntry {
    /// Entry number `seq`, of `kind`, once, with nothing else known.
    #[must_use]
    pub const fn new(seq: u64, kind: TrailKind) -> Self {
        Self {
            seq,
            kind,
            times: 1,
            window: None,
            at: None,
            name: None,
            taken: None,
            readers: None,
            text: None,
            framework: false,
        }
    }
}

vocabulary! {
    /// Why no mark reaches the trail.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    #[cfg_attr(
        feature = "serde",
        derive(serde::Serialize, serde::Deserialize),
        serde(rename_all = "snake_case")
    )]
    #[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
    pub enum MarksUnseen {
        /// The application is built without debug assertions, where a `mark!` is no code.
        CompiledOut => "compiled_out",
        /// The application set up its log without FLUI's layer that keeps marks
        /// (`flui_log::marks::layer`).
        NoLayer => "no_layer",
        /// A reason this reader's protocol version does not name.
        #[cfg_attr(feature = "serde", serde(other))]
        Unknown => "unknown",
    }
}

/// A part of the application's trail.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct Trail {
    /// The entries, in the order each last ran; the last one's `seq` is the next `since`.
    pub entries: Vec<TrailEntry>,
    /// The part begins after the entry of this number: the next `since` when `entries` is empty.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "crate::skip::is_default")
    )]
    pub since: u64,
    /// Entries of this part, of any window, the bounded trail no longer holds.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "crate::skip::is_default")
    )]
    pub dropped: u64,
    /// Entries after the last one here, left out because the answer was full.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "crate::skip::is_default")
    )]
    pub omitted: u64,
    /// Entries of the framework's own code left out up to the last one here, or every one when
    /// `entries` is empty: `app.trail` with `include_framework` has them.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "crate::skip::is_default")
    )]
    pub framework: u64,
    /// In an act's answer: input of the window still waits, a gesture for its time or for a double
    /// tap's second tap, a wheel for its end, a pointer's event for the frame it is for, and its
    /// handler may run after this answer. `app.trail` has it then.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "crate::skip::is_default")
    )]
    pub input_waits: bool,
    /// Why no `mark!` is among the entries, when none can be.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub marks_unseen: Option<MarksUnseen>,
}

impl Trail {
    /// `entries`, in the order each last ran, and nothing left out.
    #[must_use]
    pub const fn new(entries: Vec<TrailEntry>) -> Self {
        Self {
            entries,
            since: 0,
            dropped: 0,
            omitted: 0,
            framework: 0,
            input_waits: false,
            marks_unseen: None,
        }
    }

    /// Whether the trail says that no code of the application took the input: no handler ran and
    /// no key was taken, nothing was lost or left out, and no input still waits.
    ///
    /// Code the trail does not see may have run: a callback with no event context, such as a
    /// timer's, that neither wrote a signal nor has a mark.
    #[must_use]
    pub fn is_unhandled(&self) -> bool {
        let handled = |entry: &TrailEntry| match entry.kind {
            TrailKind::Handler => true,
            TrailKind::Key => entry.taken == Some(true),
            _ => false,
        };
        !self.input_waits
            && self.dropped == 0
            && self.omitted == 0
            && !self.entries.iter().any(handled)
    }
}

/// `app.trail`: the entries after `since`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct TrailParams {
    /// Entries after this sequence number; every entry still held when absent.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub since: Option<u64>,
    /// Entries to answer at most, the oldest first, several alike as one; 100 when absent.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub max_entries: Option<u32>,
    /// The entries of the framework's own code too.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "crate::skip::is_default")
    )]
    pub include_framework: bool,
}

impl TrailParams {
    /// How many entries an answer has at most when the request does not say.
    pub const DEFAULT_MAX_ENTRIES: u32 = 100;

    /// The oldest entries still held, of the application's own code.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            since: None,
            max_entries: None,
            include_framework: false,
        }
    }

    /// The same, only the entries after number `since`.
    #[must_use]
    pub const fn since(mut self, since: u64) -> Self {
        self.since = Some(since);
        self
    }
}
