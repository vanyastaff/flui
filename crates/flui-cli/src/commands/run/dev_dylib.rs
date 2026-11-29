//! The development dylib (ADR-0096 §3, §4): every dependency of the application's reloadable
//! crates, linked once into a `dylib` that the launcher and every image of the application share.
//!
//! The *reloadable crates* are the application's library and the workspace members it depends on
//! by path (ADR-0394 §1); the dylib holds each of their normal dependencies that is not itself
//! reloadable, procedural macros aside. `flui run` writes, under the project's target directory,
//! a workspace of two crates of its own ([`manifest`]): the dylib, which names each dependency
//! (`use <crate> as _;`), and a launcher, which depends on it and on the reload package. The dylib
//! is built as the launcher's dependency, the one way cargo passes it `-C prefer-dynamic`, so std
//! is the shared one too. Every build of the tool goes to a target directory of its own and gives
//! each crate `--cfg flui_dev_reload` after the author's rustflags: a plain `cargo build` passes
//! neither, so the two share no artifact.
//!
//! A dependency gets the features cargo built it with for the application's library, read from
//! that build's messages: `cargo metadata` resolves the features of every target at once, a
//! development dependency's included. Cargo can still give a crate another unit in the dylib's
//! build than in the application's (a feature the reload package adds, a profile, a patch), and
//! such a crate would be linked again into every image without an error, so the build ends with
//! the two builds' units compared ([`units`]) and a crate whose units differ named.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::Command;

use cargo_metadata::{DependencyKind, Metadata, Package, PackageId, TargetKind};
use flui_protocol::build::Diagnostics;

use super::launch;
use crate::build::source_paths;
use crate::build::util::cargo_messages::BuiltLibrary;

mod manifest;
mod units;

pub(crate) use units::UnitMismatch;

/// The `cfg` every crate of the tool's builds is compiled with, and no other build's.
pub(crate) const RELOAD_CFG: &str = "flui_dev_reload";

/// The directory under the project's target directory that holds the tool's builds.
const TOOL_DIRECTORY: &str = "flui-dev";

/// The generated dylib's package.
const DYLIB_PACKAGE: &str = "flui-dev-dylib";

/// The generated dylib's crate, as its launcher and each image link it.
const DYLIB_CRATE: &str = "flui_dev_dylib";

/// The generated launcher's package.
const LAUNCHER_PACKAGE: &str = "flui-dev-launcher";

/// The package whose `main` the launcher runs (ADR-0394 §1).
const RELOAD_PACKAGE: &str = "flui-hot-reload";

/// The facade, whose version and source the reload package shares.
const FACADE_PACKAGE: &str = "flui";

/// Why the development dylib could not be built.
#[derive(Debug, thiserror::Error)]
pub(crate) enum DevDylibError {
    /// The project's `cargo metadata` failed or named no library.
    #[error("{0}")]
    Project(String),
    /// A dependency comes from a source the generated manifest cannot name.
    #[error("`{package}` comes from `{origin}`, which the development dylib cannot name")]
    UnsupportedSource { package: String, origin: String },
    /// The reload package is not where the facade's source puts it.
    #[error("the reload package `{RELOAD_PACKAGE}` is not at {}", .0.display())]
    NoReloadPackage(PathBuf),
    /// The generated workspace could not be written.
    #[error("could not write the development dylib's workspace in {}: {error}", .dir.display())]
    Write { dir: PathBuf, error: std::io::Error },
    /// A build failed; its compiler errors, which cargo has already printed.
    #[error("the {what} did not build")]
    Build {
        what: &'static str,
        errors: Diagnostics,
    },
    /// A build succeeded without the file it is built for.
    #[error("the build of the {0} named no file for it")]
    NoArtifact(&'static str),
    /// A crate would be linked twice.
    #[error(transparent)]
    Units(#[from] UnitMismatch),
}

/// Where a dependency comes from, as a manifest names it.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Source {
    /// A directory.
    Path(PathBuf),
    /// A registry, crates.io when `index` is `None`, at the version the lock file holds.
    Registry {
        version: String,
        index: Option<String>,
    },
    /// A git repository at a commit.
    Git { url: String, rev: String },
}

impl Source {
    fn of(package: &Package) -> Result<Self, DevDylibError> {
        let Some(source) = &package.source else {
            let dir = package
                .manifest_path
                .parent()
                .map(|dir| dir.as_std_path().to_path_buf())
                .ok_or_else(|| {
                    DevDylibError::Project(format!("`{}` has no manifest directory", package.name))
                })?;
            return Ok(Self::Path(dir));
        };
        let version = package.version.to_string();
        if source.is_crates_io() {
            return Ok(Self::Registry {
                version,
                index: None,
            });
        }
        let repr = source.repr.as_str();
        let unsupported = || DevDylibError::UnsupportedSource {
            package: package.name.to_string(),
            origin: repr.to_owned(),
        };
        if let Some(index) = repr.strip_prefix("registry+") {
            return Ok(Self::Registry {
                version,
                index: Some(index.to_owned()),
            });
        }
        if repr.starts_with("sparse+") {
            return Ok(Self::Registry {
                version,
                index: Some(repr.to_owned()),
            });
        }
        if let Some(git) = repr.strip_prefix("git+") {
            let (location, rev) = git.split_once('#').ok_or_else(unsupported)?;
            let url = location.split_once('?').map_or(location, |(url, _)| url);
            return Ok(Self::Git {
                url: url.to_owned(),
                rev: rev.to_owned(),
            });
        }
        Err(unsupported())
    }
}

/// A dependency the dylib holds.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Held {
    id: PackageId,
    /// The key the dylib's manifest names it by: its package's name, with its version where two
    /// held packages share one.
    key: String,
    package: String,
    source: Source,
}

/// What the dylib holds for one application: see the [module docs](self).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Plan {
    /// The application's library package.
    library: PackageId,
    /// The application's library and the workspace members it depends on by path.
    reloadable: BTreeSet<PackageId>,
    /// The dependencies of the reloadable crates the dylib holds, by key.
    held: Vec<Held>,
    /// The reload package, from the facade's source.
    reload: Source,
}

impl Plan {
    /// What the dylib of `library`, a package of `metadata`, holds. `metadata` is resolved for
    /// the host alone (`--filter-platform`), whose build the dylib serves.
    ///
    /// # Errors
    ///
    /// When `metadata` has no resolved graph or no facade, or a dependency comes from a source a
    /// manifest cannot name.
    pub(crate) fn of(metadata: &Metadata, library: &PackageId) -> Result<Self, DevDylibError> {
        let resolve = metadata.resolve.as_ref().ok_or_else(|| {
            DevDylibError::Project("cargo metadata resolved no dependency graph".to_owned())
        })?;
        let nodes: BTreeMap<&PackageId, &cargo_metadata::Node> =
            resolve.nodes.iter().map(|node| (&node.id, node)).collect();
        let normal = |id: &PackageId| -> Vec<&PackageId> {
            nodes.get(id).map_or_else(Vec::new, |node| {
                node.deps
                    .iter()
                    .filter(|dep| {
                        dep.dep_kinds
                            .iter()
                            .any(|kind| kind.kind == DependencyKind::Normal)
                    })
                    .map(|dep| &dep.pkg)
                    .collect()
            })
        };
        let members: BTreeSet<&PackageId> = metadata.workspace_members.iter().collect();
        let mut reloadable = BTreeSet::from([library.clone()]);
        let mut pending = vec![library];
        while let Some(id) = pending.pop() {
            for dep in normal(id) {
                if members.contains(dep) && reloadable.insert(dep.clone()) {
                    pending.push(dep);
                }
            }
        }
        let mut held_ids = BTreeSet::new();
        for id in &reloadable {
            for dep in normal(id) {
                if !reloadable.contains(dep) && !is_proc_macro(&metadata[dep]) {
                    held_ids.insert(dep.clone());
                }
            }
        }
        let mut names: BTreeMap<&str, usize> = BTreeMap::new();
        for id in &held_ids {
            *names.entry(metadata[id].name.as_str()).or_default() += 1;
        }
        let held = held_ids
            .iter()
            .filter_map(|id| {
                let package = &metadata[id];
                has_library(package).then_some(())?;
                let key = if names[package.name.as_str()] > 1 {
                    format!("{}-{}", package.name, package.version).replace(['.', '+'], "-")
                } else {
                    package.name.to_string()
                };
                Some(Source::of(package).map(|source| Held {
                    id: id.clone(),
                    key,
                    package: package.name.to_string(),
                    source,
                }))
            })
            .collect::<Result<Vec<Held>, DevDylibError>>()?;
        let reload = reload_source(metadata)?;
        Ok(Self {
            library: library.clone(),
            reloadable,
            held,
            reload,
        })
    }
}

fn is_proc_macro(package: &Package) -> bool {
    package
        .targets
        .iter()
        .any(|target| target.kind.contains(&TargetKind::ProcMacro))
}

/// Whether `package` has a library another crate can link.
fn has_library(package: &Package) -> bool {
    package.targets.iter().any(|target| {
        target
            .kind
            .iter()
            .any(|kind| matches!(kind, TargetKind::Lib | TargetKind::RLib | TargetKind::DyLib))
    })
}

/// The reload package's source: beside the facade, at its version. A facade from a directory is
/// FLUI's own checkout, which holds the package under `packages/`.
fn reload_source(metadata: &Metadata) -> Result<Source, DevDylibError> {
    let facade = metadata
        .packages
        .iter()
        .find(|package| package.name.as_str() == FACADE_PACKAGE)
        .ok_or_else(|| {
            DevDylibError::Project(format!(
                "the application does not depend on `{FACADE_PACKAGE}`"
            ))
        })?;
    match Source::of(facade)? {
        Source::Path(dir) => {
            let dir = dir.join("packages").join(RELOAD_PACKAGE);
            if dir.join("Cargo.toml").is_file() {
                Ok(Source::Path(dir))
            } else {
                Err(DevDylibError::NoReloadPackage(dir))
            }
        }
        source => Ok(source),
    }
}

/// A built development dylib and the launcher that links it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DevDylib {
    /// The dylib.
    pub(crate) dylib: PathBuf,
    /// The launcher's executable.
    pub(crate) launcher: PathBuf,
    /// The tool's own target directory, which an image is built into too.
    pub(crate) target_dir: PathBuf,
}

/// How the tool builds for one project.
#[derive(Debug, Clone)]
pub(crate) struct Builds<'a> {
    /// The application's workspace root, where each cargo command runs, so it reads the project's
    /// toolchain and cargo configuration.
    pub(crate) workspace_root: &'a Path,
    /// The application's library manifest.
    pub(crate) library_manifest: &'a Path,
    /// The project's target directory, which the tool's builds go under.
    pub(crate) target_directory: &'a Path,
    /// The host the builds are for, whose rustflags they join.
    pub(crate) host: &'a str,
    /// The cargo profile, `dev` when `None`.
    pub(crate) profile: Option<&'a str>,
}

impl Builds<'_> {
    /// The tool's target directory.
    fn target_dir(&self) -> PathBuf {
        self.target_directory.join(TOOL_DIRECTORY).join("target")
    }

    /// The generated workspace's directory.
    fn workspace_dir(&self) -> PathBuf {
        self.target_directory.join(TOOL_DIRECTORY).join("workspace")
    }

    /// A `cargo build` of the tool's: its target directory, the host named as the target (so the
    /// host's own units, a build script's and a procedural macro's, are written apart and take
    /// no reload `cfg`), its profile, and the reload `cfg` after the author's rustflags.
    fn cargo(&self) -> Result<Command, DevDylibError> {
        let source = source_paths::rustflags_source(self.workspace_root, self.host)
            .map_err(|error| DevDylibError::Project(error.to_string()))?;
        let flags = source.joined(&["--cfg".to_owned(), RELOAD_CFG.to_owned()]);
        let mut cmd = Command::new("cargo");
        cmd.current_dir(self.workspace_root)
            .arg("build")
            .arg("--target-dir")
            .arg(self.target_dir())
            .args(["--target", self.host])
            .args(&flags.args)
            .envs(flags.env.iter().map(|(name, value)| (*name, value)));
        if let Some(profile) = self.profile {
            cmd.args(["--profile", profile]);
        }
        Ok(cmd)
    }

    /// Builds the application's library, writes the dylib's workspace with the features that
    /// build chose, builds the launcher and the dylib, and compares the two builds' units.
    ///
    /// # Errors
    ///
    /// When a build fails, the workspace cannot be written, or a crate's units differ.
    pub(crate) fn dev_dylib(&self, plan: &Plan) -> Result<DevDylib, DevDylibError> {
        let mut library = self.cargo()?;
        library
            .arg("--lib")
            .arg("--manifest-path")
            .arg(self.library_manifest);
        let application = launch::messages(library).map_err(|errors| DevDylibError::Build {
            what: "application's library",
            errors,
        })?;
        let features: BTreeMap<&PackageId, &[String]> = application
            .libraries
            .iter()
            .map(|built| (&built.package_id, built.features.as_slice()))
            .collect();
        let dir = self.workspace_dir();
        let root_manifest = self.workspace_root.join("Cargo.toml");
        manifest::write(&dir, plan, &features, &root_manifest).map_err(|error| {
            DevDylibError::Write {
                dir: dir.clone(),
                error,
            }
        })?;

        let mut launcher = self.cargo()?;
        launcher
            .arg("--manifest-path")
            .arg(dir.join("Cargo.toml"))
            .args(["-p", LAUNCHER_PACKAGE]);
        let built = launch::messages(launcher).map_err(|errors| DevDylibError::Build {
            what: "development dylib",
            errors,
        })?;
        units::check(
            &application.libraries,
            &built.libraries,
            &plan.reloadable,
            &self.target_dir().join(self.host),
        )?;
        let dylib = dylib_file(&built.libraries).ok_or(DevDylibError::NoArtifact("dylib"))?;
        let launcher = built
            .executables
            .into_iter()
            .find(|binary| binary.name == LAUNCHER_PACKAGE)
            .ok_or(DevDylibError::NoArtifact("launcher"))?
            .path;
        Ok(DevDylib {
            dylib,
            launcher,
            target_dir: self.target_dir(),
        })
    }
}

/// The dylib's file among the units a build wrote.
fn dylib_file(libraries: &[BuiltLibrary]) -> Option<PathBuf> {
    let suffix = std::env::consts::DLL_SUFFIX;
    libraries
        .iter()
        .filter(|built| built.name == DYLIB_CRATE)
        .flat_map(|built| &built.filenames)
        .find(|file| file.to_string_lossy().ends_with(suffix))
        .cloned()
}

#[cfg(test)]
mod tests;
