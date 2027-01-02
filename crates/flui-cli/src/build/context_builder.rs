/// Type state builder for `BuilderContext` with compile-time validation.
///
/// This module implements the Type State pattern to ensure `BuilderContext`
/// is always constructed with all required fields. The type system prevents
/// invalid configurations at compile time.
///
/// # Type States
///
/// - `NoPlatform` / `HasPlatform` - Platform configuration
/// - `NoProfile` / `HasProfile` - Build profile (debug/release)
use std::path::PathBuf;

use crate::build::app_floor::AppFloors;
use crate::build::output::default_output_dir;
use crate::build::platform::{AppBundle, BuildUnit, BuilderContext, Platform, Profile};

/// Type state: No platform set
#[derive(Debug)]
pub(crate) struct NoPlatform;

/// Type state: Platform is set
#[derive(Debug)]
pub(crate) struct HasPlatform(pub(crate) Platform);

/// Type state: No profile set
#[derive(Debug)]
pub(crate) struct NoProfile;

/// Type state: Profile is set
#[derive(Debug)]
pub(crate) struct HasProfile(pub(crate) Profile);

/// Builder for `BuilderContext` with compile-time validation.
///
/// Uses the Type State pattern to ensure all required fields are set before `build()`.
///
/// # Type Parameters
///
/// - `P`: Platform state (`NoPlatform` or `HasPlatform`)
/// - `Pr`: Profile state (`NoProfile` or `HasProfile`)
///
/// # Examples
///
/// ## Basic Usage
///
/// ## With Optional Features
///
/// ## Type Safety
#[derive(Debug)]
pub(crate) struct BuilderContextBuilder<P = NoPlatform, Pr = NoProfile> {
    workspace_root: PathBuf,
    platform: P,
    target: BuildUnit,
    profile: Pr,
    output_dir: Option<PathBuf>,
    bundle: Option<AppBundle>,
    floors: AppFloors,
    agent_driver: Option<String>,
    heap_count: Option<String>,
}

// Initial builder creation
impl BuilderContextBuilder<NoPlatform, NoProfile> {
    /// Create a new builder with the workspace root.
    ///
    /// # Arguments
    ///
    /// * `workspace_root` - Root directory of the workspace
    #[must_use]
    pub(crate) fn new(workspace_root: PathBuf) -> Self {
        Self {
            workspace_root,
            platform: NoPlatform,
            target: BuildUnit::DefaultBinary,
            profile: NoProfile,
            output_dir: None,
            bundle: None,
            floors: AppFloors::default(),
            agent_driver: None,
            heap_count: None,
        }
    }
}

// Platform configuration - works regardless of profile state
impl<Pr> BuilderContextBuilder<NoPlatform, Pr> {
    /// Set the target platform.
    ///
    /// # Arguments
    ///
    /// * `platform` - Target platform (Android, Web, or Desktop)
    pub(crate) fn platform(self, platform: Platform) -> BuilderContextBuilder<HasPlatform, Pr> {
        BuilderContextBuilder {
            workspace_root: self.workspace_root,
            platform: HasPlatform(platform),
            target: self.target,
            profile: self.profile,
            output_dir: self.output_dir,
            bundle: self.bundle,
            floors: self.floors,
            agent_driver: self.agent_driver,
            heap_count: self.heap_count,
        }
    }
}

// Profile configuration - works regardless of platform state
impl<P> BuilderContextBuilder<P, NoProfile> {
    /// Set the build profile.
    ///
    /// # Arguments
    ///
    /// * `profile` - Build profile (Debug or Release)
    pub(crate) fn profile(self, profile: Profile) -> BuilderContextBuilder<P, HasProfile> {
        BuilderContextBuilder {
            workspace_root: self.workspace_root,
            platform: self.platform,
            target: self.target,
            profile: HasProfile(profile),
            output_dir: self.output_dir,
            bundle: self.bundle,
            floors: self.floors,
            agent_driver: self.agent_driver,
            heap_count: self.heap_count,
        }
    }
}

// Optional fields - available regardless of state
impl<P, Pr> BuilderContextBuilder<P, Pr> {
    /// Select which cargo package or example to compile.
    ///
    /// # Arguments
    ///
    /// * `target` - The [`BuildUnit`] to compile
    #[must_use]
    pub(crate) fn target(mut self, target: BuildUnit) -> Self {
        self.target = target;
        self
    }

    /// Stage the built executable into an application bundle with this identity.
    #[must_use]
    pub(crate) fn bundle(mut self, bundle: AppBundle) -> Self {
        self.bundle = Some(bundle);
        self
    }

    /// Build against these floors (FLUI's, raised where `flui.toml` asks)
    /// instead of FLUI's alone.
    #[must_use]
    pub(crate) fn floors(mut self, floors: AppFloors) -> Self {
        self.floors = floors;
        self
    }

    /// Build for the agent with its `driver` feature (`<key>/driver`, as
    /// `--features` takes it), which an optimized agent build needs. An
    /// agent build is a development build, not one that ships, so it keeps
    /// its trace and debug events (ADR-0398 §2).
    #[must_use]
    pub(crate) fn agent_driver(mut self, feature: Option<String>) -> Self {
        self.agent_driver = feature;
        self
    }

    /// Build with the facade's `heap-count` feature (`<key>/heap-count`, as
    /// `--features` takes it) so `flui_foundation::heap::held()` reports live
    /// Rust heap bytes (ADR-0603 §3).
    #[must_use]
    pub(crate) fn heap_count(mut self, feature: Option<String>) -> Self {
        self.heap_count = feature;
        self
    }

    /// Set custom output directory.
    ///
    /// If not set, defaults to `<cargo target-dir>/flui-out/<project>/<platform>`
    /// (see [`default_output_dir`]).
    ///
    /// # Arguments
    ///
    /// * `output_dir` - Custom output directory
    #[must_use]
    pub(crate) fn output_dir(mut self, output_dir: PathBuf) -> Self {
        self.output_dir = Some(output_dir);
        self
    }
}

// Build only when both platform and profile are set
impl BuilderContextBuilder<HasPlatform, HasProfile> {
    /// Build the final `BuilderContext`.
    ///
    /// This method is only available when both platform and profile have been set,
    /// ensuring compile-time validation of required fields.
    ///
    /// # Returns
    ///
    /// A fully configured `BuilderContext`.
    #[must_use]
    pub(crate) fn build(self) -> BuilderContext {
        let output_dir = self
            .output_dir
            .unwrap_or_else(|| default_output_dir(&self.workspace_root, self.platform.0.name()));

        BuilderContext {
            workspace_root: self.workspace_root,
            platform: self.platform.0,
            target: self.target,
            profile: self.profile.0,
            output_dir,
            bundle: self.bundle,
            floors: self.floors,
            agent_driver: self.agent_driver,
            heap_count: self.heap_count,
            apple_signing: None,
            notary: None,
            guide: None,
        }
    }
}
