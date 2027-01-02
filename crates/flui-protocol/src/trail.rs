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

use std::fmt;
use std::num::NonZeroU64;
use std::str::FromStr;

use crate::overlay::SourceLocation;
use crate::tree::{ParseHandleError, WindowId};
use crate::version::canonical_decimal;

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

/// An entry of the application's trail, `t47` on the wire. The app numbers its entries from 1
/// in the order they run, and anew in every run of it, so a later entry of one run is the greater
/// one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TrailEntryId(NonZeroU64);

impl TrailEntryId {
    /// The `n`th entry of a run, or `None` for zero.
    #[must_use]
    pub const fn from_u64(n: u64) -> Option<Self> {
        match NonZeroU64::new(n) {
            Some(n) => Some(Self(n)),
            None => None,
        }
    }

    /// The entry's number.
    #[must_use]
    pub const fn get(self) -> u64 {
        self.0.get()
    }
}

impl fmt::Display for TrailEntryId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "t{}", self.0)
    }
}

impl FromStr for TrailEntryId {
    type Err = ParseHandleError;

    /// Only the spelling [`Display`](fmt::Display) writes, with no leading zero.
    fn from_str(text: &str) -> Result<Self, Self::Err> {
        text.strip_prefix('t')
            .and_then(canonical_decimal::<u64>)
            .and_then(Self::from_u64)
            .ok_or_else(|| {
                ParseHandleError::new(text, "a trail entry as the app writes it, such as `t12`")
            })
    }
}

crate::tree::handle_text!(TrailEntryId, "^t[1-9][0-9]*$");

/// One entry of a trail, or several alike as one.
///
/// `{"id": "t7", "kind": "write", "at": {"file": "src/lib.rs", "line": 46, "column": 26},
/// "readers": 1}`.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct TrailEntry {
    /// The entry; of several alike, the last one.
    pub id: TrailEntryId,
    /// What it records.
    pub kind: TrailKind,
    /// How many alike it stands for; 1 when absent.
    #[cfg_attr(
        feature = "serde",
        serde(default = "once", skip_serializing_if = "crate::skip::is_one")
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

impl TrailEntry {
    /// Entry `id`, of `kind`, once, with nothing else known.
    #[must_use]
    pub const fn new(id: TrailEntryId, kind: TrailKind) -> Self {
        Self {
            id,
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
    /// The entries, in the order each last ran; the last one's `id` is the next `since`.
    pub entries: Vec<TrailEntry>,
    /// The part begins after this entry, or with the first when absent: the next `since` when
    /// `entries` is empty.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub since: Option<TrailEntryId>,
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
            since: None,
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

/// A part of the application's trail by its ends, as `app.trail` takes them: the entries after
/// `since`, up to `until` itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct TrailSpan {
    /// The entry before its first; absent when it begins with the first of the run.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub since: Option<TrailEntryId>,
    /// Its last entry.
    pub until: TrailEntryId,
}

impl TrailSpan {
    /// The entries after `since`, up to `until` itself; `None` when `until` is not after `since`.
    #[must_use]
    pub fn new(since: Option<TrailEntryId>, until: TrailEntryId) -> Option<Self> {
        since
            .is_none_or(|since| since < until)
            .then_some(Self { since, until })
    }
}

/// `app.trail`: the entries after `since`, up to `until`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(deny_unknown_fields)
)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct TrailParams {
    /// Entries after this one, as an earlier answer named it; every entry still held when absent.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub since: Option<TrailEntryId>,
    /// Entries up to this one, as a frame's `trail` names it; up to the last one when absent.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub until: Option<TrailEntryId>,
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
    /// The entries of this window and those of none, without the ones of other windows; every
    /// window's when absent.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub window: Option<WindowId>,
}

impl TrailParams {
    /// How many entries an answer has at most when the request does not say.
    pub const DEFAULT_MAX_ENTRIES: u32 = 100;

    /// The oldest entries still held, of the application's own code.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            since: None,
            until: None,
            max_entries: None,
            include_framework: false,
            window: None,
        }
    }

    /// The same, only the entries after `since`.
    #[must_use]
    pub const fn since(mut self, since: TrailEntryId) -> Self {
        self.since = Some(since);
        self
    }

    /// The same, only the entries of `span`.
    #[must_use]
    pub const fn within(mut self, span: TrailSpan) -> Self {
        self.since = span.since;
        self.until = Some(span.until);
        self
    }

    /// The same, without the entries of windows other than `window`.
    #[must_use]
    pub const fn of_window(mut self, window: WindowId) -> Self {
        self.window = Some(window);
        self
    }
}
