//! The method table (ADR-0238 §1): every operation the protocol knows, each with its wire
//! name, the side that serves it, its effect class, its MCP tier and its typed parameters and
//! output.
//!
//! [`METHODS`] is the one list. The MCP tool list (in this order, tool name `group_member`), the
//! CLI's `flui drive <group> <member>` subcommands, the agent's dispatch and the schema golden
//! file are all read from it, so none of the front ends can know a method the others do not.
//! [`Method`] is sealed: a method exists only by being declared here.
//!
//! A gesture (`element.*` but the actionability read) is the agent's row on the synthetic and
//! semantic paths, which a window serving it holds until its target is actionable or the act's
//! timeout passes (ADR-0400 §2), then plays as [`input::gestures`](crate::input::gestures)
//! composes it. On the `os` path, and for an app whose agent does not list it in its hello, the
//! driver composes it from the agent's methods and its lane (ADR-0238 §5).
//!
//! The rest of the design's table joins as its tasks land: the OS lanes (`os.*`), pixel baselines,
//! recording and traces, and the other audits.

use std::fmt;
use std::time::Duration;

use crate::input::gestures::PlayBound;
use crate::locator::Target;
use crate::session::WindowHolds;
use crate::tree::WindowId;

mod leaves;

pub use leaves::{Authority, Change, Leaves, Making, Touch, Touching};

vocabulary! {
    /// Which side answers a method.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    #[cfg_attr(
        feature = "serde",
        derive(serde::Serialize, serde::Deserialize),
        serde(rename_all = "snake_case")
    )]
    #[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
    pub enum ServedBy {
        /// The agent inside the app: what the app's endpoint answers.
        Agent => "agent",
        /// The driver, composing agent methods; the app never sees it.
        Driver => "driver",
        /// A platform lane of the driver: OS input, OS trees, devices.
        Lane => "lane",
        /// The tool that started the app and rebuilds it (`flui run`), at the run endpoint its
        /// session file names (ADR-0401); the app never sees it.
        Supervisor => "supervisor",
    }
}

vocabulary! {
    /// What calling a method can change, which MCP's annotations report.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    #[cfg_attr(
        feature = "serde",
        derive(serde::Serialize, serde::Deserialize),
        serde(rename_all = "snake_case")
    )]
    #[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
    pub enum MethodEffect {
        /// Nothing in the app.
        ReadOnly => "read_only",
        /// Only what the development tools draw over the app's windows, never the app's own
        /// state: an observer may call it (ADR-0395). A window serves it from that drawing
        /// alone.
        Annotates => "annotates",
        /// The app's state, as a user's input would. Never sent again once it may have reached
        /// the app ([`Method::repeats`]).
        Acts => "acts",
        /// Something that cannot be taken back, such as ending the app.
        Destructive => "destructive",
    }
}

impl MethodEffect {
    /// Whether a call can change the app's own state: an observer may not make it (ADR-0395), and
    /// it never [repeats](Method::repeats). A read and an annotation leave the app as it was;
    /// whether one of them repeats is its row's [`Change`] (ADR-0421 §4).
    #[must_use]
    pub const fn changes_app(self) -> bool {
        matches!(self, Self::Acts | Self::Destructive)
    }
}

vocabulary! {
    /// Where MCP lists a method: the core set by default, or a capability group the client
    /// enables with `--caps` (ADR-0421 §9). Every method stays callable; the tier only decides what
    /// a model is shown.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    #[cfg_attr(
        feature = "serde",
        derive(serde::Serialize, serde::Deserialize),
        serde(rename_all = "snake_case")
    )]
    #[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
    pub enum Tier {
        /// Listed by default: at most [`MAX_CORE`] methods, enough to read a window and its log,
        /// locate, act, type, wait, capture and audit a screen.
        Core => "core",
        /// Control beyond the core: launch, attach, capabilities, a window's placement and environment,
        /// the app's build and configuration, the reload, the build
        /// status, frame and settle waits and the animation clock.
        Control => "control",
        /// Raw input, the other gestures, actionability and the journal.
        Input => "input",
        /// The widget, render and layer trees.
        Inspect => "inspect",
        /// Captures beyond the presented frame, and the references a run of the tests would change.
        Pixels => "pixels",
        /// Events, recordings and traces.
        Record => "record",
        /// Frame performance.
        Perf => "perf",
        /// Audits beyond the screen audit.
        Audit => "audit",
        /// Seeded exploration.
        Explore => "explore",
        /// Layout facts, assertions and snapshots.
        Layout => "layout",
        /// Coordinate targets and OS captures.
        Vision => "vision",
    }
}

vocabulary! {
    /// The kinds of state a call leaves in a window after its answer: each is a hold of the
    /// caller's lease, which the window's runtime keeps and lets go when the lease ends
    /// (ADR-0421 §1).
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    #[cfg_attr(
        feature = "serde",
        derive(serde::Serialize, serde::Deserialize),
        serde(rename_all = "snake_case")
    )]
    #[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
    pub enum Hold {
        /// Contacts down, keys pressed, the gesture under way (ADR-0410), and with them the
        /// injections queued and the acts held for actionability.
        Input => "input",
        /// A rate of the animation clock other than the presentation's own.
        Clock => "clock",
        /// A perf span.
        Span => "span",
        /// A recording's tap.
        Recording => "recording",
        /// An event subscription.
        Subscription => "subscription",
        /// What the development tools draw over the window: the build status.
        Overlay => "overlay",
        /// The window's dialogs, answered by the lease in the system's place.
        Dialog => "dialog",
        /// The preferences the lease set for the window in the place of the host's.
        Emulation => "emulation",
    }
}

/// The most methods [`Tier::Core`] may hold: the set MCP lists by default (ADR-0421 §9).
pub const MAX_CORE: usize = 13;

/// What a group of the method table is for (ADR-0403 §1).
///
/// A method is placed by the procedure of ADR-0403 §1, which reads the kind of each group the
/// row could belong to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum GroupKind {
    /// Something a caller addresses: the connection, the application, a window, an element.
    Subject,
    /// A development facility that keeps state a call leaves in the app: held input and its
    /// journal, a stream, a clock's rate, what is drawn over a window, a span, a recording.
    Instrument,
    /// A family of rows with one output type, each a judgement of a window. A row that must
    /// drive the app to judge it declares that it acts.
    Examination,
    /// The app as the operating system shows and drives it. Every row is a lane's.
    Lane,
}

/// The groups of the method table, each with its kind: the first word of every method name
/// (ADR-0403 §1). A group joins the table with the record that lands its first row.
pub const GROUPS: &[(&str, GroupKind)] = &[
    ("app", GroupKind::Subject),
    ("audit", GroupKind::Examination),
    ("clock", GroupKind::Instrument),
    ("dialog", GroupKind::Instrument),
    ("element", GroupKind::Subject),
    ("emulation", GroupKind::Instrument),
    ("events", GroupKind::Instrument),
    ("input", GroupKind::Instrument),
    ("inspect", GroupKind::Examination),
    ("layout", GroupKind::Examination),
    ("overlay", GroupKind::Instrument),
    ("perf", GroupKind::Instrument),
    ("recording", GroupKind::Instrument),
    ("references", GroupKind::Subject),
    ("session", GroupKind::Subject),
    ("wait", GroupKind::Examination),
    ("window", GroupKind::Subject),
];

/// The kind of the group `group`, or `None` for a name the table does not hold.
#[must_use]
pub fn group_kind(group: &str) -> Option<GroupKind> {
    GROUPS
        .iter()
        .find(|(name, _)| *name == group)
        .map(|(_, kind)| *kind)
}

mod sealed {
    pub trait Sealed {}
}

/// One operation of the protocol. Each is an uninhabited type named for its method, so a
/// client writes `driver.call::<ElementLocate>(params)` and gets `Matches` back.
///
/// With the `serde` feature every `Params` and `Output` serializes both ways, and with
/// `schemars` each has a JSON schema; generic code states the bound it needs
/// (`where M::Params: serde::Serialize`), or reads the concrete types from
/// [`for_each_method!`](crate::for_each_method).
pub trait Method: sealed::Sealed + 'static {
    /// The wire name, `group.member`; the CLI path is `<group> <member>`, the MCP tool
    /// `group_member`.
    const NAME: &'static str;
    /// Which side answers it.
    const SERVED_BY: ServedBy;
    /// What calling it can change.
    const EFFECT: MethodEffect;
    /// Where MCP lists it.
    const TIER: Tier;
    /// What its calls can leave in a window after their answer (ADR-0421 §3).
    const LEAVES: Leaves;
    /// What the person must have granted a front end before it sends it (ADR-0421 §9).
    const NEEDS: Option<Authority>;
    /// What it takes.
    type Params: fmt::Debug + Clone + 'static;
    /// What it answers.
    type Output: fmt::Debug + Clone + 'static;

    /// What a call with `params` does to the hold [`Self::LEAVES`] names. `held` is the caller's
    /// lease in the window as `session.holds` reads it, `None` for one that holds nothing. It
    /// decides only `input.inject`'s and `input.perform_actions`' change; a client outside a
    /// drive session passes `None`, which is exact for the lease it opens for one call.
    fn change(params: &Self::Params, held: Option<&WindowHolds>) -> Change;

    /// Whether a call with `params` may be sent again when its answer did not arrive
    /// (ADR-0421 §4): it changes nothing of the app and passes or sets. A start that makes a
    /// hold would make a second, and a stop's repeat would find none and lose the report. The
    /// two rows whose change reads `held` change the app, so this never needs it.
    #[must_use]
    fn repeats(params: &Self::Params) -> bool {
        !Self::EFFECT.changes_app()
            && matches!(Self::change(params, None), Change::Passes | Change::Sets)
    }
}

/// A method one window of the app answers: the agent asks the window its parameters address
/// ([`TargetsWindow::window`]), or the app's only window when they name none. Marked
/// `Agent(window)` in the table, and only there.
///
/// Its parameters and output cross from the agent's threads to the window's owner and back.
pub trait WindowMethod: Method<Params: TargetsWindow + Send, Output: Send> {}

/// Parameters that address one window of the app.
pub trait TargetsWindow {
    /// The window they name; `None` for a locator that names none, which searches the app's
    /// only window.
    fn window(&self) -> Option<WindowId>;

    /// Name `window` where they name none: a locator's window, or a key press's window when it
    /// has no target. Parameters that name a window keep it, so afterwards [`Self::window`] is
    /// `Some`, `window` or the one they already named.
    fn address(&mut self, window: WindowId);

    /// How long the window may hold the request before it answers, past the time it takes to
    /// serve: a wait's timeout, an injection's ticks and span ([`ActionSequence::plays_within`]),
    /// a gesture's act timeout. A server bounding the reply adds it.
    ///
    /// [`ActionSequence::plays_within`]: crate::input::ActionSequence::plays_within
    fn holds_for(&self) -> Duration {
        Duration::ZERO
    }
}

macro_rules! addressed_by_window_field {
    ($($params:ty),+ $(,)?) => {$(
        impl TargetsWindow for $params {
            fn window(&self) -> Option<WindowId> {
                Some(self.window)
            }

            fn address(&mut self, _: WindowId) {}
        }
    )+};
}

addressed_by_window_field!(
    crate::audit::AuditParams,
    crate::overlay::BuildStatusParams,
    crate::overlay::DebugOverlaysParams,
    crate::window::ScreenshotParams,
    crate::log::LogParams,
    crate::input::JournalParams,
    crate::inspect::InspectParams,
    crate::clock::ClockParams,
    crate::dialog::AnswererParams,
    crate::dialog::DialogAnswerParams,
    crate::dialog::DialogAnswerPathParams,
    crate::emulation::EmulationParams,
    crate::perf::PerfStartParams,
    crate::timeline::TimelineParams,
    crate::events::AnnouncementsParams,
    crate::session::WindowParams,
    crate::tree::ReadParams,
    crate::wait::FramesParams,
    crate::wait::SettledParams,
    crate::record::RecordStopParams,
);

/// A subscription's filters name the window whose events it selects (ADR-0421 §1): the window
/// of the first filter that names one. A filter that names none is resolved, as the
/// subscription is made, to the window the request is routed to.
impl TargetsWindow for crate::events::SubscribeParams {
    fn window(&self) -> Option<WindowId> {
        self.events.iter().find_map(|filter| filter.window)
    }

    fn address(&mut self, window: WindowId) {
        for filter in &mut self.events {
            filter.window.get_or_insert(window);
        }
    }
}

impl TargetsWindow for crate::events::Subscription {
    fn window(&self) -> Option<WindowId> {
        self.window
    }

    fn address(&mut self, window: WindowId) {
        self.window.get_or_insert(window);
    }
}

impl TargetsWindow for crate::record::RecordParams {
    fn window(&self) -> Option<WindowId> {
        self.window
    }

    fn address(&mut self, window: WindowId) {
        self.window.get_or_insert(window);
    }
}

impl TargetsWindow for crate::input::InputParams {
    fn window(&self) -> Option<WindowId> {
        Some(self.window)
    }

    fn address(&mut self, _: WindowId) {}

    /// The input plays its ticks, one frame each at least, and its span before the answer.
    fn holds_for(&self) -> Duration {
        self.actions.plays_within()
    }
}

impl TargetsWindow for crate::act::ActionabilityParams {
    fn window(&self) -> Option<WindowId> {
        Some(self.element.window)
    }

    fn address(&mut self, _: WindowId) {}
}

impl TargetsWindow for crate::layout::ExplainParams {
    fn window(&self) -> Option<WindowId> {
        Some(self.element.window)
    }

    fn address(&mut self, _: WindowId) {}
}

impl TargetsWindow for crate::locator::LocatorParams {
    fn window(&self) -> Option<WindowId> {
        Some(self.element.window)
    }

    fn address(&mut self, _: WindowId) {}
}

impl TargetsWindow for crate::act::ActParams {
    fn window(&self) -> Option<WindowId> {
        target_window(&self.target)
    }

    fn address(&mut self, window: WindowId) {
        address_target(&mut self.target, window);
    }

    /// The act holds out for its element until its timeout.
    fn holds_for(&self) -> Duration {
        Duration::from_millis(self.effective_timeout_ms())
    }
}

/// The window a gesture's target names: an element's or a point's, or the window a locator names.
fn target_window(target: &Target) -> Option<WindowId> {
    match target {
        Target::Element(element) => Some(element.window),
        Target::Locator(locator) => locator.window,
        Target::Point { window, .. } => Some(*window),
    }
}

/// Name `window` on a target's locator that names none; an element and a point name theirs.
fn address_target(target: &mut Target, window: WindowId) {
    if let Target::Locator(locator) = target {
        locator.window.get_or_insert(window);
    }
}

/// How long a window may hold a gesture: its act timeout, which it may hold out for actionability
/// (ADR-0400 §2), then the time its sequences take to play once the target is found.
fn act_holds_for(options: &crate::input::GestureOptions, gesture: &impl PlayBound) -> Duration {
    Duration::from_millis(options.effective_timeout_ms()).saturating_add(gesture.plays_within())
}

macro_rules! addressed_by_gesture_target {
    ($($params:ty),+ $(,)?) => {$(
        impl TargetsWindow for $params {
            fn window(&self) -> Option<WindowId> {
                target_window(&self.target)
            }

            fn address(&mut self, window: WindowId) {
                address_target(&mut self.target, window);
            }

            /// The act holds out for actionability until its timeout, then plays.
            fn holds_for(&self) -> Duration {
                act_holds_for(&self.options, self)
            }
        }
    )+};
}

addressed_by_gesture_target!(
    crate::input::DragParams,
    crate::input::LongPressParams,
    crate::input::PinchParams,
    crate::input::ScrollIntoViewParams,
    crate::input::ScrollUntilVisibleParams,
    crate::input::SwipeParams,
    crate::input::TapParams,
    crate::input::TypeTextParams,
);

impl TargetsWindow for crate::input::PressKeysParams {
    /// The target's window, or the window named when there is no target.
    fn window(&self) -> Option<WindowId> {
        self.target.as_ref().map_or(self.window, target_window)
    }

    fn address(&mut self, window: WindowId) {
        match &mut self.target {
            Some(target) => address_target(target, window),
            None => {
                self.window.get_or_insert(window);
            }
        }
    }

    fn holds_for(&self) -> Duration {
        act_holds_for(&self.options, self)
    }
}

impl TargetsWindow for crate::locator::LocateParams {
    fn window(&self) -> Option<WindowId> {
        self.locator.window
    }

    fn address(&mut self, window: WindowId) {
        self.locator.window.get_or_insert(window);
    }
}

impl TargetsWindow for crate::wait::WaitParams {
    fn window(&self) -> Option<WindowId> {
        Some(self.window)
    }

    fn address(&mut self, _: WindowId) {}

    fn holds_for(&self) -> Duration {
        Duration::from_millis(self.effective_timeout_ms())
    }
}

/// A method as data: one row of [`METHODS`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct MethodRow {
    /// The wire name, `group.member`.
    pub name: &'static str,
    /// Which side answers it.
    pub served_by: ServedBy,
    /// What calling it can change.
    pub effect: MethodEffect,
    /// Where MCP lists it.
    pub tier: Tier,
    /// What its calls can leave in a window after their answer.
    pub leaves: Leaves,
    /// What the person must have granted a front end before it sends it.
    pub needs: Option<Authority>,
}

impl MethodRow {
    /// `M`'s row.
    #[must_use]
    pub const fn of<M: Method>() -> Self {
        Self {
            name: M::NAME,
            served_by: M::SERVED_BY,
            effect: M::EFFECT,
            tier: M::TIER,
            leaves: M::LEAVES,
            needs: M::NEEDS,
        }
    }

    /// The group, the part of the name before the dot.
    #[must_use]
    pub fn group(&self) -> &'static str {
        self.name
            .split_once('.')
            .map_or(self.name, |(group, _)| group)
    }

    /// The member, the part of the name after the dot.
    #[must_use]
    pub fn member(&self) -> &'static str {
        self.name.split_once('.').map_or("", |(_, member)| member)
    }

    /// The MCP tool name: the wire name with `_` for the dot.
    #[must_use]
    pub fn tool_name(&self) -> String {
        self.name.replace('.', "_")
    }
}

/// The method named `name` on the wire.
#[must_use]
pub fn find(name: &str) -> Option<&'static MethodRow> {
    METHODS.iter().find(|method| method.name == name)
}

/// Hands the method table to a macro, with each method's concrete types.
///
/// `for_each_method!(rows)` expands to `rows! { … }` with one entry per method, sorted by wire
/// name:
///
/// ```text
/// $(#[doc = "…"])* Type = "group.member", ServedBy $((window))?, MethodEffect,
///     leaves nothing | plays hold | touches hold | makes hold $(needs authority)?, Tier,
///     Params => Output;
/// ```
///
/// `Type` names [`flui_protocol::method::Type`](crate::method); `ServedBy`, `MethodEffect` and
/// `Tier` are variants of [`ServedBy`], [`MethodEffect`] and [`Tier`]; the words after the
/// effect are the row's [`Leaves`], `hold` a [`Hold`]'s name, and `authority` an [`Authority`]'s
/// name where the row needs one. A consumer that reads none of them matches them as
/// `$($leaves:ident)+`. `Agent(window)` marks a [`WindowMethod`]. `Params` and `Output` are full
/// paths, so a dispatcher can deserialize them and a schema writer can describe them without a
/// generic bound naming serde or schemars in this crate's signatures (ADR-0089 §2).
#[macro_export]
macro_rules! for_each_method {
    ($callback:ident) => {
        $crate::__method_table! { [$callback] }
    };
}

/// Hands the window methods ([`WindowMethod`]) to a macro, as
/// [`for_each_method!`](crate::for_each_method) hands every method: `for_each_window_method!(rows)`
/// expands to `rows! { … }` with one entry per window method, sorted by wire name:
///
/// ```text
/// Type = "group.member", MethodEffect, $($leaves)+, Tier, Params => Output;
/// ```
///
/// The words after the effect are the row's, as `for_each_method!` hands them.
///
/// A host that answers window methods generates its dispatch from it, so a window method the
/// table gains is one the host's build refuses to compile without.
#[macro_export]
macro_rules! for_each_window_method {
    ($callback:ident) => {
        $crate::__method_table! { [$crate::__window_rows] @rows $callback [] }
    };
}

/// Keeps the window methods of the table, one row at a time, and hands them on.
#[doc(hidden)]
#[macro_export]
macro_rules! __window_rows {
    (@rows $callback:ident [$($kept:tt)*]) => {
        $callback! { $($kept)* }
    };
    (
        @rows $callback:ident [$($kept:tt)*]
        $(#[$meta:meta])*
        $ty:ident = $name:literal, Agent(window), $effect:ident, $($leaves:ident)+, $tier:ident,
            $params:ty => $output:ty;
        $($rest:tt)*
    ) => {
        $crate::__window_rows! {
            @rows $callback [$($kept)* $ty = $name, $effect, $($leaves)+, $tier, $params => $output;]
            $($rest)*
        }
    };
    (
        @rows $callback:ident [$($kept:tt)*]
        $(#[$meta:meta])*
        $ty:ident = $name:literal, $served:ident, $effect:ident, $($leaves:ident)+, $tier:ident,
            $params:ty => $output:ty;
        $($rest:tt)*
    ) => {
        $crate::__window_rows! { @rows $callback [$($kept)*] $($rest)* }
    };
}

/// The table itself, handed to `$callback` after `$prefix`.
#[doc(hidden)]
#[macro_export]
macro_rules! __method_table {
    ([$($callback:tt)+] $($prefix:tt)*) => {
        $($callback)+! {
            $($prefix)*
            /// What is running: the application's name and identifier, and the build of it.
            AppBuild = "app.build", Agent, ReadOnly, leaves nothing, Control,
                $crate::session::Empty => $crate::session::AppDescription;
            /// Say what is wrong with the application and where it is slow, in one report with a score: build
            /// it as its sources are now, start it afresh and use it as somebody would who tries everything.
            /// Answers with the failures, the steps to each and a Rust test that takes them; the steps whose
            /// frames ran late and the views that cost most; the views that could be skipped; the defects of
            /// the screens; the ways there and back that leave memory behind; and what is new since an earlier
            /// check of this run asked for alike. The app that runs is left alone, but what the application writes to files
            /// or sends is written and sent.
            AppCheck = "app.check", Supervisor, Destructive, leaves nothing, Control,
                $crate::check::CheckParams => $crate::check::CheckReport;
            /// What the application that runs was configured with.
            AppConfig = "app.config", Agent, ReadOnly, leaves nothing, Control,
                $crate::session::Empty => $crate::app::AppConfigReading;
            /// Look for what goes wrong in the application where nobody tried: build it as its sources
            /// are now, start it afresh as often as that takes and use it as somebody would who tries
            /// everything, until a failure is found or the time is over. Answers with the failure, the
            /// fewest steps to it and a Rust test that takes them, and with the defects of the screens it came by,
            /// each with its element and the way to it. The app that runs is left alone, but
            /// what the application writes to files or sends is written and sent.
            AppExplore = "app.explore", Supervisor, Destructive, leaves nothing, Control,
                $crate::explore::ExploreParams => $crate::explore::ExploreReport;
            /// Start an app with the agent attached.
            AppLaunch = "app.launch", Driver, Acts, leaves nothing needs launch, Control,
                $crate::session::LaunchParams => $crate::session::AttachReply;
            /// How much memory the application holds now: the bytes its code asked for and did
            /// not give back, or why nobody counts them. Read twice around something that should leave
            /// nothing behind, it shows what was left.
            AppMemory = "app.memory", Agent, ReadOnly, leaves nothing, Control,
                $crate::session::Empty => $crate::app::AppMemoryReading;
            /// The application's current or last process, as the run that started it sees it:
            /// whether it runs, how it ended and the tail of its standard error.
            AppProcess = "app.process", Supervisor, ReadOnly, leaves nothing, Control,
                $crate::session::Empty => $crate::process::ProcessState;
            /// Rebuild the application and apply the build at a tier, at least the one asked
            /// for; answered once the build is applied (a new process is applied once it is
            /// started) or failed.
            AppReload = "app.reload", Supervisor, Destructive, leaves nothing, Control,
                $crate::reload::ReloadParams => $crate::reload::ReloadReport;
            /// The application's code that ran, entry by entry after one an earlier answer named:
            /// the handlers the widgets called, the keys taken, the signals written, the views
            /// built again and the marks.
            AppTrail = "app.trail", Agent, ReadOnly, leaves nothing, Control,
                $crate::trail::TrailParams => $crate::trail::Trail;
            /// What is wrong with the screen a window shows: content with no room, cut text, controls
            /// nobody can reach, name or read. Says what was not checked.
            AuditScreen = "audit.screen", Agent(window), ReadOnly, leaves nothing, Core,
                $crate::audit::AuditParams => $crate::audit::AuditReport;
            /// What of a window's layout breaks as its text grows: the window is laid out at each scale, and
            /// each defect is told once with the smallest scale that shows it, or with none where a smaller one
            /// was not judged whole. It looks at what is mounted now,
            /// at the offsets the lists stand at. A pass says that nothing broke at those scales, not that every
            /// text grew: one that sizes itself keeps its size. The window's own scale is given back.
            AuditTextScale = "audit.text_scale", Driver, Acts, plays emulation, Audit,
                $crate::audit::TextScaleParams => $crate::audit::AuditReport;
            /// Change, step or read a window's animation clock (ADR-0176).
            ClockSet = "clock.set", Agent(window), Acts, touches clock, Control,
                $crate::clock::ClockParams => $crate::clock::ClockState;
            /// Answer a window's open dialog: a button, files by their contents, a name to save under, or
            /// `cancelled`.
            DialogAnswer = "dialog.answer", Agent(window), Acts, leaves nothing, Control,
                $crate::dialog::DialogAnswerParams => $crate::dialog::DialogAnswered;
            /// Answer a window's open file dialog with paths on the application's machine.
            DialogAnswerPath = "dialog.answer_path", Agent(window), Acts, leaves nothing needs files, Control,
                $crate::dialog::DialogAnswerPathParams => $crate::dialog::DialogAnswered;
            /// Choose who is asked a window's dialogs from now on: the system, or this client.
            DialogSetAnswerer = "dialog.set_answerer", Agent(window), Acts, touches dialog, Control,
                $crate::dialog::AnswererParams => $crate::session::Empty;
            /// Attached, visible, stable, enabled and receives, from one frame.
            ElementActionability = "element.actionability", Agent(window), ReadOnly, leaves nothing, Input,
                $crate::act::ActionabilityParams => $crate::act::Actionability;
            /// Two taps, close enough to count as one double tap.
            ElementDoubleTap = "element.double_tap", Agent(window), Acts, plays input, Input,
                $crate::input::TapParams => $crate::act::ActOutcome;
            /// Press on one target, move to another, release.
            ElementDragTo = "element.drag_to", Agent(window), Acts, plays input, Input,
                $crate::input::DragParams => $crate::act::ActOutcome;
            /// A stroke that ends above the fling velocity.
            ElementFling = "element.fling", Agent(window), Acts, plays input, Input,
                $crate::input::SwipeParams => $crate::act::ActOutcome;
            /// The elements a locator matches now.
            ElementLocate = "element.locate", Agent(window), ReadOnly, leaves nothing, Core,
                $crate::locator::LocateParams => $crate::locator::Matches;
            /// A locator that finds the element again in another run, where its handle names
            /// nothing: its identifier, its role and name, or what stands around it.
            ElementLocator = "element.locator", Agent(window), ReadOnly, leaves nothing, Record,
                $crate::locator::LocatorParams => $crate::locator::DerivedLocator;
            /// Press and hold.
            ElementLongPress = "element.long_press", Agent(window), Acts, plays input, Input,
                $crate::input::LongPressParams => $crate::act::ActOutcome;
            /// Perform one semantics action on one element: one of those its node lists.
            ElementPerformAction = "element.perform_action", Agent(window), Acts, leaves nothing, Core,
                $crate::act::ActParams => $crate::act::ActOutcome;
            /// Two contacts spreading or closing.
            ElementPinch = "element.pinch", Agent(window), Acts, plays input, Input,
                $crate::input::PinchParams => $crate::act::ActOutcome;
            /// Press key chords, one after another.
            ElementPressKeys = "element.press_keys", Agent(window), Acts, plays input, Core,
                $crate::input::PressKeysParams => $crate::act::ActOutcome;
            /// Scroll until the element is visible.
            ElementScrollIntoView = "element.scroll_into_view", Agent(window), Acts, leaves nothing, Core,
                $crate::input::ScrollIntoViewParams => $crate::act::ActOutcome;
            /// Scroll a scrollable a viewport at a time until a locator resolves inside it.
            ElementScrollUntilVisible = "element.scroll_until_visible", Agent(window), Acts, plays input, Input,
                $crate::input::ScrollUntilVisibleParams => $crate::act::ActOutcome;
            /// A stroke that ends below the fling velocity.
            ElementSwipe = "element.swipe", Agent(window), Acts, plays input, Input,
                $crate::input::SwipeParams => $crate::act::ActOutcome;
            /// Tap an element or a point once the target can be acted on, and read what changed.
            ElementTap = "element.tap", Agent(window), Acts, plays input, Core,
                $crate::input::TapParams => $crate::act::ActOutcome;
            /// Focus the element and commit text into it.
            ElementTypeText = "element.type_text", Agent(window), Acts, plays input, Core,
                $crate::input::TypeTextParams => $crate::act::ActOutcome;
            /// Show a window as it is for a user with other preferences: larger text, a dark appearance, less
            /// motion, high contrast. The set takes the place of the one before, a preference left out is the
            /// system's, and the empty set ends it. It lasts as long as this session. Answers with what the
            /// window reads now.
            EmulationSetPreferences = "emulation.set_preferences", Agent(window), Acts, touches emulation, Control,
                $crate::emulation::EmulationParams => $crate::window::Environment;
            /// Stream events.
            EventsSubscribe = "events.subscribe", Agent(window), ReadOnly, makes subscription, Record,
                $crate::events::SubscribeParams => $crate::events::Subscription;
            /// Stop a stream.
            EventsUnsubscribe = "events.unsubscribe", Agent(window), ReadOnly, touches subscription, Record,
                $crate::events::Subscription => $crate::session::Empty;
            /// Synthetic input into the window's own input path.
            InputInject = "input.inject", Agent(window), Acts, makes input, Input,
                $crate::input::InputParams => $crate::act::ActOutcome;
            /// The input delivered since a sequence number.
            InputJournal = "input.journal", Agent(window), ReadOnly, leaves nothing, Input,
                $crate::input::JournalParams => $crate::input::Journal;
            /// Input by the path the policy chooses.
            InputPerformActions = "input.perform_actions", Driver, Acts, makes input, Input,
                $crate::input::InputParams => $crate::act::ActOutcome;
            /// Release every contact and key the agent holds.
            InputReleaseActions = "input.release_actions", Agent(window), Acts, touches input, Input,
                $crate::session::WindowParams => $crate::input::ReleasedInput;
            /// The layer tree.
            InspectLayerTree = "inspect.layer_tree", Agent(window), ReadOnly, leaves nothing, Inspect,
                $crate::inspect::InspectParams => $crate::inspect::InspectReading;
            /// The render tree.
            InspectRenderTree = "inspect.render_tree", Agent(window), ReadOnly, leaves nothing, Inspect,
                $crate::inspect::InspectParams => $crate::inspect::InspectReading;
            /// The widget (element) tree.
            InspectWidgetTree = "inspect.widget_tree", Agent(window), ReadOnly, leaves nothing, Inspect,
                $crate::inspect::InspectParams => $crate::inspect::InspectReading;
            /// Where an element stands and by whose doing: how far its label is off the centre of the
            /// box drawn around it, the gaps between it and its neighbours, and which padding, alignment
            /// or spacing of which source line made each. Measured in the frame, so nothing is read off
            /// a picture. With `to`, how it stands to another element.
            LayoutExplain = "layout.explain", Agent(window), ReadOnly, leaves nothing, Layout,
                $crate::layout::ExplainParams => $crate::layout::LayoutReading;
            /// Choose which overlays a window's frames carry: the damage, what was recorded and
            /// the layers' bounds.
            OverlaySetDebugOverlays = "overlay.set_debug_overlays", Agent(window), Annotates, leaves nothing, Control,
                $crate::overlay::DebugOverlaysParams => $crate::session::Empty;
            /// Show a window where the application's next build is: building, failed with its
            /// diagnostics, or done.
            OverlayShowBuildStatus = "overlay.show_build_status", Agent(window), Annotates, touches overlay, Control,
                $crate::overlay::BuildStatusParams => $crate::session::Empty;
            /// Judge runs against a target's budget.
            PerfExpect = "perf.expect", Driver, ReadOnly, leaves nothing, Perf,
                $crate::perf::PerfExpectParams => $crate::perf::PerfVerdict;
            /// Where the time of a window's frames went since `perf.start` with `timeline: true`: how many ran
            /// past their budget, the views and render objects that took the most time over all of them, and
            /// the slowest frames with what each was spent on. Asked again it answers for all of them again;
            /// `frame` tells more of one.
            PerfExplain = "perf.explain", Driver, ReadOnly, touches span, Perf,
                $crate::perf::PerfExplainParams => $crate::perf::PerfExplanation;
            /// Read a journal of the time line the lease's span asked for.
            PerfRead = "perf.read", Agent(window), ReadOnly, touches span, Perf,
                $crate::timeline::TimelineParams => $crate::timeline::Timeline;
            /// Begin keeping frame samples, and with `timeline: true` the work inside each frame, which
            /// `perf.explain` tells.
            PerfStart = "perf.start", Agent(window), ReadOnly, makes span, Perf,
                $crate::perf::PerfStartParams => $crate::session::Empty;
            /// End the span and report it.
            PerfStop = "perf.stop", Agent(window), ReadOnly, touches span, Perf,
                $crate::session::WindowParams => $crate::perf::PerfReport;
            /// Record what a window's UI runtime applies, sent row by row as `recording.row`
            /// events.
            RecordingStart = "recording.start", Agent(window), ReadOnly, makes recording, Record,
                $crate::record::RecordParams => $crate::record::Recording;
            /// End a recording, once its `end` row was sent.
            RecordingStop = "recording.stop", Agent(window), ReadOnly, touches recording, Record,
                $crate::record::RecordStopParams => $crate::record::RecordSummary;
            /// Take changes of the project's references, each as it was drawn when the test ran:
            /// its bytes become the file. One whose file changed since, or that another run replaced, is
            /// refused and its file left as it was; each change is answered for itself. Take only what was
            /// asked for and looked at (`references.show`). Never under CI.
            ReferencesAccept = "references.accept", Driver, Destructive, leaves nothing needs references, Pixels,
                $crate::references::ReferencesParams => $crate::references::ReferencesOutcome;
            /// What the project's tests would change in its references, the files they hold a result to: each
            /// with its numbers and the test that left it. Needs no running app. A person takes or refuses them
            /// with `flui test --review`, and a model only with tools that were allowed for it.
            ReferencesList = "references.list", Driver, ReadOnly, leaves nothing, Pixels,
                $crate::references::ListReferencesParams => $crate::references::ReferenceChanges;
            /// Refuse changes of the project's references: the files stay as they are, and the changes wait
            /// no more. Each is answered for itself. Never under CI.
            ReferencesRefuse = "references.refuse", Driver, Destructive, leaves nothing needs references, Pixels,
                $crate::references::ReferencesParams => $crate::references::ReferencesOutcome;
            /// One change of a reference: of a picture the part that differs, before, after and
            /// marked, in one image; of a text the lines that differ.
            ReferencesShow = "references.show", Driver, ReadOnly, leaves nothing, Pixels,
                $crate::references::ShowReferenceParams => $crate::references::ReferenceReading;
            /// Connect to an app already running with the agent.
            SessionAttach = "session.attach", Driver, Acts, leaves nothing needs attach, Control,
                $crate::session::AttachParams => $crate::session::AttachReply;
            /// What the target can do.
            SessionCapabilities = "session.capabilities", Driver, ReadOnly, leaves nothing, Control,
                $crate::session::Empty => $crate::session::Capabilities;
            /// End the session. An app the session launched ends with it; one that was running already goes on.
            SessionClose = "session.close", Driver, Destructive, leaves nothing, Core,
                $crate::session::CloseParams => $crate::session::CloseReply;
            /// What the connection's leases hold, window by window, and its subscriptions to
            /// the app's events (ADR-0421 §6).
            SessionHolds = "session.holds", Agent, ReadOnly, leaves nothing, Control,
                $crate::session::Empty => $crate::session::Holds;
            /// Hold out until a window presents more frames.
            WaitFrames = "wait.frames", Agent(window), ReadOnly, leaves nothing, Control,
                $crate::wait::FramesParams => $crate::wait::WaitOutcome;
            /// Hold out until a window settles.
            WaitSettled = "wait.settled", Agent(window), ReadOnly, leaves nothing, Control,
                $crate::wait::SettledParams => $crate::wait::WaitOutcome;
            /// Hold out until a condition holds: an element appears, goes or shows a state, an event
            /// is emitted, the window settles.
            WaitUntil = "wait.until", Agent(window), ReadOnly, leaves nothing, Core,
                $crate::wait::WaitParams => $crate::wait::WaitOutcome;
            /// The announcements spoken since a sequence number.
            WindowAnnouncements = "window.announcements", Agent(window), ReadOnly, leaves nothing, Record,
                $crate::events::AnnouncementsParams => $crate::events::AnnouncementJournal;
            /// The dialog a window has open: what it asks, and whether the system shows it.
            WindowDialog = "window.dialog", Agent(window), ReadOnly, leaves nothing, Control,
                $crate::session::WindowParams => $crate::dialog::DialogReading;
            /// What the runtime installs above a window's root: the preferences the host observed,
            /// what the application made of them, and the platform whose conventions its widgets follow.
            WindowEnvironment = "window.environment", Agent(window), ReadOnly, leaves nothing, Control,
                $crate::session::WindowParams => $crate::window::Environment;
            /// What moved in a window since the last reload, or since the layout `from`: each change of a
            /// distance or a size once, with the elements it moved. Keeps the layout of now under a name.
            WindowLayoutShifts = "window.layout_shifts", Driver, ReadOnly, leaves nothing, Layout,
                $crate::layout::LayoutShiftsParams => $crate::layout::LayoutShiftsReading;
            /// The app's windows.
            WindowList = "window.list", Agent, ReadOnly, leaves nothing, Core,
                $crate::session::Empty => $crate::window::Windows;
            /// The entries of the window's log since a sequence number: the failures it contained.
            WindowLog = "window.log", Agent(window), ReadOnly, leaves nothing, Core,
                $crate::log::LogParams => $crate::log::LogJournal;
            /// A window's size, scale, position and focus.
            WindowPlacement = "window.placement", Agent(window), ReadOnly, leaves nothing, Control,
                $crate::session::WindowParams => $crate::session::Placement;
            /// The committed layer tree rendered again offscreen.
            WindowRenderedScreenshot = "window.rendered_screenshot", Agent(window), ReadOnly, leaves nothing, Pixels,
                $crate::window::ScreenshotParams => $crate::window::Screenshot;
            /// The pixels the window last put on screen.
            WindowScreenshot = "window.screenshot", Agent(window), ReadOnly, leaves nothing, Core,
                $crate::window::ScreenshotParams => $crate::window::Screenshot;
            /// A window's semantics tree, or the part of it under one element.
            WindowSnapshot = "window.snapshot", Agent(window), ReadOnly, leaves nothing, Core,
                $crate::tree::ReadParams => $crate::tree::Tree;
        }
    };
}

/// A row's scope: `Agent(window)` declares a [`WindowMethod`]; any other marker, or one on a
/// method the agent does not serve, does not compile.
macro_rules! scoped {
    ($ty:ident, $served:ident) => {};
    ($ty:ident, Agent, window) => {
        impl WindowMethod for $ty {}
    };
}

/// A row's words for what it leaves: its [`Leaves`].
macro_rules! leaves {
    (leaves nothing) => {
        Leaves::Nothing
    };
    (plays $hold:ident) => {
        Leaves::Plays(hold!($hold))
    };
    (touches $hold:ident) => {
        Leaves::Touches(hold!($hold))
    };
    (makes $hold:ident) => {
        Leaves::Makes(hold!($hold))
    };
}

/// A row's word for a kind of hold: the [`Hold`] of that name.
macro_rules! hold {
    (input) => {
        Hold::Input
    };
    (clock) => {
        Hold::Clock
    };
    (span) => {
        Hold::Span
    };
    (recording) => {
        Hold::Recording
    };
    (subscription) => {
        Hold::Subscription
    };
    (overlay) => {
        Hold::Overlay
    };
    (emulation) => {
        Hold::Emulation
    };
    (dialog) => {
        Hold::Dialog
    };
}

/// A row's `needs` word: the [`Authority`] of that name, `None` for a row that needs none.
macro_rules! needs {
    () => {
        None
    };
    (os) => {
        Some(Authority::Os)
    };
    (launch) => {
        Some(Authority::Launch)
    };
    (attach) => {
        Some(Authority::Attach)
    };
    (files) => {
        Some(Authority::Files)
    };
    (references) => {
        Some(Authority::References)
    };
}

/// A row's [`Method::change`], from its words: a row that leaves nothing or plays passes, one
/// that touches says it through [`Touching`], and only one that makes through [`Making`].
macro_rules! change {
    (leaves nothing) => {
        fn change(_: &Self::Params, _: Option<&WindowHolds>) -> Change {
            Change::Passes
        }
    };
    (plays $hold:ident) => {
        fn change(_: &Self::Params, _: Option<&WindowHolds>) -> Change {
            Change::Passes
        }
    };
    (touches $hold:ident) => {
        fn change(params: &Self::Params, _: Option<&WindowHolds>) -> Change {
            Change::from(<Self as Touching>::touch(params))
        }
    };
    (makes $hold:ident) => {
        fn change(params: &Self::Params, held: Option<&WindowHolds>) -> Change {
            <Self as Making>::made(params, held)
        }
    };
}

macro_rules! declare_methods {
    (
        $(
            $(#[$meta:meta])*
            $ty:ident = $name:literal, $served:ident $(($scope:ident))?, $effect:ident,
                $verb:ident $kind:ident $(needs $needs:ident)?, $tier:ident,
                $params:ty => $output:ty;
        )+
    ) => {
        $(
            $(#[$meta])*
            #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
            #[expect(clippy::exhaustive_enums, reason = "a method marker has no values")]
            pub enum $ty {}

            impl sealed::Sealed for $ty {}

            impl Method for $ty {
                const NAME: &'static str = $name;
                const SERVED_BY: ServedBy = ServedBy::$served;
                const EFFECT: MethodEffect = MethodEffect::$effect;
                const TIER: Tier = Tier::$tier;
                const LEAVES: Leaves = leaves!($verb $kind);
                const NEEDS: Option<Authority> = needs!($($needs)?);
                type Params = $params;
                type Output = $output;

                change!($verb $kind);
            }

            // An observer holds no input, no clock rate, no dialogs and no preferences (ADR-0421 §1): a row that plays,
            // touches or makes one changes the app, which only a driver may.
            const _: () = assert!(
                !matches!(<$ty as Method>::LEAVES.hold(), Some(Hold::Input | Hold::Clock | Hold::Dialog | Hold::Emulation))
                    || <$ty as Method>::EFFECT.changes_app(),
                concat!($name, " holds input, the clock, the dialogs or the preferences and must change the app"),
            );
            // A lane reaches the operating system's input queue, which the person grants as `os`
            // (ADR-0421 §9).
            const _: () = assert!(
                !matches!(<$ty as Method>::SERVED_BY, ServedBy::Lane)
                    || matches!(<$ty as Method>::NEEDS, Some(Authority::Os)),
                concat!($name, " is served by a lane and must need os"),
            );

            scoped!($ty, $served $(, $scope)?);
        )+

        /// Every method, sorted by wire name: the order MCP lists tools in.
        ///
        /// Generated from the same list as the method types, so a method cannot be declared
        /// without a row.
        pub const METHODS: &[MethodRow] = &[$(MethodRow::of::<$ty>()),+];
    };
}

for_each_method!(declare_methods);
