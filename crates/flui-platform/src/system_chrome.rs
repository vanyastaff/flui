//! System chrome a window's content can style: today the overlay style of the
//! system bars drawn over it (the icons of the status and the navigation bar).
//!
//! The framework reads the style from the composited scene after each frame,
//! at the edge of the window each bar lies on, and calls
//! [`PlatformSystemChrome::set_overlay_style`] only when the topmost style
//! there changes. Backends without system bars (the desktop targets) return no
//! capability; mobile backends implement it.

/// Whether the system bars over the content draw light or dark icons.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
pub enum SystemUiOverlayStyle {
    /// Light icons, for dark content under the bars.
    #[default]
    Light,
    /// Dark icons, for light content under the bars.
    Dark,
}

/// A bar the system draws over a window's content.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum SystemBar {
    /// The clock and the notifications, at the window's top edge.
    Status,
    /// Android's Back, Home and Recents, or the handle that stands for them,
    /// at the window's bottom edge.
    Navigation,
}

/// A window's system-bar styling capability.
///
/// Calls arrive on the UI thread, deduplicated for each bar: a style equal to
/// the last one delivered is not repeated until the presentation detaches and
/// attaches again. Applying it is best-effort: a system without one of the bars
/// (iOS has no navigation bar) ignores its style.
pub trait PlatformSystemChrome: std::any::Any {
    /// Style `bar` over this window. `None` once the content names no style any more: the bar
    /// draws the icons that are seen on the colour the window's frames clear to, as before the first call.
    fn set_overlay_style(&self, bar: SystemBar, style: Option<SystemUiOverlayStyle>);
}
