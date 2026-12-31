//! What an application was configured with: [`AppConfigReading`], which `app.config` answers.
//!
//! The reading says what was configured, not what is in effect now: a value the application
//! changes while it runs is read where it takes effect (the motion policy of a window in
//! [`Environment`](crate::window::Environment)). A value that would name a place on the user's
//! disk or hold the application's own code is named and never carried: [`StorageDir`] has no
//! path, [`InstalledHook`] no payload.

use crate::geometry::LogicalSize;
use crate::native_recording::{WindowFrame, WindowMode};
use crate::session::cut_text;

/// What the application that runs was configured with (ADR-0403 §6).
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct AppConfigReading {
    /// Whom its diagnostics are for.
    pub diagnostics_profile: DiagnosticsProfile,
    /// What ends it.
    pub exit_policy: ExitPolicy,
    /// What it makes of the user's motion preference.
    pub motion_override: MotionOverride,
    /// Whether it starts with the performance overlay shown.
    pub performance_overlay: bool,
    /// The window it opens with.
    pub window: WindowDefaults,
    /// Where it keeps what it stores.
    pub storage: StorageReading,
    /// The hooks it is configured with, by name.
    pub installed: Vec<InstalledHook>,
}

impl AppConfigReading {
    /// A configuration that opens `window`, for `diagnostics_profile`, and ends by
    /// `exit_policy`: it follows the user's motion preference, shows no overlay, stores nothing
    /// and installed no hook.
    #[must_use]
    pub const fn new(
        window: WindowDefaults,
        diagnostics_profile: DiagnosticsProfile,
        exit_policy: ExitPolicy,
    ) -> Self {
        Self {
            diagnostics_profile,
            exit_policy,
            motion_override: MotionOverride::FollowSystem,
            performance_overlay: false,
            window,
            storage: StorageReading::new(StorageDir::None),
            installed: Vec::new(),
        }
    }

    /// This reading with its texts cut to
    /// [`AppDescription::MAX_TEXT`](crate::session::AppDescription::MAX_TEXT) bytes, at a
    /// character.
    #[must_use]
    pub fn bounded(self) -> Self {
        let WindowDefaults {
            title,
            size,
            min_size,
            max_size,
            mode,
            resizable,
            frame,
        } = self.window;
        Self {
            window: WindowDefaults {
                title: cut_text(title),
                size,
                min_size,
                max_size,
                mode,
                resizable,
                frame,
            },
            ..self
        }
    }

    /// Overriding the user's motion preference with `motion`.
    #[must_use]
    pub const fn motion_override(mut self, motion: MotionOverride) -> Self {
        self.motion_override = motion;
        self
    }

    /// Starting with the performance overlay, when `shown`.
    #[must_use]
    pub const fn performance_overlay(mut self, shown: bool) -> Self {
        self.performance_overlay = shown;
        self
    }

    /// Keeping what it stores as `storage` says.
    #[must_use]
    pub const fn storage(mut self, storage: StorageReading) -> Self {
        self.storage = storage;
        self
    }

    /// With the hooks `installed`.
    #[must_use]
    pub fn installed(mut self, installed: Vec<InstalledHook>) -> Self {
        self.installed = installed;
        self
    }
}

/// The window an application opens with, as configured.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct WindowDefaults {
    /// Its title.
    pub title: String,
    /// Its content's size.
    pub size: LogicalSize,
    /// The smallest its content may be made.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub min_size: Option<LogicalSize>,
    /// The largest its content may be made.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub max_size: Option<LogicalSize>,
    /// How it occupies its display.
    pub mode: WindowMode,
    /// Whether the user may resize it.
    pub resizable: bool,
    /// The frame around its content.
    pub frame: WindowFrame,
}

impl WindowDefaults {
    /// A window titled `title` with content of `size`: in its own bounds, resizable without
    /// limits, in the system's frame.
    #[must_use]
    pub fn new(title: impl Into<String>, size: LogicalSize) -> Self {
        Self {
            title: title.into(),
            size,
            min_size: None,
            max_size: None,
            mode: WindowMode::Normal,
            resizable: true,
            frame: WindowFrame::System,
        }
    }

    /// Resized between `min` and `max`, where each is set.
    #[must_use]
    pub const fn limits(mut self, min: Option<LogicalSize>, max: Option<LogicalSize>) -> Self {
        self.min_size = min;
        self.max_size = max;
        self
    }

    /// Occupying its display as `mode` says.
    #[must_use]
    pub const fn mode(mut self, mode: WindowMode) -> Self {
        self.mode = mode;
        self
    }

    /// Resized by the user, when `resizable`.
    #[must_use]
    pub const fn resizable(mut self, resizable: bool) -> Self {
        self.resizable = resizable;
        self
    }

    /// In `frame`.
    #[must_use]
    pub const fn frame(mut self, frame: WindowFrame) -> Self {
        self.frame = frame;
        self
    }
}

/// Where an application keeps what it stores, as configured.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct StorageReading {
    /// Its directory.
    pub dir: StorageDir,
    /// Whether it remembers there where its window was.
    pub placement: bool,
}

impl StorageReading {
    /// Stored in `dir`, without its window's place.
    #[must_use]
    pub const fn new(dir: StorageDir) -> Self {
        Self {
            dir,
            placement: false,
        }
    }

    /// Remembering where its window was, when `placement`.
    #[must_use]
    pub const fn placement(mut self, placement: bool) -> Self {
        self.placement = placement;
        self
    }
}

vocabulary! {
    /// Whom an application's diagnostics are for.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    #[cfg_attr(
        feature = "serde",
        derive(serde::Serialize, serde::Deserialize),
        serde(rename_all = "snake_case")
    )]
    #[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
    pub enum DiagnosticsProfile {
        /// Its developers: the framework's debug events are traced.
        Development => "development",
        /// Its users: warnings and errors alone.
        Production => "production",
    }
}

vocabulary! {
    /// What ends an application.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    #[cfg_attr(
        feature = "serde",
        derive(serde::Serialize, serde::Deserialize),
        serde(rename_all = "snake_case")
    )]
    #[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
    pub enum ExitPolicy {
        /// Its last window closing.
        OnLastWindowClosed => "on_last_window_closed",
        /// Its own request alone.
        ExplicitQuit => "explicit_quit",
    }
}

vocabulary! {
    /// What an application makes of the user's motion preference.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    #[cfg_attr(
        feature = "serde",
        derive(serde::Serialize, serde::Deserialize),
        serde(rename_all = "snake_case")
    )]
    #[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
    pub enum MotionOverride {
        /// It follows it.
        FollowSystem => "follow_system",
        /// Motion is reduced whatever the user chose.
        Reduce => "reduce",
        /// Animations play in full whatever the user chose.
        Full => "full",
    }
}

vocabulary! {
    /// The directory an application stores in. The path is never on the wire.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    #[cfg_attr(
        feature = "serde",
        derive(serde::Serialize, serde::Deserialize),
        serde(rename_all = "snake_case")
    )]
    #[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
    pub enum StorageDir {
        /// None: its widgets store nothing.
        None => "none",
        /// The one the platform gives it: by its identifier, or the sandbox's own.
        Default => "default",
        /// One it named itself.
        Custom => "custom",
    }
}

vocabulary! {
    /// A hook an application is configured with, by name alone.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    #[cfg_attr(
        feature = "serde",
        derive(serde::Serialize, serde::Deserialize),
        serde(rename_all = "snake_case")
    )]
    #[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
    pub enum InstalledHook {
        /// A reload of its code in development.
        DevReload => "dev_reload",
        /// A plugin that draws its scenes in development.
        DevScene => "dev_scene",
        /// A development agent.
        DevAgent => "dev_agent",
        /// An observer of its element tree in development.
        DevTreeObserver => "dev_tree_observer",
        /// What runs when a frame fails.
        FrameFailureHandler => "frame_failure_handler",
        /// What sees every input before the window does.
        InputTap => "input_tap",
        /// The view shown in place of one that failed.
        ErrorViewBuilder => "error_view_builder",
        /// What decides whether a window may close.
        CloseRequestHandler => "close_request_handler",
    }
}

/// How much memory the application holds now, which `app.memory` answers.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct AppMemoryReading {
    /// What its process holds on the heap.
    pub heap: HeapReading,
}

impl AppMemoryReading {
    /// `heap` is held.
    #[must_use]
    pub const fn new(heap: HeapReading) -> Self {
        Self { heap }
    }
}

/// What a process holds on its heap.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(tag = "kind", rename_all = "snake_case")
)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub enum HeapReading {
    /// It is counted: what the code of the application and of FLUI asked for and did not give back, the
    /// system's libraries and the graphics driver aside. This is not the size of the
    /// process: an allocator keeps what is freed for the next request, so the process may grow
    /// where the application holds no more, and stay as it is where it holds less.
    InUse {
        /// The bytes held.
        bytes: u64,
    },
    /// Nobody counts it here.
    NotMeasured {
        /// Why not, for people.
        reason: String,
    },
}

impl HeapReading {
    /// The bytes in use, where they are counted.
    #[must_use]
    pub const fn bytes(&self) -> Option<u64> {
        match self {
            Self::InUse { bytes } => Some(*bytes),
            Self::NotMeasured { .. } => None,
        }
    }
}
