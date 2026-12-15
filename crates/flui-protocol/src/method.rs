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
//! The rest of the design's table joins as its tasks land: the OS lanes (`os.*`,
//! `device.*`), pixel baselines, recording and traces, layout facts, the other
//! audits, review and reports, devices and exploration.

use std::fmt;
use std::time::Duration;

use crate::input::gestures::PlayBound;
use crate::locator::Target;
use crate::tree::WindowId;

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
        /// The app's state, as a user's input would. Never resent on timeout.
        Acts => "acts",
        /// Something that cannot be taken back, such as ending the app.
        Destructive => "destructive",
    }
}

impl MethodEffect {
    /// Whether a call can change the app's own state: an observer may not make it, and one that
    /// timed out may have run, so it is never resent (ADR-0395). A read and an annotation leave
    /// the app as it was, and a resend shows what the first call showed.
    #[must_use]
    pub const fn changes_app(self) -> bool {
        matches!(self, Self::Acts | Self::Destructive)
    }
}

vocabulary! {
    /// Where MCP lists a method: the core set by default, or a capability group the client
    /// enables with `--caps` (ADR-0238 §9). Every method stays callable; the tier only decides what
    /// a model is shown.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    #[cfg_attr(
        feature = "serde",
        derive(serde::Serialize, serde::Deserialize),
        serde(rename_all = "snake_case")
    )]
    #[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
    pub enum Tier {
        /// Listed by default: at most [`MAX_CORE`] methods, enough to launch, read, locate,
        /// act, type, wait, capture and audit a screen.
        Core => "core",
        /// Control beyond the core: attach, capabilities, placement, the reload, the build status,
        /// frame and settle waits and the animation clock.
        Control => "control",
        /// Raw input, the other gestures, actionability and the journal.
        Input => "input",
        /// The widget, render and layer trees.
        Inspect => "inspect",
        /// Captures beyond the presented frame, and baselines.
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
    }
}

/// The most methods [`Tier::Core`] may hold: the set MCP lists by default (ADR-0238 §9).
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
    ("element", GroupKind::Subject),
    ("events", GroupKind::Instrument),
    ("input", GroupKind::Instrument),
    ("inspect", GroupKind::Examination),
    ("overlay", GroupKind::Instrument),
    ("perf", GroupKind::Instrument),
    ("recording", GroupKind::Instrument),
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
    /// What it takes.
    type Params: fmt::Debug + Clone + 'static;
    /// What it answers.
    type Output: fmt::Debug + Clone + 'static;
}

/// A method one window of the app answers: the agent asks the window its parameters address
/// ([`Addressed::window`]), or the app's only window when they name none. Marked
/// `Agent(window)` in the table, and only there.
///
/// Its parameters and output cross from the agent's threads to the window's owner and back.
pub trait WindowMethod: Method<Params: Addressed + Send, Output: Send> {}

/// Parameters that address one window of the app.
pub trait Addressed {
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
        impl Addressed for $params {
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
    crate::window::ScreenshotParams,
    crate::log::LogParams,
    crate::input::JournalParams,
    crate::inspect::InspectParams,
    crate::clock::ClockParams,
    crate::perf::PerfStartParams,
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
impl Addressed for crate::events::SubscribeParams {
    fn window(&self) -> Option<WindowId> {
        self.events.iter().find_map(|filter| filter.window)
    }

    fn address(&mut self, window: WindowId) {
        for filter in &mut self.events {
            filter.window.get_or_insert(window);
        }
    }
}

impl Addressed for crate::events::Subscription {
    fn window(&self) -> Option<WindowId> {
        self.window
    }

    fn address(&mut self, window: WindowId) {
        self.window.get_or_insert(window);
    }
}

impl Addressed for crate::record::RecordParams {
    fn window(&self) -> Option<WindowId> {
        self.window
    }

    fn address(&mut self, window: WindowId) {
        self.window.get_or_insert(window);
    }
}

impl Addressed for crate::input::InputParams {
    fn window(&self) -> Option<WindowId> {
        Some(self.window)
    }

    fn address(&mut self, _: WindowId) {}

    /// The input plays its ticks, one frame each at least, and its span before the answer.
    fn holds_for(&self) -> Duration {
        self.actions.plays_within()
    }
}

impl Addressed for crate::act::ActionabilityParams {
    fn window(&self) -> Option<WindowId> {
        Some(self.element.window)
    }

    fn address(&mut self, _: WindowId) {}
}

impl Addressed for crate::act::ActParams {
    fn window(&self) -> Option<WindowId> {
        target_window(&self.target)
    }

    fn address(&mut self, window: WindowId) {
        address_target(&mut self.target, window);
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
        impl Addressed for $params {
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

impl Addressed for crate::input::PressKeysParams {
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

impl Addressed for crate::locator::LocateParams {
    fn window(&self) -> Option<WindowId> {
        self.locator.window
    }

    fn address(&mut self, window: WindowId) {
        self.locator.window.get_or_insert(window);
    }
}

impl Addressed for crate::wait::WaitParams {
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
/// $(#[doc = "…"])* Type = "group.member", ServedBy $((window))?, MethodEffect, Tier, Params => Output;
/// ```
///
/// `Type` names [`flui_protocol::method::Type`](crate::method), and the three middle words
/// are variants of [`ServedBy`], [`MethodEffect`] and [`Tier`]. `Agent(window)` marks a
/// [`WindowMethod`]. `Params` and `Output` are full paths, so a dispatcher can deserialize them
/// and a schema writer can describe them without a generic bound naming serde or schemars in
/// this crate's signatures (ADR-0089 §2).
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
/// Type = "group.member", MethodEffect, Tier, Params => Output;
/// ```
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
        $ty:ident = $name:literal, Agent(window), $effect:ident, $tier:ident,
            $params:ty => $output:ty;
        $($rest:tt)*
    ) => {
        $crate::__window_rows! {
            @rows $callback [$($kept)* $ty = $name, $effect, $tier, $params => $output;]
            $($rest)*
        }
    };
    (
        @rows $callback:ident [$($kept:tt)*]
        $(#[$meta:meta])*
        $ty:ident = $name:literal, $served:ident, $effect:ident, $tier:ident,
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
            /// Start an app with the agent attached.
            AppLaunch = "app.launch", Driver, Acts, Core,
                $crate::session::LaunchParams => $crate::session::Attached;
            /// The application's current or last process, as the run that started it sees it:
            /// whether it runs, how it ended and the tail of its standard error.
            AppProcess = "app.process", Supervisor, ReadOnly, Control,
                $crate::session::Empty => $crate::process::ProcessState;
            /// Rebuild the application and apply the build at a tier, at least the one asked
            /// for; answered once the build is applied (a new process is applied once it is
            /// started) or failed.
            AppReload = "app.reload", Supervisor, Destructive, Control,
                $crate::reload::ReloadParams => $crate::reload::ReloadReport;
            /// Accessibility rules over a window's published tree.
            AuditAccessibility = "audit.accessibility", Agent(window), ReadOnly, Audit,
                $crate::audit::AuditParams => $crate::audit::AuditReport;
            /// The screen audit: every rule this build applies, saying what was checked and
            /// what was not.
            AuditScreen = "audit.screen", Driver, ReadOnly, Core,
                $crate::audit::AuditParams => $crate::audit::AuditReport;
            /// Change, step or read a window's animation clock (ADR-0176).
            ClockSet = "clock.set", Agent(window), Acts, Control,
                $crate::clock::ClockParams => $crate::clock::ClockState;
            /// Attached, visible, stable, enabled and receives, from one frame.
            ElementActionability = "element.actionability", Agent(window), ReadOnly, Input,
                $crate::act::ActionabilityParams => $crate::act::Actionability;
            /// Two taps, close enough to count as one double tap.
            ElementDoubleTap = "element.double_tap", Agent(window), Acts, Input,
                $crate::input::TapParams => $crate::act::ActOutcome;
            /// Press on one target, move to another, release.
            ElementDragTo = "element.drag_to", Agent(window), Acts, Input,
                $crate::input::DragParams => $crate::act::ActOutcome;
            /// A stroke that ends above the fling velocity.
            ElementFling = "element.fling", Agent(window), Acts, Input,
                $crate::input::SwipeParams => $crate::act::ActOutcome;
            /// The elements a locator matches now.
            ElementLocate = "element.locate", Agent(window), ReadOnly, Core,
                $crate::locator::LocateParams => $crate::locator::Matches;
            /// Press and hold.
            ElementLongPress = "element.long_press", Agent(window), Acts, Input,
                $crate::input::LongPressParams => $crate::act::ActOutcome;
            /// One semantics action on one element.
            ElementPerformAction = "element.perform_action", Agent(window), Acts, Core,
                $crate::act::ActParams => $crate::act::ActOutcome;
            /// Two contacts spreading or closing.
            ElementPinch = "element.pinch", Agent(window), Acts, Input,
                $crate::input::PinchParams => $crate::act::ActOutcome;
            /// Key chords, in turn.
            ElementPressKeys = "element.press_keys", Agent(window), Acts, Core,
                $crate::input::PressKeysParams => $crate::act::ActOutcome;
            /// Scroll until the element is visible.
            ElementScrollIntoView = "element.scroll_into_view", Agent(window), Acts, Core,
                $crate::input::ScrollIntoViewParams => $crate::act::ActOutcome;
            /// Scroll a scrollable a viewport at a time until a locator resolves inside it.
            ElementScrollUntilVisible = "element.scroll_until_visible", Agent(window), Acts, Input,
                $crate::input::ScrollUntilVisibleParams => $crate::act::ActOutcome;
            /// A stroke that ends below the fling velocity.
            ElementSwipe = "element.swipe", Agent(window), Acts, Input,
                $crate::input::SwipeParams => $crate::act::ActOutcome;
            /// Locate, check actionability, tap, observe.
            ElementTap = "element.tap", Agent(window), Acts, Core,
                $crate::input::TapParams => $crate::act::ActOutcome;
            /// Focus the element and commit text into it.
            ElementTypeText = "element.type_text", Agent(window), Acts, Core,
                $crate::input::TypeTextParams => $crate::act::ActOutcome;
            /// Stream events.
            EventsSubscribe = "events.subscribe", Agent(window), ReadOnly, Record,
                $crate::events::SubscribeParams => $crate::events::Subscription;
            /// Stop a stream.
            EventsUnsubscribe = "events.unsubscribe", Agent(window), ReadOnly, Record,
                $crate::events::Subscription => $crate::session::Empty;
            /// Synthetic input into the window's own input path.
            InputInject = "input.inject", Agent(window), Acts, Input,
                $crate::input::InputParams => $crate::act::ActOutcome;
            /// The input delivered since a sequence number.
            InputJournal = "input.journal", Agent(window), ReadOnly, Input,
                $crate::input::JournalParams => $crate::input::Journal;
            /// Input by the path the policy chooses.
            InputPerformActions = "input.perform_actions", Driver, Acts, Input,
                $crate::input::InputParams => $crate::act::ActOutcome;
            /// Release every contact and key the agent holds.
            InputReleaseActions = "input.release_actions", Agent(window), Acts, Input,
                $crate::session::WindowParams => $crate::input::Released;
            /// The layer tree.
            InspectLayerTree = "inspect.layer_tree", Agent(window), ReadOnly, Inspect,
                $crate::inspect::InspectParams => $crate::inspect::InspectReading;
            /// The render tree.
            InspectRenderTree = "inspect.render_tree", Agent(window), ReadOnly, Inspect,
                $crate::inspect::InspectParams => $crate::inspect::InspectReading;
            /// The widget (element) tree.
            InspectWidgetTree = "inspect.widget_tree", Agent(window), ReadOnly, Inspect,
                $crate::inspect::InspectParams => $crate::inspect::InspectReading;
            /// Show a window where the application's next build is: building, failed with its
            /// diagnostics, or done.
            OverlayShowBuildStatus = "overlay.show_build_status", Agent(window), Annotates, Control,
                $crate::overlay::BuildStatusParams => $crate::session::Empty;
            /// Judge runs against a target's budget.
            PerfExpect = "perf.expect", Driver, ReadOnly, Perf,
                $crate::perf::PerfExpectParams => $crate::perf::PerfVerdict;
            /// Begin keeping frame samples.
            PerfStart = "perf.start", Agent(window), ReadOnly, Perf,
                $crate::perf::PerfStartParams => $crate::session::Empty;
            /// End the span and report it.
            PerfStop = "perf.stop", Agent(window), ReadOnly, Perf,
                $crate::session::WindowParams => $crate::perf::PerfReport;
            /// Record what a window's UI runtime applies, sent row by row as `recording.row`
            /// events.
            RecordingStart = "recording.start", Agent(window), ReadOnly, Record,
                $crate::record::RecordParams => $crate::record::Recording;
            /// End a recording, once its `end` row was sent.
            RecordingStop = "recording.stop", Agent(window), ReadOnly, Record,
                $crate::record::RecordStopParams => $crate::record::RecordSummary;
            /// Connect to an app already running with the agent.
            SessionAttach = "session.attach", Driver, Acts, Control,
                $crate::session::AttachParams => $crate::session::Attached;
            /// What the target can do.
            SessionCapabilities = "session.capabilities", Driver, ReadOnly, Control,
                $crate::session::Empty => $crate::session::Capabilities;
            /// End the session, and the app it launched.
            SessionClose = "session.close", Driver, Destructive, Core,
                $crate::session::CloseParams => $crate::session::Closed;
            /// What the connection's leases hold, window by window, and its subscriptions to
            /// the app's events (ADR-0421 §6).
            SessionHolds = "session.holds", Agent, ReadOnly, Control,
                $crate::session::Empty => $crate::session::Holds;
            /// Hold out until a window presents more frames.
            WaitFrames = "wait.frames", Agent(window), ReadOnly, Control,
                $crate::wait::FramesParams => $crate::wait::WaitOutcome;
            /// Hold out until a window settles.
            WaitSettled = "wait.settled", Agent(window), ReadOnly, Control,
                $crate::wait::SettledParams => $crate::wait::WaitOutcome;
            /// Hold out for a condition on the frame and event timeline.
            WaitUntil = "wait.until", Agent(window), ReadOnly, Core,
                $crate::wait::WaitParams => $crate::wait::WaitOutcome;
            /// The announcements spoken since a sequence number.
            WindowAnnouncements = "window.announcements", Agent(window), ReadOnly, Record,
                $crate::events::AnnouncementsParams => $crate::events::AnnouncementJournal;
            /// The app's windows.
            WindowList = "window.list", Agent, ReadOnly, Core,
                $crate::session::Empty => $crate::window::Windows;
            /// The entries of the window's log since a sequence number: the failures it contained.
            WindowLog = "window.log", Agent(window), ReadOnly, Record,
                $crate::log::LogParams => $crate::log::LogJournal;
            /// A window's size, scale, position and focus.
            WindowPlacement = "window.placement", Agent(window), ReadOnly, Control,
                $crate::session::WindowParams => $crate::session::Placement;
            /// The committed layer tree rendered again offscreen.
            WindowRenderedScreenshot = "window.rendered_screenshot", Agent(window), ReadOnly, Pixels,
                $crate::window::ScreenshotParams => $crate::window::Screenshot;
            /// The pixels the window last put on screen.
            WindowScreenshot = "window.screenshot", Agent(window), ReadOnly, Core,
                $crate::window::ScreenshotParams => $crate::window::Screenshot;
            /// A window's semantics tree, or the part of it under one element.
            WindowSnapshot = "window.snapshot", Agent(window), ReadOnly, Core,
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

macro_rules! declare_methods {
    (
        $(
            $(#[$meta:meta])*
            $ty:ident = $name:literal, $served:ident $(($scope:ident))?, $effect:ident,
                $tier:ident, $params:ty => $output:ty;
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
                type Params = $params;
                type Output = $output;
            }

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
