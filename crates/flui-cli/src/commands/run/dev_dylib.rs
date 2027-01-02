//! The development dylib (ADR-0096 §3, §4): every dependency of the application's reloadable
//! crates, linked once into a `dylib` that the launcher and every image of the application share.
//!
//! The *reloadable crates* are the application's library and the workspace members it depends on
//! by path (ADR-0394 §1); the dylib holds each of their normal dependencies that is not itself
//! reloadable, procedural macros aside. `flui run` writes, under the project's target directory,
//! a workspace of two crates of its own ([`manifest`]): the dylib, which names each dependency
//! (`extern crate <crate> as _;`), and a launcher, which depends on it and on the reload package.
//! The dylib is built as the launcher's dependency, the one way cargo passes it
//! `-C prefer-dynamic`, so std is the shared one too. Every build of the tool goes to a target
//! directory of its own, names the host as its target, and gives every crate compiled for it
//! `--cfg flui_dev_reload` after the author's rustflags: a plain `cargo build` passes neither, so
//! the two share no artifact. A build script and a procedural macro are compiled for the host,
//! apart, and take no `cfg`.
//!
//! A dependency gets the features cargo built it with for the target in the application's
//! library build, read from
//! that build's messages: `cargo metadata` resolves the features of every target at once, a
//! development dependency's included. Cargo can still give a crate another unit in the dylib's
//! build than in the application's (a feature the reload package adds, a profile, a patch), and
//! such a crate would be linked again into every image without an error, so the build ends with
//! the two builds' units compared ([`units`]) and a crate whose units differ named.
//!
//! The image (ADR-0394 §1) is the application's library built as a `cdylib` against the dylib:
//! only its own compile takes the image's `cfg`, under which `#[flui::main]` names the dylib, with
//! the dylib as an `--extern` and one directory of links to its units, so every crate the
//! dylib holds is linked from it and the image holds the reloadable crates alone. The launcher's
//! `main` runs the facade's development launch with the reload package's `ImageReloadHook`.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Command;

use cargo_metadata::{DependencyKind, Metadata, Package, PackageId, TargetKind};
use flui_protocol::overlay::Diagnostics;

use super::launch;
use crate::build::rustflags;
use crate::build::toolchain::cargo_config;
use crate::build::toolchain::cargo_messages::BuiltLibrary;
use crate::interrupt::Stop;

pub(crate) mod image_compile;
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

/// The reload package's feature that builds its host hooks, `ImageReloadHook` among them.
const RELOAD_HOOK_FEATURE: &str = "host-hook";

/// The `cfg` of the one crate an image build compiles: the application's library, whose
/// `#[flui::main]` then links the dylib (ADR-0394 §1).
const IMAGE_CFG: &str = "flui_dev_image";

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
    /// The dylib exports more symbols than the host's budget (ADR-0096 §4).
    #[error(
        "the development dylib exports {count} symbols, over the {budget} that leave a Windows \
         DLL room for the dependencies an application adds"
    )]
    Exports { count: usize, budget: usize },
    /// The dylib's export table could not be read.
    #[error("could not read the exports of {}: {why}", .path.display())]
    UnreadableExports { path: PathBuf, why: String },
}

impl DevDylibError {
    /// Whether no edit of the application's code can fix this failure, so the run goes on by the
    /// static build until the dependencies change (ADR-0096 §4): the dylib holds more exports
    /// than the host's budget, its export table cannot be read, or the build of the dylib and the
    /// launcher failed after the application's library built. That build holds none of the
    /// application's code: what fails there is its link (on Windows, a PE export table past
    /// 65,535, which `link.exe` names `LNK1189` and `lld-link` does not tell apart from its other
    /// failures), the launcher's own crates or the environment, and an edit of the application
    /// changes none of them. Any other failure is reported as a build error, which the next edit
    /// builds again.
    pub(crate) fn fixed_only_by_dependencies(&self) -> bool {
        match self {
            Self::Exports { .. } | Self::UnreadableExports { .. } => true,
            Self::Build { what, .. } => *what == DYLIB_BUILD,
            Self::Project(_)
            | Self::UnsupportedSource { .. }
            | Self::NoReloadPackage(_)
            | Self::Write { .. }
            | Self::NoArtifact(_)
            | Self::Units(_) => false,
        }
    }
}

/// What the build of the generated workspace is called in its errors: the dylib and the launcher.
const DYLIB_BUILD: &str = "development dylib";

/// The exports a development dylib may hold on Windows (ADR-0096 §4): a PE export table numbers
/// its entries with 16 bits, so 65,535 at most, and the rest is the margin for the dependencies an
/// application adds after the count was measured. Other hosts' loaders have no such table, and
/// their dylibs are not counted.
pub(crate) const EXPORT_BUDGET: Option<usize> = if cfg!(windows) { Some(55_000) } else { None };

/// Whether `count` exports fit `budget`.
fn within_export_budget(count: usize, budget: usize) -> Result<(), DevDylibError> {
    if count > budget {
        Err(DevDylibError::Exports { count, budget })
    } else {
        Ok(())
    }
}

/// How many symbols the dynamic library at `path` exports.
fn export_count(path: &Path) -> Result<usize, DevDylibError> {
    use object::Object as _;

    let unreadable = |why: String| DevDylibError::UnreadableExports {
        path: path.to_path_buf(),
        why,
    };
    let bytes = std::fs::read(path).map_err(|error| unreadable(error.to_string()))?;
    let file = object::File::parse(&*bytes).map_err(|error| unreadable(error.to_string()))?;
    let mut count = 0_usize;
    // An export that cannot be read ends the count, as it ends `exports_symbol`'s walk.
    for export in file
        .exports()
        .map_err(|error| unreadable(error.to_string()))?
    {
        export.map_err(|error| unreadable(error.to_string()))?;
        count += 1;
    }
    Ok(count)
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
    /// A git repository, by the branch, tag or revision its source names (`(kind, value)`), or its
    /// default branch; the lock file holds the commit.
    Git {
        url: String,
        reference: Option<(String, String)>,
    },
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
            let (location, _commit) = git.split_once('#').ok_or_else(unsupported)?;
            let (url, query) = location.split_once('?').unwrap_or((location, ""));
            // The reference the lock file's source names: the same source, so cargo keeps the
            // commit it holds.
            let reference = match query
                .split_once('=')
                .filter(|(_, value)| !value.contains('&'))
            {
                None if query.is_empty() => None,
                Some((kind @ ("branch" | "tag" | "rev"), value)) => Some((
                    kind.to_owned(),
                    percent_decoded(value).ok_or_else(unsupported)?,
                )),
                _ => return Err(unsupported()),
            };
            return Ok(Self::Git {
                url: url.to_owned(),
                reference,
            });
        }
        Err(unsupported())
    }
}

/// `text` with each `%XX` escape cargo writes into a source's query decoded; `None` when an
/// escape is malformed or the bytes are not UTF-8.
fn percent_decoded(text: &str) -> Option<String> {
    let mut bytes = Vec::with_capacity(text.len());
    let mut rest = text.as_bytes();
    while let Some((&byte, tail)) = rest.split_first() {
        if byte == b'%' {
            let hex = tail.get(..2)?;
            if !hex.iter().all(u8::is_ascii_hexdigit) {
                return None;
            }
            let hex = std::str::from_utf8(hex).ok()?;
            bytes.push(u8::from_str_radix(hex, 16).ok()?);
            rest = tail.get(2..)?;
        } else {
            bytes.push(byte);
            rest = tail;
        }
    }
    String::from_utf8(bytes).ok()
}

/// A dependency the dylib holds.
#[derive(Debug, Clone, PartialEq, Eq)]
struct DylibDependency {
    id: PackageId,
    /// The key the dylib's manifest names it by: its package's name, numbered where several
    /// held packages share one.
    key: String,
    package: String,
    source: Source,
}

/// What the dylib holds for one application: see the [module docs](self).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Plan {
    /// The application's library.
    library: PackageId,
    /// The application's library and the workspace members it depends on by path.
    reloadable: BTreeSet<PackageId>,
    /// The dependencies of the reloadable crates the dylib holds, by key.
    dylib_dependencies: Vec<DylibDependency>,
    /// The reload package, from the facade's source.
    reload: Source,
}

impl Plan {
    /// What the dylib of `library`, a package of `metadata`, holds. A dependency the application's
    /// build does not compile (another platform's, an optional one only a development dependency
    /// turns on) is left out when the workspace is written.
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
        // The packages of one name are told apart by their order, which a version alone does not
        // do for one version from two sources.
        let mut seen: BTreeMap<&str, usize> = BTreeMap::new();
        let dylib_dependencies = held_ids
            .iter()
            .filter_map(|id| {
                let package = &metadata[id];
                has_library(package).then_some(())?;
                let name = package.name.as_str();
                let key = if names[name] > 1 {
                    let nth = seen.entry(name).or_default();
                    *nth += 1;
                    format!("{name}-dup{nth}")
                } else {
                    name.to_owned()
                };
                Some(Source::of(package).map(|source| DylibDependency {
                    id: id.clone(),
                    key,
                    package: package.name.to_string(),
                    source,
                }))
            })
            .collect::<Result<Vec<DylibDependency>, DevDylibError>>()?;
        // The launcher links the facade from the dylib: one held copy, never a reloadable one,
        // which the image would hold beside the launcher's.
        let facades = dylib_dependencies
            .iter()
            .filter(|dylib_dependency| dylib_dependency.package == FACADE_PACKAGE)
            .count();
        if facades != 1 {
            let why = if facades > 1 {
                format!("depends on {facades} packages named `{FACADE_PACKAGE}`")
            } else if reloadable
                .iter()
                .any(|id| metadata[id].name.as_str() == FACADE_PACKAGE)
            {
                format!(
                    "takes `{FACADE_PACKAGE}` from its own workspace, so it would reload with the \
                     application"
                )
            } else {
                format!("does not depend on `{FACADE_PACKAGE}`")
            };
            return Err(DevDylibError::Project(format!(
                "the application's library {why}: the development dylib needs one `{FACADE_PACKAGE}` \
                 from outside the application's workspace"
            )));
        }
        let reload = reload_source(metadata)?;
        Ok(Self {
            library: library.clone(),
            reloadable,
            dylib_dependencies,
            reload,
        })
    }

    /// The facade among the held dependencies, which the launcher names too.
    fn facade(&self) -> Option<&DylibDependency> {
        self.dylib_dependencies
            .iter()
            .find(|dylib_dependency| dylib_dependency.package == FACADE_PACKAGE)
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
    linkable_library(package).is_some()
}

/// The library of `package` another crate can link, whatever crate types it declares beside
/// the default (`lib`, `rlib`, `dylib`): `None` for a package of binaries, a `cdylib` or
/// `staticlib` alone, or a procedural macro.
pub(super) fn linkable_library(package: &Package) -> Option<&cargo_metadata::Target> {
    package.targets.iter().find(|target| {
        target
            .kind
            .iter()
            .any(|kind| matches!(kind, TargetKind::Lib | TargetKind::RLib | TargetKind::DyLib))
    })
}

/// The reload package's source: beside the facade, at its version. A facade from a directory is
/// FLUI's own checkout, which holds the package under `crates/`.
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
            let dir = dir.join("crates").join(RELOAD_PACKAGE);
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
    /// The launcher's executable, with the paths the build linked it from, which its library
    /// path names.
    pub(crate) launcher: launch::BuiltExecutable,
    /// The tool's own target directory, which an image is built into too.
    pub(crate) target_dir: PathBuf,
    /// The files of the units the dylib was linked from, which [`gather_units`] links into the
    /// one directory an image's build searches.
    pub(crate) units: Vec<PathBuf>,
    /// How many symbols the dylib exports, counted where the host has a budget for them.
    pub(crate) exports: Option<usize>,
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
    /// The features the build turns on beyond the package's defaults, for the application's
    /// library and its image (`DesktopBuild::features`); the dylib takes the ones its build chose.
    pub(crate) features: &'a [String],
    /// The environment the application's floors give every build (ADR-0244 §10).
    pub(crate) env: &'a [(&'static str, String)],
    /// The exports the dylib may hold, counted after it links: [`EXPORT_BUDGET`] on the host that
    /// has one, `None` where nothing is counted.
    pub(crate) export_budget: Option<usize>,
    /// The `flui` an image's build names cargo's rustc wrapper, which records the image's
    /// compile ([`CompileCommand`](image_compile::CompileCommand)); `None` records none.
    pub(crate) recorder: Option<&'a Path>,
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
    /// no reload `cfg`), its profile, and the reload `cfg` after the author's rustflags, with the
    /// image's `cfg` declared, which only an image build sets.
    fn cargo(&self) -> Result<Command, DevDylibError> {
        self.cargo_running("build")
    }

    /// [`cargo`](Self::cargo) with `subcommand` in place of `build`.
    fn cargo_running(&self, subcommand: &str) -> Result<Command, DevDylibError> {
        let source = rustflags::rustflags_source(self.workspace_root, self.host)
            .map_err(|error| DevDylibError::Project(error.to_string()))?;
        let flags = source.joined(&[
            "--cfg".to_owned(),
            RELOAD_CFG.to_owned(),
            format!("--check-cfg=cfg({IMAGE_CFG})"),
        ]);
        let mut cmd = Command::new("cargo");
        cmd.current_dir(self.workspace_root)
            .arg(subcommand)
            .arg("--target-dir")
            .arg(self.target_dir())
            .args(["--target", self.host])
            .args(&flags.args)
            .envs(flags.env.iter().map(|(name, value)| (*name, value)))
            .envs(self.env.iter().map(|(name, value)| (*name, value)));
        if let Some(profile) = self.profile {
            cmd.args(["--profile", profile]);
        }
        Ok(cmd)
    }

    /// [`cargo_running`](Self::cargo_running) `subcommand` of the application's library, with
    /// the run's features.
    fn library(&self, subcommand: &str) -> Result<Command, DevDylibError> {
        let mut cmd = self.cargo_running(subcommand)?;
        cmd.arg("--lib")
            .arg("--manifest-path")
            .arg(self.library_manifest)
            .args(
                self.features
                    .iter()
                    .flat_map(|feature| ["--features", feature.as_str()]),
            );
        Ok(cmd)
    }

    /// Builds the application's library, writes the dylib's workspace with the features that
    /// build chose, builds the launcher and the dylib, and compares the two builds' units.
    ///
    /// # Errors
    ///
    /// When `flui.toml` cannot be honoured, a build fails, the workspace cannot be written, or a
    /// crate's units differ.
    pub(crate) fn dev_dylib(&self, plan: &Plan) -> Result<DevDylib, DevDylibError> {
        // The dylib holds the runtime, which is compiled with the project's languages.
        let package = self
            .library_manifest
            .parent()
            .unwrap_or(self.workspace_root);
        crate::config::sync_app_env_of_project_at(package)
            .map_err(|error| DevDylibError::Project(error.to_string()))?;
        let library = self.library("build")?;
        let application =
            launch::messages(library, &Stop::default()).map_err(|errors| DevDylibError::Build {
                what: "application's library",
                errors,
            })?;
        let target_output = self.target_dir().join(self.host);
        let features = units::target_features(&application.libraries, &target_output);
        if plan
            .facade()
            .is_some_and(|facade| !features.contains_key(&facade.id))
        {
            return Err(DevDylibError::Project(format!(
                "the application's build did not compile `{FACADE_PACKAGE}` for {}",
                self.host
            )));
        }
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
        let built = launch::messages(launcher, &Stop::default()).map_err(|errors| {
            DevDylibError::Build {
                what: DYLIB_BUILD,
                errors,
            }
        })?;
        units::check(
            &application.libraries,
            &built.libraries,
            &plan.reloadable,
            &target_output,
        )?;
        let dylib = dylib_file(&built.libraries).ok_or(DevDylibError::NoArtifact("dylib"))?;
        // A PE export table holds 65,535 entries: an application whose dependencies come near it
        // goes on by the static build before a dependency it adds fails the link (ADR-0096 §4).
        let exports = match self.export_budget {
            Some(budget) => {
                let count = export_count(&dylib)?;
                within_export_budget(count, budget)?;
                Some(count)
            }
            None => None,
        };
        let units = built
            .libraries
            .iter()
            .flat_map(|unit| unit.filenames.iter().cloned())
            .collect::<Vec<PathBuf>>();
        let launcher = launch::BuiltExecutable {
            path: built
                .executables
                .into_iter()
                .find(|binary| binary.name == LAUNCHER_PACKAGE)
                .ok_or(DevDylibError::NoArtifact("launcher"))?
                .path,
            linked_paths: built.linked_paths,
        };
        Ok(DevDylib {
            dylib,
            launcher,
            target_dir: self.target_dir(),
            units,
            exports,
        })
    }

    /// Builds the application's library as an image (ADR-0394 §1): a `cdylib` of the reloadable
    /// crates alone, which links `dev`'s dylib, and std, for every other crate, found through
    /// `units`, the directory [`gather_units`] filled with the dylib's units, and answers the
    /// file the build wrote. The build writes it in place, so the caller stages a copy before
    /// a launcher maps it. A compile of the image the build runs is recorded to `record` by the
    /// [`recorder`](Self::recorder), unless the author names a rustc wrapper of their own.
    ///
    /// # Errors
    ///
    /// When the build fails or names no image.
    pub(crate) fn image(
        &self,
        plan: &Plan,
        dev: &DevDylib,
        units: &Path,
        record: &Path,
    ) -> Result<PathBuf, DevDylibError> {
        let mut image = self.library("rustc")?;
        image.args(["--crate-type", "cdylib"]);
        if let Some(recorder) = self.recorder {
            let configs = cargo_config::tables_by_precedence(
                self.workspace_root,
                cargo_config::cargo_home(self.workspace_root),
            );
            if !image_compile::authored_wrapper(|name| std::env::var_os(name), &configs) {
                image
                    .env("RUSTC_WRAPPER", recorder)
                    .env(image_compile::RECORD_VARIABLE, record);
            }
        }
        let mut extern_dylib = OsString::from(format!("{DYLIB_CRATE}="));
        extern_dylib.push(&dev.dylib);
        let mut rustc: Vec<OsString> = vec![
            "--cfg".into(),
            IMAGE_CFG.into(),
            "--extern".into(),
            extern_dylib,
            "-C".into(),
            "prefer-dynamic".into(),
        ];
        let mut search = OsString::from("dependency=");
        search.push(units);
        rustc.extend(["-L".into(), search]);
        let built =
            launch::messages_passing(image, &rustc, &Stop::default()).map_err(|errors| {
                DevDylibError::Build {
                    what: "application's image",
                    errors,
                }
            })?;
        let suffix = std::env::consts::DLL_SUFFIX;
        built
            .libraries
            .iter()
            .filter(|built| built.package_id == plan.library)
            .flat_map(|built| &built.filenames)
            .find(|file| file.to_string_lossy().ends_with(suffix))
            .cloned()
            .ok_or(DevDylibError::NoArtifact("image"))
    }
}

/// Links each of `files`, the units the dylib was linked from, into `dir`, made afresh so a unit
/// a later dylib build replaced is not found beside its successor: the one directory an image's
/// build searches for the crates the dylib names (cargo writes each unit to a directory of its
/// own, and hundreds of search paths pass Windows' 32,767 characters of command line). `dir` is
/// the run's own, so no other run's dylib build rewrites it while this run's image builds. Cargo
/// names a unit's files by its hash, so two units do not share a name, and a name seen twice is
/// the same unit listed again. A file that cannot be hard-linked (another volume, a file system
/// without links) is copied.
///
/// # Errors
///
/// When `dir` cannot be emptied or made, or a file can be neither linked nor copied.
pub(crate) fn gather_units(dir: &Path, files: &[PathBuf]) -> std::io::Result<()> {
    match std::fs::remove_dir_all(dir) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    std::fs::create_dir_all(dir)?;
    for file in files {
        let Some(name) = file.file_name() else {
            continue;
        };
        let link = dir.join(name);
        if link.exists() {
            continue;
        }
        if std::fs::hard_link(file, &link).is_err() {
            std::fs::copy(file, &link)?;
        }
    }
    Ok(())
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
pub(super) mod tests;
