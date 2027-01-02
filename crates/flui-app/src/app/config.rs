//! Application configuration.

pub use flui_animation::MotionOverride;
use flui_engine::{DebugOverlays, FrameLatency, SwapMode};
use flui_foundation::AppId;
use flui_foundation::geometry::{Point, Size};
use flui_log::identity::AppIdentity;
pub use flui_runtime::presentation::PointerResampling;

use flui_platform::WindowMode;

use super::CloseRequestHandler;
use super::dev_agent::DevAgent;
use super::dev_tree_observer::DevTreeObserver;
use super::hot_reload::{DevReloadFactory, DevSceneFactory};
#[cfg(not(target_arch = "wasm32"))]
use super::lifecycle::ServiceDefinition;
use super::runtime::ExitPolicy;
use flui_runtime::InputTapFactory;
use flui_runtime::execution::HostExecutors;
use flui_runtime::frame_failure::{FrameFailureDetail, FrameFailureHandlerFactory};

/// Default diagnostics policy for a managed application.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum DiagnosticsProfile {
    /// Developer-oriented diagnostics with framework debug events enabled.
    Development,

    /// Shipped-application diagnostics limited to actionable warnings/errors.
    Production,
}

impl Default for DiagnosticsProfile {
    fn default() -> Self {
        if cfg!(debug_assertions) {
            Self::Development
        } else {
            Self::Production
        }
    }
}

/// Application configuration.
///
/// Use this to customize the app window and behavior.
///
/// # Frame pacing
///
/// A frame-configuration field here is wired end to end or does not exist:
/// there is no `vsync` or `target_fps`. Frames follow the refresh of the
/// display the window is on (ADR-0353). An application chooses how deep the
/// swapchain is, [`frame_latency`](Self::frame_latency), and how its frames
/// reach the screen, [`swap_mode`](Self::swap_mode): the engine grants the
/// closest mode each window's surface offers, and each frame request reports
/// what it granted (ADR-0462).
///
/// # Example
///
/// ```rust
/// use flui_app::AppConfig;
///
/// let _config = AppConfig::new()
///     .title("My App")
///     .size(1024, 768)
///     .resizable(true);
/// ```
#[derive(Debug, Clone)]
pub struct AppConfig {
    /// Process-level application identity used by native diagnostics sinks
    /// and the storage host.
    ///
    /// This is deliberately independent from [`Self::title`]: a multi-window
    /// application has one identity and may give every window a different title.
    /// The default carries the identifier `flui build` and `flui run` compile
    /// the application with (`FLUI_APP_ID`, from `flui.toml`), if any.
    pub(crate) application_identity: AppIdentity,

    /// Diagnostics defaults for a managed application.
    pub(crate) diagnostics_profile: DiagnosticsProfile,

    /// Animation policy for this UI runtime and its later presentations.
    pub(crate) motion_override: MotionOverride,

    /// Window title: the application's name until [`Self::title`] gives another.
    pub(crate) title: String,

    /// The picture of the window; see [`Self::icon`].
    pub(crate) icon: Option<flui_platform::WindowIcon>,

    /// Whether every window is kept out of captures; see [`Self::excluded_from_capture`].
    pub(crate) excluded_from_capture: bool,
    /// What every window opens on; see [`Self::window_material`].
    pub(crate) window_material: flui_platform::WindowMaterial,

    /// Initial content size, in logical pixels.
    pub(crate) size: flui_platform::WindowExtent,

    /// Minimum window size.
    pub(crate) min_size: Option<flui_platform::WindowExtent>,

    /// Maximum window size.
    pub(crate) max_size: Option<flui_platform::WindowExtent>,

    /// Initial outer position, in whole logical pixels of the primary display
    /// from its top-left corner (the first display where the platform marks
    /// none primary); `None` lets the system place the window. A platform that
    /// cannot place a window ignores it, and so does one that reports no
    /// display to measure it on.
    pub(crate) position: Option<Point<i32>>,

    /// The mode the window opens in. A platform that cannot enter it opens the
    /// window in [`WindowMode::Normal`].
    pub(crate) mode: WindowMode,

    /// Whether the window is resizable.
    pub(crate) resizable: bool,

    /// What frames the window: the system's title bar, the application's, or none.
    /// A desktop host that cannot take a title bar of the application's opens the window
    /// with the system's frame. Hosts without a system frame, such as mobile and web,
    /// retain their native frame policy.
    pub(crate) frame: flui_platform::WindowFrame,

    /// What the window is created with on each operating system that has
    /// options of its own, each read only by that system's host (ADR-0254
    /// §8); see [`OsWindowOptions`](flui_platform::window::os_options::OsWindowOptions).
    pub(crate) os_options: flui_platform::window::os_options::OsWindowOptions,

    /// Whether to draw the performance overlay; see [`Self::performance_overlay`].
    pub(crate) show_performance_overlay: bool,

    /// Post-composition debug overlays drawn on every window; see [`Self::debug_overlays`].
    pub(crate) debug_overlays: DebugOverlays,

    /// Swapchain depth of every window; see [`Self::frame_latency`].
    pub(crate) frame_latency: FrameLatency,

    /// How every window's frames reach the screen; see [`Self::swap_mode`].
    pub(crate) swap_mode: SwapMode,

    /// How early pointer samples reach every window; see [`Self::input_latency`].
    pub(crate) input_latency: flui_platform::InputLatency,

    /// The factory of the reload hook, installed with [`Self::dev_reload`].
    pub(crate) dev_reload: Option<DevReloadFactory>,

    /// The factory of the scene hook, installed with [`Self::dev_scene`].
    pub(crate) dev_scene: Option<DevSceneFactory>,

    /// The development agent hooks, installed with [`Self::dev_agent`].
    pub(crate) dev_agent: Option<DevAgent>,

    /// The factory of development tree observers, installed with
    /// [`Self::dev_tree_observer`].
    pub(crate) dev_tree_observer: Option<DevTreeObserver>,

    /// Governs when the platform loop exits once every hosted window has
    /// closed. See [`ExitPolicy`]'s own doc for the drain-before-decide
    /// rule; `run_desktop`'s bootstrap installs this into the live platform
    /// event loop. Not present on
    /// iOS: [`ExitPolicy`]/`AppRuntime` are themselves not compiled there
    /// (`run_ios` never reads any field of this config beyond ignoring it
    /// entirely — see that function's own doc).
    pub(crate) exit_policy: ExitPolicy,

    /// Host-injected background executors; see [`Self::executors`].
    pub(crate) executors: Option<HostExecutors>,

    /// The factory of frame-failure handlers; see [`Self::frame_failure_handler`].
    pub(crate) frame_failure_handler: Option<FrameFailureHandlerFactory>,

    /// The factory of input taps; see [`Self::input_tap`].
    pub(crate) input_tap: Option<InputTapFactory>,

    /// The factory that renders a failed view; see [`Self::error_view_builder`].
    pub(crate) error_view_builder: Option<flui_view::ErrorViewBuilder>,

    /// How much text frame-failure diagnostics retain; see [`Self::frame_failure_detail`].
    pub(crate) frame_failure_detail: FrameFailureDetail,
    /// Whether a finger is followed at frame time; it is by default.
    pub(crate) pointer_resampling: PointerResampling,
    /// The colour capability requested of this window's surface; `Srgb8` by default.
    /// The window's slot grants as much as the surface and display allow, falls
    /// back toward `Srgb8` for the rest and logs a `surface_color_downgraded`
    /// warning on the `flui.gpu` target when it does.
    pub(crate) surface_color: flui_engine::SurfaceColor,
    /// The colour each window clears to under its content; see [`Self::background`].
    pub(crate) background: flui_painting::styling::OpaqueColor,

    /// The per-window close-request veto; see [`Self::close_request_handler`].
    pub(crate) close_request_handler: Option<CloseRequestHandler>,

    /// The application services started at bootstrap; see [`Self::service`].
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) services: Vec<ServiceDefinition>,

    /// The application's directory name under the per-user data roots, set
    /// with [`Self::storage_dir`].
    pub(crate) storage_dir: Option<flui_platform::AppDataDir>,

    /// The most bytes the kept answers of servers take, set with
    /// [`Self::kept_answers_limit`].
    #[cfg(all(feature = "http", not(target_arch = "wasm32")))]
    pub(crate) kept_answers_limit: u64,

    /// The storage name a window's placement is kept under, set with
    /// [`Self::restore_placement`].
    pub(crate) placement: Option<flui_platform::StorageName>,

    /// The receivers registered with [`Self::memory_reclaim`].
    pub(crate) memory_reclaimers: MemoryReceivers,

    /// Fragment programs pre-registered with [`Self::fragment_program`].
    pub(crate) fragment_programs: Vec<flui_engine::ProgramDraws>,

    /// Explicit byte ceiling for the GPU engine's cache and transient memory,
    /// set with [`Self::memory_budget`] (ADR-0461 §3).
    pub(crate) memory_budget: Option<u64>,
}

/// The memory receivers an application registered, cloned with the
/// configuration.
#[derive(Clone, Default)]
pub(crate) struct MemoryReceivers(pub(crate) Vec<super::host_memory::SharedReceiver>);

impl std::fmt::Debug for MemoryReceivers {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("MemoryReceivers")
            .field(&self.0.len())
            .finish()
    }
}

/// The name of an application whose build states none: one cargo compiled
/// outside a project of `flui create`.
const UNNAMED: &str = "FLUI App";

/// The identity an application gets by default, from what its build passed:
/// the name in `FLUI_APP_NAME` and the identifier in `FLUI_APP_ID`, each where
/// it is one.
fn build_identity() -> AppIdentity {
    identity_of(option_env!("FLUI_APP_NAME"), option_env!("FLUI_APP_ID"))
}

/// The identity of an application whose build passed `name` and `id`.
fn identity_of(name: Option<&str>, id: Option<&str>) -> AppIdentity {
    let named = name.and_then(|name| match AppIdentity::try_new(name) {
        Ok(identity) => Some(identity),
        Err(error) => {
            tracing::warn!(%error, "FLUI_APP_NAME is not an application name; ignored");
            None
        }
    });
    let identity = named.unwrap_or_else(|| {
        AppIdentity::try_new(UNNAMED).expect("BUG: the default application identity is valid")
    });
    let Some(declared) = id else {
        return identity;
    };
    match AppId::try_new(declared) {
        Ok(app_id) => identity.with_app_id(app_id),
        Err(error) => {
            tracing::warn!(%error, "FLUI_APP_ID is not an application identifier; ignored");
            identity
        }
    }
}

impl Default for AppConfig {
    fn default() -> Self {
        let application_identity = build_identity();
        Self {
            title: application_identity.display_name().to_owned(),
            application_identity,
            diagnostics_profile: DiagnosticsProfile::default(),
            motion_override: MotionOverride::FollowSystem,
            icon: None,
            excluded_from_capture: false,
            window_material: flui_platform::WindowMaterial::Opaque,
            size: window_extent(800, 600),
            min_size: None,
            max_size: None,
            position: None,
            mode: WindowMode::Normal,
            resizable: true,
            frame: flui_platform::WindowFrame::System,
            os_options: flui_platform::window::os_options::OsWindowOptions::default(),
            show_performance_overlay: false,
            debug_overlays: DebugOverlays::NONE,
            frame_latency: FrameLatency::Balanced,
            swap_mode: SwapMode::Paced,
            input_latency: flui_platform::InputLatency::Balanced,
            dev_reload: None,
            dev_scene: None,
            dev_agent: None,
            dev_tree_observer: None,
            exit_policy: ExitPolicy::default(),
            executors: None,
            frame_failure_handler: None,
            input_tap: None,
            error_view_builder: None,
            frame_failure_detail: FrameFailureDetail::default(),
            pointer_resampling: PointerResampling::FrameAligned,
            surface_color: flui_engine::SurfaceColor::Srgb8,
            background: flui_painting::styling::OpaqueColor::WHITE,
            close_request_handler: None,
            #[cfg(not(target_arch = "wasm32"))]
            services: Vec::new(),
            storage_dir: None,
            #[cfg(all(feature = "http", not(target_arch = "wasm32")))]
            kept_answers_limit: 256 * 1024 * 1024,
            placement: None,
            memory_reclaimers: MemoryReceivers::default(),
            fragment_programs: Vec::new(),
            memory_budget: None,
        }
    }
}

impl AppConfig {
    /// Override the host motion preference before the first root is mounted.
    #[must_use]
    pub fn motion_override(mut self, preference: MotionOverride) -> Self {
        self.motion_override = preference;
        self
    }

    /// Give a runtime just built the app's error view factory, before its
    /// first root is mounted.
    pub(crate) fn install_error_view_builder(&self, runtime: &flui_runtime::ui_runtime::UiRuntime) {
        runtime.set_error_view_builder(self.error_view_builder);
    }

    /// Install a handler from [`Self::frame_failure_handler`] on a runtime
    /// just built, before its first frame.
    pub(crate) fn install_frame_failure_handler(
        &self,
        runtime: &flui_runtime::ui_runtime::UiRuntime,
    ) {
        if let Some(factory) = &self.frame_failure_handler {
            factory.install_on(runtime);
        }
    }

    /// [`Self::install_frame_failure_handler`], with each report handed to
    /// `watch` before the application's handler hears it.
    #[cfg(all(
        not(target_os = "android"),
        not(target_os = "ios"),
        not(target_arch = "wasm32")
    ))]
    pub(crate) fn install_frame_failure_handler_beside(
        &self,
        runtime: &flui_runtime::ui_runtime::UiRuntime,
        watch: impl Fn(&flui_runtime::frame_failure::FrameFailureReport) + 'static,
    ) {
        match &self.frame_failure_handler {
            Some(factory) => factory.install_beside(runtime, watch),
            None => runtime.set_frame_failure_handler(Some(
                flui_runtime::frame_failure::FrameFailureHandler::new(watch),
            )),
        }
    }

    /// Install a tap from [`Self::input_tap`] on a runtime just built, before
    /// its first input.
    pub(crate) fn install_input_tap(&self, runtime: &flui_runtime::ui_runtime::UiRuntime) {
        if let Some(factory) = &self.input_tap {
            factory
                .install_on(runtime)
                .expect("BUG: a fresh runtime issues its first tap registration");
        }
    }

    /// Install an observer from [`Self::dev_tree_observer`] on a runtime just
    /// built, before its first root is mounted.
    pub(crate) fn install_dev_tree_observer(&self, runtime: &flui_runtime::ui_runtime::UiRuntime) {
        if let Some(factory) = &self.dev_tree_observer {
            factory.install_on(runtime);
        }
    }

    /// Whether what a finger drags is placed where the finger is for the frame,
    /// the default ([`PointerResampling::FrameAligned`]), or at its latest reading.
    #[must_use]
    pub fn pointer_resampling(mut self, policy: PointerResampling) -> Self {
        self.pointer_resampling = policy;
        self
    }

    /// Ask for a wider or brighter surface than 8-bit sRGB. The request is met
    /// as far as the surface and the display allow; a request it cannot meet is
    /// logged as a `surface_color_downgraded` warning on the `flui.gpu` target.
    #[must_use]
    pub fn surface_color(mut self, color: flui_engine::SurfaceColor) -> Self {
        self.surface_color = color;
        self
    }

    /// Set the colour each window clears to under its content from its open,
    /// white by default (ADR-0469 §1). Where the window draws a material
    /// behind its content, its frames clear to transparent instead, and to
    /// this colour where the surface cannot show the material. A widget
    /// changes it later through `WindowHandle::set_background`, as
    /// `MaterialApp` and `CupertinoApp` do with their theme's background.
    #[must_use]
    pub fn background(mut self, color: flui_painting::styling::OpaqueColor) -> Self {
        self.background = color;
        self
    }

    /// Create a new default configuration.
    pub fn new() -> Self {
        Self::default()
    }

    /// Set the window title. Without one the window carries the name `flui build` and `flui run`
    /// compile the application with (`FLUI_APP_NAME`, from `flui.toml`'s `[app]`).
    #[must_use = "the builder returns the updated configuration; assign or chain it"]
    pub fn title(mut self, title: impl Into<String>) -> Self {
        self.title = title.into();
        self
    }

    /// Set the picture the window system shows for every window of the
    /// application: in its title bar, the taskbar and the window switcher.
    ///
    /// One large picture is enough: a host draws the sizes its window system
    /// asks for from it. [`decode_window_icon`](crate::decode_window_icon)
    /// makes an icon of an image or an `.ico` file. Without one a window shows
    /// the application's own: the executable's on Windows, the desktop entry's
    /// on Linux, the bundle's on macOS, which has no other
    /// (`WindowCapabilities::sets_icon`).
    /// A window that needs another sets it through its `WindowHandle`.
    #[must_use = "the builder returns the updated configuration; assign or chain it"]
    pub fn icon(mut self, icon: impl Into<flui_platform::WindowIcon>) -> Self {
        self.icon = Some(icon.into());
        self
    }

    /// Keep every window of the application out of screenshots, recordings and shared screens from
    /// before it is first seen, where the window system can
    /// (`WindowCapabilities::excludes_from_capture`): a password manager, a bank. On Android the
    /// first frame may be in a capture of that very moment
    /// (`WindowCommand::ExcludeFromCapture`).
    ///
    /// One window is kept out through its `WindowHandle`.
    #[must_use = "the builder returns the updated configuration; assign or chain it"]
    pub const fn excluded_from_capture(mut self, excluded: bool) -> Self {
        self.excluded_from_capture = excluded;
        self
    }

    /// Open every window of the application on `material`, which the window system draws behind it
    /// and which shows where the content is transparent, where the window system has one
    /// (`WindowCapabilities::material`): Mica on Windows 11, the window's background material on
    /// macOS. Elsewhere, and unless asked, a window is opaque in [`Self::background`].
    ///
    /// One window takes another through its `WindowHandle`.
    #[must_use = "the builder returns the updated configuration; assign or chain it"]
    pub const fn window_material(mut self, material: flui_platform::WindowMaterial) -> Self {
        self.window_material = material;
        self
    }

    /// Set the process-level identity used by native diagnostics sinks and the
    /// storage host.
    ///
    /// This is deliberately independent from [`title`](Self::title): a
    /// multi-window application has one identity and may give every window a
    /// different title. The default carries the identifier `flui build` and
    /// `flui run` compile the application with (`FLUI_APP_ID`, from
    /// `flui.toml`), if any.
    #[must_use = "the builder returns the updated configuration; assign or chain it"]
    pub fn application_identity(mut self, identity: AppIdentity) -> Self {
        self.application_identity = identity;
        self
    }

    /// Select development or production diagnostics defaults explicitly.
    #[must_use = "the builder returns the updated configuration; assign or chain it"]
    pub fn diagnostics_profile(mut self, profile: DiagnosticsProfile) -> Self {
        self.diagnostics_profile = profile;
        self
    }

    /// Set the initial window size: the content area, in logical pixels, which
    /// is what the window reports as its content size once it is open. A side
    /// of zero is no size a window can be asked for: the application does not
    /// start, on any platform, and `run` answers
    /// [`LaunchError::InvalidWindowOption`](crate::LaunchError::InvalidWindowOption)
    /// naming `size`.
    #[must_use = "the builder returns the updated configuration; assign or chain it"]
    pub fn size(mut self, width: u32, height: u32) -> Self {
        self.size = window_extent(width, height);
        self
    }

    /// Set the minimum window size. A side of zero, or a minimum above the
    /// [maximum](Self::max_size) in either dimension, is a limit no window can
    /// be asked for: the application does not start, on any platform, and
    /// `run` answers [`LaunchError::InvalidWindowOption`](crate::LaunchError::InvalidWindowOption)
    /// naming the limit and its numbers.
    #[must_use = "the builder returns the updated configuration; assign or chain it"]
    pub fn min_size(mut self, width: u32, height: u32) -> Self {
        self.min_size = Some(window_extent(width, height));
        self
    }

    /// Set the maximum window size. A side of zero, or a maximum below the
    /// [minimum](Self::min_size), refuses the start as
    /// [`min_size`](Self::min_size) says.
    #[must_use = "the builder returns the updated configuration; assign or chain it"]
    pub fn max_size(mut self, width: u32, height: u32) -> Self {
        self.max_size = Some(window_extent(width, height));
        self
    }

    /// Set the initial outer position: `(x, y)` whole logical pixels of the
    /// primary display from its top-left corner (the first display where the
    /// platform marks none primary), which the runner turns into a
    /// [`WindowPosition`](flui_platform::WindowPosition) on that display when
    /// it opens the window. Whole pixels are always a place, so no position
    /// refuses the start.
    ///
    /// Applied where the backend places a window at open
    /// ([`WindowCapabilities::places_at_open`](flui_platform::WindowCapabilities::places_at_open)):
    /// a backend that does not report it (the Wayland host, where the
    /// compositor places windows) leaves the place to the system, and so does
    /// one that reports no display.
    #[must_use = "the builder returns the updated configuration; assign or chain it"]
    pub fn position(mut self, x: i32, y: i32) -> Self {
        self.position = Some(Point::new(x, y));
        self
    }

    /// The window options this configuration opens a window with, among
    /// `displays`: every window field of the configuration, with
    /// [`position`](Self::position) placed on the primary display (the first
    /// where none is marked). Without displays, or among none, the options
    /// name no position and the system places the window.
    ///
    /// `visible` and `reveal` are not the configuration's to set and keep the
    /// options' own defaults: on screen when the window opens
    /// ([`WindowReveal::AtOpen`](flui_platform::WindowReveal::AtOpen)).
    /// [`AfterFirstFrame`](flui_platform::WindowReveal::AfterFirstFrame) is a
    /// promise to call `reveal_after_first_frame`, which only the runner that
    /// keeps it opts into at its own open site, so nothing opens a window at
    /// alpha 0 that no one will reveal.
    #[must_use]
    pub fn window_options(
        &self,
        displays: Option<&flui_platform::DisplaySnapshot>,
    ) -> flui_platform::WindowOptions {
        let display = displays.and_then(|displays| {
            displays
                .primary()
                .or_else(|| displays.displays().first())
                .map(|display| display.id)
        });
        let position = self.position.zip(display).and_then(|(at, display)| {
            flui_platform::WindowPosition::try_new(
                display,
                Point::new(f64::from(at.x), f64::from(at.y)),
            )
            .ok()
        });
        flui_platform::WindowOptions::default()
            .title(self.title.clone())
            .icon(self.icon.clone())
            .excluded_from_capture(self.excluded_from_capture)
            .material(self.window_material)
            .size(self.size)
            .position(position)
            .resizable(self.resizable)
            .frame(self.frame)
            .min_size(self.min_size)
            .max_size(self.max_size)
            .mode(self.mode)
            .input_latency(self.input_latency)
            .os_options(os_options_for(self))
    }

    /// Set the mode the window opens in.
    ///
    /// Win32, AppKit, X11 and Wayland show the window in it from the first
    /// frame, over the size and the position it returns to in normal mode. A
    /// mode the window system does not have (its capability in
    /// [`WindowState::capabilities`](flui_platform::WindowState::capabilities)
    /// is not available) leaves the window in the one the system opens it in.
    /// On Android and iOS `WindowMode::Fullscreen` hides the bars of the system.
    #[must_use = "the builder returns the updated configuration; assign or chain it"]
    pub fn mode(mut self, mode: WindowMode) -> Self {
        self.mode = mode;
        self
    }

    /// Set whether the window is resizable.
    #[must_use = "the builder returns the updated configuration; assign or chain it"]
    pub fn resizable(mut self, resizable: bool) -> Self {
        self.resizable = resizable;
        self
    }

    /// Set what frames the window.
    #[must_use = "the builder returns the updated configuration; assign or chain it"]
    pub fn frame(mut self, frame: flui_platform::WindowFrame) -> Self {
        self.frame = frame;
        self
    }

    /// Set how many frames each window's swapchain holds ahead of the display
    /// at the most (ADR-0347).
    ///
    /// [`FrameLatency::Balanced`] by default: a window has the second one only
    /// while its frames take longer than a refresh. With [`FrameLatency::Low`] it
    /// never has, which keeps the newest frame on screen, for drawing and games,
    /// and shows frames that long at half the rate. Every window the application
    /// opens starts with it.
    #[must_use = "the builder returns the updated configuration; assign or chain it"]
    pub fn frame_latency(mut self, latency: FrameLatency) -> Self {
        self.frame_latency = latency;
        self
    }

    /// Set how every window's frames reach the screen (ADR-0462).
    ///
    /// [`SwapMode::Paced`] by default: each frame waits for the display's
    /// refresh. A window's surface grants the closest mode it offers, down to
    /// `Paced`, and a window paced by its compositor (Wayland) presents as
    /// that compositor allows whatever is asked. What a window's last presented
    /// frame was granted reaches the application through the window's handle
    /// ([`WindowHandle::present_grant`](flui_view::WindowHandle::present_grant)).
    ///
    /// # Examples
    ///
    /// ```
    /// use flui_app::{AppConfig, SwapMode};
    ///
    /// let _config = AppConfig::new().swap_mode(SwapMode::Newest);
    /// ```
    #[must_use = "the builder returns the updated configuration; assign or chain it"]
    pub fn swap_mode(mut self, mode: SwapMode) -> Self {
        self.swap_mode = mode;
        self
    }

    /// Set how early pointer samples reach every window the application
    /// opens.
    ///
    /// [`InputLatency::Balanced`](flui_platform::InputLatency::Balanced) by
    /// default: the system's per-frame batches.
    /// [`InputLatency::Low`](flui_platform::InputLatency::Low) asks for every
    /// sample as soon as the system has it, for live ink and drawing: the web
    /// host listens to `pointerrawupdate`, Android (API 30+) asks for unbuffered
    /// pointer dispatch; a host that cannot deliver earlier ignores it.
    #[must_use = "the builder returns the updated configuration; assign or chain it"]
    pub fn input_latency(mut self, latency: flui_platform::InputLatency) -> Self {
        self.input_latency = latency;
        self
    }

    /// Set what the window is created with on each operating system that has
    /// options of its own.
    #[must_use = "the builder returns the updated configuration; assign or chain it"]
    pub fn os_options(
        mut self,
        os_options: flui_platform::window::os_options::OsWindowOptions,
    ) -> Self {
        self.os_options = os_options;
        self
    }

    /// Show the performance overlay: FPS, average frame time, and runtime
    /// tail-latency/counter telemetry drawn over the app's own content.
    ///
    /// Scope, deliberately narrow: the overlay's three rows are shaped
    /// through the UI runtime's text context at scene assembly and the renderer
    /// only rasterizes them. The sampled
    /// interval is between *composited* frames — an idle frame publishes no
    /// scene, so it is a repaint rate, not a wall-clock frame rate. The telemetry
    /// row reports p99 present/input latency, deferred/dropped counts, and
    /// whether input attribution was truncated by the bounded per-frame buffer.
    ///
    /// Each painted frame publishes the readout as one chunk under a clip, at
    /// a scene node slotted after the frame's own, so no boundary of the app
    /// repaints for it. Off costs a cheap `None` check per frame; snapshot
    /// collection, percentile reduction, and line formatting run only while the
    /// overlay is enabled.
    ///
    /// [`window_options`](Self::window_options) drops this setting: it is a
    /// compositing concern, not a window-creation one.
    #[must_use = "the builder returns the updated configuration; assign or chain it"]
    pub fn performance_overlay(mut self, show: bool) -> Self {
        self.show_performance_overlay = show;
        self
    }

    /// Draw post-composition debug overlays (`DAMAGE`, `RECORDED`,
    /// `LAYER_BOUNDS`) on every window's presented image without altering
    /// `RetainedTarget`, `GpuWork` or GPU frame time (ADR-0459 §4).
    ///
    /// # Examples
    ///
    /// ```
    /// use flui_app::{AppConfig, DebugOverlays};
    ///
    /// let _config = AppConfig::new()
    ///     .debug_overlays(DebugOverlays::DAMAGE | DebugOverlays::RECORDED);
    /// ```
    #[must_use = "the builder returns the updated configuration; assign or chain it"]
    pub fn debug_overlays(mut self, overlays: DebugOverlays) -> Self {
        self.debug_overlays = overlays;
        self
    }

    /// Set the policy governing when the platform loop exits once every
    /// hosted window has closed. See [`ExitPolicy`]'s own doc.
    #[must_use = "the builder returns the updated configuration; assign or chain it"]
    pub fn exit_policy(mut self, policy: ExitPolicy) -> Self {
        self.exit_policy = policy;
        self
    }

    /// Install what builds a development reload hook, such as `flui-hot-reload`'s
    /// `ImageReloadHook` (ADR-0311 §1); see
    /// [`DevReloadHook`](flui_view::dev_reload::DevReloadHook) for the hook's
    /// contract. Replaces any factory installed before.
    ///
    /// Each event loop of a desktop or iOS runner calls `make` once, on its
    /// owner thread and before its first window, attaches the hook it returns,
    /// polls it at the frame boundary of every window, whatever configuration
    /// the window was opened with, and detaches and destroys it as it ends. The
    /// hook and `make` stay on that thread, so they may hold an `Rc`. A `make`
    /// or a hook that panics is logged and leaves the loop without reload. A
    /// development restart keeps the hook the loop started with, and does not
    /// call the later application's `make`.
    ///
    /// Without a hook nothing reloads, and no reload tool is in the
    /// application's graph. The Android and web runners drive no reload hook,
    /// and log that one is installed.
    ///
    /// ```
    /// use std::{cell::Cell, rc::Rc};
    ///
    /// use flui_app::AppConfig;
    /// use flui_view::dev_reload::{DevReloadHook, ReloadEvent, ReloadWake};
    ///
    /// /// Counts its polls for the thread that built it.
    /// struct Polls(Rc<Cell<u32>>);
    ///
    /// impl DevReloadHook for Polls {
    ///     fn attach(&mut self, _wake: ReloadWake) {}
    ///
    ///     fn poll(&mut self) -> ReloadEvent {
    ///         self.0.set(self.0.get() + 1);
    ///         ReloadEvent::Unchanged
    ///     }
    /// }
    ///
    /// let polls = Rc::new(Cell::new(0));
    /// let _config = AppConfig::new().dev_reload(move || Polls(Rc::clone(&polls)));
    /// ```
    #[must_use = "the builder returns the updated configuration; assign or chain it"]
    pub fn dev_reload<H: flui_view::dev_reload::DevReloadHook>(
        mut self,
        make: impl Fn() -> H + 'static,
    ) -> Self {
        self.dev_reload = Some(DevReloadFactory::new(make));
        self
    }

    /// Install what builds a development scene hook, such as `flui-hot-reload`'s
    /// `ScenePluginHook`, which may draw a window's whole frame in place of the
    /// widget tree (ADR-0311 §3, ADR-0391); see
    /// [`DevSceneHook`](flui_view::dev_reload::DevSceneHook) for the hook's
    /// contract. Replaces any factory installed before.
    ///
    /// Each event loop of a native runner calls `make` once, on its owner
    /// thread and before its first window, and asks the hook it returns for
    /// every window's frame, whatever configuration the window was opened
    /// with. The hook and `make` stay on that thread, so they may hold an `Rc`. A
    /// `make` or a hook that panics is logged and leaves the loop without the
    /// hook. Every window of an application with a scene hook is drawn on the
    /// thread that runs its loop, where a raster thread draws them otherwise.
    /// A development restart keeps the hook the loop started with, and does not
    /// install the later application's.
    /// The web runner drives no scene hook, and logs that one is installed.
    ///
    /// ```
    /// use std::rc::Rc;
    ///
    /// use flui_app::AppConfig;
    /// use flui_layer::Scene;
    /// use flui_view::dev_reload::DevSceneHook;
    ///
    /// /// Shares its scene with nothing on another thread.
    /// struct OneScene(Rc<Scene>);
    ///
    /// impl DevSceneHook for OneScene {
    ///     unsafe fn scene_frame(
    ///         &mut self,
    ///         _width: f64,
    ///         _height: f64,
    ///         render: &mut dyn FnMut(&Scene, bool) -> bool,
    ///     ) -> bool {
    ///         render(&self.0, false)
    ///     }
    /// }
    ///
    /// let _config = AppConfig::new().dev_scene(|| OneScene(Rc::new(Scene::default())));
    /// ```
    #[must_use = "the builder returns the updated configuration; assign or chain it"]
    pub fn dev_scene<H: flui_view::dev_reload::DevSceneHook>(
        mut self,
        make: impl Fn() -> H + 'static,
    ) -> Self {
        // A hook may lend a scene that a library recorded with a framework of its own.
        flui_painting::DisplayList::accept_from_other_images();
        self.dev_scene = Some(DevSceneFactory::new(make));
        self
    }

    /// Install a development agent hook: a tool of the application's own
    /// that reads and acts on its windows. The event loop that starts with
    /// this configuration takes it, attaches it, and hands it every window
    /// that mounts a root view; see
    /// [`DevAgentHook`](flui_view::dev_agent::DevAgentHook) for the hook's
    /// contract. Adds to the hooks installed before, each of which keeps
    /// being served if another panics. The driver agent needs none of this:
    /// the runner installs it itself (ADR-0239).
    ///
    /// The event loop that starts with this configuration, or a clone of it,
    /// owns the hooks until it ends (ADR-0288 §7): it attaches each when it
    /// starts and hands each every window that mounts a root view once the
    /// window is installed, whatever configuration the window was opened with;
    /// a window with no content, and a presentation opened into another
    /// window's UI runtime, are not handed over. A loop started later with a
    /// clone finds the hooks taken. The web runner does the same for the
    /// page's one window and never detaches the hooks.
    #[must_use = "the builder returns the updated configuration; assign or chain it"]
    pub fn dev_agent(mut self, hook: impl flui_view::dev_agent::DevAgentHook) -> Self {
        self.dev_agent = Some(DevAgent::with(self.dev_agent.take(), hook));
        self
    }

    /// Observe each UI runtime's element tree through observers `factory`
    /// makes: a development tool of the application's own, such as
    /// `flui-devtools`' `InspectorCounters`, that counts or logs mounts,
    /// moves, rebuilds and unmounts (ADR-0040). Replaces any factory installed
    /// before.
    ///
    /// For every UI runtime a runner builds for a window (the desktop, iOS,
    /// Android and web runners, and each window opened through `Windows`),
    /// the runner calls `factory` once with the runtime's id on its owner
    /// thread, before its first root is mounted, and installs the observer it
    /// returns through the seeded install, which replays what is already
    /// mounted. The observer sees the tree of the runtime's primary
    /// presentation. When the runtime retires, the observer's stream ends
    /// with `detached()`.
    ///
    /// `factory` is called with no lock held. One that panics is logged, its
    /// panic is destroyed, and that runtime runs without an observer. The
    /// factory and the observer it returns are used only on the owner thread.
    #[must_use = "the builder returns the updated configuration; assign or chain it"]
    pub fn dev_tree_observer(
        mut self,
        factory: impl Fn(
            flui_foundation::UiRuntimeId,
        ) -> std::rc::Rc<dyn flui_foundation::observe::TreeObserver>
        + 'static,
    ) -> Self {
        self.dev_tree_observer = Some(DevTreeObserver::new(factory));
        self
    }

    /// Inject the host's own background executors.
    ///
    /// Without them the runtime constructs its own worker pools, lazily, on
    /// first background spawn. With them, all background work routes to the
    /// host's pools and the default pools are **never** constructed — the seam
    /// by which FLUI embedded next to an engine that already owns a thread
    /// pool avoids oversubscribing the machine. See [`HostExecutors`]'s own
    /// doc for the contract layered on top.
    #[must_use = "the builder returns the updated configuration; assign or chain it"]
    pub fn executors(mut self, executors: HostExecutors) -> Self {
        self.executors = Some(executors);
        self
    }

    /// Register a factory of typed frame-failure callbacks, one for each
    /// window's runtime: the embedder's receiver of addressed sampling
    /// failures, terminal frame failures and contained recoveries.
    ///
    /// Without one, reports remain surfaced through `tracing`; only typed
    /// delivery is skipped. See
    /// [`FrameFailureHandler`](flui_runtime::frame_failure::FrameFailureHandler)'s
    /// own doc for the delivery timing and owner-admission contract.
    ///
    /// The handler is owner-local (`Rc`), so the configuration carries a
    /// factory that crosses threads, and each runtime the app builds for a
    /// window installs a fresh handler from it before its first frame. State a
    /// handler captures is therefore per window; see
    /// [`FrameFailureHandlerFactory`] for sharing it across windows.
    #[must_use = "the builder returns the updated configuration; assign or chain it"]
    pub fn frame_failure_handler(mut self, factory: FrameFailureHandlerFactory) -> Self {
        self.frame_failure_handler = Some(factory);
        self
    }

    /// Record every runtime's input stream through taps `factory` makes.
    ///
    /// Each runtime the app builds installs a fresh tap from the factory
    /// before its first input, and the tap observes every input, arena verdict
    /// and preference revision the runtime applies (ADR-0215 §1). Without one,
    /// nothing is recorded or cloned. The serialiser for these records lives in
    /// test and tool builds only.
    #[must_use = "the builder returns the updated configuration; assign or chain it"]
    pub fn input_tap(mut self, factory: InputTapFactory) -> Self {
        self.input_tap = Some(factory);
        self
    }

    /// Render a view whose build, mount or update failed with `builder`, for
    /// every window of this app. Without one, the framework's `ErrorView`
    /// renders it. Held per UI runtime, never in a process global, so two apps
    /// in one process (or one test process) keep their own.
    #[must_use = "the builder returns the updated configuration; assign or chain it"]
    pub fn error_view_builder(mut self, builder: flui_view::ErrorViewBuilder) -> Self {
        self.error_view_builder = Some(builder);
        self
    }

    /// Select how much unstructured text frame-failure diagnostics retain.
    ///
    /// This controls whether typed panic reports retain string payloads, and
    /// whether FLUI-owned pipeline tracing materializes error text. Debug
    /// builds default to [`FrameFailureDetail::Verbatim`]; release builds
    /// default to [`FrameFailureDetail::Redacted`]. It is independent of
    /// [`diagnostics_profile`](Self::diagnostics_profile), so changing the
    /// broader logging profile never silently changes the data retained in
    /// typed panic reports. It does not sanitize a handler's
    /// `FrameFailureReport` `Debug` output or its typed pipeline
    /// `RenderError`; handlers must treat those as potentially sensitive.
    ///
    /// # Examples
    ///
    /// ```
    /// use flui_app::{AppConfig, FrameFailureDetail};
    ///
    /// let _config = AppConfig::new().frame_failure_detail(FrameFailureDetail::Redacted);
    /// ```
    #[must_use]
    pub fn frame_failure_detail(mut self, detail: FrameFailureDetail) -> Self {
        self.frame_failure_detail = detail;
        self
    }

    /// Register a per-window close-request veto: asked, for each window
    /// opened with this configuration, whether that window may actually close
    /// when the user requests it.
    ///
    /// Without one, every close request is allowed. With one, the handler is
    /// registered against the presentation's own
    /// [`PresentationAddress`](flui_foundation::PresentationAddress) and
    /// receives it back on every request, so one handler shared by several
    /// windows can still answer per window. See [`CloseRequestHandler`]'s own
    /// doc for the thread and panic contract, and
    /// [`CloseResponse::KeepOpen`](super::CloseResponse::KeepOpen) for why a
    /// veto needs no deadline.
    ///
    /// Only the Win32, AppKit, X11 and Wayland backends consult the underlying
    /// platform seam; on web and Android a registered handler is inert. Not
    /// present on iOS; UIKit scene destruction does not use the desktop
    /// close-request veto policy.
    #[must_use = "the builder returns the updated configuration; assign or chain it"]
    pub fn close_request_handler(mut self, handler: CloseRequestHandler) -> Self {
        self.close_request_handler = Some(handler);
        self
    }

    /// Register an application service to start at bootstrap: durable,
    /// app-lifetime background work with a declared
    /// [`ServiceLifetime`](super::lifecycle::ServiceLifetime) (does the last
    /// window closing stop the app, or does the service keep it alive?) and a
    /// graceful-shutdown contract: at loop exit each service is cancelled
    /// cooperatively, given a bounded flush window, and joined with evidence.
    ///
    /// Services start in the desktop and Android bootstraps after the UI
    /// runtime install resolves the loop's execution services; a start failure
    /// fails the bootstrap. On Android the platform installs no exit-policy
    /// hook, so the lifetime has no observable effect on process lifetime there
    /// yet — the services themselves still run and get the staged teardown. On
    /// iOS services start once during process bootstrap and survive scene
    /// disconnection; framework quit cancels and joins them. Their lifetime
    /// does not grant background execution time from the operating system.
    /// Native-only: `wasm32` does not build the lifecycle module.
    #[cfg(not(target_arch = "wasm32"))]
    #[must_use = "the builder returns the updated configuration; assign or chain it"]
    pub fn service(mut self, service: ServiceDefinition) -> Self {
        self.services.push(service);
        self
    }

    /// Keep the application's data in `dir` rather than in the directory named
    /// after its identifier.
    ///
    /// Every widget acquires the application's storage as the
    /// `StorageCapability` (`ctx.capability::<StorageCapability>()`). It lives
    /// in one directory under the platform's data roots: the current user's
    /// data directories on desktop and iOS, the app's private `files` and
    /// `no_backup` directories on Android, and the page's IndexedDB on the
    /// Web. That directory is `dir` when this is set, otherwise the
    /// application's identifier ([`AppIdentity::with_app_id`], which
    /// `flui build` sets from `flui.toml`); on Android, iOS and the Web, whose
    /// roots already belong to this application alone, a fixed name stands
    /// in when there is no identifier. With neither, or where the platform
    /// has no data root, widgets get no storage. A desktop application with
    /// neither still has its compiled pipelines kept by the engine, in a
    /// directory it shares with every other FLUI application that names none.
    ///
    /// The host has one storage, read from the configuration the run starts
    /// with: every window shares it, a window opened through `Windows`
    /// included.
    ///
    /// Outside an app sandbox the desktop roots are shared by every
    /// application of the user, so pick a name only this application uses
    /// (`com.acme.notes`, not `notes`).
    #[must_use = "the builder returns the updated configuration; assign or chain it"]
    pub fn storage_dir(mut self, dir: flui_platform::AppDataDir) -> Self {
        self.storage_dir = Some(dir);
        self
    }

    /// Bound at `bytes` what the answers of servers take on the disk, 256 MiB
    /// unless said; 0 keeps none (ADR-0612).
    ///
    /// Kept are the answers to requests that ask for it
    /// ([`HttpRequest::keep`](flui_platform::http::HttpRequest::keep)), as the
    /// pictures of `NetworkImage` do, so that the next start shows them without
    /// the network. They lie in the system's folder for what may be lost, under
    /// the name of [`Self::storage_dir`] or the application's identifier; a
    /// desktop application with neither keeps none. Past the bound those used
    /// longest ago go, and one answer takes an eighth of it at most. With 0
    /// those of an earlier run go too, once a widget asks for the HTTP client.
    /// [`Http::forget_kept`](flui_platform::http::Http::forget_kept)
    /// removes them all. A browser keeps answers in a cache of its own, by its
    /// own bound.
    #[cfg(feature = "http")]
    #[must_use = "the builder returns the updated configuration; assign or chain it"]
    #[cfg_attr(
        target_arch = "wasm32",
        expect(
            unused_mut,
            unused_variables,
            reason = "a browser keeps answers in a cache of its own"
        )
    )]
    pub fn kept_answers_limit(mut self, bytes: u64) -> Self {
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.kept_answers_limit = bytes;
        }
        self
    }

    /// Remember where this window was and open the next run there.
    ///
    /// The window's position, size and mode are kept under `name` in the
    /// application's storage: the `StorageCapability` its widgets acquire, the
    /// application's own provider when it registers one
    /// ([`Application::capability`](crate::Application::capability)), else the
    /// host's store in [`Self::storage_dir`]. The next run reads them before the
    /// window is first shown, waiting a fraction of a second at most: a store
    /// that answers later, refuses, or holds something that is no placement
    /// leaves the window opening from its configuration. What was read is
    /// fitted to the displays of that run first: a window whose display is gone
    /// opens on the primary one, and a window that would lie off the screen is
    /// moved back onto it ([`WindowPlacement::resolve`]). What it restores
    /// replaces the configuration's [`size`](Self::size),
    /// [`position`](Self::position) and [`mode`](Self::mode); they apply the
    /// first time, when nothing is stored yet, and whenever the stored value
    /// cannot be read in time.
    ///
    /// The placement is written at most once every two seconds while the window
    /// moves (a change inside the interval is written when it is over), when
    /// the displays change, and at once when the window closes and when the
    /// session ends; the application's exit waits for those last writes within
    /// its deadline, and a store that keeps refusing is tried a few times and
    /// then not again until the placement changes. A window that could not
    /// read its placement in time leaves what is stored alone until the user
    /// moves, resizes or changes the mode of the window. One open window holds
    /// `name`: a second window opened with the same name while the first is
    /// open opens from its configuration and is never remembered, so give each
    /// window a name of its own. Desktop only: Android, iOS and the Web size
    /// the window themselves.
    ///
    /// Where it is applied: Windows, macOS and X11 open the window at the
    /// remembered size and position and in the remembered mode, on the display
    /// it was on. A backend that does not place a window at open (it reports so
    /// through
    /// [`WindowCapabilities::places_at_open`](flui_platform::WindowCapabilities::places_at_open)),
    /// Wayland among them, restores the size and the mode and leaves the
    /// position to the system; see `docs/platform-parity.md`.
    ///
    /// [`WindowPlacement::resolve`]: flui_platform::WindowPlacement::resolve
    #[must_use = "the builder returns the updated configuration; assign or chain it"]
    pub fn restore_placement(mut self, name: flui_platform::StorageName) -> Self {
        self.placement = Some(name);
        self
    }

    /// Give `receiver` memory back when the system reports memory pressure.
    ///
    /// The framework reclaims its own caches (text, decoded images, GPU
    /// buffers, the glyph atlas and image textures) itself; register what the
    /// application owns beside them (an `Arc` of a receiver is a receiver).
    /// Receivers are reclaimed once per notice, in the
    /// order registered, before any subscriber of
    /// [`HostNotice::MemoryPressure`](flui_platform::HostNotice::MemoryPressure)
    /// hears the notice. The host has one set of receivers, read from the
    /// configuration the run starts with. A receiver is reclaimed on the
    /// thread that runs the application and never leaves it, so it needs no
    /// `Send` or `Sync` and may keep `Rc`, `Cell` and `RefCell` state.
    #[must_use = "the builder returns the updated configuration; assign or chain it"]
    pub fn memory_reclaim(
        mut self,
        receiver: impl flui_foundation::memory::ReclaimMemory + 'static,
    ) -> Self {
        self.memory_reclaimers.0.push(std::rc::Rc::new(receiver));
        self
    }

    /// Pre-register `draws`' fragment program with the application's GPU
    /// context so its pipelines are compiled ahead of the frames that draw it
    /// and retained across critical memory trims and device rebuilds
    /// (ADR-0456 §1).
    ///
    /// Registering the same [`FragmentProgram`](flui_painting::paint::FragmentProgram)
    /// again replaces its earlier [`ProgramDraws`](flui_engine::ProgramDraws).
    /// A context retains at most [`MAX_REGISTERED_PROGRAMS`](flui_engine::MAX_REGISTERED_PROGRAMS)
    /// programs; any entry rejected by shader validation or that bound is
    /// logged at placement and built on demand if drawn.
    #[must_use = "the builder returns the updated configuration; assign or chain it"]
    pub fn fragment_program(mut self, draws: flui_engine::ProgramDraws) -> Self {
        let id = draws.program().id();
        self.fragment_programs
            .retain(|held| held.program().id() != id);
        self.fragment_programs.push(draws);
        self
    }
    /// Bound the GPU engine's cache and transient memory at `bytes` (ADR-0461
    /// §3).
    ///
    /// Without an explicit bound, the engine derives its ceiling from the
    /// shown windows and what the device can spare whatever they show: 512 MiB
    /// on a card with memory of its own, 128 MiB in an Android or iOS
    /// application and 256 MiB elsewhere. The bound holds across every window on
    /// the application's GPU context and across device rebuilds; a window's
    /// retained target and what the open frame holds are counted toward it and
    /// never evicted while live.
    #[must_use = "the builder returns the updated configuration; assign or chain it"]
    pub fn memory_budget(mut self, bytes: u64) -> Self {
        self.memory_budget = Some(bytes);
        self
    }
}

/// A size in whole logical pixels as a window extent.
fn window_extent(width: u32, height: u32) -> flui_platform::WindowExtent {
    flui_platform::WindowExtent::try_new(Size::new(f64::from(width), f64::from(height)))
        .expect("BUG: a side in whole pixels is finite and not negative")
}

/// The application's per-system window options, with the Android window's
/// colour mode following the surface colour it asks for where the
/// application set no Android options of its own: Android composes a window
/// in a wide gamut or in HDR only when the window asks.
fn os_options_for(config: &AppConfig) -> flui_platform::window::os_options::OsWindowOptions {
    use flui_platform::window::os_options::{AndroidColorMode, AndroidWindowOptions};

    let mut options = config.os_options.clone();
    let color_mode = match config.surface_color {
        flui_engine::SurfaceColor::WideGamut => Some(AndroidColorMode::WideColorGamut),
        flui_engine::SurfaceColor::Hdr => Some(AndroidColorMode::Hdr),
        // `Srgb8` is the window's default and needs no options; a request a
        // later engine adds asks for nothing either.
        flui_engine::SurfaceColor::Srgb8 | _ => None,
    };
    if options.android.is_none()
        && let Some(color_mode) = color_mode
    {
        options.android = Some(AndroidWindowOptions::default().color_mode(color_mode));
    }
    options
}

#[cfg(test)]
mod tests {
    use flui_foundation::sync::CrossThreadMutex;
    use std::sync::Arc;

    use flui_interaction::events::Code;
    use flui_interaction::testing::input::KeyEventBuilder;
    use flui_platform::PlatformInput;
    use flui_runtime::ui_runtime::UiRuntime;
    use flui_runtime::{HostInput, InputRecord, InputTapFactory};

    use super::AppConfig;

    /// An application is called what its build states; what names none leaves
    /// the name of an unnamed one, and the identifier stands apart from it.
    #[test]
    fn an_application_is_called_what_its_build_says() {
        let named = |name, id| {
            let identity = super::identity_of(name, id);
            (
                identity.display_name().to_owned(),
                identity.app_id().map(ToString::to_string),
            )
        };
        let id = Some("com.example.shop");
        let carried = id.map(str::to_owned);
        assert_eq!(
            named(Some("Shop"), id),
            ("Shop".to_owned(), carried.clone())
        );
        assert_eq!(named(None, id), (super::UNNAMED.to_owned(), carried));
        assert_eq!(named(Some(" "), None), (super::UNNAMED.to_owned(), None));
        assert_eq!(
            super::AppConfig::default().title,
            super::build_identity().display_name(),
            "a window given no title carries the name"
        );
    }

    /// The Android window asks for the colour mode the surface is requested
    /// in, and an application's own Android options are kept as they are.
    #[test]
    fn the_android_colour_mode_follows_the_requested_surface_colour() {
        use flui_platform::window::os_options::{
            AndroidColorMode, AndroidWindowOptions, OsWindowOptions,
        };

        let mode = |config: &AppConfig| {
            config
                .window_options(None)
                .os_options
                .android
                .map(|android| android.color_mode)
        };
        for (requested, expected) in [
            (flui_engine::SurfaceColor::Srgb8, None),
            (
                flui_engine::SurfaceColor::WideGamut,
                Some(AndroidColorMode::WideColorGamut),
            ),
            (flui_engine::SurfaceColor::Hdr, Some(AndroidColorMode::Hdr)),
        ] {
            assert_eq!(
                mode(&AppConfig::new().surface_color(requested)),
                expected,
                "{requested:?}"
            );
        }
        let own = AppConfig::new()
            .surface_color(flui_engine::SurfaceColor::Hdr)
            .os_options(OsWindowOptions::default().android(
                AndroidWindowOptions::default().color_mode(AndroidColorMode::WideColorGamut),
            ));
        assert_eq!(mode(&own), Some(AndroidColorMode::WideColorGamut));
    }

    /// Each runtime the app builds records through a fresh tap from the
    /// configured factory, and only its own input.
    #[test]
    fn a_configured_input_tap_records_each_runtime_it_is_installed_on() {
        let seen: Arc<CrossThreadMutex<Vec<(usize, String)>>> =
            Arc::new(CrossThreadMutex::new(Vec::new()));
        let made = Arc::new(CrossThreadMutex::new(0_usize));
        let config = AppConfig::new().input_tap(InputTapFactory::new({
            let seen = Arc::clone(&seen);
            let made = Arc::clone(&made);
            move |_start: &crate::RecordingStart| {
                let index = {
                    let mut made = made.lock();
                    *made += 1;
                    *made
                };
                let seen = Arc::clone(&seen);
                Box::new(move |record: &InputRecord| {
                    if let InputRecord::Input(row) = record
                        && let HostInput::Platform(PlatformInput::Keyboard(key)) = &row.input
                    {
                        seen.lock().push((index, format!("{:?}", key.code)));
                    }
                })
            }
        }));
        let runtimes = [UiRuntime::for_test(), UiRuntime::for_test()];
        for runtime in &runtimes {
            config.install_input_tap(runtime);
        }
        for (runtime, code) in runtimes.iter().zip([Code::F1, Code::F2]) {
            runtime.enter(|runtime| {
                runtime.handle_input_addressed(
                    runtime.presentation_id(),
                    PlatformInput::Keyboard(KeyEventBuilder::new(code).build()),
                );
            });
        }
        assert_eq!(*seen.lock(), [(1, "F1".to_owned()), (2, "F2".to_owned())]);
    }
}
