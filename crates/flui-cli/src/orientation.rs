//! The way up an application starts, which each package for a phone states in
//! its system's words (ADR-0567 §3).

use serde::{Deserialize, Serialize};

/// `flui.toml`'s `[app] orientation`; an application without one turns with the
/// device. A page may hold another one while it is shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum AppOrientation {
    /// Upright.
    Portrait,
    /// On its side, either way up.
    Landscape,
}

impl AppOrientation {
    /// The activity's `android:screenOrientation`.
    pub(crate) const fn android(self) -> &'static str {
        match self {
            Self::Portrait => "portrait",
            Self::Landscape => "sensorLandscape",
        }
    }

    /// The iPhone's `UISupportedInterfaceOrientations`; every one but upside down
    /// for an application that names none.
    pub(crate) const fn iphone(orientation: Option<Self>) -> &'static [&'static str] {
        const PORTRAIT: &str = "UIInterfaceOrientationPortrait";
        const LEFT: &str = "UIInterfaceOrientationLandscapeLeft";
        const RIGHT: &str = "UIInterfaceOrientationLandscapeRight";
        match orientation {
            None => &[PORTRAIT, LEFT, RIGHT],
            Some(Self::Portrait) => &[PORTRAIT],
            Some(Self::Landscape) => &[LEFT, RIGHT],
        }
    }

    /// The web app manifest's `orientation`.
    pub(crate) const fn web(self) -> &'static str {
        match self {
            Self::Portrait => "portrait",
            Self::Landscape => "landscape",
        }
    }
}
