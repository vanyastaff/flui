//! An application built once and started as often as its caller likes: what `flui drive explore`
//! explores.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use flui_driver::Launch;

use super::process_restart::{Built, build_staged};
use super::staged::Staging;
use super::{
    BuildOf, application_target, desktop_build, launch, require_one_instance, select_unit,
    with_asset_root,
};
use crate::build::DesktopBuilder;
use crate::build::platform::BuildUnit;
use crate::error::{CliError, CliResult, ResultExt as _};
use crate::interrupt;

/// A debug build, which serves the agent, copied so that a build made meanwhile is not the one the
/// next start runs.
pub(in crate::commands) struct BuiltApp {
    /// The name of the target it is built from.
    name: String,
    /// The name of its package.
    package: String,
    /// The directory of that package.
    directory: PathBuf,
    built: Built,
    environment: Vec<(OsString, OsString)>,
    /// The directory of the project, which it is started in.
    root: PathBuf,
    /// Holds the copy.
    _staging: Staging,
}

impl BuiltApp {
    /// Builds `unit` of the project in the working directory, as `flui run` does; one that the unit names, in the
    /// directory of its package, so with the assets, the identifier and the platforms of that one.
    ///
    /// # Errors
    ///
    /// No project is there, or it has no such unit; its `[platforms]` cannot be honoured; it opens links or files
    /// a later launch could not hand to it; the build fails, its compiler errors on stderr already; Ctrl-C ended
    /// it, or the word whoever it is `of` gave.
    pub(in crate::commands) fn build(
        unit: &BuildUnit,
        verbose: bool,
        of: &BuildOf,
    ) -> CliResult<Self> {
        let here = std::env::current_dir().context("failed to resolve application directory")?;
        let selected = match unit {
            BuildUnit::DefaultBinary => application_target()?,
            unit => select_unit(&here, unit).map_err(|error| CliError::Usage(error.to_string()))?,
        };
        let root = match unit {
            BuildUnit::DefaultBinary => &here,
            _ => selected.directory(),
        };
        crate::config::sync_app_id_env_of_project_at(root)?;
        crate::config::project_floors(root)?;
        let build = desktop_build(&selected, false, None);
        let host = DesktopBuilder::detect_host_target(root)?;
        require_one_instance(root, &host, &selected.built_package(), &build.features)?;
        interrupt::listen();
        let mut staging = None;
        let built = build_staged(&build, root, None, verbose, &mut staging, of);
        let (Ok(built), Some(staging)) = (built, staging) else {
            return Err(if of.stop().is_set() {
                CliError::Interrupted
            } else {
                CliError::BuildFailed {
                    platform: "desktop".to_owned(),
                    details: format!("`{}` does not build", selected.name()),
                }
            });
        };
        let toolchain = launch::toolchain_libraries();
        let mut command = built.command(toolchain.as_deref());
        with_asset_root(&mut command, root);
        let environment = command
            .get_envs()
            .filter_map(|(name, value)| Some((name.to_owned(), value?.to_owned())))
            .collect();
        Ok(Self {
            name: selected.name().to_owned(),
            package: selected.built_package().name,
            directory: selected.directory().to_path_buf(),
            built,
            environment,
            root: root.to_path_buf(),
            _staging: staging,
        })
    }

    /// The name of its binary or example.
    pub(in crate::commands) fn name(&self) -> &str {
        &self.name
    }

    /// The name of the package it is of.
    pub(in crate::commands) fn package(&self) -> &str {
        &self.package
    }

    /// The directory of that package.
    pub(in crate::commands) fn directory(&self) -> &Path {
        &self.directory
    }

    /// A start of it, as `flui run` starts it.
    pub(in crate::commands) fn launch(&self) -> Launch {
        self.environment.iter().fold(
            Launch::executable(self.built.program()).current_dir(&self.root),
            |launch, (name, value)| launch.env(name, value),
        )
    }
}
