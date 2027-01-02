//! The test programs of a run: which cargo builds, what cargo starts each one with, and the tests
//! each holds.
//!
//! Cargo alone knows the directory and the variables a test program runs with (the package's
//! `CARGO_*`, the path its dynamic libraries are found on), so it is asked rather than copied: a
//! second `cargo test`, over programs just built, names this program the runner of this machine's.
//! Started so ([`COLLECT_VARIABLE`]), it writes down what it was started with and runs nothing.
//!
//! A program built for another target cannot be started here: cargo runs it whole in that second
//! `cargo test`, through the runner configured for its target.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::{OsStr, OsString};
use std::io;
use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, SystemTime};

use cargo_metadata::camino::Utf8PathBuf;
use cargo_metadata::{Message, Metadata, PackageId, TargetKind};
use serde::{Deserialize, Serialize};

use super::built_of::Artifacts;
use super::harness_args::HarnessArgs;
use super::harness_report::Target;
use super::host_runner;
use crate::build::toolchain::cargo::metadata_failed;
use crate::build::toolchain::environment::rust_host_triple;
use crate::compiler_stand_in;
use crate::error::{CliError, CliResult, ResultExt};
use crate::interrupt::Stop;
use crate::process_tree::{End, follow};
use crate::runner::{CargoCommand, CommandFailure};

/// The variable that makes this program stand in for a test program cargo starts. Its value is the
/// directory the start is written down in.
pub(crate) const COLLECT_VARIABLE: &str = "FLUI_TEST_COLLECT";

/// Which tests of the project a run takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Scope {
    /// Every test, documentation examples included.
    All,
    /// Every test but the documentation examples.
    Programs,
    /// The tests inside the library and the binaries.
    Unit,
    /// The tests in `tests/`.
    Integration,
}

/// A test program, and what cargo starts it with.
#[derive(Debug, Clone)]
pub(super) struct Program {
    /// How the run names it.
    pub(super) target: Target,
    /// Its name in the manifest.
    pub(super) name: String,
    /// It is built on the standard harness, which lists its tests and runs one by name.
    pub(super) has_harness: bool,
    /// Its tests are those inside a library.
    pub(super) is_of_library: bool,
    /// When cargo wrote it, or a program of its package that it may start if that was later; none
    /// where the file system does not say.
    pub(super) written: Option<SystemTime>,
    start: Start,
    /// What the project's configuration starts it through, with its arguments.
    runner: Vec<OsString>,
}

/// What cargo starts a test program with.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Start {
    executable: PathBuf,
    directory: PathBuf,
    /// The variables whose values are Unicode; the rest a program inherits as they are.
    variables: BTreeMap<String, String>,
}

/// A test of a program.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ProgramTest {
    /// The test's path in its program.
    pub(super) name: String,
    /// The run leaves it out, as its attribute asks.
    pub(super) is_ignored: bool,
}

/// The tests of a program a run asked for.
#[derive(Debug, Default)]
pub(super) struct Listing {
    pub(super) tests: Vec<ProgramTest>,
    /// How many were left out.
    pub(super) filtered_out: u64,
}

/// Why the tests of a program are not known.
#[derive(Debug)]
pub(super) enum Unlisted {
    /// The program did not list them: what it said.
    Failed(String),
    /// The run was stopped.
    Interrupted,
}

/// A library whose documentation examples `cargo test` runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Documented {
    pub(super) package: String,
    /// What names the package to cargo, and no other.
    pub(super) spec: String,
    /// How a run names the examples.
    pub(super) label: String,
}

impl Program {
    /// Its file.
    pub(super) fn executable(&self) -> &Path {
        &self.start.executable
    }

    /// Has it started with `value` in the variable `name`.
    pub(super) fn set_variable(&mut self, name: &str, value: &str) {
        let variables = &mut self.start.variables;
        variables.insert(name.to_owned(), value.to_owned());
    }

    /// The value cargo starts it with of the variable `name`.
    pub(super) fn variable(&self, name: &str) -> Option<&str> {
        self.start.variables.get(name).map(String::as_str)
    }

    /// The command that runs the program with `arguments`, reading no input.
    pub(super) fn command<A: AsRef<OsStr>>(
        &self,
        arguments: impl IntoIterator<Item = A>,
    ) -> Command {
        let mut command = match self.runner.split_first() {
            Some((runner, its)) => {
                let mut command = Command::new(runner);
                command.args(its).arg(&self.start.executable);
                command
            }
            None => Command::new(&self.start.executable),
        };
        command
            .current_dir(&self.start.directory)
            .envs(&self.start.variables)
            .stdin(Stdio::null())
            .args(arguments);
        command
    }

    /// The tests `args` choose, which the program has `limit` to say.
    fn list(&self, args: &HarnessArgs, limit: Duration, stop: &Stop) -> Result<Listing, Unlisted> {
        let choosing = || args.choosing.iter().map(String::as_str);
        let chosen = self.names(choosing(), limit, stop)?;
        let ignored = if args.takes_ignored {
            Vec::new()
        } else {
            self.names(choosing().chain(["--ignored"]), limit, stop)?
        };
        let all = if args.choosing.is_empty() {
            chosen.len()
        } else {
            self.names(std::iter::empty::<&str>(), limit, stop)?.len()
        };
        let left_out = u64::try_from(all.saturating_sub(chosen.len())).unwrap_or(u64::MAX);
        Ok(Listing {
            tests: chosen
                .into_iter()
                .map(|name| ProgramTest {
                    is_ignored: ignored.contains(&name),
                    name,
                })
                .collect(),
            filtered_out: left_out,
        })
    }

    fn names<'a>(
        &self,
        arguments: impl Iterator<Item = &'a str>,
        limit: Duration,
        stop: &Stop,
    ) -> Result<Vec<String>, Unlisted> {
        let command = self.command(arguments.chain(["--list", "--format", "terse"]));
        let mut printed = Vec::new();
        let end = follow(command, Some(limit), stop, |chunk| {
            printed.extend_from_slice(chunk);
        });
        let printed = String::from_utf8_lossy(&printed);
        let why = match end {
            // A benchmark is listed apart, and `cargo test` runs it once as it runs a test.
            Ok(End::Ended(status)) if status.success() => {
                return Ok(printed
                    .lines()
                    .filter_map(|line| {
                        line.strip_suffix(": test")
                            .or_else(|| line.strip_suffix(": benchmark"))
                    })
                    .map(str::to_owned)
                    .collect());
            }
            Ok(End::Ended(status)) => format!("it does not list its tests: {status}"),
            Ok(End::OverTime) => format!(
                "it did not list its tests in {} s and was stopped",
                limit.as_secs()
            ),
            Ok(End::Interrupted) => return Err(Unlisted::Interrupted),
            Err(error) => format!("it did not start: {error}"),
        };
        Err(Unlisted::Failed(format!("{why}\n{printed}")))
    }
}

/// The tests of each of `programs` that `args` choose, `at_once` of them asked at a time, each with
/// `limit` to answer; none of a program without the standard harness, which does not list its own.
pub(super) fn listings(
    programs: &[Program],
    args: &HarnessArgs,
    at_once: NonZeroUsize,
    limit: Duration,
    stop: &Stop,
) -> Vec<Option<Result<Listing, Unlisted>>> {
    let next = AtomicUsize::new(0);
    let mut listings: Vec<_> = programs.iter().map(|_| None).collect();
    std::thread::scope(|scope| {
        let ask = || {
            let mut asked = Vec::new();
            while let Some((at, program)) = {
                let at = next.fetch_add(1, Ordering::Relaxed);
                programs.get(at).map(|program| (at, program))
            } {
                if program.has_harness {
                    asked.push((at, program.list(args, limit, stop)));
                }
            }
            asked
        };
        let askers: Vec<_> = (0..at_once.get().min(programs.len()))
            .map(|_| scope.spawn(ask))
            .collect();
        for asker in askers {
            match asker.join() {
                Ok(asked) => {
                    for (at, listing) in asked {
                        listings[at] = Some(listing);
                    }
                }
                Err(panic) => std::panic::resume_unwind(panic),
            }
        }
    });
    listings
}

/// What a `cargo test` built.
#[derive(Debug, Default)]
pub(super) struct Build {
    pub(super) programs: Vec<Built>,
    /// The programs of the project's packages, which their tests may start.
    binaries: Vec<(PackageId, Utf8PathBuf)>,
    /// All of it, which tells what it was built of.
    pub(super) artifacts: Artifacts,
}

impl Build {
    /// When cargo wrote `built`, or a program that it starts, whichever is later. Cargo builds a
    /// package's own programs for its tests in `tests/`, and writes no test anew when one changes.
    fn written(&self, built: &Built) -> Option<SystemTime> {
        let at = |file: &Utf8PathBuf| std::fs::metadata(file).ok()?.modified().ok();
        let starts = self
            .binaries
            .iter()
            .filter(|(package, _)| built.target.is_test() && *package == built.package)
            .map(|(_, binary)| at(binary));
        starts.fold(at(&built.executable), Option::max)
    }

    /// The programs that run while the tests of this machine do.
    pub(super) fn run_by_the_tests(&self) -> impl Iterator<Item = &Path> {
        let tests = self.programs.iter().filter(|built| built.is_native);
        let started = self.binaries.iter().map(|(_, binary)| binary);
        let tests = tests.map(|built| &built.executable);
        tests.chain(started).map(|program| program.as_std_path())
    }
}

/// A test program cargo built.
#[derive(Debug)]
pub(super) struct Built {
    executable: Utf8PathBuf,
    package: PackageId,
    target: cargo_metadata::Target,
    /// It is built for this machine, which can start it.
    pub(super) is_native: bool,
}

/// What a [`Project::collecting`] cargo leaves: the start of each test program, written down.
#[derive(Debug)]
pub(super) struct Starts {
    /// Holds a file per start.
    directory: tempfile::TempDir,
    /// The directory put at the front of the search path, for cargo to find this program in.
    found_in: Option<PathBuf>,
}

impl Starts {
    /// In cargo's order.
    fn read(&self) -> io::Result<Vec<Start>> {
        let mut files = std::fs::read_dir(self.directory.path())?
            .map(|entry| entry.map(|entry| entry.path()))
            .collect::<io::Result<Vec<PathBuf>>>()?;
        files.sort_unstable();
        files
            .iter()
            .map(|file| Ok(serde_json::from_slice(&std::fs::read(file)?)?))
            .collect()
    }
}

impl Start {
    /// Without what had this program stand in for the test program: a cargo that a test starts has
    /// the runner and the search path this process was given.
    fn without_the_stand_in(mut self, host: &str, found_in: Option<&Path>) -> Self {
        let of_the_runner = [COLLECT_VARIABLE, &host_runner::variable(host)];
        for variable in of_the_runner
            .into_iter()
            .chain(compiler_stand_in::variables())
        {
            self.variables.remove(variable);
        }
        let path = self
            .variables
            .iter_mut()
            .find(|(name, _)| name.eq_ignore_ascii_case("PATH"));
        if let (Some((_, path)), Some(found_in)) = (path, found_in) {
            let mut directories: Vec<PathBuf> = std::env::split_paths(&*path).collect();
            // Cargo may have put directories of its own before it.
            if let Some(at) = directories.iter().position(|of| of == found_in) {
                directories.remove(at);
            }
            if let Some(rest) = std::env::join_paths(directories)
                .ok()
                .and_then(|rest| rest.into_string().ok())
            {
                *path = rest;
            }
        }
        self
    }
}

/// The packages `cargo test` takes in a directory.
#[derive(Debug)]
pub(super) struct Project {
    /// The directory, whole.
    directory: PathBuf,
    /// The target triple of this machine.
    host: String,
    metadata: Metadata,
    packages: Vec<PackageId>,
    /// The directory cargo is told to build into, where that is not the project's.
    built_into: Option<PathBuf>,
}

impl Project {
    /// The project at `directory`, a whole path.
    ///
    /// # Errors
    ///
    /// The failure of `cargo metadata`, such as a missing or invalid manifest, or of `rustc`.
    pub(super) fn at(directory: PathBuf) -> CliResult<Self> {
        let metadata = cargo_metadata::MetadataCommand::new()
            .current_dir(&directory)
            .no_deps()
            .exec()
            .map_err(metadata_failed)?;
        let packages = metadata
            .workspace_default_packages()
            .iter()
            .map(|package| package.id.clone())
            .collect();
        Ok(Self {
            host: rust_host_triple(&directory)?,
            directory,
            metadata,
            packages,
            built_into: None,
        })
    }

    /// It as a cargo builds it that is told to build into `directory`.
    pub(super) fn building_into(mut self, directory: &Path) -> Self {
        self.built_into = Some(directory.to_path_buf());
        self
    }

    /// The root of the workspace, from which cargo has its sources named.
    pub(super) fn root(&self) -> &Path {
        self.metadata.workspace_root.as_std_path()
    }

    /// The directory cargo builds into.
    pub(super) fn target_directory(&self) -> &Path {
        self.metadata.target_directory.as_std_path()
    }

    /// The directories cargo writes what it builds to.
    pub(super) fn build_directories(&self) -> impl Iterator<Item = &Path> {
        let build = self.metadata.build_directory.as_ref();
        let build = build.map(|build| build.as_std_path());
        let told = self.built_into.as_deref();
        std::iter::once(self.target_directory())
            .chain(build)
            .chain(told)
    }

    /// Where the project is.
    pub(super) fn directory(&self) -> &Path {
        &self.directory
    }

    /// The target triple of this machine.
    pub(super) fn host(&self) -> &str {
        &self.host
    }

    /// The sources of the project's libraries and programs that `build` built, canonical, and
    /// whether each is the first of one.
    pub(super) fn sources(&self, build: &Build) -> BTreeMap<PathBuf, bool> {
        let packages = self.package_roots();
        build.artifacts.sources_of_the_app(&packages, self.root())
    }

    /// The files of the project's libraries that `build` built for other crates.
    pub(super) fn libraries<'a>(&self, build: &'a Build) -> Vec<&'a Path> {
        let packages = self.package_roots();
        build.artifacts.libraries_of_the_app(&packages).collect()
    }

    fn package_roots(&self) -> BTreeSet<&Path> {
        let packages = self.metadata.packages.iter();
        packages
            .filter_map(|package| Some(package.manifest_path.parent()?.as_std_path()))
            .collect()
    }

    /// Whether the library a run names `label` where it runs its documentation examples may hold
    /// any; `None` where no package the project takes has such a library.
    pub(super) fn holds_examples(&self, label: &str) -> Option<bool> {
        let name = label.strip_prefix("doc-tests ")?;
        self.targets()
            .find(|target| is_library(target) && target.name.replace('-', "_") == name)
            .map(|target| target.doctest)
    }

    /// The libraries of the project that may hold documentation examples.
    pub(super) fn documented(&self) -> Vec<Documented> {
        let mut documented = Vec::new();
        for package in self.packages.iter().map(|id| &self.metadata[id]) {
            let libraries = package.targets.iter().filter(|target| target.doctest);
            documented.extend(libraries.map(|library| Documented {
                package: package.name.to_string(),
                spec: package.id.repr.clone(),
                label: format!("doc-tests {}", library.name.replace('-', "_")),
            }));
        }
        documented
    }

    /// Whether the test program a run names `label` in `package` is still one of the project's;
    /// `None` for a package the project does not take.
    pub(super) fn holds(&self, package: &str, label: &str) -> Option<bool> {
        let package = self
            .packages
            .iter()
            .map(|id| &self.metadata[id])
            .find(|of| *of.name == package)?;
        Some(
            package
                .targets
                .iter()
                .any(|target| self.label(package, target) == label),
        )
    }

    fn targets(&self) -> impl Iterator<Item = &cargo_metadata::Target> {
        self.packages
            .iter()
            .flat_map(|id| &self.metadata[id].targets)
    }

    /// How cargo names the test program of `target`: by its source, and by its kind where the
    /// tests are inside it.
    #[expect(
        clippy::unused_self,
        reason = "a label is the project's name for a program"
    )]
    fn label(&self, package: &cargo_metadata::Package, target: &cargo_metadata::Target) -> String {
        let root = package.manifest_path.parent();
        let source = root
            .and_then(|root| target.src_path.strip_prefix(root).ok())
            .unwrap_or(&target.src_path);
        if target.is_test() {
            source.to_string()
        } else {
            format!("unittests {source}")
        }
    }

    /// The arguments that have cargo take the programs of `scope`, none for [`Scope::All`]; `None`
    /// when the project has no such program.
    pub(super) fn arguments(&self, scope: Scope) -> Option<Vec<&'static str>> {
        let has = |is: fn(&cargo_metadata::Target) -> bool| self.targets().any(is);
        let arguments = match scope {
            Scope::All => return Some(Vec::new()),
            Scope::Programs => return Some(vec!["--tests"]),
            // Cargo refuses `--lib` where no package has a library.
            Scope::Unit => [
                (has(is_library), "--lib"),
                (has(cargo_metadata::Target::is_bin), "--bins"),
            ]
            .into_iter()
            .filter_map(|(has, argument)| has.then_some(argument))
            .collect::<Vec<&'static str>>(),
            Scope::Integration if has(cargo_metadata::Target::is_test) => vec!["--test", "*"],
            Scope::Integration => Vec::new(),
        };
        (!arguments.is_empty()).then_some(arguments)
    }

    /// Builds the test programs `cargo`, a `cargo test`, takes.
    ///
    /// # Errors
    ///
    /// [`CliError::TestsNotBuilt`] when a program does not build, and what cannot be read of cargo's answer.
    pub(super) fn build(&self, cargo: CargoCommand) -> CliResult<Build> {
        let printed = cargo
            .on_failure(CommandFailure::TestBuild)
            .arg("--no-run")
            .arg("--message-format=json-render-diagnostics")
            .run_for_stdout()?;
        let mut build = Build::default();
        for message in Message::parse_stream(printed.as_slice()) {
            let message = message.context("failed to read cargo's messages")?;
            let Message::CompilerArtifact(artifact) = message else {
                continue;
            };
            build.artifacts.add(&artifact);
            let Some(executable) = artifact.executable else {
                continue;
            };
            if artifact.target.is_bin() && !artifact.profile.test {
                build.binaries.push((artifact.package_id, executable));
            } else if artifact.profile.test {
                build.programs.push(Built {
                    is_native: self.is_native(executable.as_std_path()),
                    executable,
                    package: artifact.package_id,
                    target: artifact.target,
                });
            }
        }
        Ok(build)
    }

    /// Whether `executable` is built for this machine.
    fn is_native(&self, executable: &Path) -> bool {
        is_built_for(&self.host, self.build_directories(), executable)
    }

    /// `cargo`, a `cargo test` over programs just built, told to write down what it starts each
    /// native one with instead of starting it.
    ///
    /// # Errors
    ///
    /// When the directory for it cannot be made, or this program cannot be named.
    pub(super) fn collecting(&self, cargo: CargoCommand) -> CliResult<(CargoCommand, Starts)> {
        let directory = tempfile::tempdir().context("failed to create a directory")?;
        let this = std::env::current_exe().context("failed to find this program")?;
        let cargo = cargo.env(COLLECT_VARIABLE, directory.path());
        // The variable is before every configured runner, and cargo splits its value at spaces: a
        // path that holds one goes to the front of the search path instead, and its name here.
        let has_space = this.to_string_lossy().contains(char::is_whitespace);
        let (cargo, runner, found_in) = match (this.parent(), this.file_name()) {
            (Some(beside), Some(name)) if has_space => {
                let path = std::env::var_os("PATH").unwrap_or_default();
                let path =
                    std::iter::once(beside.to_path_buf()).chain(std::env::split_paths(&path));
                let path = std::env::join_paths(path).context("failed to name this program")?;
                (
                    cargo.env("PATH", path),
                    PathBuf::from(name),
                    Some(beside.to_path_buf()),
                )
            }
            _ => (cargo, this, None),
        };
        let cargo = cargo
            .arg("--no-fail-fast")
            .env(host_runner::variable(&self.host), runner);
        Ok((
            cargo,
            Starts {
                directory,
                found_in,
            },
        ))
    }

    /// The native programs of `build`, each with the start cargo gave it, in cargo's order.
    ///
    /// # Errors
    ///
    /// When cargo started one of them without this program.
    pub(super) fn programs(&self, build: &Build, starts: &Starts) -> CliResult<Vec<Program>> {
        let runner = host_runner::configured(&self.directory, &self.host)?;
        let mut programs = Vec::with_capacity(build.programs.len());
        for start in starts.read().context("failed to read what cargo started")? {
            let is_started = |built: &&Built| built.executable.as_std_path() == start.executable;
            let Some(built) = build.programs.iter().find(is_started) else {
                continue;
            };
            let Built {
                package, target, ..
            } = built;
            let package = &self.metadata[package];
            programs.push(Program {
                target: Target {
                    label: self.label(package, target),
                    package: Some(package.name.to_string()),
                    executable: Some(start.executable.display().to_string()),
                },
                name: target.name.clone(),
                has_harness: has_harness(package.manifest_path.as_std_path(), target)
                    .context("failed to read a manifest")?,
                is_of_library: is_library(target),
                written: build.written(built),
                start: start.without_the_stand_in(&self.host, starts.found_in.as_deref()),
                runner: runner.clone(),
            });
        }
        let is_started = |built: &Built| {
            programs
                .iter()
                .any(|program| built.executable.as_std_path() == program.start.executable)
        };
        match build
            .programs
            .iter()
            .find(|built| built.is_native && !is_started(built))
        {
            Some(Built { executable, .. }) => Err(CliError::command_failed(
                format!("cargo did not say what it starts {executable} with"),
                None,
            )),
            None => Ok(programs),
        }
    }
}

/// Whether `executable`, which cargo built into one of `directories`, is of `host`: cargo puts what
/// it builds for a target it was told in a directory of the target's name, above the profile's.
fn is_built_for<'a>(
    host: &str,
    directories: impl Iterator<Item = &'a Path>,
    executable: &Path,
) -> bool {
    // One of them may be inside the other.
    let above = directories
        .filter_map(|directory| executable.strip_prefix(directory).ok())
        .min_by_key(|inside| inside.iter().count())
        .and_then(|inside| inside.iter().next());
    above.is_none_or(|above| [host, "debug", "release"].contains(&above.to_string_lossy().as_ref()))
}

pub(super) fn is_library(target: &cargo_metadata::Target) -> bool {
    target.kind.iter().any(|kind| {
        matches!(
            kind,
            TargetKind::Lib
                | TargetKind::RLib
                | TargetKind::DyLib
                | TargetKind::CDyLib
                | TargetKind::StaticLib
                | TargetKind::ProcMacro
        )
    })
}

/// Whether the manifest leaves `target` on the standard harness, which `cargo metadata` does not
/// say.
fn has_harness(manifest: &Path, target: &cargo_metadata::Target) -> io::Result<bool> {
    let manifest: toml::Table = std::fs::read_to_string(manifest)?
        .parse()
        .map_err(io::Error::other)?;
    let is_off = |section: &toml::Value| {
        section.get("harness").and_then(toml::Value::as_bool) == Some(false)
    };
    if is_library(target) {
        return Ok(!manifest.get("lib").is_some_and(is_off));
    }
    Ok(!["bin", "test", "example", "bench"]
        .iter()
        .filter(|&&kind| target.kind.iter().any(|of| of.to_string() == kind))
        .filter_map(|&kind| manifest.get(kind)?.as_array())
        .flatten()
        .any(|section| {
            section.get("name").and_then(toml::Value::as_str) == Some(&target.name)
                && is_off(section)
        }))
}

/// Stands in for the test program cargo starts: writes down in `into` what it was started with, and
/// ends.
pub(crate) fn collect(into: &Path) -> ! {
    // A run reads the reports of the programs cargo does start in the same output: this one's is
    // that it holds no test.
    println!(
        "test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in \
         0.00s"
    );
    let code = match write_start(into) {
        Ok(()) => 0,
        Err(error) => {
            crate::ui::debug(format!("a test program's start was not kept: {error}"));
            1
        }
    };
    std::process::exit(code)
}

fn write_start(into: &Path) -> io::Result<()> {
    let executable = std::env::args_os()
        .nth(1)
        .ok_or_else(|| io::Error::other("cargo named no program"))?;
    let unicode = |(name, value): (OsString, OsString)| {
        Some((name.into_string().ok()?, value.into_string().ok()?))
    };
    let start = Start {
        executable: PathBuf::from(executable),
        directory: std::env::current_dir()?,
        variables: std::env::vars_os().filter_map(unicode).collect(),
    };
    // Cargo starts one program at a time, so each finds those before it.
    let before = std::fs::read_dir(into)?.count();
    let written = serde_json::to_vec(&start)?;
    std::fs::write(into.join(format!("{before:08}")), written)
}

#[cfg(test)]
mod tests {
    use super::{Path, is_built_for};

    /// A program built for the triple of this machine by name runs here as one built for none.
    #[test]
    fn a_program_is_of_the_target_cargo_built_it_for() {
        const HOST: &str = "aarch64-apple-darwin";

        let directories = ["target", "target/build", "elsewhere"].map(Path::new);
        for (executable, is_native) in [
            ("target/debug/deps/app-01", true),
            ("target/release/deps/app-01", true),
            ("target/aarch64-apple-darwin/debug/deps/app-01", true),
            ("target/aarch64-linux-android/debug/deps/app-01", false),
            ("target/build/debug/build/app/01/out/app-01", true),
            (
                "elsewhere/wasm32-wasip1/debug/build/app/01/out/app-01.wasm",
                false,
            ),
        ] {
            let is_of_host = is_built_for(HOST, directories.into_iter(), Path::new(executable));
            assert_eq!(is_of_host, is_native, "{executable}");
        }
    }
}
