//! BuildContext - interface for View building.
//!
//! This module provides:
//! - [`BuildContext`] - The trait Views use during build
//! - [`BuildContextExt`] - Extension methods for typed lookups

pub(crate) mod build_context;
mod live_build_context;

pub use build_context::{BuildContext, BuildContextExt, LifecycleContext, LifecycleContextExt};
// Build-time borrowed context + its deferred dependent-record. Crate
// -internal: constructed by the behaviors during `build_scope`, applied by
// `BuildOwner`.
pub(crate) use live_build_context::{
    BuildCapabilities, DependentRecord, LiveBuildContext, read_inherited,
};
// The unconstructible-outside-this-crate token gating dependency mutation.
pub(crate) use build_context::sealed::CrateToken;
