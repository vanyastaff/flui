//! What the tool that started the app does when a client asks it to reload (`app.reload`,
//! ADR-0401), and what the app did with each build it loaded (the `app.reloaded` event, ADR-0393 §5).
//!
//! `flui run` rebuilds the application and applies the build at a tier ADR-0393 names. A
//! client reaches it at the run endpoint its session file names, not at the app's endpoint: the
//! app cannot rebuild itself, and the call outlives the process a restart replaces. The answer
//! is the [`ReloadReport`] the run writes for every reload, whatever started it (a save, a key,
//! a call). The app tells the tool what its process did with a build as the development agent's
//! `app.reloaded` event ([`ReloadEvent`](crate::events::ReloadEvent)): a [`CodeVersion`] and its
//! [`ProcessOutcome`].

use std::num::NonZeroU64;

use crate::overlay::Diagnostics;

vocabulary! {
    /// How much of the running application a reload replaces (ADR-0393 §1), cheapest first.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
    #[cfg_attr(
        feature = "serde",
        derive(serde::Serialize, serde::Deserialize),
        serde(rename_all = "snake_case")
    )]
    #[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
    pub enum ReloadTier {
        /// New code runs in the elements that are mounted; every `State` is kept.
        Reassemble => "reassemble",
        /// The application is composed again in the same process and windows; its state is not
        /// kept.
        Restart => "restart",
        /// A new process runs the new build.
        ProcessRestart => "process_restart",
    }
}

/// `app.reload`: rebuild the application and apply the build.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(deny_unknown_fields)
)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ReloadParams {
    /// The cheapest tier the reload may apply; absent, the tool places the reload itself. The
    /// tool may apply a higher one, and never a lower one (ADR-0393 §2).
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub at_least: Option<ReloadTier>,
}

/// Why the tool applied a reload at its tier (ADR-0393 §5): what the edit changed, as the tool
/// placed it; for a reload that changed nothing or failed, the edit it built. A file under the
/// directory `flui run` runs in is named relative to it, with `/` between its components, and
/// any other as the tool was given it.
///
/// `{"kind": "shape", "file": "logic/src/lib.rs", "item": "struct Counter"}`.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(tag = "kind", rename_all = "snake_case")
)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub enum ReloadReason {
    /// Only function bodies changed; `file` is the first Rust source the save named.
    Bodies {
        /// The first Rust source saved.
        file: String,
    },
    /// The shape of `item` changed in `file`; an item added or removed is a change.
    Shape {
        /// The file the item is in.
        file: String,
        /// The first item whose shape changed, as the tool names it (`struct Counter`).
        item: String,
    },
    /// `file`, a source of the reloadable crate, was added or removed.
    Source {
        /// The source.
        file: String,
    },
    /// `file` changed and the tool does not place it by its shape: a source that does not parse,
    /// or another file the build read.
    Unplaced {
        /// The file.
        file: String,
    },
    /// `file` is a manifest, the lock file, a build script or a source of a crate the tool does
    /// not reload.
    Dependency {
        /// The file.
        file: String,
    },
    /// `file` changed and no placement names it: an edit of a project the tool places no edit of,
    /// whose every edit replaces its process, or a save of no Rust source.
    Edited {
        /// The first changed file.
        file: String,
    },
    /// The edit would have reloaded the application in its process, but no process ran it, or the
    /// one that ran could not be polled, so the build started one.
    NotRunning,
    /// The author or a client asked for the reload, and no edit placed it higher.
    Requested,
    /// A reason a newer schema added.
    #[cfg_attr(feature = "serde", serde(other))]
    Unknown,
}

/// What a reload came to, and how long it took from what started it to its outcome.
///
/// `{"outcome": {"applied": {"tier": "process_restart"}}, "elapsed_ms": 1640, "reason": {"kind":
/// "dependency", "file": "Cargo.toml"}}`.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ReloadReport {
    /// What the reload came to.
    pub outcome: ReloadReply,
    /// From the moment the run took what started the reload (a save, a key, or a call as it
    /// reached the run, a build it waited behind included) to its outcome.
    pub elapsed_ms: u64,
    /// Why the tool applied it at its tier; absent from a tool older than protocol 0.35.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub reason: Option<ReloadReason>,
    /// Why the tool replaced the application's process after handing it a build to apply in
    /// that process; absent when the reload applied the build as it was handed, and from a tool
    /// older than protocol 0.42.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub fallback: Option<ProcessFallback>,
}

impl ReloadReport {
    /// `outcome`, reached `elapsed_ms` after the reload started, for no reason given.
    #[must_use]
    pub const fn new(outcome: ReloadReply, elapsed_ms: u64) -> Self {
        Self {
            outcome,
            elapsed_ms,
            reason: None,
            fallback: None,
        }
    }

    /// The report with its reason.
    #[must_use]
    pub fn reason(mut self, reason: ReloadReason) -> Self {
        self.reason = Some(reason);
        self
    }

    /// The report with the reason the tool replaced the process instead of applying the build
    /// in it.
    #[must_use]
    pub fn fallback(mut self, fallback: ProcessFallback) -> Self {
        self.fallback = Some(fallback);
        self
    }
}

/// Why the tool replaced the application's process after it handed the running application a
/// build to apply in its process (ADR-0393 §5): the application did not apply it there.
///
/// `{"kind": "no_outcome", "waited_ms": 10000}`, `{"kind": "restart_failed", "reason": {"kind":
/// "entry_panicked"}}`.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(tag = "kind", rename_all = "snake_case")
)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub enum ProcessFallback {
    /// The application reported no outcome for the build within `waited_ms`.
    NoOutcome {
        /// How long the tool waited for the outcome.
        waited_ms: u64,
    },
    /// The application restarted in its process, but left these settings as the process started
    /// with them; a new process applies them.
    Unapplied {
        /// The settings the restart left.
        settings: Vec<UnappliedSetting>,
    },
    /// The application could not restart in its process.
    RestartFailed {
        /// Why the restart composed no application.
        reason: RestartFailureKind,
    },
    /// The connection to the application's agent ended before the application reported an
    /// outcome.
    AgentGone {
        /// How the connection ended, as the tool saw it.
        message: String,
    },
    /// The application reported an outcome the tool does not know.
    UnrecognizedOutcome,
    /// A cause a newer schema added.
    #[cfg_attr(feature = "serde", serde(other))]
    Unknown,
}

/// What a reload came to.
///
/// `{"applied": {"tier": "reassemble"}}`, `{"applied": {"tier": "reassemble", "behind": {"named":
/// ["Column<(Text,)>"], "omitted": 0}}}`, `"unchanged"`,
/// `{"failed": {"diagnostics": [ … ], "omitted": 0}}`.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(rename_all = "snake_case")
)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
// The name in the published schema, which a client may have read already.
#[cfg_attr(feature = "schemars", schemars(rename = "Reloaded"))]
pub enum ReloadReply {
    /// The build succeeded and the tool applied it at `tier`.
    #[non_exhaustive]
    Applied {
        /// The tier applied: the one asked for or a higher one.
        tier: ReloadTier,
        /// The view types whose elements a reassemble left on an earlier build's code, as the
        /// application reported them: a restart brings them onto this one. Absent when none is
        /// behind, or the tool heard no outcome.
        #[cfg_attr(
            feature = "serde",
            serde(default, skip_serializing_if = "ViewsBehind::is_empty")
        )]
        behind: ViewsBehind,
        /// The bodies the edit changed that state the application keeps runs as they were,
        /// named by the tool from the edit (ADR-0394 §4): a restart applies them. At most
        /// [`MAX_KEPT_BODIES`]; absent when there are none, or the reload was not a reassemble.
        #[cfg_attr(
            feature = "serde",
            serde(
                default,
                skip_serializing_if = "Vec::is_empty",
                deserialize_with = "kept_bodies"
            )
        )]
        #[cfg_attr(feature = "schemars", schemars(length(max = MAX_KEPT_BODIES)))]
        kept: Vec<KeptBody>,
    },
    /// The build succeeded with nothing new to apply: it is the build the running application
    /// was started from, so the application runs on as it was.
    Unchanged,
    /// The build failed with these errors. A reload that stops the application before it
    /// builds (a restart, or a platform that cannot replace a running build) leaves none
    /// running; any other leaves the running application as it was. A tool that does not read
    /// the compiler's messages for this target reports no errors.
    Failed(Diagnostics),
}

impl ReloadReply {
    /// The build was applied at `tier`.
    #[must_use]
    pub const fn applied(tier: ReloadTier) -> Self {
        Self::Applied {
            tier,
            behind: ViewsBehind::new(),
            kept: Vec::new(),
        }
    }

    /// The build was reassembled into the running application, which left `behind` on an
    /// earlier build's code.
    #[must_use]
    pub const fn reassembled(behind: ViewsBehind) -> Self {
        Self::Applied {
            tier: ReloadTier::Reassemble,
            behind,
            kept: Vec::new(),
        }
    }

    /// A reassemble that names `kept`, the bodies state the application keeps runs as they
    /// were, its first [`MAX_KEPT_BODIES`]; any other outcome, a higher tier included, as it is.
    #[must_use]
    pub fn kept(mut self, kept: impl IntoIterator<Item = KeptBody>) -> Self {
        if let Self::Applied {
            tier: ReloadTier::Reassemble,
            kept: named,
            ..
        } = &mut self
        {
            named.clear();
            named.extend(kept.into_iter().take(MAX_KEPT_BODIES));
        }
        self
    }
}

/// The most bodies one report names as kept. The terminal names them all.
pub const MAX_KEPT_BODIES: usize = 16;

/// A body an edit changed that a kept value runs as it was (ADR-0394 §4): a closure written in a
/// `create_state`, an `init_state` or the entry, or stored in a field of `self`, a function such
/// a closure calls, or one of those three itself, which a reassemble does not run again.
///
/// `{"file": "src/lib.rs", "body": "CounterView::create_state"}`.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct KeptBody {
    /// The source that declares it, named as a [`ReloadReason`]'s file is.
    pub file: String,
    /// The body: `Type::method` or `function`.
    pub body: String,
}

impl KeptBody {
    /// The body `body` in `file`.
    #[must_use]
    pub const fn new(file: String, body: String) -> Self {
        Self { file, body }
    }
}

/// The kept bodies, read up to [`MAX_KEPT_BODIES`].
#[cfg(feature = "serde")]
fn kept_bodies<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Vec<KeptBody>, D::Error> {
    crate::bounded::at_most::<D, KeptBody, MAX_KEPT_BODIES>(deserializer, "kept bodies")
}

/// The build a process runs, as the development agent reports it: the wire form of the
/// application's `CodeVersion` (ADR-0393 §3), which the tool that built it minted. Both
/// components count from 1; two builds whose `layout` is equal may read each other's kept
/// values, and every build has its own `revision`.
///
/// `{"layout": 1, "revision": 2}`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct CodeVersion {
    /// Equal for two builds whose kept values the later build may read; from 1.
    pub layout: NonZeroU64,
    /// The build's own; from 1.
    pub revision: NonZeroU64,
}

impl CodeVersion {
    /// The build `revision` of layout `layout`.
    #[must_use]
    pub const fn new(layout: NonZeroU64, revision: NonZeroU64) -> Self {
        Self { layout, revision }
    }

    /// The build `revision` of layout `layout`; `None` when either is 0.
    #[must_use]
    pub const fn try_new(layout: u64, revision: u64) -> Option<Self> {
        match (NonZeroU64::new(layout), NonZeroU64::new(revision)) {
            (Some(layout), Some(revision)) => Some(Self::new(layout, revision)),
            _ => None,
        }
    }
}

/// The most view types one outcome names. A reassemble that left more behind says how many it
/// left out ([`ViewsBehind::omitted`]).
pub const MAX_VIEWS_BEHIND: usize = 16;

/// The view types whose elements a reassemble left on the code of an earlier build when its frame
/// ended (ADR-0394 §2), in the order the sender gives them (the app names each once, in the order
/// its tree was walked), and how many more there were. Such an element keeps the code it was
/// built with until a restart.
/// [`push`](Self::push) keeps the first [`MAX_VIEWS_BEHIND`] and counts the rest.
///
/// No value holds more than [`MAX_VIEWS_BEHIND`], a decoded one included: decoding refuses the
/// name past the bound before it reads it. A decoded count of omitted types is the sender's word,
/// and so are the names: they are shown as they came, not checked for repeats. The bound is on
/// the count of names; their length is bounded by the line the protocol frames.
///
/// `{"named": ["Column<(Text, Button)>"], "omitted": 0}`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
pub struct ViewsBehind {
    #[cfg_attr(feature = "serde", serde(deserialize_with = "views_behind"))]
    #[cfg_attr(feature = "schemars", schemars(length(max = MAX_VIEWS_BEHIND)))]
    named: Vec<String>,
    omitted: u32,
}

impl ViewsBehind {
    /// No view type behind.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            named: Vec::new(),
            omitted: 0,
        }
    }

    /// Adds the next view type: named while fewer than [`MAX_VIEWS_BEHIND`] are, counted in
    /// [`omitted`](Self::omitted) after.
    pub fn push(&mut self, view: String) {
        if self.named.len() < MAX_VIEWS_BEHIND {
            self.named.push(view);
        } else {
            self.omitted = self.omitted.saturating_add(1);
        }
    }

    /// The view types named: at most [`MAX_VIEWS_BEHIND`].
    #[must_use]
    pub fn named(&self) -> &[String] {
        &self.named
    }

    /// How many view types were behind past those named.
    #[must_use]
    pub const fn omitted(&self) -> u32 {
        self.omitted
    }

    /// Whether no view type is behind.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.named.is_empty() && self.omitted == 0
    }
}

impl FromIterator<String> for ViewsBehind {
    fn from_iter<I: IntoIterator<Item = String>>(views: I) -> Self {
        let mut behind = Self::new();
        for view in views {
            behind.push(view);
        }
        behind
    }
}

/// The named view types, read up to [`MAX_VIEWS_BEHIND`].
#[cfg(feature = "serde")]
fn views_behind<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Vec<String>, D::Error> {
    crate::bounded::at_most::<D, String, MAX_VIEWS_BEHIND>(deserializer, "view types")
}

/// What the process did with a version of the code (ADR-0393 §5): the application's, not a
/// window's.
///
/// `{"kind": "reassembled"}`,
/// `{"kind": "reassembled", "behind": {"named": ["Column<(Text,)>"], "omitted": 0}}`,
/// `{"kind": "restarted", "unapplied": ["executors"]}`,
/// `{"kind": "restart_failed", "reason": {"kind": "entry_panicked"}}`.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(tag = "kind", rename_all = "snake_case")
)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub enum ProcessOutcome {
    /// The application's UI runtimes reassembled to the version: their elements rebuilt with the
    /// new code, every `State` kept. Reported once for the version, when every UI runtime that
    /// reassembled to it ended the frame after, naming what any of them left behind (ADR-0394 §4).
    #[non_exhaustive]
    Reassembled {
        /// The view types whose elements still run an earlier build's code (ADR-0394 §2), which
        /// a restart brings onto this one. Absent when none is behind, and from an app older than
        /// protocol 0.38.
        #[cfg_attr(
            feature = "serde",
            serde(default, skip_serializing_if = "ViewsBehind::is_empty")
        )]
        behind: ViewsBehind,
    },
    /// The application was composed again from the version, in the same process and windows.
    Restarted {
        /// What the later application configured that the restart left as the process started
        /// it: a process restart applies it. Absent when the restart applied everything.
        #[cfg_attr(
            feature = "serde",
            serde(default, skip_serializing_if = "Vec::is_empty")
        )]
        unapplied: Vec<UnappliedSetting>,
    },
    /// The restart to the version composed no application; the process runs none until a later
    /// version composes one.
    RestartFailed {
        /// Why it composed nothing.
        reason: RestartFailureKind,
    },
    /// An outcome a newer schema added.
    #[cfg_attr(feature = "serde", serde(other))]
    Unknown,
}

impl ProcessOutcome {
    /// The UI runtimes reassembled to the version, their frames leaving `behind` on an earlier
    /// build's code.
    #[must_use]
    pub const fn reassembled(behind: ViewsBehind) -> Self {
        Self::Reassembled { behind }
    }
}

vocabulary! {
    /// What a later application configured that a restart leaves as the process started it
    /// (ADR-0393 §4).
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    #[cfg_attr(
        feature = "serde",
        derive(serde::Serialize, serde::Deserialize),
        serde(rename_all = "snake_case")
    )]
    #[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
    pub enum UnappliedSetting {
        /// The application configures its executors: the process keeps the pools it started
        /// with.
        Executors => "executors",
        /// A setting a newer schema added: a process restart applies it too.
        #[cfg_attr(feature = "serde", serde(other))]
        Unknown => "unknown",
    }
}

/// Why a restart composed no application.
///
/// `{"kind": "no_application"}`, `{"kind": "launch", "message": "…"}`.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(tag = "kind", rename_all = "snake_case")
)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub enum RestartFailureKind {
    /// The application's entry panicked.
    EntryPanicked,
    /// The entry returned without handing an application over, or the host cannot restart in
    /// the process.
    NoApplication,
    /// The host refused the handed application, or composing it failed.
    Launch {
        /// The host's error, as it displays.
        message: String,
    },
    /// User code that composing runs (a plugin's registration, a service's start) panicked.
    ComposePanicked,
    /// A reason a newer schema added.
    #[cfg_attr(feature = "serde", serde(other))]
    Unknown,
}
