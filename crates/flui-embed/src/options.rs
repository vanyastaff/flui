//! What an interface is made from.

use std::fmt;

use flui_foundation::geometry::{DevicePixelRatio, DeviceSize};
use flui_painting::FontCollection;
use flui_platform::TargetPlatform;
use flui_runtime::capability::CapabilityRegistry;
use web_time::Instant;

/// What an [`EmbeddedUi`](crate::EmbeddedUi) is made from: the size it is drawn at, the time it
/// begins at, and what the application gives it of its own.
pub struct EmbedOptions {
    pub(crate) size: DeviceSize,
    pub(crate) scale: DevicePixelRatio,
    pub(crate) now: Instant,
    pub(crate) wake: Option<Box<dyn Fn() + Send + Sync>>,
    pub(crate) fonts: Option<FontCollection>,
    pub(crate) capabilities: Option<CapabilityRegistry>,
    pub(crate) platform: TargetPlatform,
}

impl fmt::Debug for EmbedOptions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("EmbedOptions")
            .field("size", &self.size)
            .field("scale", &self.scale)
            .field("now", &self.now)
            .field("platform", &self.platform)
            .finish_non_exhaustive()
    }
}

impl EmbedOptions {
    /// An interface `size` device pixels large, at `scale` device pixels to a logical one, whose
    /// time begins at `now`.
    #[must_use]
    pub fn new(size: DeviceSize, scale: DevicePixelRatio, now: Instant) -> Self {
        Self {
            size,
            scale,
            now,
            wake: None,
            fonts: None,
            capabilities: None,
            platform: built_for(),
        }
    }

    /// How the interface asks for a turn: `wake` is called when something happened that the last
    /// [`Turn::next`](crate::Turn::next) did not count, as an answer from a worker or a frame that
    /// ended.
    ///
    /// Any thread may call it, and one of the application's own does: it sends a message or sets a
    /// flag for the loop, and does not call the interface. Without one, an application calls
    /// [`turn`](crate::EmbeddedUi::turn) in every iteration.
    #[must_use]
    pub fn on_wake(mut self, wake: impl Fn() + Send + Sync + 'static) -> Self {
        self.wake = Some(Box::new(wake));
        self
    }

    /// The fonts text is shaped with, the framework's own by default. The fonts of the system are
    /// among them only when the application put them there. A font registered later is used from
    /// the next [`turn`](crate::EmbeddedUi::turn), which nothing wakes the application for.
    #[must_use]
    pub fn fonts(mut self, fonts: FontCollection) -> Self {
        self.fonts = Some(fonts);
        self
    }

    /// The capabilities widgets find with `ctx.capability` (a clipboard, files, HTTP), none by
    /// default. One that is not among them answers that it is not supported, as on any host that
    /// lacks it.
    #[must_use]
    pub fn capabilities(mut self, capabilities: CapabilityRegistry) -> Self {
        self.capabilities = Some(capabilities);
        self
    }

    /// The platform whose conventions the interface follows (keys, gestures, scrolling), the one
    /// the application was built for by default.
    #[must_use]
    pub fn platform(mut self, platform: TargetPlatform) -> Self {
        self.platform = platform;
        self
    }
}

/// The platform an interface follows unless the application names another.
#[expect(
    clippy::disallowed_methods,
    reason = "ADR-0028: what makes the runtime is the one root default, as the application's runner is"
)]
fn built_for() -> TargetPlatform {
    TargetPlatform::current()
}
