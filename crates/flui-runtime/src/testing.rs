//! Test doubles for driving a UI runtime with no platform backend and no GPU.
//!
//! Compiled for this crate's own tests and, through the `testing`
//! feature, for `flui-app`'s, which enables it on its dev edge only.
//!
//! - [`ScriptedHost`]: the host of a test that drives an owner, and [`ScriptedInstall`], a window it
//!   installs.
//! - [`ScriptedSink`]: a [`FrameSink`](crate::sink::FrameSink) whose submit verdicts a test scripts.
//! - [`RuntimeProbe`]: what a test reads of a UI runtime that no host does, and the faults it plants.
//! - [`SceneTotals`]: a presentation's retained scene as running totals a test kit
//!   differences across a frame.
//!
//! The sink is not a raster backend: those are minted by a GPU device, and a state-level
//! UI runtime test wants a value with no device ceremony. The window double is
//! `flui_platform::testing::MockWindow`.

pub use crate::ui_runtime::probe::RuntimeProbe;
mod scripted_host;
pub use scripted_host::{HostCall, ScriptedHost, ScriptedInstall};
mod scripted_sink;
pub use scripted_sink::ScriptedSink;

/// A presentation's retained scene, as running totals a test kit differences
/// across a frame: what the frame's patch made the owner copy, create and
/// re-depth, and the damage of the version it holds now.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct SceneTotals {
    /// The version the scene holds: a frame applied a patch when this moved.
    pub version: flui_layer::SceneVersionId,
    /// Scene nodes the owner's applies have copied or created, in total.
    pub nodes_visited: u64,
    /// Node depths the owner's applies have recomputed, in total.
    pub depth_updates: u64,
    /// The damage of the patch the owner applied last.
    pub patch_damage: flui_layer::DamageRegion,
    /// Nodes the version holds besides its root and the debug overlays' (the
    /// performance overlay's readout, the build banner): what the pipeline
    /// published, unattached ones included.
    pub pipeline_nodes: usize,
}
