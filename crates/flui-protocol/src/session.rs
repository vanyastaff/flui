//! The session around the calls: the `hello` that opens a connection, launching or attaching
//! to an app, what the target can do, and its windows (ADR-0238 §2, §5).

use crate::emulation::EmulatedPreferences;
use crate::events::SubscriptionNumber;
use crate::geometry::{LogicalInsets, LogicalPoint, LogicalSize};
use crate::input::{InputPath, InputPolicy, PointerDevice};
use crate::method::MethodEffect;
use crate::record::RecordingNumber;
use crate::tree::WindowId;
use crate::version::ProtocolVersion;
use crate::window::CaptureSource;

mod run;

pub use run::{
    Epoch, EpochUnavailable, ParseEpochError, QualifiedHandle, ReadQualifiedError, RunMark,
};

/// Parameters of a method that takes none: `{}`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
pub struct Empty {}

/// Parameters naming one window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(deny_unknown_fields)
)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct WindowParams {
    /// The window.
    pub window: WindowId,
}

impl WindowParams {
    /// `window`.
    #[must_use]
    pub const fn new(window: WindowId) -> Self {
        Self { window }
    }
}

vocabulary! {
    /// What a client may do on its connection, named in its hello (ADR-0288 §8).
    #[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
    #[cfg_attr(
        feature = "serde",
        derive(serde::Serialize, serde::Deserialize),
        serde(rename_all = "snake_case")
    )]
    #[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
    pub enum ClientRole {
        /// Reads, subscribes and acts. One driver is admitted per app at a time; another
        /// driver's hello is refused `not_driver`. When the app was launched to exit on its
        /// driver's disconnect, this is the connection it exits with. The default.
        #[default]
        Driver => "driver",
        /// Reads, subscribes and annotates the windows (ADR-0395), beside the driver. A call that
        /// acts is refused `not_driver`, and its disconnect never ends the app.
        Observer => "observer",
    }
}

impl ClientRole {
    /// Whether this is [`Self::Driver`], the role a hello that names none asks for.
    #[must_use]
    pub const fn is_driver(&self) -> bool {
        matches!(self, Self::Driver)
    }

    /// Whether a connection admitted in this role may call a method whose effect is `effect`:
    /// a driver calls every method, an observer only one that does not change the app (ADR-0288
    /// §8, ADR-0395 §1). Every server of the protocol refuses the rest `not_driver`.
    #[must_use]
    pub const fn may_call(self, effect: MethodEffect) -> bool {
        self.is_driver() || !effect.changes_app()
    }
}

/// The first line a client sends: `{"hello": {…}}`.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct Hello {
    /// The token the app was launched with.
    pub token: String,
    /// The schema the client speaks; an app that shares none answers `version`.
    pub protocol: ProtocolVersion,
    /// The client and its version, such as `flui-driver/0.1.0`.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub client: Option<String>,
    /// What the client may do on this connection; absent, it asks to drive.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "ClientRole::is_driver")
    )]
    pub role: ClientRole,
}

impl Hello {
    /// A hello presenting `token` in `protocol` as the app's driver, naming no client.
    #[must_use]
    pub fn new(token: impl Into<String>, protocol: ProtocolVersion) -> Self {
        Self {
            token: token.into(),
            protocol,
            client: None,
            role: ClientRole::Driver,
        }
    }

    /// Naming the client, such as `flui-driver/0.1.0`.
    #[must_use]
    pub fn client(mut self, client: impl Into<String>) -> Self {
        self.client = Some(client.into());
        self
    }

    /// Asking for `role` instead of the driver's.
    #[must_use]
    pub const fn with_role(mut self, role: ClientRole) -> Self {
        self.role = role;
        self
    }
}

/// Who answered a hello.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
// The schema keeps the definition name it published as `AppInfo`: renaming a definition is a
// break, and the bytes on the wire are the same.
#[cfg_attr(
    feature = "schemars",
    derive(schemars::JsonSchema),
    schemars(rename = "AppInfo")
)]
#[non_exhaustive]
pub struct AppDescription {
    /// The application's name.
    pub name: String,
    /// Its process id, where it has one.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub pid: Option<u32>,
    /// The target it runs on, such as `windows`, `android` or `headless`.
    pub target: String,
    /// The identifier it declares, such as `com.example.notes`, where it declares one.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub id: Option<String>,
    /// The architecture it was built for, such as `x86_64` or `aarch64`.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub arch: Option<String>,
    /// Whether the crate that hosts its agent was built with debug assertions.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub debug_assertions: Option<bool>,
    /// The version of FLUI it was built with: the agent's service fills it.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub flui: Option<String>,
}

impl AppDescription {
    /// The app `name`, running on `target`.
    #[must_use]
    pub fn new(name: impl Into<String>, target: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            pid: None,
            target: target.into(),
            id: None,
            arch: None,
            debug_assertions: None,
            flui: None,
        }
    }

    /// With its process id.
    #[must_use]
    pub const fn with_pid(mut self, pid: u32) -> Self {
        self.pid = Some(pid);
        self
    }

    /// The most bytes a text of a description, or of the configuration beside it, has in an
    /// answer.
    pub const MAX_TEXT: usize = 256;

    /// This description with each text cut to [`Self::MAX_TEXT`] bytes, at a character.
    #[must_use]
    pub fn bounded(self) -> Self {
        let Self {
            name,
            pid,
            target,
            id,
            arch,
            debug_assertions,
            flui,
        } = self;
        Self {
            name: cut_text(name),
            pid,
            target: cut_text(target),
            id: id.map(cut_text),
            arch: arch.map(cut_text),
            debug_assertions,
            flui: flui.map(cut_text),
        }
    }

    /// Built with FLUI `version`.
    #[must_use]
    pub fn with_flui(mut self, version: impl Into<String>) -> Self {
        self.flui = Some(version.into());
        self
    }

    /// Declaring the identifier `id`.
    #[must_use]
    pub fn with_id(mut self, id: impl Into<String>) -> Self {
        self.id = Some(id.into());
        self
    }

    /// Built for `arch`, with debug assertions when `debug_assertions`.
    #[must_use]
    pub fn with_build(mut self, arch: impl Into<String>, debug_assertions: bool) -> Self {
        self.arch = Some(arch.into());
        self.debug_assertions = Some(debug_assertions);
        self
    }
}

/// `text` within [`AppDescription::MAX_TEXT`], cut at a character.
pub(crate) fn cut_text(mut text: String) -> String {
    text.truncate(text.floor_char_boundary(AppDescription::MAX_TEXT));
    text
}

/// What an app answers a hello with.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct HelloReply {
    /// The schema the app speaks on this connection.
    pub protocol: ProtocolVersion,
    /// The run of the app this connection reached: a request that carries another is refused
    /// `stale`.
    pub epoch: Epoch,
    /// The app.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub app: Option<AppDescription>,
    /// What it can do.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub capabilities: Option<Capabilities>,
}

impl HelloReply {
    /// A reply in `protocol` from run `epoch` of the app, naming neither the app nor what it can
    /// do.
    #[must_use]
    pub const fn new(protocol: ProtocolVersion, epoch: Epoch) -> Self {
        Self {
            protocol,
            epoch,
            app: None,
            capabilities: None,
        }
    }

    /// Naming the app.
    #[must_use]
    pub fn app(mut self, app: AppDescription) -> Self {
        self.app = Some(app);
        self
    }

    /// Saying what it can do.
    #[must_use]
    pub fn capabilities(mut self, capabilities: Capabilities) -> Self {
        self.capabilities = Some(capabilities);
        self
    }
}

vocabulary! {
    /// Where OS input runs, so it cannot reach the user's own session (ADR-0238 §5): a session
    /// and its report name the mode.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    #[cfg_attr(
        feature = "serde",
        derive(serde::Serialize, serde::Deserialize),
        serde(rename_all = "snake_case")
    )]
    #[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
    pub enum Isolation {
        /// In the test process: no OS input at all.
        InProcess => "in_process",
        /// The user's own desktop: OS input is announced and guarded.
        Shared => "shared",
        /// Windows Sandbox.
        Sandbox => "sandbox",
        /// A second interactive user session.
        SecondSession => "second_session",
        /// An X virtual framebuffer.
        Xvfb => "xvfb",
        /// A separate seat, or a nested or headless compositor.
        Seat => "seat",
        /// A virtual machine.
        VirtualMachine => "virtual_machine",
        /// An Android emulator.
        Emulator => "emulator",
        /// The iOS Simulator.
        Simulator => "simulator",
        /// A headless browser.
        HeadlessBrowser => "headless_browser",
        /// A physical device.
        Device => "device",
    }
}

/// What a session's target can do.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct Capabilities {
    /// The input paths it takes.
    pub paths: Vec<InputPath>,
    /// The pointer devices it takes.
    pub pointers: Vec<PointerDevice>,
    /// Where its captures can come from.
    pub captures: Vec<CaptureSource>,
    /// Where its OS input runs, when it takes any.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub isolation: Option<Isolation>,
    /// The methods it answers, by wire name.
    pub methods: Vec<String>,
    /// The events a subscription it answers can select and a wait can hold out for, by wire name;
    /// `app.reloaded` is a subscription's alone. None when it answers no `events.subscribe`.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Vec::is_empty")
    )]
    pub events: Vec<String>,
    /// The layers `recording.start` records; none when it does not record.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Vec::is_empty")
    )]
    pub record: Vec<crate::record::RecordLayer>,
}

/// `app.launch`: start an app with the agent attached.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(deny_unknown_fields)
)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct LaunchParams {
    /// The target, such as `windows`, `android:emulator-5554` or `headless`.
    pub target: String,
    /// What to launch: an executable, `.app`, `.apk` or wasm bundle; the project's build when
    /// absent.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub artifact: Option<String>,
    /// Arguments for the app.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Vec::is_empty")
    )]
    pub args: Vec<String>,
    /// The session's input path.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "crate::skip::is_default")
    )]
    pub input: InputPolicy,
    /// Where OS input must run; the lane's default when absent.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub isolation: Option<Isolation>,
}

impl LaunchParams {
    /// The project's build on `target`.
    #[must_use]
    pub fn new(target: impl Into<String>) -> Self {
        Self {
            target: target.into(),
            artifact: None,
            args: Vec::new(),
            input: InputPolicy::default(),
            isolation: None,
        }
    }
}

/// `session.attach`: connect to an app already running with the agent.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(deny_unknown_fields)
)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct AttachParams {
    /// The app's endpoint: a pipe name, socket path or forwarded port.
    pub endpoint: String,
    /// The file holding its token; never the token itself.
    pub token_file: String,
    /// The session's input path.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "crate::skip::is_default")
    )]
    pub input: InputPolicy,
}

/// What `app.launch` and `session.attach` answer.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
// The schema keeps the definition name it published as `SessionInfo`: renaming a definition is a
// break, and the bytes on the wire are the same.
#[cfg_attr(
    feature = "schemars",
    derive(schemars::JsonSchema),
    schemars(rename = "SessionInfo")
)]
#[non_exhaustive]
pub struct AttachReply {
    /// The schema the app speaks.
    pub protocol: ProtocolVersion,
    /// The app.
    pub app: AppDescription,
    /// Its windows when the session began.
    pub windows: Vec<WindowId>,
    /// What it can do.
    pub capabilities: Capabilities,
}

impl AttachReply {
    /// A session with `app`, which speaks `protocol`, shows `windows` and can do what
    /// `capabilities` say.
    #[must_use]
    pub const fn new(
        protocol: ProtocolVersion,
        app: AppDescription,
        windows: Vec<WindowId>,
        capabilities: Capabilities,
    ) -> Self {
        Self {
            protocol,
            app,
            windows,
            capabilities,
        }
    }
}

/// `session.close`: end the session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(deny_unknown_fields)
)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct CloseParams {
    /// Leave a launched app running. An attached app is never ended.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "std::ops::Not::not")
    )]
    pub keep_app: bool,
}

/// What `session.close` answers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
// The name in the published schema, which a client may have read already.
#[cfg_attr(feature = "schemars", schemars(rename = "Closed"))]
pub struct CloseReply {
    /// The app's exit code, when the session ended it and the OS reported one.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub exit: Option<i32>,
}

vocabulary! {
    /// The platform whose conventions a window's widgets follow (ADR-0028): its chords, handles,
    /// menus and transitions, whichever host runs it.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    #[cfg_attr(
        feature = "serde",
        derive(serde::Serialize, serde::Deserialize),
        serde(rename_all = "snake_case")
    )]
    #[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
    pub enum Platform {
        /// Android's.
        Android => "android",
        /// iOS's.
        Ios => "ios",
        /// Linux's.
        Linux => "linux",
        /// macOS's.
        Macos => "macos",
        /// Windows's.
        Windows => "windows",
        /// Fuchsia's.
        Fuchsia => "fuchsia",
        /// No platform's: the platform-neutral conventions a tree follows when it names none.
        Neutral => "neutral",
    }
}

/// What `window.placement` answers.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct Placement {
    /// The window.
    pub window: WindowId,
    /// Its title, when it has one.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub title: Option<String>,
    /// Its surface's size.
    pub size: LogicalSize,
    /// Device pixels per logical pixel.
    pub scale: f64,
    /// Where its surface's top-left is on screen, in logical pixels, where the platform says.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub position: Option<LogicalPoint>,
    /// Whether it is shown, not minimized or occluded as far as the platform says.
    pub visible: bool,
    /// Whether it has keyboard focus.
    pub focused: bool,
    /// The safe-area insets the platform reserves on its surface (a notch, a status bar, a home
    /// indicator), whether or not other system UI covers them, where the app says.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub safe_area: Option<LogicalInsets>,
}

impl Placement {
    /// `window`'s surface of `size` at `scale`: untitled, its position and safe area
    /// unknown, neither shown nor focused.
    #[must_use]
    pub const fn new(window: WindowId, size: LogicalSize, scale: f64) -> Self {
        Self {
            window,
            title: None,
            size,
            scale,
            position: None,
            visible: false,
            focused: false,
            safe_area: None,
        }
    }

    /// Shown, when `visible`.
    #[must_use]
    pub const fn visible(mut self, visible: bool) -> Self {
        self.visible = visible;
        self
    }

    /// Holding keyboard focus, when `focused`.
    #[must_use]
    pub const fn focused(mut self, focused: bool) -> Self {
        self.focused = focused;
        self
    }

    /// With `safe_area` reserved on its surface.
    #[must_use]
    pub const fn safe_area(mut self, safe_area: LogicalInsets) -> Self {
        self.safe_area = Some(safe_area);
        self
    }
}

/// What `session.holds` answers: what the caller's leases hold, window by window (ADR-0421 §6).
#[derive(Debug, Clone, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct Holds {
    /// One entry for each window the connection holds a lease on, by ascending window id. A
    /// window the connection never called, and one that closed, has none.
    pub windows: Vec<WindowHolds>,
    /// The connection's subscriptions to the app's events, no window's, by ascending number.
    pub app_subscriptions: Vec<SubscriptionNumber>,
}

impl Holds {
    /// `windows`' holds, and the subscriptions to the app's events numbered `app_subscriptions`.
    #[must_use]
    pub const fn new(
        windows: Vec<WindowHolds>,
        app_subscriptions: Vec<SubscriptionNumber>,
    ) -> Self {
        Self {
            windows,
            app_subscriptions,
        }
    }
}

/// What one lease holds in its window: the entry of `session.holds` for that window.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct WindowHolds {
    /// The window.
    pub window: WindowId,
    /// The sources of the action sequences, by their names there, that hold a contact down or a
    /// button pressed, the earliest down first.
    pub pointers: Vec<String>,
    /// The keys held pressed, as the sequences name them (a W3C key name, or the text the key
    /// types), the earliest first.
    pub keys: Vec<String>,
    /// Whether a scroll or trackpad gesture a source of the lease began is under way.
    pub gesture: bool,
    /// Whether the lease has input still to play in the window: an `input.inject`, an act's input
    /// or a release queued or playing, or an act held there (a gesture until its target turns
    /// actionable, a scroll search until its element shows). `pointers`, `keys` and `gesture`
    /// are what the window holds now, and may change when that input plays.
    pub input_queued: bool,
    /// The rate the window's animation clock runs at for the lease, when it is not the
    /// presentation's own.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub clock_rate: Option<f64>,
    /// Whether a perf span is running.
    pub span: bool,
    /// The window's numbers of the lease's recordings, including one that ended by itself and
    /// that `recording.stop` has not named yet.
    pub recordings: Vec<RecordingNumber>,
    /// The window's numbers of the lease's event subscriptions.
    pub subscriptions: Vec<SubscriptionNumber>,
    /// Whether the build status the window draws was set by this lease.
    pub build_status: bool,
    /// Whether the lease answers the window's dialogs in the system's place (`dialog.set_answerer`).
    pub dialogs: bool,
    /// The preferences the lease set for the window (`emulation.set_preferences`), `None` for none.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub emulated: Option<EmulatedPreferences>,
}

impl WindowHolds {
    /// A lease on `window` that holds nothing.
    #[must_use]
    pub const fn new(window: WindowId) -> Self {
        Self {
            window,
            pointers: Vec::new(),
            keys: Vec::new(),
            gesture: false,
            input_queued: false,
            clock_rate: None,
            span: false,
            recordings: Vec::new(),
            subscriptions: Vec::new(),
            build_status: false,
            dialogs: false,
            emulated: None,
        }
    }
}
