//! Test support for the native hosts (ADR-0243); not part of the release API.
//!
//! With the `scripted` feature, the headless host's doubles and controls: the
//! [`HeadlessPlatform`] a test runs an application on, the windows it opens
//! ([`HeadlessHostWindow`]), the handles that drive it from outside
//! ([`HeadlessOwnerTurns`], [`HeadlessHostEvents`], [`HeadlessDisplayControls`], ...)
//! and the capability doubles ([`FakeTextInput`], [`FakeAccessibility`]). They are
//! named here and nowhere else: the crate root names no double.
//!
//! With the `testing` feature too, a text sizing capture a test withdraws ([`unscaled_capture`]) and
//! the submodules: the application handlers a
//! test runs a platform with, what a test of a host's windows needs from the
//! host itself, such as turns of its event loop for a window fixture's `settle`,
//! the scenarios every host runs over its own clipboard, and the properties of
//! the parsers of bytes another process sends, which the fuzz targets hold.

#[cfg(feature = "scripted")]
pub use crate::accessibility::headless::FakeAccessibility;
#[cfg(feature = "scripted")]
pub use crate::display::headless::{
    DisplayChange, DisplayChangeError, DisplaySpec, HeadlessDisplayControls,
};
#[cfg(feature = "scripted")]
pub use crate::drag::headless::HeadlessDragAndDrop;
#[cfg(feature = "scripted")]
pub use crate::hosts::HeadlessPlatform;
#[cfg(feature = "scripted")]
pub use crate::input::headless::HeadlessInputDevices;
#[cfg(feature = "scripted")]
pub use crate::lifecycle::headless::HeadlessHostEvents;
#[cfg(feature = "scripted")]
pub use crate::owner::headless::{
    HeadlessDeferredWindowOpens, HeadlessExitReevaluation, HeadlessOwnerTurns,
};
#[cfg(feature = "scripted")]
pub use crate::preferences::headless::HeadlessPreferences;
#[cfg(feature = "scripted")]
pub use crate::text::headless::FakeTextInput;
#[cfg(feature = "testing")]
pub use crate::text::sizing::unscaled_capture;
#[cfg(feature = "scripted")]
pub use crate::window::headless::{
    HeadlessHostWindow, HeadlessOpenWindows, HeadlessWindowPolicy, HeadlessWindowSystem,
    UnknownDisplay,
};

/// The drag-and-drop transport `platform` answers
/// [`OwnerPlatform::data_transfer`](crate::OwnerPlatform::data_transfer) with
/// once it runs, for a test that has no run and so no `OwnerPlatform`: one
/// that turns a host's loop by hand, or hands the transport to a UI runtime
/// it builds itself.
#[cfg(any(test, feature = "scripted"))]
#[must_use]
pub fn data_transfer<H: crate::host::Host>(
    platform: &crate::platform::HostPlatform<H>,
) -> std::rc::Rc<dyn flui_platform::transfer::data::DragTransport> {
    <H::Drag as crate::host::Drag<H::Loop>>::data_transfer(platform.owner())
}

// The submodules are the heavy half: the Wayland server and the native
// recording codec come with the `testing` feature, which this crate's own
// tests turn on through its dev-dependency.
#[cfg(any(test, feature = "testing"))]
pub mod app;
#[cfg(all(target_os = "macos", any(test, feature = "testing")))]
pub mod appkit;
#[cfg(any(test, feature = "testing"))]
pub mod clipboard;
#[cfg(feature = "testing")]
pub mod foreign_bytes;
/// The `docs/gaps.md` entry a scenario fails as, and the known-failure assertion.
#[cfg(any(test, feature = "testing"))]
pub mod gap;
/// The blocking HTTP client's scripted stack.
#[cfg(test)]
pub(crate) mod http;
/// A loopback server for the HTTP clients over a real stack.
#[cfg(all(test, any(ureq_host, target_os = "windows", target_os = "macos")))]
pub(crate) mod http_server;
#[cfg(any(test, feature = "testing"))]
pub mod keyboard_layout;
/// How a unit test counts the log lines a host writes.
#[cfg(test)]
pub(crate) mod log;
/// `docs/platform-parity.md`, rendered from `platform-parity.toml`.
#[cfg(test)]
pub(crate) mod parity;
#[cfg(all(wayland_host, any(test, feature = "testing")))]
pub mod wayland;
// What a desktop portal provider asks a Linux window, whichever host made it.
#[cfg(all(target_os = "linux", any(test, feature = "testing")))]
pub mod portal;
// A server alone, so it needs only the `testing` feature. Its own `//!` is its
// doc: an outer doc here would resolve that one's links in this scope.
#[cfg(all(target_os = "linux", feature = "testing"))]
pub mod wayland_compositor;
#[cfg(all(x11_host, any(test, feature = "testing")))]
pub mod x11;
#[cfg(all(target_os = "linux", any(test, feature = "testing")))]
pub mod xvfb;
