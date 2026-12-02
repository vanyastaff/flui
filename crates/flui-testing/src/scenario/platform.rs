//! [`TestPlatform`]: what the platform reports to a [`Headless`] tester's window, written by the
//! test (ADR-0400 §4).
//!
//! The counterparts in Flutter 3.50.1's `flutter_test` are `tester.platformDispatcher`'s
//! `*TestValue` setters (`TestPlatformDispatcher`, `window.dart`) and `tester.view`: a write is
//! heard by the runtime at once, as the platform's own report is, and the tree it changes is
//! built by the next frame the test runs. A device's operating system owns these values, so a
//! scenario over a [`Connection`](flui_protocol::client::Connection) cannot write them.

use std::panic::Location;

use flui_animation::MotionOverride;
use flui_platform::SystemPreferences;

use super::headless::Headless;
use super::target::Target;
use super::tester::Tester;
use crate::host::HeadlessHost;

/// What the platform reports to a [`Headless`] tester's window, lent by [`Tester::platform`].
///
/// Each write is a step of the tester's journal, delivered through the host's own path for that
/// report, and runs no frame: the runtime hears it at once (a lifecycle listener the change
/// reaches runs inside the write), and what it changes in the tree (a `MediaQuery` reader, an
/// animation's motion) is built by the next [`pump`](Tester::pump), [`pump_for`](Tester::pump_for)
/// or [`settle`](Tester::settle). A write after the test has ended panics as every step then does.
///
/// ```
/// use flui_testing::scenario::{TestWindow, Tester};
/// use flui_widgets::SizedBox;
///
/// let mut t = Tester::mount_unobserved(SizedBox::shrink(), TestWindow::default());
/// t.platform()
///     .set_window_focused(false)
///     .set_window_visible(false);
/// t.pump();
/// t.finish();
/// ```
pub struct TestPlatform<'t, S>
where
    Headless<S>: Target,
{
    tester: &'t mut Tester<Headless<S>>,
}

impl<S> std::fmt::Debug for TestPlatform<'_, S>
where
    Headless<S>: Target,
{
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TestPlatform")
            .field("window", &self.tester.window())
            .finish_non_exhaustive()
    }
}

impl<S> Tester<Headless<S>>
where
    Headless<S>: Target,
{
    /// The platform of the tester's window, for writing what it reports: the system preferences,
    /// the motion policy, and whether the window is focused or shown. Closing the window is not
    /// among them, since that retires the runtime the tester runs.
    pub fn platform(&mut self) -> TestPlatform<'_, S> {
        TestPlatform { tester: self }
    }
}

impl<S> TestPlatform<'_, S>
where
    Headless<S>: Target,
{
    /// Report `values` as the host's next system-preference revision, as its preference source
    /// delivers one (ADR-0172): the text scale, the motion preference, high contrast, the accent
    /// colour, the locales and the gesture timing the window's `MediaQuery` and recognizers read.
    /// The counterpart in Flutter 3.50.1 is `platformDispatcher.textScaleFactorTestValue`,
    /// `accessibilityFeaturesTestValue`, `localesTestValue` and their kin, one value each.
    ///
    /// # Panics
    ///
    /// With the first failure of the application code the change notifies, or when the test has
    /// ended.
    #[track_caller]
    pub fn set_system_preferences(&mut self, values: SystemPreferences) -> &mut Self {
        self.report("platform.set_system_preferences", |host| {
            host.set_system_preferences(values);
        })
    }

    /// Apply `motion` as the application's motion policy over the platform's motion preference,
    /// as `AppConfig::motion_override` does at launch: a running animation and the window's
    /// `MediaQuery` take it at the next frame.
    ///
    /// # Panics
    ///
    /// With the first failure of the application code the change notifies, after the runtime
    /// has committed the policy, or when the test has ended.
    #[track_caller]
    pub fn set_motion(&mut self, motion: MotionOverride) -> &mut Self {
        self.report("platform.set_motion", |host| {
            host.set_motion_override(motion);
        })
    }

    /// Report the window focused (`true`) or not, as a backend's focus callback does: its
    /// lifecycle becomes `Inactive` while it shows, and `Resumed` when it is focused again. What
    /// else a lost focus releases is the host's (`HeadlessHost::set_window_focused`).
    ///
    /// # Panics
    ///
    /// With the first failure of a lifecycle listener, or when the test has ended.
    #[track_caller]
    pub fn set_window_focused(&mut self, focused: bool) -> &mut Self {
        self.report("platform.set_window_focused", |host| {
            host.set_window_focused(focused);
        })
    }

    /// Report the window shown (`true`) or hidden, minimized or fully covered, as a backend's
    /// visibility callback does: its lifecycle becomes `Hidden`, and `Inactive` when it shows
    /// again while unfocused. What else hiding changes is the host's
    /// (`HeadlessHost::set_window_visible`).
    ///
    /// # Panics
    ///
    /// With the first failure of a lifecycle listener, or when the test has ended.
    #[track_caller]
    pub fn set_window_visible(&mut self, visible: bool) -> &mut Self {
        self.report("platform.set_window_visible", |host| {
            host.set_window_visible(visible);
        })
    }

    /// One step of the journal that hands `write` the host, or fails as a step after the end.
    #[track_caller]
    fn report(&mut self, verb: &'static str, write: impl FnOnce(&HeadlessHost)) -> &mut Self {
        let (step, _running) = self.tester.begin(verb, Location::caller());
        match self.tester.connection_of_step().host_mut() {
            Ok(host) => write(host),
            Err(error) => {
                let error = self.tester.failed(&step, error);
                self.tester.raise(error)
            }
        }
        self.tester.returned(&step, ());
        self
    }
}
