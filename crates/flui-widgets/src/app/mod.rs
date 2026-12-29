//! Application-scoped widgets: the [`WidgetsApp`] shell, [`SafeArea`],
//! [`KeepScreenOn`], [`Fullscreen`] and [`HoldOrientation`], and [`app_root()`],
//! the root wrapper every composition
//! root installs.
//!
//! These are infrastructure widgets that sit near the root of the widget tree
//! and provide ambient data every descendant can read without explicit
//! parameter threading.
//!
//! Inherited presentation data ([`MediaQuery`](flui_view::environment::MediaQuery))
//! lives in `flui-view`'s `environment` module, so text and interaction
//! consumers can read it without depending on application composition.
//! [`InheritedTheme`](crate::InheritedTheme), [`CapturedThemes`](crate::CapturedThemes),
//! and [`InheritedThemeCapture`](crate::InheritedThemeCapture) live in
//! `navigator` so [`PageHandle`](crate::PageHandle) replays local theme
//! overrides across popup overlay boundaries without an upward module edge.

mod app_root;
mod fullscreen;
mod hold_orientation;
mod keep_screen_on;
mod safe_area;
mod widgets_app;
pub(crate) mod window_background;

pub use app_root::app_root;
pub use fullscreen::{Fullscreen, FullscreenState};
pub use hold_orientation::{HoldOrientation, HoldOrientationState};
pub use keep_screen_on::{KeepScreenOn, KeepScreenOnState};
pub use safe_area::SafeArea;
pub use widgets_app::{AppBuilder, WidgetsApp, WidgetsAppState};
