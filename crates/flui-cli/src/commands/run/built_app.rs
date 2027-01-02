//! An application built once and started as often as its caller likes: what `flui drive explore`
//! explores.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use flui_driver::Launch;

use super::process_restart::{StagedBuild, build_staged};
use super::staged::Staging;
use super::{
    BuildOf, application_target, desktop_build, launch, require_one_instance, select_unit,
    with_asset_root,
};
use crate::build::DesktopBuilder;
use crate::build::platform::BuildUnit;
use crate::error::{CliError, CliResult, ResultExt as _};
use crate::{interrupt, ui};
use flui_protocol::overlay::Diagnostics;

/// Whether a build counts what the application holds on the heap.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::commands) enum Heap {
    /// It is the build `flui run` makes.
    AsItIs,
    /// It counts, where the application names the facade and leaves the allocator to it.
    Counted,
}

/// Whether a build that counts the heap failed for it: a binary has one global allocator.
fn allocates_by_itself(errors: &Diagnostics) -> bool {
    let mut messages = errors.kept().iter().map(|error| &error.message);
    messages
        .any(|message| message.contains("global_allocator") && message.contains("conflicts with"))
}

/// A debug build, which serves the agent, copied so that a build made meanwhile is not the one the
/// next start runs.
pub(in crate::commands) struct BuiltApp {
    /// The name of the target it is built from.
    name: String,
    /// The name of its package.
    package: String,
    /// The directory of that package.
    directory: PathBuf,
    staged_build: StagedBuild,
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
        heap: Heap,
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
        crate::config::sync_app_env_of_project_at(root)?;
        crate::config::project_floors(root)?;
        let mut build = desktop_build(&selected, false, None, None);
        let counts_heap = (heap == Heap::Counted)
            .then(|| {
                selected
                    .framework()
                    .heap_count(&selected.built_package().name)
            })
            .flatten();
        build.features.extend(counts_heap.clone());
        let host = DesktopBuilder::detect_host_target(root)?;
        require_one_instance(root, &host, &selected.built_package(), &build.features)?;
        interrupt::listen();
        let mut staging = None;
        let mut staged_build = build_staged(&build, root, None, verbose, &mut staging, of);
        if let (Err(errors), Some(feature)) = (&staged_build, counts_heap)
            && allocates_by_itself(errors)
        {
            let _ = ui::warning(
                "the application has an allocator of its own: built again without counting what it holds in memory",
            );
            build.features.retain(|asked| *asked != feature);
            staged_build = build_staged(&build, root, None, verbose, &mut staging, of);
        }
        let (Ok(staged_build), Some(staging)) = (staged_build, staging) else {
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
        let mut command = staged_build.command(toolchain.as_deref());
        with_asset_root(&mut command, root);
        let environment = command
            .get_envs()
            .filter_map(|(name, value)| Some((name.to_owned(), value?.to_owned())))
            .collect();
        Ok(Self {
            name: selected.name().to_owned(),
            package: selected.built_package().name,
            directory: selected.directory().to_path_buf(),
            staged_build,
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
            Launch::executable(self.staged_build.program()).current_dir(&self.root),
            |launch, (name, value)| launch.env(name, value),
        )
    }
}

#[cfg(test)]
mod tests {
    use flui_protocol::overlay::{Diagnostic, Diagnostics};

    use super::allocates_by_itself;

    /// A build is made again without the count only where the count is what broke it: any other error of
    /// the application is told as it is, whatever it says of allocators.
    #[test]
    fn a_second_allocator_is_told_from_an_error_of_the_application() {
        let failed = |message: &str| {
            let mut errors = Diagnostics::new();
            errors.push(Diagnostic::new(
                "cannot find value `x` in this scope".to_owned(),
                None,
            ));
            errors.push(Diagnostic::new(message.to_owned(), None));
            allocates_by_itself(&errors)
        };
        // As rustc words it, whichever of the crates holds the application's.
        assert!(failed(
            "the `#[global_allocator]` in this crate conflicts with global allocator in: flui"
        ));
        assert!(failed(
            "the `#[global_allocator]` in flui conflicts with global allocator in: shop_heap"
        ));
        assert!(!failed("cannot define multiple global allocators"));
        assert!(!failed(
            "the trait bound `Heap: GlobalAlloc` is not satisfied"
        ));
    }
}
