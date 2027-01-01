//! [`WindowSpec`], the window a scenario fixes, and [`TestWindow`], the window a
//! [`Tester`](super::Tester) mounts its view in.

use flui_foundation::geometry::{DevicePixelRatio, EdgeInsets};
use flui_layer::testing::{Present, RasterizeError};
use flui_platform::popup::PopupArea;
use flui_platform::text::store::SelectionUi;
use flui_platform::{InvalidInsets, SoftKeyboard, TargetPlatform, WindowInsets};
use flui_protocol::geometry::LogicalInsets;
use flui_protocol::session::Placement;
use flui_protocol::window::Environment;
use flui_runtime::agent::wire_platform;
use flui_runtime::owner_turn::CloseRequestHandler;
use flui_view::navigation::OpenDeclarations;

use crate::host::window_renderer::OpenRenderer;
use crate::host::{AppRegistrations, HeadlessWindow};
use flui_platform::testing::{MemoryStorage, ScriptedActivity};

/// Two device pixels per logical pixel, checked when it is compiled.
const TWO: DevicePixelRatio = match DevicePixelRatio::try_new(2.0) {
    Some(ratio) => ratio,
    None => panic!("BUG: 2 is within a screen's ratios"),
};

/// Three device pixels per logical pixel, checked when it is compiled.
const THREE: DevicePixelRatio = match DevicePixelRatio::try_new(3.0) {
    Some(ratio) => ratio,
    None => panic!("BUG: 3 is within a screen's ratios"),
};

/// The window a scenario fixes (ADR-0400 §1): its logical size, its scale factor, the platform
/// whose conventions the application follows, and the safe area the platform reserves on it.
///
/// A headless tester builds its window to it. A preset is a device's documented screen; a test
/// that needs a notch or a platform's conventions says so with [`safe_area`](Self::safe_area)
/// and [`platform`](Self::platform), which no preset sets.
///
/// The counterpart in Flutter 3.50.1 is what a `flutter_test` author sets on `tester.view`
/// (`physicalSize`, `devicePixelRatio`, `viewPadding`) and `debugDefaultTargetPlatformOverride`;
/// here the window is fixed before the mount, so no frame runs at another size or scale.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WindowSpec {
    width: u32,
    height: u32,
    scale: DevicePixelRatio,
    platform: Option<TargetPlatform>,
    /// The safe area alone, checked where it was given: no keyboard, no system gestures.
    insets: WindowInsets,
}

impl WindowSpec {
    /// A window of `width` by `height` logical pixels at scale factor 1, following no
    /// platform's conventions, with no safe area.
    #[must_use]
    pub const fn new(width: u32, height: u32) -> Self {
        Self {
            width,
            height,
            scale: DevicePixelRatio::ONE,
            platform: None,
            insets: WindowInsets::ZERO,
        }
    }

    /// A phone's portrait screen: 393 by 852 points at 3 device pixels each, the iPhone 15's,
    /// as Apple's Human Interface Guidelines list its screen ("Layout", device screen sizes).
    #[must_use]
    pub const fn phone() -> Self {
        Self::new(393, 852).scale(THREE)
    }

    /// A laptop's screen: 1440 by 900 points at 2 device pixels each, the default scaled
    /// resolution of the MacBook Air (M1, 2020)'s 2560 by 1600 panel, as Apple's technical
    /// specifications of that model list it.
    #[must_use]
    pub const fn desktop() -> Self {
        Self::new(1440, 900).scale(TWO)
    }

    /// Open at `scale` device pixels per logical pixel; the logical size stays.
    #[must_use]
    pub const fn scale(mut self, scale: DevicePixelRatio) -> Self {
        self.scale = scale;
        self
    }

    /// Follow `platform`'s conventions (chords, handles, menus, transitions) instead of the
    /// platform-neutral ones a headless window follows.
    #[must_use]
    pub const fn platform(mut self, platform: TargetPlatform) -> Self {
        self.platform = Some(platform);
        self
    }

    /// Reserve `safe_area` on the window's edges, in logical pixels, as a notch, a status bar
    /// or a home indicator does: the application reads it as its `MediaQuery`'s view padding.
    ///
    /// # Panics
    ///
    /// When an edge of `safe_area` is not finite or is negative;
    /// [`try_safe_area`](Self::try_safe_area) answers that instead.
    #[must_use]
    pub fn safe_area(self, safe_area: EdgeInsets) -> Self {
        self.try_safe_area(safe_area)
            .expect("finite, non-negative safe-area edges; try_safe_area answers others")
    }

    /// [`safe_area`](Self::safe_area) for edges that may not be a safe area.
    ///
    /// # Errors
    ///
    /// [`InvalidInsets`] when an edge of `safe_area` is not finite or is negative.
    pub fn try_safe_area(mut self, safe_area: EdgeInsets) -> Result<Self, InvalidInsets> {
        self.insets = WindowInsets::ZERO.try_with_safe_area(safe_area)?;
        Ok(self)
    }
}

/// How far, in logical pixels, a window's size or a safe-area edge may be from the spec's and
/// still be it: half a pixel, what an OS that rounds a surface to whole device pixels moves it by.
const LENGTH_TOLERANCE: f64 = 0.5;

/// How far a window's scale may be from the spec's: an OS reports a scale such as 1.2 as a ratio
/// of integers.
const SCALE_TOLERANCE: f64 = 1e-3;

impl WindowSpec {
    /// Whether a window must follow one platform's conventions to be the one described.
    pub(super) const fn names_a_platform(&self) -> bool {
        self.platform.is_some()
    }

    /// What the window at `placement`, in `environment`, has otherwise than this spec fixes it, a
    /// line for each
    /// fact; empty when it is the window the spec describes. A spec that names no platform is
    /// met by any, and a fact it fixes that the window does not say is a difference: it cannot
    /// be held.
    pub(super) fn differences(
        &self,
        placement: &Placement,
        environment: Option<&Environment>,
    ) -> Vec<String> {
        let mut differences = Vec::new();
        let (width, height) = (f64::from(self.width), f64::from(self.height));
        let size = placement.size;
        if !near(size.width, width, LENGTH_TOLERANCE)
            || !near(size.height, height, LENGTH_TOLERANCE)
        {
            differences.push(format!(
                "its size is {} x {}, not {width} x {height}",
                size.width, size.height
            ));
        }
        let scale = self.scale.get();
        if !near(placement.scale, scale, SCALE_TOLERANCE) {
            differences.push(format!("its scale is {}, not {scale}", placement.scale));
        }
        let followed = environment.and_then(|environment| environment.platform);
        if let Some(platform) = self.platform
            && followed != wire_platform(platform)
        {
            let shown = followed.map_or_else(
                || "it does not say whose conventions it follows".to_owned(),
                |shown| format!("it follows the conventions of {}", shown.name()),
            );
            differences.push(format!("{shown}, not of {}", platform.as_str()));
        }
        let reserved = self.insets.safe_area();
        let reserved =
            LogicalInsets::new(reserved.top, reserved.right, reserved.bottom, reserved.left);
        if !near_insets(placement.safe_area.unwrap_or_default(), reserved) {
            let shown = placement.safe_area.map_or_else(
                || "it does not say its safe area".to_owned(),
                |safe| format!("its safe area is {}", edges(safe)),
            );
            differences.push(format!("{shown}, not {}", edges(reserved)));
        }
        differences
    }
}

fn near(left: f64, right: f64, tolerance: f64) -> bool {
    (left - right).abs() <= tolerance
}

fn near_insets(left: LogicalInsets, right: LogicalInsets) -> bool {
    near(left.top, right.top, LENGTH_TOLERANCE)
        && near(left.right, right.right, LENGTH_TOLERANCE)
        && near(left.bottom, right.bottom, LENGTH_TOLERANCE)
        && near(left.left, right.left, LENGTH_TOLERANCE)
}

/// `insets` edge by edge, in the order CSS names them.
fn edges(insets: LogicalInsets) -> String {
    format!(
        "top {}, right {}, bottom {}, left {}",
        insets.top, insets.right, insets.bottom, insets.left
    )
}

impl Default for WindowSpec {
    /// 800 by 600 logical pixels at scale factor 1, as `flutter_test` sizes its surface.
    fn default() -> Self {
        Self::new(800, 600)
    }
}

/// The window a [`Tester`](super::Tester) mounts its view in: the [`WindowSpec`] it is built to,
/// the storage its documents are kept in, and the capability providers the application
/// registers.
#[derive(Clone)]
pub struct TestWindow {
    spec: WindowSpec,
    /// The soft keyboard the window opens under ([`TestWindow::keyboard`]).
    keyboard: SoftKeyboard,
    /// Whether the window plays a browser's page ([`TestWindow::in_browser`]).
    pub(crate) in_browser: bool,
    pub(crate) storage: WindowStorage,
    pub(crate) registrations: AppRegistrations,
    pub(crate) close_request_handler: Option<CloseRequestHandler>,
    /// What the application declares it opens ([`TestWindow::opens`]).
    pub(crate) declarations: OpenDeclarations,
    /// The URL the platform launched it with ([`TestWindow::launched_with`]).
    pub(crate) launch_url: Option<String>,
    /// Where the window's popups go ([`TestWindow::popups`]).
    popups: Option<PopupArea>,
    /// The system has a menu bar ([`TestWindow::system_menu_bar`]).
    has_menu_bar: bool,
    /// What opens the renderer its frames are drawn by ([`TestWindow::drawn_by`]).
    pub(crate) renderer: Option<OpenRenderer>,
    /// The system shows views of its own in the window ([`TestWindow::native_views`]).
    has_native_views: bool,
    /// The Activity a test plays to the providers ([`TestWindow::activity`]).
    activity: Option<ScriptedActivity>,
    /// What the input method reads the focused field through ([`TestWindow::text_services`]).
    text_services: Option<SelectionUi>,
}

impl std::fmt::Debug for TestWindow {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let (overrides, plugins) = self.registrations.counts();
        f.debug_struct("TestWindow")
            .field("spec", &self.spec)
            .field("keyboard", &self.keyboard)
            .field("in_browser", &self.in_browser)
            .field("storage", &self.storage)
            .field("overrides", &overrides)
            .field("plugins", &plugins)
            .field("close_request_handler", &self.close_request_handler)
            .field("declarations", &self.declarations)
            .field("launch_url", &self.launch_url)
            .field("popups", &self.popups)
            .field("has_menu_bar", &self.has_menu_bar)
            .field("renderer", &self.renderer)
            .field("has_native_views", &self.has_native_views)
            .field("activity", &self.activity)
            .field("text_services", &self.text_services)
            .finish()
    }
}

/// Where a [`TestWindow`]'s application keeps its documents.
#[derive(Debug, Clone)]
pub(crate) enum WindowStorage {
    /// A fresh, empty [`MemoryStorage`] for each mount.
    Fresh,
    /// This storage, as left by an earlier run.
    Given(MemoryStorage),
    /// None at all, as on a platform without files.
    Absent,
}

impl TestWindow {
    /// A window built to `spec`, its application keeping its documents in a fresh, empty
    /// [`MemoryStorage`].
    #[must_use]
    pub const fn new(spec: WindowSpec) -> Self {
        Self {
            spec,
            keyboard: WindowInsets::ZERO.keyboard(),
            in_browser: false,
            storage: WindowStorage::Fresh,
            registrations: AppRegistrations::new(),
            close_request_handler: None,
            declarations: OpenDeclarations::new(),
            launch_url: None,
            popups: None,
            has_menu_bar: false,
            renderer: None,
            has_native_views: false,
            activity: None,
            text_services: None,
        }
    }

    /// The headless window this one is built as: its spec's size, scale, platform and safe
    /// area, a recording text input, the browser's window system when it plays one, and its
    /// close handler. Its storage and registrations are the host's to wire.
    pub(crate) fn headless(&self) -> HeadlessWindow {
        let spec = &self.spec;
        let mut headless = HeadlessWindow::new(spec.width, spec.height)
            .with_scale_factor(spec.scale)
            .with_insets(spec.insets.with_keyboard(self.keyboard))
            .with_text_input();
        if let Some(platform) = spec.platform {
            headless = headless.with_platform(platform);
        }
        if self.in_browser {
            headless = headless.in_browser();
        }
        if let Some(handler) = self.close_request_handler.clone() {
            headless = headless.with_close_request_handler(handler);
        }
        if let Some(area) = self.popups.clone() {
            headless = headless.with_popups(area);
        }
        if let Some(ui) = self.text_services {
            headless = headless.with_text_store_host_drawing(ui);
        }
        if self.has_menu_bar {
            headless = headless.with_menu_bar();
        }
        if self.has_native_views {
            headless = headless.with_native_views();
        }
        if let Some(activity) = &self.activity {
            headless = headless.with_activity(activity);
        }
        headless
    }

    /// The platform whose conventions the window follows, `None` for the platform-neutral
    /// ones.
    pub(crate) const fn platform(&self) -> Option<TargetPlatform> {
        self.spec.platform
    }
    /// Answer the window's close requests with `handler`, as
    /// `AppConfig::close_request_handler` does: asked after the window's close
    /// guard for the user's close and a quit, and first at the session's end,
    /// on the platforms whose window system asks.
    #[must_use]
    pub fn close_request_handler(mut self, handler: CloseRequestHandler) -> Self {
        self.close_request_handler = Some(handler);
        self
    }

    /// Declare the URL schemes and the domains the application opens, as its package does: a URL
    /// outside them is refused.
    #[must_use]
    pub fn opens(mut self, declarations: OpenDeclarations) -> Self {
        self.declarations = declarations;
        self
    }

    /// Launch the application with `url`, as a click on a link in another program does: its
    /// `Router` opens on that URL's page in the first frame.
    /// [`TestPlatform::open_url`](super::TestPlatform::open_url) opens one in an application that
    /// runs.
    ///
    /// The mount panics when the application does not [declare](Self::opens) the URL.
    #[must_use]
    pub fn launched_with(mut self, url: impl Into<String>) -> Self {
        self.launch_url = Some(url.into());
        self
    }

    /// Open the window where the window system shows popups on surfaces of their own, within
    /// `area` around it: a menu near the edge opens past it (ADR-0536).
    /// [`TestPlatform::popups`](super::TestPlatform::popups) is what it shows. Without this a
    /// popup stays inside its window.
    #[must_use]
    pub fn popups(mut self, area: PopupArea) -> Self {
        self.popups = Some(area);
        self
    }

    /// Open the window where the system has a menu bar of its own, as macOS does: the menus of
    /// a `MenuBar` stand there (ADR-0557 §3).
    /// [`TestPlatform::menu_bar`](super::TestPlatform::menu_bar) is what it shows. Without this
    /// they stay inside the window, whatever platform's conventions it follows.
    #[must_use]
    pub fn system_menu_bar(mut self) -> Self {
        self.has_menu_bar = true;
        self
    }

    /// Draw the window's frames with a renderer `open` opens for its size in device pixels, which
    /// is given the damage a running application's is (ADR-0406 §5). A capture then holds
    /// [`Seam::Raster`](crate::frame::Seam::Raster), what a renderer opened for it records to draw
    /// the scene, and [`Seam::Pixels`](crate::frame::Seam::Pixels), the image the window's keeps, with the
    /// scene's motion tracks at rest, and
    /// [`Tester::recompute`](super::Tester::recompute) compares the image with the scene drawn whole by
    /// a renderer opened for that alone: `open` answers one that has kept nothing at every call.
    ///
    /// Without this the frames are presented and not drawn.
    #[must_use]
    pub fn drawn_by(
        mut self,
        open: impl Fn((u32, u32)) -> Result<Box<dyn Present>, RasterizeError> + 'static,
    ) -> Self {
        self.renderer = Some(OpenRenderer::new(open));
        self
    }

    /// Open the window where the system shows views of its own inside it, as a browser shows a
    /// page in a page (ADR-0577).
    /// [`TestPlatform::native_views`](super::TestPlatform::native_views) is what it shows. Without
    /// this a `NativeView` keeps its placeholder.
    #[must_use]
    pub fn native_views(mut self) -> Self {
        self.has_native_views = true;
        self
    }

    /// Offer the application's providers the Android Activity `activity` plays, as a runner on
    /// Android offers its own: a provider that starts another application's activity asks
    /// `activity`, and the test answers there. Without this a provider sees no Activity, as on
    /// every other system.
    ///
    /// A relaunch over the same window is the Activity Android starts in place of the one it
    /// ended: an answer still to come reaches the provider that reattaches in it.
    #[must_use]
    pub fn activity(mut self, activity: &ScriptedActivity) -> Self {
        self.activity = Some(activity.clone());
        self
    }

    /// Register `plugin`'s providers, as `Application::plugin` does: a widget
    /// acquires what it provides and nothing else does. A
    /// relaunch over the same window registers it again.
    ///
    /// The mount panics when two registrations conflict, as a run fails
    /// before its platform starts.
    #[must_use]
    pub fn plugin(mut self, plugin: impl flui_platform::capability::Plugin) -> Self {
        self.registrations.plugin(plugin);
        self
    }

    /// Provide the capability `C` with `provider`, in place of the built-in
    /// one and of any plugin's, as `Application::capability` does.
    ///
    /// The mount panics when two registrations conflict.
    #[must_use]
    pub fn capability<C: flui_platform::capability::Capability>(
        mut self,
        provider: impl flui_platform::capability::CapabilityProvider<C>,
    ) -> Self {
        self.registrations.capability::<C, _>(provider);
        self
    }

    /// Open the window with `keyboard` already up, as a page opened while the user types is:
    /// the first frame is laid out over it. [`TestPlatform`](super::TestPlatform) moves the
    /// keyboard of a window that is open.
    #[must_use]
    pub const fn keyboard(mut self, keyboard: SoftKeyboard) -> Self {
        self.keyboard = keyboard;
        self
    }

    /// Give the window text services that read and edit the focused field through its store, as
    /// Windows, macOS and iOS have, in place of an input method that is only told of it. `ui` is who
    /// draws the handles and the menu of the field: the field itself, or the platform, as on iOS.
    /// [`TestPlatform::text_services`](super::TestPlatform::text_services) hands them to the test.
    #[must_use]
    pub const fn text_services(mut self, ui: SelectionUi) -> Self {
        self.text_services = Some(ui);
        self
    }

    /// Play a browser's page, on whatever target the test runs
    /// ([`HeadlessWindow::in_browser`](crate::host::HeadlessWindow::in_browser)): no close is put to the window's
    /// guard or handler, and the session's end delivers its notice alone.
    #[must_use]
    pub fn in_browser(mut self) -> Self {
        self.in_browser = true;
        self
    }

    /// Keep the application's documents in `storage`: a launch over what an
    /// earlier run left there, or over contents the test put there.
    #[must_use]
    pub fn storage(mut self, storage: MemoryStorage) -> Self {
        self.storage = WindowStorage::Given(storage);
        self
    }

    /// Give the application no storage at all, as a platform without files
    /// runs it: a document it opens is read-only and starts from its initial
    /// value.
    #[must_use]
    pub fn without_storage(mut self) -> Self {
        self.storage = WindowStorage::Absent;
        self
    }
}

impl Default for TestWindow {
    /// A window built to [`WindowSpec::default`].
    fn default() -> Self {
        Self::new(WindowSpec::default())
    }
}

impl From<WindowSpec> for TestWindow {
    fn from(spec: WindowSpec) -> Self {
        Self::new(spec)
    }
}
