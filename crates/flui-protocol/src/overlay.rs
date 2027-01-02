//! What a development tool tells a window to draw over it: the build that will replace the running
//! code (`overlay.show_build_status`, ADR-0395) and the frame overlays (`overlay.set_debug_overlays`,
//! ADR-0459 §4).
//!
//! `flui run` reports each rebuild of the application to every window of the running build: that
//! one started, that it succeeded, or that it failed and with which diagnostics. A window draws
//! the report over its scene, beside the performance overlay, and nothing in the application
//! sees it: the method's effect is [`MethodEffect::Annotates`](crate::method::MethodEffect), so an
//! observer may call it.

use crate::tree::WindowId;

/// `overlay.set_debug_overlays`: which overlays one window's frames carry, as plain flags, so the
/// wire names no type of the application.
///
/// Every flag is written: a call that leaves one `false` turns that overlay off.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(deny_unknown_fields)
)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct DebugOverlaysParams {
    /// The window.
    pub window: WindowId,
    /// The region each frame repainted.
    pub damage: bool,
    /// What each frame recorded.
    pub recorded: bool,
    /// The bounds of each layer.
    pub layer_bounds: bool,
}

impl DebugOverlaysParams {
    /// The overlays `window` draws: each `true` flag is shown, each `false` one is not.
    #[must_use]
    pub const fn new(window: WindowId, damage: bool, recorded: bool, layer_bounds: bool) -> Self {
        Self {
            window,
            damage,
            recorded,
            layer_bounds,
        }
    }
}

/// The most diagnostics one report carries. A build that failed with more says how many it left
/// out ([`Diagnostics::omitted`]).
pub const MAX_DIAGNOSTICS: usize = 8;

/// `overlay.show_build_status`: what one window shows of the application's build.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(deny_unknown_fields)
)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct BuildStatusParams {
    /// The window.
    pub window: WindowId,
    /// The build's state.
    pub state: BuildState,
}

impl BuildStatusParams {
    /// `state`, shown in `window`.
    #[must_use]
    pub const fn new(window: WindowId, state: BuildState) -> Self {
        Self { window, state }
    }
}

/// Where the application's build is.
///
/// `"building"`, `"succeeded"`, `{"failed": {"diagnostics": [ … ], "omitted": 0}}`.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(rename_all = "snake_case")
)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub enum BuildState {
    /// A build started; the window keeps running the code it has.
    Building,
    /// The build succeeded: the window shows nothing of it.
    Succeeded,
    /// The build failed with these errors; the window keeps running the code it has.
    Failed(Diagnostics),
}

/// The errors of a failed build: those kept, in the compiler's order, and how many more it
/// reported. [`push`](Self::push) keeps the first [`MAX_DIAGNOSTICS`] and counts the rest.
///
/// No value holds more than [`MAX_DIAGNOSTICS`], a decoded one included: decoding refuses the
/// element past the bound before it reads it, so a report's size on the wire does not decide how
/// much a window holds. A decoded count of omitted errors is the sender's word: it is shown, not
/// checked against how many were kept.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema), schemars(inline))]
pub struct Diagnostics {
    #[cfg_attr(feature = "serde", serde(deserialize_with = "bounded"))]
    #[cfg_attr(feature = "schemars", schemars(length(max = MAX_DIAGNOSTICS)))]
    diagnostics: Vec<Diagnostic>,
    omitted: u32,
}

impl Diagnostics {
    /// No errors.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            diagnostics: Vec::new(),
            omitted: 0,
        }
    }

    /// Adds the compiler's next error: kept while fewer than [`MAX_DIAGNOSTICS`] are, counted in
    /// [`omitted`](Self::omitted) after.
    pub fn push(&mut self, diagnostic: Diagnostic) {
        if self.diagnostics.len() < MAX_DIAGNOSTICS {
            self.diagnostics.push(diagnostic);
        } else {
            self.omitted = self.omitted.saturating_add(1);
        }
    }

    /// The errors kept, in the compiler's order: at most [`MAX_DIAGNOSTICS`].
    #[must_use]
    pub fn kept(&self) -> &[Diagnostic] {
        &self.diagnostics
    }

    /// How many errors the compiler reported past those kept.
    #[must_use]
    pub const fn omitted(&self) -> u32 {
        self.omitted
    }
}

/// The kept diagnostics, read up to [`MAX_DIAGNOSTICS`].
#[cfg(feature = "serde")]
fn bounded<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Vec<Diagnostic>, D::Error> {
    crate::bounded::at_most::<D, Diagnostic, MAX_DIAGNOSTICS>(deserializer, "diagnostics")
}

/// One message the compiler reported.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct Diagnostic {
    /// The message's first line, as the compiler wrote it.
    pub message: String,
    /// The primary span's start, when the message has one.
    pub location: Option<SourceLocation>,
}

impl Diagnostic {
    /// `message`, at `location`.
    #[must_use]
    pub const fn new(message: String, location: Option<SourceLocation>) -> Self {
        Self { message, location }
    }
}

/// A place in a source file, as the compiler names it.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct SourceLocation {
    /// The file, as the compiler names it: relative to the workspace root for the workspace's own
    /// files.
    pub file: String,
    /// The line, from 1.
    pub line: u32,
    /// The column, from 1, in characters.
    pub column: u32,
}

impl SourceLocation {
    /// `file:line:column`.
    #[must_use]
    pub const fn new(file: String, line: u32, column: u32) -> Self {
        Self { file, line, column }
    }
}
