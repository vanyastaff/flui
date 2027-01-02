//! Platform abstraction layer for FLUI
//!
//! This crate provides a complete platform abstraction for the FLUI framework,
//! enabling cross-platform UI development with a unified API.
//!
//! # Architecture
//!
//! The architecture is inspired by GPUI's platform layer:
//!
//! ```text
//! flui-platform         - Contracts: PlatformWindow, capability traits,
//!                             window/input and data-transfer vocabulary
//!                             (re-exported here)
//!
//! flui-native
//!   ├─ platform.rs          - Central Platform trait and HostPlatform<H>,
//!   │                         its one implementation
//!   ├─ host_window.rs       - HostWindow: PlatformWindow + accessibility
//!   ├─ host.rs              - A host's table: one type per position, and
//!   │                         Absent<F> for a position a platform lacks
//!   ├─ hosts/               - One table per host and its constructor
//!   ├─ owner/               - The owner thread (ADR-0039) and each platform's
//!   │                         loop: the capability, its signal, the panic
//!   │                         boundary, the one call point for handlers
//!   ├─ version/             - The OS version floors and gates (ADR-0244)
//!   │
//!   ├─ window/              - A feature each (ADR-0151 §10): its model beside
//!   ├─ input/                 one file per platform (windows, apple,
//!   ├─ text/                  android, web, linux, headless)
//!   ├─ display/
//!   ├─ clipboard/, drag/
//!   ├─ accessibility/
//!   ├─ haptics/
//!   ├─ preferences/
//!   ├─ lifecycle/
//!   │
//!   └─ storage/             - Where an application keeps its data
//! ```
//!
//! # Key Concepts
//!
//! ## Platform Trait
//!
//! The [`Platform`] trait is what every host offers, through its one
//! implementation [`HostPlatform`] over the host's table. It covers:
//!
//! - **Lifecycle**: `run` with the application's [`AppHandler`], `quit`, the
//!   exit policy and the session's end
//! - **Windows**: opening one, the window capabilities and frame insets
//! - **Displays and preferences**: the display snapshot and the system
//!   preferences
//! - **Data transfer**: the clipboard, the primary selection where the system
//!   has one, drag and drop
//! - **Launch and storage**: the launch values, the page origin on the web
//!   and the application's data store
//!
//! ## Platform Selection
//!
//! Use [`current_platform()`] to get the appropriate platform for the current
//! environment:
//!
//! ```rust,ignore
//! use flui_native::current_platform;
//!
//! let platform = current_platform()?;
//! // `App` implements `AppHandler`: its `ready` is the bootstrap.
//! platform.run(Rc::new(App::default()))?;
//! ```
//!
//! ## The headless host
//!
//! The headless host is a host whose every position is simulated in memory:
//! no display server, GPU or windowing system, for unit tests, CI and
//! benchmarks that do not render. It has no event loop of its own: `run`
//! runs the bootstrap and returns, and the test drives what follows.
//!
//! Every build runs it, as a `dyn Platform`; its type (`HeadlessPlatform`),
//! its window (`HeadlessHostWindow`), its doubles (`FakeTextInput`,
//! `FakeAccessibility`) and the handles a test drives it with (the other
//! `Headless*` types) are named at the crate root only with the `scripted`
//! feature.
//!
//! ### Direct Usage
//!
//! ```rust
//! use flui_native::{Platform, headless_platform};
//!
//! let platform = headless_platform();
//! assert_eq!(platform.name(), "Headless");
//! ```
//!
//! ### Environment Variable (Recommended for CI)
//!
//! Set `FLUI_HEADLESS=1` to force headless mode via [`current_platform()`]:
//!
//! ```bash
//! # Run tests in headless mode
//! FLUI_HEADLESS=1 cargo test
//!
//! # CI configuration
//! - name: Run tests
//!   run: cargo test
//!   env:
//!     FLUI_HEADLESS: 1
//! ```
//!
//! ```rust,ignore
//! use flui_native::current_platform;
//!
//! // The headless host when FLUI_HEADLESS=1
//! let platform = current_platform()?;
//! assert_eq!(platform.name(), "Headless");
//! ```
//!
//! ### What the headless host simulates
//!
//! - **Windows**: `open_window()` returns `HeadlessHostWindow`s, with no OS
//!   window behind them
//! - **Clipboard**: in memory; it reads back what the application wrote
//! - **Displays**: one display, 1920 by 1080 at scale 1, unless the platform
//!   is built `with_displays`
//! - **The owner thread**: like every host it is neither `Send` nor `Sync`, so
//!   each test builds its own platform on its own thread
//!
//! ### Example Test
//!
//! ```rust
//! use flui_native::headless_platform;
//! use flui_platform::{WindowExtent, WindowOptions};
//! use flui_foundation::geometry::Size;
//! use flui_platform::testing::RecordingWindowHandler;
//!
//! fn test_window_creation() {
//!     let platform = headless_platform();
//!
//!     let size = WindowExtent::try_new(Size::new(800.0, 600.0))
//!         .expect("800 × 600 is a finite, non-negative extent");
//!     let options = WindowOptions::default()
//!         .title("Test")
//!         .size(size)
//!         .visible(true);
//!
//!     let handler = RecordingWindowHandler::new();
//!     let window = platform
//!         .open_window(options, handler.clone())
//!         .expect("Failed to create window");
//!     // The handler's first input is the window's capability snapshot.
//!     assert!(!handler.inputs().is_empty());
//!     // No OS window stands behind it.
//! }
//! ```
//!
//! # Feature Flags
//!
//! - `default` (`desktop`): the native desktop backend for the target OS, on
//!   Linux the Wayland and X11 hosts (`wayland`, `x11`).
//! - `wayland`: on Linux, the native Wayland host (`WaylandPlatform`) and the
//!   client the display source reads the compositor's outputs with. `x11`: the
//!   native X11 host (`X11Platform`) and the display source's RandR client. On
//!   other targets they add nothing.
//! - `scripted`: the headless host's type, window, doubles and test controls
//!   at the crate root (ADR-0243). Not part of the release API.
//! - `testing`: `scripted`, and the `testing` module, test support for a
//!   native host's own windows (ADR-0243). Not part of the release API.
//!
//! Accessibility has no feature: Win32, AppKit, Wayland and X11
//! windows always hand out their operating system's AccessKit adapter. The
//! headless host runs in every build; naming its doubles takes `scripted`.
//!
//! # Input capabilities
//!
//! There is no per-platform capability constant (ADR-0213). A capability with
//! a handle answers through it (`PlatformWindow::haptics`, `text_input`); the
//! rest arrive per window as `PlatformInput::Capabilities`: first as a
//! snapshot, the first input of the handler the window was opened with,
//! delivered before the open returns, then as changes in order with the input
//! around them.

// Platform FFI is the sanctioned `unsafe` boundary of the workspace (Win32 /
// AppKit / UIKit / Android NDK / wasm-bindgen — `headless` has none). The
// crate does not opt the whole tree out of `unsafe_code = "warn"`: each FFI
// island carries its own `expect(unsafe_code)` where it is declared — the
// loops `owner::windows`, `owner::apple` and
// `owner::android::java_view`, and the platform files of the features that
// call the OS directly (`window::windows`, `input::windows`,
// `text::windows::tsf`, `display::apple::{macos, ios}`, `preferences::windows`
// and the like) — and the reading of the Windows build in `version::gate` is
// one item-level `expect`. A platform file's pure half forbids it. Every
// `unsafe` block and `unsafe impl` carries a `// SAFETY:` comment stating the
// invariant that makes it sound, and every `unsafe fn` a `# Safety` rustdoc
// section; the workspace's `clippy::undocumented_unsafe_blocks` holds the
// first on every target.
// Every public item is documented; keep it that way.
#![deny(missing_docs)]

pub(crate) mod accessibility;
// The typed Android SDK bindings `tools/android-sdk-bindings.sh` generates (ADR-0377 §5).
#[cfg(target_os = "android")]
mod android_sdk;
pub mod assets;
pub(crate) mod clipboard;
mod display;
mod display_connection;
pub(crate) mod drag;
pub mod error;
// The executor is named at the root (`NativeExecutor`).
#[cfg(not(target_arch = "wasm32"))]
mod executor;
pub mod fonts;
// The haptics models of every host. The backend conformance suite reads every
// backend's degradation table through this path (`tests/backend_conformance.rs`).
// Hidden, not API: the hosts of every target and that suite are its only users,
// and a private module would leave the tables other targets read unused here.
#[doc(hidden)]
pub mod haptics;
pub mod http;
// The host table (ADR-0151 §10): `HostPlatform<H>` is bounded by its `Host`, so
// the trait and its position traits are named by a public signature. Hidden, not
// an embedding API: nothing outside the crate can build a `HostPlatform`, and
// `tests/ui/host_table_names_every_position.rs` names the table to show that one
// missing a position does not compile.
#[cfg(all(test, not(target_arch = "wasm32")))]
mod hold;
#[doc(hidden)]
pub mod host;
mod host_window;
mod hosts;
// The input models of every host: the pointer assembly and the key rules that
// the backend conformance table and the native recordings in `tests/` decode
// through, the availability constants they assert, and the allocation test's own
// binary. Hidden, not API: only the hosts and those tests use it, and a private
// module would leave the models of other targets unused here. The event timeline,
// which the composition root stamps frames on, is named at the root.
#[doc(hidden)]
pub mod input;
pub use input::event_timestamp_ns;
#[cfg(any(target_arch = "wasm32", test))]
mod web_platform;
#[cfg(target_arch = "wasm32")]
pub use web_platform::web_client_platform;

// The identifier a host is started with (`CurrentHost::start_with`).
#[cfg(not(target_arch = "wasm32"))]
use flui_foundation::AppId;

// The native input journal (ADR-0215 §4): the recording codec, recorder and
// line capture that `flui-app` journals a served application's native layer
// with (`native_journal`), and the native recordings in `tests/` replay through.
// Hidden because its types are the recording format's, not an embedding API.
#[doc(hidden)]
pub mod journal;
mod lifecycle;
// An unpackaged Windows application's registration of its URL schemes and
// file types (ADR-0307 §4), which `flui-app` runs after the first frame; its
// rules run in the tests of every host.
#[cfg(windows)]
pub mod associations;
#[cfg(all(test, not(windows)))]
mod associations;
pub mod os;
// A page's script connections to the application, and the page's timer: the
// web's development-agent endpoint (ADR-0288 §6).
mod owner;
#[cfg(target_arch = "wasm32")]
pub mod page_export;
#[cfg(target_arch = "wasm32")]
pub mod page_start;
mod platform;
mod preferences;
#[cfg(any(windows, unix))]
mod process;
mod refused_links;
pub mod storage;
#[cfg(all(test, target_os = "windows"))]
mod table_test;
// The headless host's doubles and controls with `scripted`; the kit of the
// hosts' own tests with `testing` (ADR-0243).
#[cfg(any(test, feature = "scripted"))]
pub mod testing;
#[cfg(wayland_host)]
mod transfer;
// The text input models of every host. `host::Host` bounds its text position
// with `text::TextInput`, so a public signature names the trait, and the native
// recordings and the backend conformance table in `tests/` replay through the
// conformance models (`text::conformance`). Hidden, not an embedding API. The
// text sizing a window captures is named at the root.
#[doc(hidden)]
pub mod text;
pub use text::sizing::{
    CapturedTextSizing, TextSizingCaptureError, TextSizingCaptureState, capture_text_sizing,
};
mod version;
mod window;

// The acknowledgement a host waits for before it publishes a window it
// attached (a UIKit scene's), which the composition root completes.
pub use window::installation::{
    InstallationCancelled, PendingWindowInstallation, WindowInstallation,
};
// The typed lifecycle/service error taxonomy — `anyhow` is retired from
// this crate's public API (the window-open family lives with its
// capability types in `owner`).
pub use error::{BootstrapError, PlatformError, PlatformResult};
pub use host::{ExpiredClear, ExpiredEntry, NativeClipboard, NativePrimarySelection};
// Re-export executor types
#[cfg(not(target_arch = "wasm32"))]
pub use executor::NativeExecutor;
// Each host's platform: the one implementation of `Platform` over its table.
// The headless host runs as a `dyn Platform` (`FLUI_HEADLESS`, `headless_platform`);
// a test names its `HeadlessPlatform` through `testing`.
#[cfg(target_os = "ios")]
pub use hosts::IOSPlatform;
#[cfg(target_os = "macos")]
pub use hosts::MacOSPlatform;
pub use platform::HostPlatform;
// Web platform
#[cfg(target_arch = "wasm32")]
pub use hosts::WebPlatform;
// Desktop platforms. The native Linux hosts are built with the `wayland` and
// `x11` features (both in `desktop`); `current_platform` picks the session's.
#[cfg(wayland_host)]
pub use hosts::WaylandPlatform;
#[cfg(windows)]
pub use hosts::WindowsPlatform;
#[cfg(x11_host)]
pub use hosts::X11Platform;
// What a UIKit scene tells the composition root.
#[cfg(target_os = "ios")]
pub use owner::apple::ios::{IOSSceneAttachmentId, IOSSceneSessionId};
#[cfg(target_os = "ios")]
pub use window::apple::ios::IOSSceneEvent;
// The frame request a host stamps on the event clock (`owner/frame_timing.rs`).
pub use owner::frame_timing::{frame_request_aged, frame_request_now, frame_request_timed};
// The core host's own traits; the contract's names are imported from
// `flui_platform`, the accessibility capability from `flui_semantics::platform`.
// Each has this one path (ADR-0151 §9).
pub use host_window::HostWindow;
pub use platform::{AppHandler, ExitAnswer, Platform, QuitAnswer};
#[cfg(unix)]
pub use process::current_user_id;
#[cfg(windows)]
pub use process::current_user_sid;
#[cfg(any(windows, unix))]
pub use process::end_process;
pub use refused_links::RefusedLinks;
// The owner-thread capability (ADR-0039 §1): minted only by a backend,
// handed to `on_ready`, never re-exported with a public minting seam.
pub use owner::{
    MainWindowReceipt, OpenWindowError, OpenedWindow, OwnerPlatform, PendingWindow, PlatformProxy,
    ProxySendError, WaitError, WindowHandlerFactory, WindowOpen,
};

/// Get the current platform implementation
///
/// Automatically selects the correct platform based on the target OS at compile
/// time. This is the recommended way to obtain a platform instance in
/// cross-platform code.
///
/// # Detection Logic
///
/// The platform selection follows a two-stage process:
///
/// 1. **Runtime Environment Check** (executed first):
///    - Checks `FLUI_HEADLESS` environment variable
///    - If set to anything but empty or `0` (`headless_requested`), returns `HeadlessPlatform`
///      immediately; `0` and empty leave the choice to the target
///    - Bypasses all compile-time OS detection
///    - Used for CI/testing without GPU or display server
///
/// 2. **Compile-Time OS Detection** (if not headless):
///    - Uses Rust's `#[cfg]` attributes to select platform at compile time
///    - Selection order (first match wins):
///      - `cfg(windows)` → `WindowsPlatform`
///      - `cfg(target_os = "macos")` → `MacOSPlatform`
///      - `cfg(target_os = "linux")` → chosen at run time: `WaylandPlatform`
///        for a Wayland session and `X11Platform` for an X11 one
///      - `cfg(target_os = "android")` → an error: the Android host starts
///        over the Activity `android_main` is handed (`android_platform`)
///      - `cfg(target_os = "ios")` → `IOSPlatform`
///      - `cfg(target_arch = "wasm32")` → `WebPlatform`
///    - Conditional guards prevent multiple platforms being compiled
///    - Results in zero runtime overhead (selection happens at compile time)
///
/// # Environment Variables
///
/// - **FLUI_HEADLESS=1** (anything but empty or `0`): Forces headless mode for CI/testing
///   (overrides OS detection); `0` or empty leaves the choice to the target
///
/// # Platform Selection
///
/// - **Headless** (if `FLUI_HEADLESS=1`): Returns `HeadlessPlatform` - testing
///   mode
/// - **Windows**: Returns `WindowsPlatform` - fully implemented with Win32 API
/// - **macOS**: Returns `MacOSPlatform` - the native AppKit backend: windows,
///   input, clipboard, IME, displays, and a vsync-paced frame loop
/// - **Linux**: Returns `WaylandPlatform` when `WAYLAND_DISPLAY` names a
///   compositor, `X11Platform` when `DISPLAY` names an X server, and an error
///   for no session (ADR-0151 section 11).
/// - **Android**: Returns an error: the host needs the Activity, which the
///   system hands only to `android_main`; `android_platform(app)` starts it
/// - **iOS**: Returns `IOSPlatform` - the native UIKit backend: windows, touch
///   input, clipboard, displays, a `CADisplayLink` frame source, and the
///   background/foreground lifecycle (verified on a real simulator)
/// - **Web/WASM**: Returns `WebPlatform` - the browser backend: canvas
///   surfaces, DOM pointer/keyboard/wheel/touch input, text input, clipboard,
///   drag and drop, storage and the ARIA accessibility mirror
///
/// # Platform Status
///
/// Each host's supported capabilities, verification lane and open gaps are
/// recorded in `docs/platform-parity.md` (generated from
/// `crates/flui-native/platform-parity.toml`) and `docs/gaps.md`.
///
/// # Errors
///
/// Returns [`PlatformError::Init`] if:
/// - Platform initialization fails (e.g., COM failure on Windows)
/// - Platform is not supported (should not happen with cfg guards)
/// - It is called on Android, whose host starts over the Activity
///   (`android_platform`)
/// - Linux is reached with no display server its native hosts can connect
///   to, or with the session's host not built
///
/// # Examples
///
/// ```rust,ignore
/// use flui_native::current_platform;
///
/// // Get platform and run event loop
/// let platform = current_platform()?;
/// println!("Running on: {}", platform.name());
///
/// // `App` implements `AppHandler`: its `ready` is the bootstrap.
/// platform.run(Rc::new(App::default()))?;
/// ```
///
/// # Platform-Specific Code
///
/// What one OS offers beyond the window contract is an extension of
/// [`HostWindow`], which answers `None` for a window of another host:
///
/// ```rust,ignore
/// let platform = current_platform()?;
/// let window = platform.open_window(WindowOptions::default(), handler)?;
///
/// #[cfg(windows)]
/// {
///     use flui_native::os::windows::{WindowsBackdrop, WindowsWindowExt};
///     // A Win32 window's view; `None` under `FLUI_HEADLESS`.
///     if let Some(win32) = window.win32() {
///         win32.set_backdrop(WindowsBackdrop::Mica)?;
///     }
/// }
/// ```
pub fn current_platform() -> Result<Box<dyn Platform>, PlatformError> {
    current_host()?.start()
}

/// A host [`current_platform`] can start on this target, chosen by [`current_host`] before it
/// starts, so a caller can prepare for it first: a debug build's native journal names its
/// backend in each stream's header, and must be installed before the platform exists.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum CurrentHost {
    /// The headless host, which `FLUI_HEADLESS` selects.
    Headless,
    /// The native Win32 host.
    #[cfg(windows)]
    Windows,
    /// The native AppKit host.
    #[cfg(target_os = "macos")]
    MacOs,
    /// The native Wayland host.
    #[cfg(target_os = "linux")]
    Wayland,
    /// The native X11 host.
    #[cfg(target_os = "linux")]
    X11,
    /// The native UIKit host.
    #[cfg(target_os = "ios")]
    Ios,
    /// The page host.
    #[cfg(target_arch = "wasm32")]
    Web,
}

/// The host [`current_platform`] starts in this session, without starting it: the headless
/// host under `FLUI_HEADLESS`, else the target's native host (on Linux, the one the session's
/// environment names among those built).
///
/// # Errors
///
/// [`PlatformError::Init`] when this session has no host [`current_platform`] can start: a
/// Linux session with no display server or none whose host is built, Android (whose host
/// `android_platform` starts from `android_main`), or an unsupported target.
pub fn current_host() -> Result<CurrentHost, PlatformError> {
    if headless_requested(std::env::var_os("FLUI_HEADLESS").as_deref()) {
        tracing::info!("FLUI_HEADLESS detected, using headless platform");
        return Ok(CurrentHost::Headless);
    }

    #[cfg(windows)]
    {
        Ok(CurrentHost::Windows)
    }

    #[cfg(target_os = "macos")]
    {
        Ok(CurrentHost::MacOs)
    }

    #[cfg(target_os = "linux")]
    {
        let built = LinuxHosts {
            wayland: cfg!(feature = "wayland"),
            x11: cfg!(feature = "x11"),
        };
        match choose_linux_host(&display::linux::protocol::Environment::current(), built) {
            Ok(LinuxHost::Wayland) => Ok(CurrentHost::Wayland),
            Ok(LinuxHost::X11) => Ok(CurrentHost::X11),
            Err(message) => Err(PlatformError::Init { message }),
        }
    }

    #[cfg(target_os = "android")]
    {
        // The Android host needs the Activity, which the system hands only to
        // `android_main`: `android_platform(app)` starts it.
        Err(PlatformError::Init {
            message: "On Android, start the platform with `flui_native::android_platform(app)` \
                      from android_main() instead of current_platform()"
                .to_string(),
        })
    }

    #[cfg(target_os = "ios")]
    {
        Ok(CurrentHost::Ios)
    }

    #[cfg(target_arch = "wasm32")]
    {
        Ok(CurrentHost::Web)
    }

    #[cfg(not(any(
        windows,
        apple_host,
        target_os = "linux",
        target_os = "android",
        target_arch = "wasm32"
    )))]
    {
        Err(PlatformError::Init {
            message: "Unsupported platform - no platform implementation available for this target"
                .to_string(),
        })
    }
}

/// Whether `FLUI_HEADLESS`, read as `value`, selects the headless host. The one rule: unset,
/// empty or `0` is off; any other value is on, `false` and `no` included (no word list).
fn headless_requested(value: Option<&std::ffi::OsStr>) -> bool {
    value.is_some_and(|value| !value.is_empty() && value != "0")
}

/// What [`CurrentHost::start_single`] does with a launch that finds the application running.
#[cfg(feature = "single-instance")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[expect(
    clippy::exhaustive_enums,
    reason = "a launch either is the running instance's to take or runs"
)]
pub enum WhenRunning {
    /// Hands it what it opens, and ends: a person's launch.
    HandOn,
    /// Leaves the running instance alone and runs beside it, without the name: the launch of a
    /// program that needs this very process, as a test's driver does.
    RunBeside,
}

/// What [`CurrentHost::start_single`] found: this process is the application's one instance and
/// its host started, or another process is and took this launch.
#[cfg(feature = "single-instance")]
#[expect(
    clippy::exhaustive_enums,
    reason = "a launch either starts its host or hands itself to the running instance"
)]
pub enum HostStart {
    /// This process is the application's instance: its host started.
    Started(Box<dyn Platform>),
    /// Another process of the application runs in this user session and took what this launch
    /// opens: this process starts no host and ends, as GApplication's second instance does.
    Forwarded,
    /// Another process of the application runs in this user session and took this launch, but
    /// does not open these links of it: this process starts no host and ends as a failure, so
    /// whoever started it learns what the running instance alone would have known.
    Refused(RefusedLinks),
}

#[cfg(feature = "single-instance")]
impl std::fmt::Debug for HostStart {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Started(platform) => f.debug_tuple("Started").field(&platform.name()).finish(),
            Self::Forwarded => f.write_str("Forwarded"),
            Self::Refused(refused) => f.debug_tuple("Refused").field(refused).finish(),
        }
    }
}

impl CurrentHost {
    /// Starts this host without an application: tests, headless, tools.
    ///
    /// Off the browser it runs its IO on a runtime of its own
    /// (`NativeExecutor::own`); the browser host runs no IO and takes none.
    ///
    /// # Errors
    ///
    /// [`PlatformError::Init`] when the host fails to start (e.g., COM failure on Windows, no
    /// connection to the display server).
    pub fn start(self) -> Result<Box<dyn Platform>, PlatformError> {
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.launch(NativeExecutor::own(), None, None)
        }
        #[cfg(target_arch = "wasm32")]
        {
            self.launch()
        }
    }

    /// Starts this host, running its IO (the Linux session sources and the Wayland title fonts) on
    /// `executor`'s runtime (ADR-0327 §3). An application passes its execution services' IO
    /// runtime, so the process runs one IO pool.
    ///
    /// `app_id` is the application's identifier, when it declared one: a Linux window carries it
    /// as its Wayland app id and its X11 `WM_CLASS` (and `_GTK_APPLICATION_ID`), which the
    /// desktop entry `flui build` installs as `<app_id>.desktop` names as its `StartupWMClass`,
    /// so the shell shows the entry's name and icon for the window and groups it under its
    /// launcher. Without one a Linux window carries its executable's file stem. The other hosts
    /// take the application's identity from its package (the bundle, the APK, the page) and
    /// ignore it.
    ///
    /// # Errors
    ///
    /// [`PlatformError::Init`] when the host fails to start (e.g., COM failure on Windows, no
    /// connection to the display server).
    #[cfg(not(target_arch = "wasm32"))]
    pub fn start_with(
        self,
        executor: NativeExecutor,
        app_id: Option<&AppId>,
    ) -> Result<Box<dyn Platform>, PlatformError> {
        self.launch(executor, None, app_id)
    }

    /// What this process was launched with under `key`, for what is decided before the host starts.
    /// The started host answers the same ([`Platform::launch_value`]).
    #[cfg(all(
        feature = "single-instance",
        not(any(target_os = "android", target_os = "ios", target_arch = "wasm32"))
    ))]
    #[must_use]
    pub fn launch_value(self, key: flui_platform::LaunchKey) -> Option<String> {
        host::environment_launch_value(key)
    }

    /// Starts this host, as [`start_with`](Self::start_with) does with `app_id`, for an
    /// application that runs as one instance per user session, named by `app_id`.
    ///
    /// On Wayland and X11 the first process owns `app_id` on the session bus and serves
    /// `org.freedesktop.Application` there, as GApplication does; on Windows it holds a mutex and
    /// serves a named pipe, both named by `app_id` and the session and granted to the current
    /// user alone. A later launch hands it what it opens, as
    /// [`Launch::Running`](flui_platform::Launch::Running), with its launcher's activation token
    /// (Linux) or its right to the foreground (Windows), and ends ([`HostStart::Forwarded`], or
    /// [`HostStart::Refused`] where the application does not open a link of it), or,
    /// where `when_running` says so, leaves it alone and starts beside it. A
    /// session that cannot keep one instance is warned about and the host starts as an instance
    /// of its own, so the launch is never lost. macOS, iOS and Android keep one instance
    /// themselves, and each page on the Web is an application of its own: there the host starts
    /// as [`start_with`](Self::start_with) starts it.
    ///
    /// # Errors
    ///
    /// [`PlatformError::Init`] when the host fails to start, as [`start_with`](Self::start_with).
    #[cfg(all(feature = "single-instance", not(target_arch = "wasm32")))]
    pub fn start_single(
        self,
        executor: NativeExecutor,
        app_id: &AppId,
        when_running: WhenRunning,
    ) -> Result<HostStart, PlatformError> {
        let identified = Some(app_id);
        #[cfg(linux_host)]
        if matches!(self, Self::Wayland | Self::X11) {
            use owner::linux::single_instance::{self, Claim, ForwardedLaunch};

            // An application id is a D-Bus well-known name as it is.
            let bus_name = app_id.as_str();
            let hands_on = when_running == WhenRunning::HandOn;
            // `Some(None)` opens more than the running instance would take.
            let launch = hands_on.then(|| {
                owner::launch_arguments::handed_on(owner::launch_arguments::process_arguments())
                    .map(|opened| {
                        ForwardedLaunch::of_launch(
                            opened,
                            single_instance::launch_token(
                                std::env::var_os("XDG_ACTIVATION_TOKEN"),
                                std::env::var_os("DESKTOP_STARTUP_ID"),
                            ),
                        )
                    })
                    .filter(ForwardedLaunch::fits)
            });
            let too_much = matches!(launch, Some(None));
            let instance = match single_instance::claim(&executor, None, bus_name, launch.flatten())
            {
                Ok(Claim::First(instance)) => Some(instance),
                Ok(Claim::Forwarded(refused)) if refused.is_empty() => {
                    tracing::info!(bus_name, "another instance took this launch");
                    return Ok(HostStart::Forwarded);
                }
                Ok(Claim::Forwarded(refused)) => {
                    tracing::warn!(
                        bus_name,
                        links = refused.len(),
                        reasons = %refused,
                        "another instance took this launch and does not open links of it"
                    );
                    return Ok(HostStart::Refused(refused));
                }
                Ok(Claim::Held) if too_much => {
                    tracing::warn!(
                        bus_name,
                        "what this launch opens is more than the running instance takes: this one runs \
                         beside it"
                    );
                    None
                }
                Ok(Claim::Held) => {
                    tracing::info!(bus_name, "another instance runs: this one runs beside it");
                    None
                }
                Err(error) => {
                    tracing::warn!(
                        %error,
                        bus_name,
                        "the session bus cannot keep one instance: this one runs on its own"
                    );
                    None
                }
            };
            return self
                .launch(executor, instance, identified)
                .map(HostStart::Started);
        }
        #[cfg(windows)]
        if self == Self::Windows {
            use owner::windows::single_instance::{self, Claim, ForwardedLaunch};

            // An application id holds no character a mutex or pipe name reserves.
            let name = app_id.as_str();
            let hands_on = when_running == WhenRunning::HandOn;
            // `Some(None)` opens more than the running instance would take.
            let launch = hands_on.then(|| {
                owner::launch_arguments::handed_on(owner::launch_arguments::process_arguments())
                    .map(ForwardedLaunch::of_launch)
                    .filter(|launch| launch.encode().is_some())
            });
            let too_much = matches!(launch, Some(None));
            let instance = match single_instance::claim(&executor, name, launch.flatten().as_ref())
            {
                Ok(Claim::First(instance)) => Some(instance),
                Ok(Claim::Forwarded(refused)) if refused.is_empty() => {
                    tracing::info!(name, "another instance took this launch");
                    return Ok(HostStart::Forwarded);
                }
                Ok(Claim::Forwarded(refused)) => {
                    tracing::warn!(
                        name,
                        links = refused.len(),
                        reasons = %refused,
                        "another instance took this launch and does not open links of it"
                    );
                    return Ok(HostStart::Refused(refused));
                }
                Ok(Claim::Held) if too_much => {
                    tracing::warn!(
                        name,
                        "what this launch opens is more than the running instance takes: this one runs \
                         beside it"
                    );
                    None
                }
                Ok(Claim::Held) => {
                    tracing::info!(name, "another instance runs: this one runs beside it");
                    None
                }
                Err(error) => {
                    tracing::warn!(
                        %error,
                        name,
                        "the session cannot keep one instance: this one runs on its own"
                    );
                    None
                }
            };
            return self
                .launch(executor, instance, identified)
                .map(HostStart::Started);
        }
        let _ = when_running;
        self.launch(executor, None, identified)
            .map(HostStart::Started)
    }

    /// The host, built on `executor` where it runs IO, its Linux and unpackaged Windows windows
    /// carrying `app_id`. The browser host has no tokio runtime and takes none.
    #[allow(
        clippy::unnecessary_wraps,
        reason = "a target whose only hosts cannot fail to start still answers through `start`'s `Result`"
    )]
    fn launch(
        self,
        #[cfg(not(target_arch = "wasm32"))] executor: NativeExecutor,
        #[cfg(not(target_arch = "wasm32"))] instance: Option<InstanceClaim>,
        #[cfg(not(target_arch = "wasm32"))] app_id: Option<&AppId>,
    ) -> Result<Box<dyn Platform>, PlatformError> {
        #[cfg(not(any(target_os = "linux", target_arch = "wasm32")))]
        let _ = executor;
        #[cfg(not(any(target_os = "linux", windows, target_arch = "wasm32")))]
        let _ = (instance, app_id);
        match self {
            Self::Headless => Ok(Box::new(hosts::HeadlessPlatform::new())),
            #[cfg(windows)]
            Self::Windows => {
                if let Some(id) = app_id {
                    owner::windows::set_process_app_id(id);
                }
                Ok(Box::new(WindowsPlatform::try_new_with(instance, app_id)?))
            }
            #[cfg(target_os = "macos")]
            Self::MacOs => Ok(Box::new(MacOSPlatform::try_new()?)),
            #[cfg(target_os = "linux")]
            Self::Wayland | Self::X11 => {
                let platform = if self == Self::Wayland {
                    start_wayland(executor, instance, app_id)
                } else {
                    start_x11(executor, instance, app_id)
                }?;
                tracing::info!(host = platform.name(), "the session's native host started");
                Ok(platform)
            }
            #[cfg(target_os = "ios")]
            Self::Ios => Ok(Box::new(IOSPlatform::try_new()?)),
            #[cfg(target_arch = "wasm32")]
            Self::Web => Ok(Box::new(WebPlatform::try_new()?)),
        }
    }

    /// The backend this host journals as, in a native recording's header (ADR-0215 §4).
    #[cfg(any(all(debug_assertions, feature = "native-capture"), feature = "testing"))]
    #[must_use]
    pub const fn backend(self) -> journal::codec::Backend {
        use journal::codec::Backend;
        match self {
            Self::Headless => Backend::Headless,
            #[cfg(windows)]
            Self::Windows => Backend::Win32,
            #[cfg(target_os = "macos")]
            Self::MacOs => Backend::AppKit,
            #[cfg(target_os = "linux")]
            Self::Wayland => Backend::Wayland,
            #[cfg(target_os = "linux")]
            Self::X11 => Backend::X11,
            #[cfg(target_os = "ios")]
            Self::Ios => Backend::UiKit,
            #[cfg(target_arch = "wasm32")]
            Self::Web => Backend::Web,
        }
    }
}

/// The name a Linux host's process owns on the session bus while it is its application's one
/// instance (`CurrentHost::start_single`, with the `single-instance` feature).
#[cfg(linux_host)]
type InstanceClaim = owner::linux::single_instance::FirstInstance;

/// The mutex and pipe a Windows process holds while it is its application's one instance in the
/// session (`CurrentHost::start_single`, with the `single-instance` feature).
#[cfg(windows)]
type InstanceClaim = owner::windows::single_instance::FirstInstance;

/// No host of this build keeps one instance itself.
#[cfg(not(any(linux_host, windows, target_arch = "wasm32")))]
type InstanceClaim = std::convert::Infallible;

/// The native Wayland host, as [`current_platform`] starts it.
#[cfg(wayland_host)]
fn start_wayland(
    executor: NativeExecutor,
    instance: Option<InstanceClaim>,
    app_id: Option<&AppId>,
) -> Result<Box<dyn Platform>, PlatformError> {
    Ok(Box::new(WaylandPlatform::try_new_with(
        executor, instance, app_id,
    )?))
}

/// A build without the Wayland host never chooses it.
#[cfg(all(target_os = "linux", not(wayland_host)))]
fn start_wayland(
    _executor: NativeExecutor,
    _instance: Option<InstanceClaim>,
    _app_id: Option<&AppId>,
) -> Result<Box<dyn Platform>, PlatformError> {
    Err(PlatformError::Init {
        message: "the Wayland host is not built".to_owned(),
    })
}

/// The native X11 host, as [`current_platform`] starts it.
#[cfg(x11_host)]
fn start_x11(
    executor: NativeExecutor,
    instance: Option<InstanceClaim>,
    app_id: Option<&AppId>,
) -> Result<Box<dyn Platform>, PlatformError> {
    Ok(Box::new(X11Platform::try_new_with(
        executor, instance, app_id,
    )?))
}

/// A build without the X11 host never chooses it.
#[cfg(all(target_os = "linux", not(x11_host)))]
fn start_x11(
    _executor: NativeExecutor,
    _instance: Option<InstanceClaim>,
    _app_id: Option<&AppId>,
) -> Result<Box<dyn Platform>, PlatformError> {
    Err(PlatformError::Init {
        message: "the X11 host is not built".to_owned(),
    })
}

/// The Linux hosts a build carries.
#[cfg(any(target_os = "linux", test))]
#[derive(Debug, Clone, Copy)]
struct LinuxHosts {
    /// The native Wayland host (`wayland`).
    wayland: bool,
    /// The native X11 host (`x11`).
    x11: bool,
}

/// A Linux host [`current_platform`] can start.
#[cfg(any(target_os = "linux", test))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LinuxHost {
    /// The native Wayland host.
    Wayland,
    /// The native X11 host.
    X11,
}

/// The host [`current_platform`] starts on Linux, chosen at run time from the
/// session `environment` names, by the one rule every Linux connection to a
/// compositor follows (`display::linux::protocol`), and the hosts the build
/// carries.
///
/// A Wayland session gets the native Wayland host and an X11 session the
/// native X11 host; a Wayland session that also names an X server gets the
/// X11 host when only that one is built (ADR-0151 §11).
#[cfg(any(target_os = "linux", test))]
fn choose_linux_host(
    environment: &display::linux::protocol::Environment,
    built: LinuxHosts,
) -> Result<LinuxHost, String> {
    use display::linux::protocol::Protocol;

    let set = |value: &Option<String>| value.as_deref().is_some_and(|text| !text.is_empty());
    match Protocol::from_environment(environment) {
        Some(Protocol::Wayland) if built.wayland => Ok(LinuxHost::Wayland),
        // A Wayland session that serves X11 clients too (Xwayland), with only
        // the X11 host built.
        Some(Protocol::Wayland) if built.x11 && set(&environment.display) => Ok(LinuxHost::X11),
        Some(Protocol::X11) if built.x11 => Ok(LinuxHost::X11),
        None if set(&environment.wayland_socket) => Err(
            "only WAYLAND_SOCKET is set: the Wayland host connects to the socket WAYLAND_DISPLAY \
             names, as its display source does"
                .to_owned(),
        ),
        Some(Protocol::Wayland) => Err(
            "the session is Wayland and the Wayland host is not built: enable the `wayland` \
             feature (part of `desktop`)"
                .to_owned(),
        ),
        Some(Protocol::X11) => Err(
            "the session is X11 and the X11 host is not built: enable the `x11` feature (part of \
             `desktop`)"
                .to_owned(),
        ),
        None => Err(
            "neither WAYLAND_DISPLAY names a socket nor DISPLAY is set: there is no display server \
             to open windows on (FLUI_HEADLESS=1 selects the headless host)"
                .to_owned(),
        ),
    }
}

/// Create a headless platform for testing
///
/// This is a convenience function for tests. Prefer using this over
/// `current_platform()` in test code for clarity.
///
/// # Example
///
/// ```rust
/// use flui_native::headless_platform;
///
/// let platform = headless_platform();
/// assert_eq!(platform.name(), "Headless");
/// ```
pub fn headless_platform() -> Box<dyn Platform> {
    Box::new(hosts::HeadlessPlatform::new())
}

/// What the Android host hands the runner at start ([`android_platform`]).
#[cfg(target_os = "android")]
#[non_exhaustive]
pub struct AndroidStart {
    /// The platform over the Activity.
    pub platform: Box<dyn Platform>,
    /// The bridge of that Activity, which the composition root installs in
    /// its `HostBridge` for capability providers (`ProviderContext::activity`,
    /// ADR-0154 §9) while the platform runs. Every Android platform has one:
    /// one whose `FluiHost` cannot give it an epoch does not start.
    pub activity: std::rc::Rc<dyn flui_platform::capability::ActivityBridge>,
}

#[cfg(target_os = "android")]
impl std::fmt::Debug for AndroidStart {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AndroidStart").finish_non_exhaustive()
    }
}

/// The Android platform over the Activity the system handed `android_main`.
///
/// The one public item of the core host that names an `android-activity`
/// type: the system hands the Activity only to the application's
/// `android_main`, and the composition root passes it on here, as the
/// `android_main` that `#[flui::main]` writes hands it to the run (ADR-0151 §8). Nothing the platform
/// hands back names it.
///
/// ```rust,ignore
/// #[unsafe(no_mangle)]
/// fn android_main(app: android_activity::AndroidApp) {
///     let platform = flui_native::android_platform(app)
///         .expect("API level at FLUI's floor")
///         .platform;
///     // `App` implements `AppHandler`: its `ready` is the bootstrap.
///     let _ = platform.run(Rc::new(App::default()));
/// }
/// ```
///
/// Beside the platform comes the bridge of the Activity it runs in
/// ([`AndroidStart::activity`]). It is the Android host's alone, so it is no
/// position of the host table and no method of [`Platform`].
///
/// # Errors
///
/// [`PlatformError::UnsupportedOs`] on an API level below FLUI's floor, as a
/// second line behind the APK's `minSdk` (ADR-0244 §3);
/// [`PlatformError::HostProtocol`] and [`PlatformError::Init`] when the APK's
/// Java classes come from another FLUI version, are missing, or the manifest
/// names another Activity than `dev.flui.platform.FluiActivity` (ADR-0255);
/// [`PlatformError::SecondActivity`] over an instance that does not run FLUI,
/// which [`android_hands_over`] tells before anything starts (ADR-0366).
#[cfg(target_os = "android")]
pub fn android_platform(app: android_activity::AndroidApp) -> Result<AndroidStart, PlatformError> {
    let platform = HostPlatform::<hosts::android::Android>::try_new(app)?;
    let activity = platform.owner().activity();
    Ok(AndroidStart {
        platform: Box::new(platform),
        activity,
    })
}

/// Whether the Activity the system handed `android_main` is an instance that
/// does not run FLUI (ADR-0366): a process runs one platform, in a task of
/// its own application, and any other `FluiActivity` instance forwards what
/// it was opened with there and finishes. An entry that asks this first
/// starts none of the application for such an instance, so its `android_main`
/// returns at once and its destruction waits for nothing. `false` where the
/// APK's classes cannot be read or are another version's: [`android_platform`]
/// then refuses the start and says why.
#[cfg(target_os = "android")]
#[must_use]
pub fn android_hands_over(app: &android_activity::AndroidApp) -> bool {
    owner::android::java_host::hands_over(app)
}

#[cfg(test)]
mod linux_host_tests {
    use super::{LinuxHost, LinuxHosts, choose_linux_host};
    use crate::display::linux::protocol::Environment;

    fn session(wayland: &str, socket: &str, display: &str) -> Environment {
        let some = |text: &str| Some(text.to_owned());
        Environment {
            wayland_display: some(wayland),
            wayland_socket: some(socket),
            display: some(display),
            runtime_dir: some("/run/user/1000"),
        }
    }

    /// The Linux host is chosen at run time from the session: the native host
    /// of the session's protocol (the X11 host for a Wayland session that
    /// names an X server too, when only that one is built), and an error that
    /// says what is missing where none fits. An inherited descriptor
    /// (`WAYLAND_SOCKET`) is no socket the host and its display source can
    /// both connect to.
    #[test]
    fn the_linux_host_follows_the_session() {
        let hosts = |wayland, x11| LinuxHosts { wayland, x11 };
        let native = hosts(true, true);
        let only_wayland = hosts(true, false);
        let only_x11 = hosts(false, true);
        let none = hosts(false, false);
        let wayland = session("wayland-0", "", ":0");
        let wayland_alone = session("wayland-0", "", "");
        let x11 = session("", "", ":0");
        for (case, environment, built, chosen) in [
            ("Wayland", &wayland, native, LinuxHost::Wayland),
            (
                "Wayland, X11 alone built",
                &wayland,
                only_x11,
                LinuxHost::X11,
            ),
            ("X11", &x11, native, LinuxHost::X11),
            ("X11, X11 alone built", &x11, only_x11, LinuxHost::X11),
        ] {
            assert_eq!(choose_linux_host(environment, built), Ok(chosen), "{case}");
        }
        for (case, environment, built) in [
            ("X11, the host not built", &x11, only_wayland),
            (
                "Wayland with no X server, X11 alone built",
                &wayland_alone,
                only_x11,
            ),
            ("no session", &session("", "", ""), native),
            (
                "only an inherited descriptor",
                &session("", "7", ""),
                native,
            ),
            ("Wayland, no host built", &wayland, none),
        ] {
            assert!(choose_linux_host(environment, built).is_err(), "{case}");
        }
    }
}
