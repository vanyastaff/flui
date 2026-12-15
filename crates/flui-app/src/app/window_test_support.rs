//! The real headless windows flui-app's test modules open, for tests that exercise the
//! platform's own capabilities. A test that needs only a window uses
//! `flui_platform::testing::MockWindow`.

#[cfg(not(target_os = "android"))]
use crate::app::runner::window_routes::OpenRouted as _;
#[cfg(not(target_os = "android"))]
use std::rc::Rc;

#[cfg(not(target_os = "android"))]
use flui_native::HostWindow;
#[cfg(not(target_os = "android"))]
use flui_platform::PlatformWindow;

/// A REAL window from the headless platform, for tests that exercise the
/// platform's own capabilities (haptics, deferred opens, exit policy) rather
/// than a state-level double.
#[cfg(not(target_os = "android"))]
pub(crate) fn headless_test_window() -> Rc<dyn PlatformWindow> {
    headless_test_host_window()
}

/// [`headless_test_window`] as the runner receives it from the owner platform.
#[cfg(not(target_os = "android"))]
pub(crate) fn headless_test_host_window() -> Rc<dyn HostWindow> {
    flui_native::headless_platform()
        .open_routed(flui_platform::WindowOptions::default())
        .expect("headless platform should create a test window")
}

/// A tracing subscriber that panics on every event, counting the events it
/// heard, so a test reads that the diagnostic it gives a panicking
/// subscriber was emitted.
pub(crate) struct PanicsOnEvent(pub(crate) std::sync::Arc<std::sync::atomic::AtomicUsize>);

impl PanicsOnEvent {
    /// The panic every event raises.
    pub(crate) const PANIC: &'static str = "the subscriber fails";
}

impl tracing::Subscriber for PanicsOnEvent {
    fn enabled(&self, _: &tracing::Metadata<'_>) -> bool {
        true
    }
    fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        tracing::span::Id::from_u64(1)
    }
    fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}
    fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
    fn event(&self, _: &tracing::Event<'_>) {
        self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        panic!("{}", Self::PANIC);
    }
    fn enter(&self, _: &tracing::span::Id) {}
    fn exit(&self, _: &tracing::span::Id) {}
}
