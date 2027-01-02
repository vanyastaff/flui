//! The image session (ADR-0394 §1): `flui run` of a desktop application whose library holds its
//! `#[flui::main]` function starts the development launcher, and rebuilds only the application's
//! image on each edit, which the running process maps beside the images before it.
//!
//! The run builds the development dylib and the launcher once ([`dev_dylib`](super::dev_dylib)),
//! then the image, which it stages under its content in a directory of the run's own
//! ([`staged`](super::staged)) and names in the build manifest beside it, with the version the
//! placer minted for the edit (ADR-0393 §2). The launcher reads that manifest: a later version of
//! the same layout reassembles the running application, one of a new layout restarts it in the
//! process, and the app's agent says which it did (ADR-0393 §5). An edit to a manifest, the lock
//! file or a crate outside the library's sources replaces the process, with the dylib and the
//! launcher built again.
//!
//! An image is kept while the process that mapped it lives: a process never unmaps one
//! (ADR-0111), so only a process restart lets the copies of the images before go.
//!
//! A library that writes no image entry (its `#[flui::main]` sits in the binary) cannot reload as
//! an image: the run says so and goes on by process restart.

use std::cell::OnceCell;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use flui_protocol::overlay::{BuildState, Diagnostics};
use flui_protocol::reload::{KeptBody, ProcessFallback, ReloadReason, ReloadReply, ReloadTier};

use super::dev_dylib::image_compile::{CompileCommand, CompileReplayOutcome};
use super::dev_dylib::{Builds, DevDylib, DevDylibError, EXPORT_BUDGET, Plan, gather_units};
use super::process_restart::ProcessRestart;
use super::staged::{StagedExecutable, Staging};
use super::{
    AppAsks, AppChild, DesktopBuild, Outcomes, Reload, ReloadDisposition, ReloadStrategy,
    announce_started, env, kept_code, placed_reason, placement, reap_exited, reported_path,
    spawn_child, statics, stop_and_report, timed_build, with_asset_root, write_build_manifest,
};
use crate::agent::Session;
use crate::agent::build_report::{self, BuildReporter};
use crate::agent::reload_outcome::describe_fallback;
use crate::dep_info;
use crate::error::{CliError, CliResult};
use crate::ui;
use crate::watch::canonical_or_given;

/// The symbol an image's `#[flui::main]` writes, which the launcher's loader runs.
const IMAGE_ENTRY: &[u8] = b"flui_image_entry";

/// The build manifest's name in the run's staging directory.
const MANIFEST: &str = "image.json";

/// The images one process maps before the run replaces it (ADR-0394 §4): a process never unmaps
/// an image, so each one it maps stays in its memory until it exits.
const IMAGES_PER_PROCESS: usize = 200;

/// Where the tool builds for the application, owned for the run.
#[derive(Debug, Clone)]
pub(super) struct Project {
    /// The application's workspace root.
    pub(super) workspace_root: PathBuf,
    /// The application's library manifest.
    pub(super) library_manifest: PathBuf,
    /// The library's source directory, canonical: the reloadable crate whose edits are placed
    /// by their shape.
    pub(super) library_root: PathBuf,
    /// The project's target directory.
    pub(super) target_directory: PathBuf,
    /// The host the builds are for.
    pub(super) host: String,
}

/// Reload an application's library as images in one running process.
pub(super) struct ImageSession {
    project: Project,
    plan: Plan,
    profile: Option<String>,
    /// The build a process restart falls back to, when the library writes no image entry.
    build: DesktopBuild,
    verbose: bool,
    /// The session the app is started with: see [`ProcessRestart`].
    agent: Option<Session>,
    /// Shows each rebuild over the running app's windows.
    build_report: Option<BuildReporter>,
    /// What the running app did with each image, from its agent.
    outcomes: Outcomes,
    /// The application's floors (ADR-0244 §10), for its builds and the process.
    floor_env: Vec<(&'static str, String)>,
    /// What each start of the application asks of it.
    asks: AppAsks,
    /// Places each edit and mints the version of each staged image.
    placer: placement::Placer,
    /// The library's statics the run has warned of (ADR-0394 §5).
    statics: statics::ReportedStatics,
    /// The dylib and the launcher, built at the start and at each process restart.
    dev: Option<DevDylib>,
    /// The copies of [`dev`](Self::dev)'s launcher and dylib that a process runs, staged when they
    /// were built: the tool's target directory may be built again, by this run or another, before
    /// a process starts.
    launcher: Option<StagedExecutable>,
    /// The exports the dylib may hold: [`EXPORT_BUDGET`] on the host that has one.
    export_budget: Option<usize>,
    /// Whether [`dev`](Self::dev) was built after the running process started, which keeps the
    /// dylib it started with.
    dylib_unstarted: bool,
    /// This run's staging directory, opened at its first image.
    staging: Option<Staging>,
    /// The images the running process may have mapped, kept while it lives.
    mapped: Vec<StagedExecutable>,
    /// How many images [`mapped`](Self::mapped) holds before an edit replaces the process.
    image_limit: usize,
    /// The files the last image's build read, canonical, from its dependency information.
    read: BTreeSet<PathBuf>,
    /// The image's compile the last build through cargo recorded, run again by an edit of the
    /// library's sources alone; none once the dylib is built again, until an image's build
    /// through cargo records the next.
    compile: Option<CompileCommand>,
    /// This `flui`, which an image's build through cargo names its rustc wrapper to record the
    /// compile; `None` when the program cannot name itself, and every image builds through cargo.
    recorder: Option<PathBuf>,
    /// Where the toolchain keeps the target's own dynamic libraries, read once.
    toolchain_libraries: OnceCell<Option<PathBuf>>,
    /// The process restart the run goes on with once no image can serve it, and why.
    fallback: Option<Fallback>,
}

/// The process restart an image session goes on with.
struct Fallback {
    restart: ProcessRestart,
    /// Why no image serves the run: a library without an image entry for the rest of the run,
    /// a development dylib no edit of the application fixes until the dependencies change.
    why: ImageUnavailable,
}

/// An image built, staged and checked for its entry.
enum Image {
    Staged(StagedExecutable),
    /// No image can serve the run, which goes on by process restart.
    Unserved(ImageUnavailable),
}

/// Why no image can serve the run.
enum ImageUnavailable {
    /// The library writes no image entry.
    NoEntry,
    /// The development dylib failed in a way no edit of the application fixes
    /// (`DevDylibError::fixed_only_by_dependencies`): what it says.
    Dylib(String),
}

impl ImageSession {
    /// The session of `project`'s application, whose development dylib holds what `plan` says.
    #[expect(
        clippy::too_many_arguments,
        reason = "the run's settings, each moved into the session once"
    )]
    pub(super) fn new(
        project: Project,
        plan: Plan,
        build: DesktopBuild,
        profile: Option<String>,
        verbose: bool,
        agent: Option<Session>,
        build_report: Option<BuildReporter>,
        floor_env: Vec<(&'static str, String)>,
        asks: AppAsks,
    ) -> Self {
        let placer = placement::Placer::new(placement::Shapes::read(&project.library_root));
        Self {
            project,
            plan,
            profile,
            build,
            verbose,
            agent,
            build_report,
            outcomes: Outcomes::Unavailable,
            floor_env,
            asks,
            placer,
            statics: statics::ReportedStatics::default(),
            dev: None,
            launcher: None,
            export_budget: EXPORT_BUDGET,
            dylib_unstarted: false,
            staging: None,
            mapped: Vec::new(),
            image_limit: IMAGES_PER_PROCESS,
            read: BTreeSet::new(),
            compile: None,
            recorder: std::env::current_exe().ok(),
            toolchain_libraries: OnceCell::new(),
            fallback: None,
        }
    }

    fn builds(&self) -> Builds<'_> {
        Builds {
            workspace_root: &self.project.workspace_root,
            library_manifest: &self.project.library_manifest,
            target_directory: &self.project.target_directory,
            host: &self.project.host,
            profile: self.profile.as_deref(),
            features: &self.build.features,
            env: &self.floor_env,
            export_budget: self.export_budget,
            recorder: self.recorder.as_deref(),
        }
    }

    /// Builds the dylib and the launcher and stages their copies; a failure is reported as its
    /// compiler errors, or as none, having said why, and one no edit of the application fixes as
    /// why the run goes on without images. A failed build leaves no dylib, so the next edit
    /// builds it again whatever it changed.
    fn build_dev(&mut self) -> Result<Option<ImageUnavailable>, Diagnostics> {
        self.dev = None;
        self.compile = None;
        self.launcher = None;
        let mut built = Err(Diagnostics::new());
        timed_build(|| {
            built = match self.builds().dev_dylib(&self.plan) {
                Ok(dev) => {
                    if let Some(exports) = dev.exports {
                        emit_exports(exports);
                    }
                    Ok(Ok(dev))
                }
                Err(error) if error.fixed_only_by_dependencies() => {
                    if let DevDylibError::Exports { count, .. } = error {
                        emit_exports(count);
                    }
                    Ok(Err(ImageUnavailable::Dylib(error.to_string())))
                }
                Err(error) => Err(refused(error)),
            };
            built.is_ok()
        });
        let dev = match built? {
            Ok(dev) => dev,
            Err(image_unavailable) => return Ok(Some(image_unavailable)),
        };
        // A process runs copies of the launcher and the dylib, staged now: a build after a change
        // of dependencies, this run's or another's, then writes files no process maps, which
        // Windows refuses to replace (ADR-0096 §3). The dylib's units are gathered beside them,
        // in a directory no other run writes, for the images to find.
        let staging = self.open_staging(&dev.launcher.path)?;
        let launcher = staging
            .stage_with(&dev.launcher.path, &[&dev.dylib])
            .map_err(|error| {
                let _ = ui::error(format!(
                    "failed to stage the launcher and the development dylib: {error}"
                ));
                Diagnostics::new()
            })?;
        let units = staging.directory().join(UNITS);
        gather_units(&units, &dev.units).map_err(|error| {
            let _ = ui::error(format!(
                "failed to gather the development dylib's units into {}: {error}",
                units.display()
            ));
            Diagnostics::new()
        })?;
        self.launcher = Some(launcher);
        self.dev = Some(dev);
        self.dylib_unstarted = true;
        Ok(None)
    }

    /// This run's staging directory, opened beside the profile's output that `launcher` was
    /// built into, the first time.
    fn open_staging(&mut self, launcher: &Path) -> Result<&Staging, Diagnostics> {
        if self.staging.is_none() {
            let Some(output) = super::launch::profile_output(launcher) else {
                let _ = ui::error(format!(
                    "the launcher {} is outside a profile's output directory",
                    launcher.display()
                ));
                return Err(Diagnostics::new());
            };
            let opened = Staging::open(output).map_err(|error| {
                let _ = ui::error(format!(
                    "failed to open the run's staging directory: {error}"
                ));
                Diagnostics::new()
            })?;
            self.staging = Some(opened);
        }
        Ok(self
            .staging
            .as_ref()
            .expect("BUG: the staging directory is opened above"))
    }

    /// Builds the image against the dylib and stages it. An edit of the library's sources alone
    /// (`edited`) runs the image's recorded compile again without cargo; another build, or a
    /// compile that cannot run, goes through cargo, which records the next.
    fn build_image(&mut self, edited: bool) -> Result<Image, Diagnostics> {
        let (Some(dev), Some(staging)) = (&self.dev, &self.staging) else {
            let _ = ui::error("the development dylib was not built");
            return Err(Diagnostics::new());
        };
        let units = staging.directory().join(UNITS);
        let record = staging.directory().join(COMPILE_RECORD);
        let compile = self.compile.as_ref().filter(|_| edited);
        // The image, its dependency information, the directory its relative names are in, and
        // whether cargo built it.
        let mut built: Result<(PathBuf, Option<PathBuf>, &Path, bool), Diagnostics> =
            Err(Diagnostics::new());
        timed_build(|| {
            let through_cargo = || {
                self.builds()
                    .image(&self.plan, dev, &units, &record)
                    .map(|image| {
                        let dep_info = image.with_extension("d");
                        (
                            image,
                            Some(dep_info),
                            self.project.workspace_root.as_path(),
                            true,
                        )
                    })
                    .map_err(refused)
            };
            built = match compile.map(|compile| (compile, compile.run(staging.directory()))) {
                Some((compile, CompileReplayOutcome::Built { image, dep_info })) => {
                    Ok((image, dep_info, compile.directory(), false))
                }
                Some((_, CompileReplayOutcome::Failed(errors))) => Err(errors),
                // A compile Ctrl-C ended stops the build: the run is ending.
                Some((_, CompileReplayOutcome::Unavailable(_)))
                    if crate::interrupt::listen().load(std::sync::atomic::Ordering::SeqCst) =>
                {
                    Err(Diagnostics::new())
                }
                Some((_, CompileReplayOutcome::Unavailable(why))) => {
                    ui::debug(format!("the image builds through cargo: {why}"));
                    through_cargo()
                }
                None => through_cargo(),
            };
            built.is_ok()
        });
        let (built, read) = match built {
            Ok((image, dep_info, base, cargo)) => {
                ui::emit("run.image", &serde_json::json!({ "cargo": cargo }));
                let read =
                    dep_info.map_or_default(|dep_info| dep_info::read_by_build(&dep_info, base));
                (Ok(image), read)
            }
            Err(errors) => (Err(errors), BTreeSet::new()),
        };
        if let Some(compile_command) = CompileCommand::take(&record) {
            self.compile = Some(compile_command);
        }
        let built = built?;
        self.read = read;
        match exports_entry(&built) {
            Ok(true) => {}
            Ok(false) => return Ok(Image::Unserved(ImageUnavailable::NoEntry)),
            Err(error) => {
                let _ = ui::error(format!("could not read {}: {error}", built.display()));
                return Err(Diagnostics::new());
            }
        }
        let launcher = dev.launcher.path.clone();
        self.open_staging(&launcher)?
            .stage(&built)
            .map(Image::Staged)
            .map_err(|error| {
                let _ = ui::error(format!("failed to stage the image for the app: {error}"));
                Diagnostics::new()
            })
    }

    /// [`build_image`](Self::build_image) of an `edited` library, after the dylib and the launcher
    /// when `dev`, shown over the running app's windows.
    fn build_shown(&mut self, dev: bool, edited: bool) -> Result<Image, Diagnostics> {
        self.show(BuildState::Building);
        let built = if dev {
            match self.build_dev() {
                Ok(None) => self.build_image(false),
                Ok(Some(image_unavailable)) => Ok(Image::Unserved(image_unavailable)),
                Err(errors) => Err(errors),
            }
        } else {
            self.build_image(edited)
        };
        self.show(build_report::finished(&built));
        built
    }

    /// Show `state` over the running app's windows, unless `--no-build-overlay`.
    fn show(&self, state: BuildState) {
        if let Some(reporter) = &self.build_report {
            reporter.report(state);
        }
    }

    /// The library's sources as they are now, read before a build so that an edit saved while
    /// it runs is placed with the build after it.
    fn sources(&self) -> placement::Shapes {
        placement::Shapes::read_incremental(&self.project.library_root, self.placer.staged())
    }

    /// The directory of the library's manifest.
    fn package_dir(&self) -> PathBuf {
        self.project
            .library_manifest
            .parent()
            .map_or_else(|| PathBuf::from("."), Path::to_path_buf)
    }

    /// The files of `paths` that change what a build places. A file cargo reads for the package
    /// (its manifest, the lock file or the build script beside it, a configuration under the
    /// package's or the workspace's `.cargo`), wherever the library's root is, and a file outside
    /// the package's directory and the library's sources, replace the process with the dylib built
    /// again: the image's recorded compile holds what they said. Another file of the package's
    /// directory, or of the library's sources, that the last image's build read (an
    /// `include_str!`) takes a restart. A Rust source of the library is placed by its shape, and a
    /// file no build read (an editor's scratch file, a README beside the manifest) changes nothing.
    fn changes(&self, paths: &[PathBuf]) -> Vec<placement::NonSourceChange> {
        let read = &self.read;
        let package = canonical_or_given(&self.package_dir());
        let configs = [
            package.join(".cargo"),
            canonical_or_given(&self.project.workspace_root).join(".cargo"),
        ];
        let read_by_cargo = |path: &Path| {
            let beside_manifest = path.parent() == Some(package.as_path())
                && path.file_name().is_some_and(|name| {
                    name == "Cargo.toml" || name == "Cargo.lock" || name == "build.rs"
                });
            beside_manifest || configs.iter().any(|config| path.starts_with(config))
        };
        paths
            .iter()
            .map(|path| canonical_or_given(path))
            .filter_map(|path| {
                let sources = path.starts_with(&self.project.library_root);
                let outside = !sources && path.parent() != Some(package.as_path());
                if read_by_cargo(&path) || outside {
                    Some(placement::NonSourceChange::Dependency { path })
                } else if (sources && path.extension().is_some_and(|ext| ext == "rs"))
                    || !read.contains(&path)
                {
                    None
                } else {
                    Some(placement::NonSourceChange::Read { path })
                }
            })
            .collect()
    }

    /// Whether an edit of `paths` is one the image's recorded compile answers for: an edit, and
    /// each file of it in the library's package. A crate whose manifest sits below the package's
    /// (a workspace member under a library rooted at the package, `path = "lib.rs"`) is compiled
    /// apart from the library, so its edit builds through cargo, which compiles it again.
    fn replays(&self, paths: &[PathBuf]) -> bool {
        let package = canonical_or_given(&self.package_dir());
        !paths.is_empty()
            && paths.iter().all(|path| {
                let path = canonical_or_given(path);
                path.starts_with(&package)
                    && path
                        .ancestors()
                        .skip(1)
                        .take_while(|dir| *dir != package)
                        .all(|dir| !dir.join("Cargo.toml").is_file())
            })
    }

    /// Warns of each static of the library that `sources` declare and the run has not warned
    /// of (ADR-0394 §5).
    fn warn_statics(&mut self, sources: &placement::Shapes) -> CliResult<()> {
        let found = self.statics.new_in(sources);
        if let Some(warning) = statics::warning(&found, reported_path) {
            ui::warning(warning)?;
        }
        Ok(())
    }

    /// The manifest the launcher reads, in the staging directory.
    fn manifest(&self) -> CliResult<PathBuf> {
        self.staging
            .as_ref()
            .map(|staging| staging.directory().join(MANIFEST))
            .ok_or_else(|| CliError::RunFailed {
                details: "no image was staged".to_owned(),
            })
    }

    /// Stages `pending_edit` with the image `staged` its build wrote: the manifest names the image
    /// and the version the placement mints, which it returns.
    fn publish(
        &mut self,
        pending_edit: placement::PendingEdit,
        staged: &StagedExecutable,
    ) -> CliResult<placement::Version> {
        let version = self
            .placer
            .stage(pending_edit)
            .map_err(|exhausted| CliError::RunFailed {
                details: exhausted.to_string(),
            })?;
        write_build_manifest(&self.manifest()?, &staged.path, version)?;
        if !self.mapped.contains(staged) {
            self.mapped.push(staged.clone());
        }
        Ok(version)
    }

    /// Starts the launcher on the manifest, with the library path `cargo run` would set for it
    /// and the run's session; the images an earlier process mapped go, since it has stopped.
    fn spawn(&mut self, staged: &StagedExecutable, child: &mut Option<AppChild>) -> CliResult<()> {
        let dev = self.dev.as_ref().ok_or_else(|| CliError::RunFailed {
            details: "no launcher was built to start".to_owned(),
        })?;
        let launcher = self.launcher.clone().ok_or_else(|| CliError::RunFailed {
            details: "the launcher was not staged".to_owned(),
        })?;
        let toolchain = self
            .toolchain_libraries
            .get_or_init(super::launch::toolchain_libraries)
            .as_deref();
        let mut cmd = super::launch::command(&launcher.path, &dev.launcher, toolchain);
        cmd.arg(self.manifest()?);
        cmd.envs(self.floor_env.iter().map(|(name, value)| (*name, value)));
        if let Some(session) = &self.agent {
            session.next_run().apply(&mut cmd);
        }
        self.asks.hand_to(&mut cmd);
        with_asset_root(&mut cmd, &self.project.workspace_root);
        cmd.env(env::HOT_RELOAD, "1");
        let processes = self.agent.as_ref().and_then(Session::processes);
        let spawned = spawn_child(cmd, "Failed to start the application", processes)?;
        announce_started(&spawned, "Application started");
        *child = Some(spawned);
        self.dylib_unstarted = false;
        // The new process's agent is watched from its start, and the earlier one's watch goes.
        self.outcomes = Outcomes::of_started(self.agent.as_ref());
        self.mapped.retain(|mapped| mapped == staged);
        if let Some(staging) = &self.staging {
            staging.remove_others(&[staged, &launcher]);
        }
        Ok(())
    }

    /// Replaces the process with one on the image `staged`, placed as `pending_edit`, for `reason`.
    fn replace_process(
        &mut self,
        pending_edit: placement::PendingEdit,
        staged: &StagedExecutable,
        reason: Option<ReloadReason>,
        child: &mut Option<AppChild>,
    ) -> CliResult<Reload> {
        stop_and_report(child);
        self.publish(pending_edit, staged)?;
        self.spawn(staged, child)?;
        Ok(Reload::placed(
            ReloadReply::applied(ReloadTier::ProcessRestart),
            reason,
        ))
    }

    /// Goes on by process restart since no image can serve the run: `why`. A library without an
    /// image entry stays there for the rest of the run, and a dylib no edit of the application
    /// fixes until the dependencies change ([`retry_images`](Self::retry_images)). The images
    /// and the launcher the earlier process ran go once a new process replaced it, and the build
    /// of the binary runs beside the app, which a build error leaves running.
    fn fall_back(
        &mut self,
        why: ImageUnavailable,
        child: &mut Option<AppChild>,
    ) -> CliResult<Reload> {
        match &why {
            ImageUnavailable::NoEntry => ui::warning(
                "The application's library has no `#[flui::main]` function, which an image \
                 needs: reloading by process restart",
            )?,
            ImageUnavailable::Dylib(reason) => ui::warning(format!(
                "{reason}: reloading by process restart with the static build until the \
                 application's dependencies change"
            ))?,
        }
        let restart = ProcessRestart {
            build: std::mem::take(&mut self.build),
            profile: self.profile.clone(),
            verbose: self.verbose,
            agent: self.agent.take(),
            build_report: self.build_report.take(),
            asks: self.asks,
            staging: None,
            started: None,
            toolchain_libraries: OnceCell::new(),
        };
        let fallback = self.fallback.insert(Fallback { restart, why });
        let reload = fallback.restart.restart(child);
        self.dev = None;
        self.launcher = None;
        self.mapped.clear();
        // The copies this session staged go once no process runs them: a static build that
        // failed leaves the launcher running on them, and they go with the run's staging.
        let replaced = matches!(
            &reload,
            Ok(Reload {
                outcome: ReloadReply::Applied { .. },
                ..
            })
        );
        if replaced && let Some(staging) = &self.staging {
            staging.remove_others(&[]);
        }
        reload
    }

    /// Leaves the static build a dylib no edit of the application fixes put the run on, once
    /// `paths` change the dependencies: the session builds the dylib again and, if it serves,
    /// replaces the process with the launcher on an image. `None` when the fallback stays.
    fn retry_images(
        &mut self,
        paths: &[PathBuf],
        child: &mut Option<AppChild>,
    ) -> Option<CliResult<Reload>> {
        let lifts = matches!(
            &self.fallback,
            Some(Fallback {
                why: ImageUnavailable::Dylib(_),
                ..
            })
        ) && self
            .changes(paths)
            .iter()
            .any(|change| matches!(change, placement::NonSourceChange::Dependency { .. }));
        if !lifts {
            return None;
        }
        let Fallback { restart, .. } = self.fallback.take()?;
        self.build = restart.build;
        self.agent = restart.agent;
        self.build_report = restart.build_report;
        let _ = ui::step("The dependencies changed: building the development dylib again");
        Some(self.apply(paths, Some(placement::Tier::ProcessRestart), child))
    }

    /// Builds the image of `paths`' edit beside the running process and hands it over, or
    /// replaces the process when the edit needs a new one, it does not run, or it did not apply
    /// the image.
    fn apply(
        &mut self,
        paths: &[PathBuf],
        requested: Option<placement::Tier>,
        child: &mut Option<AppChild>,
    ) -> CliResult<Reload> {
        let sources = self.sources();
        let changes = self.changes(paths);
        // A dylib whose last build failed is built again by any edit.
        let dependency = !changes.is_empty()
            || requested == Some(placement::Tier::ProcessRestart)
            || self.dev.is_none();
        // A restart names no file, and builds through cargo, as does an edit of another crate.
        let built = self.build_shown(dependency, self.replays(paths));
        // A process keeps the dylib it started with: an image built against a newer one runs only
        // in a new process, whichever edit's build it is.
        let requested = if self.dylib_unstarted {
            Some(placement::Tier::ProcessRestart)
        } else {
            requested
        };
        // The app was not polled while the build ran.
        reap_exited(child);
        let staged = match built {
            Ok(Image::Staged(staged)) => staged,
            Ok(Image::Unserved(why)) => return self.fall_back(why, child),
            Err(errors) => {
                let pending_edit = self.placer.place(sources, &changes, requested);
                let reason = placed_reason(&pending_edit.placement, paths);
                self.placer.hold(changes);
                if child.is_some() {
                    ui::warning(
                        "Build failed. The application keeps running its previous build... \
                         (fix errors and save to retry)",
                    )?;
                } else {
                    ui::warning(
                        "Build failed. Watching for changes... (fix errors and save to retry)",
                    )?;
                }
                return Ok(Reload::placed(ReloadReply::Failed(errors), reason));
            }
        };
        self.warn_statics(&sources)?;
        let pending_edit = self.placer.place(sources, &changes, requested);
        let reason = placed_reason(&pending_edit.placement, paths);
        if pending_edit.placement.tier == placement::Tier::ProcessRestart {
            return self.replace_process(pending_edit, &staged, reason, child);
        }
        let alive = matches!(child.as_mut().map(|app| app.try_wait()), Some(Ok(None)));
        if !alive {
            return self.replace_process(
                pending_edit,
                &staged,
                Some(ReloadReason::NotRunning),
                child,
            );
        }
        if !self.mapped.contains(&staged) && self.mapped.len() >= self.image_limit {
            ui::step(format!(
                "The application mapped {} images, which it never unmaps: restarting its process",
                self.mapped.len()
            ))?;
            return self.replace_process(pending_edit, &staged, reason, child);
        }
        // Subscribed before the image is published: a subscription hears only later outcomes.
        let watched = self.outcomes.watched();
        let tier = if pending_edit.placement.tier == placement::Tier::Restart {
            ReloadTier::Restart
        } else {
            ReloadTier::Reassemble
        };
        let kept = kept_code::reported(&pending_edit.kept, reported_path);
        let version = self.publish(pending_edit, &staged)?;
        let reload_disposition = if watched {
            ui::step("Image rebuilt — waiting for the running application to load it")?;
            self.outcomes.settle(version)
        } else {
            None
        };
        let Some(reload_disposition) = reload_disposition else {
            ui::success("Image rebuilt — the running application is loading it")?;
            return Ok(Reload::placed(
                ReloadReply::applied(tier).kept(kept),
                reason,
            ));
        };
        settled_reload(reload_disposition, kept, reason, |why| {
            ui::warning(format!(
                "The application did not load the image: {} — restarting it",
                describe_fallback(why)
            ))?;
            stop_and_report(child);
            self.spawn(&staged, child)
        })
    }
}

/// What a build handed to the running app came to, from how it `reload_disposition`: the reload the
/// app applied, or a process restart `restart` runs, whose report names why the app did not apply
/// the build. The bodies `kept` and the edit's `reason` go with either.
fn settled_reload(
    reload_disposition: ReloadDisposition,
    kept: Vec<KeptBody>,
    reason: Option<ReloadReason>,
    restart: impl FnOnce(&ProcessFallback) -> CliResult<()>,
) -> CliResult<Reload> {
    match reload_disposition {
        ReloadDisposition::Applied(reload_reply) => {
            ui::success("The running application loaded the image")?;
            Ok(Reload::placed(reload_reply.kept(kept), reason))
        }
        ReloadDisposition::RestartProcess(why) => {
            restart(&why)?;
            let reload_reply = ReloadReply::applied(ReloadTier::ProcessRestart).kept(kept);
            Ok(Reload::placed(reload_reply, reason).fell_back(why))
        }
    }
}

impl ReloadStrategy for ImageSession {
    /// The library's sources, its manifest and build script, the workspace's manifest, the lock
    /// file and the `.cargo` configurations, on the static build too: a change of the dependencies
    /// is what lifts a fallback (`retry_images`), and the static build's binary is in the
    /// library's package.
    fn watch_paths(&self) -> Vec<(PathBuf, bool)> {
        // Beside the manifest, the files cargo reads for the package, and each `.cargo` that
        // configures the build: an image's recorded compile holds what they said. A watch is of
        // what exists at the start, so a build script the package gains takes `R`.
        let package = self.package_dir();
        let mut paths = vec![
            (self.project.library_root.clone(), true),
            (package.join("Cargo.toml"), false),
            (package.join("build.rs"), false),
            (package.join(".cargo"), true),
            (self.project.workspace_root.join("Cargo.lock"), false),
        ];
        if self.project.workspace_root != package {
            paths.push((self.project.workspace_root.join("Cargo.toml"), false));
            paths.push((self.project.workspace_root.join(".cargo"), true));
        }
        paths
    }

    fn build_and_spawn(&mut self, child: &mut Option<AppChild>) -> CliResult<Reload> {
        if let Some(fallback) = &mut self.fallback {
            return fallback.restart.build_and_spawn(child);
        }
        self.apply(&[], Some(placement::Tier::ProcessRestart), child)
    }

    fn on_change(&mut self, paths: &[PathBuf], child: &mut Option<AppChild>) -> CliResult<Reload> {
        if let Some(retried) = self.retry_images(paths, child) {
            return retried;
        }
        if let Some(fallback) = &mut self.fallback {
            return fallback.restart.on_change(paths, child);
        }
        ui::step("Rebuilding the image...")?;
        self.apply(paths, None, child)
    }

    /// `R`: build beside the running app, and replace the process with one on the build once it
    /// succeeded; a build error leaves the app running.
    fn restart(&mut self, child: &mut Option<AppChild>) -> CliResult<Reload> {
        if let Some(fallback) = &mut self.fallback {
            return fallback.restart.restart(child);
        }
        self.apply(&[], Some(placement::Tier::ProcessRestart), child)
    }

    /// A client's restart in the process: the image built now, placed at least at a restart.
    fn restart_in_process(&mut self, child: &mut Option<AppChild>) -> CliResult<Reload> {
        if let Some(fallback) = &mut self.fallback {
            return fallback.restart.restart(child);
        }
        self.apply(&[], Some(placement::Tier::Restart), child)
    }

    fn reload_label(&self) -> &'static str {
        if let Some(fallback) = &self.fallback {
            return fallback.restart.reload_label();
        }
        "Rebuild the image (hot reload)"
    }
}

/// `run.dylib {exports}`: how many symbols the development dylib that linked exports, which a
/// Windows DLL holds at most 65,535 of (ADR-0096 §4).
fn emit_exports(exports: usize) {
    ui::emit("run.dylib", &serde_json::json!({ "exports": exports }));
}

/// Whether the file at `path` exports the image entry; why it cannot be read, otherwise.
fn exports_entry(path: &Path) -> Result<bool, String> {
    let bytes = std::fs::read(path).map_err(|error| error.to_string())?;
    let file = object::File::parse(&*bytes).map_err(|error| error.to_string())?;
    exports_symbol(&file, IMAGE_ENTRY)
}

/// Whether `file` exports the symbol a `#[unsafe(no_mangle)]` item named `name` writes. Mach-O
/// prefixes a C symbol with `_`, so `_flui_image_entry` there is `flui_image_entry` in the source;
/// ELF and PE write the name as it is.
pub(super) fn exports_symbol(file: &object::File<'_>, name: &[u8]) -> Result<bool, String> {
    use object::Object as _;

    let prefix: &[u8] = if file.format() == object::BinaryFormat::MachO {
        b"_"
    } else {
        b""
    };
    // An export that cannot be read ends the walk: a corrupt export trie can fail at one node
    // without moving past it, and skipping the failure would read that node forever.
    for export in file.exports().map_err(|error| error.to_string())? {
        let export = export.map_err(|error| error.to_string())?;
        if matches!(export.name(), object::NameOrOrdinal::Name(exported)
            if exported.strip_prefix(prefix) == Some(name))
        {
            return Ok(true);
        }
    }
    Ok(false)
}

/// A build that failed: its compiler errors, or none, having said why.
fn refused(error: DevDylibError) -> Diagnostics {
    match error {
        DevDylibError::Build { errors, .. } => errors,
        other => {
            let _ = ui::error(other.to_string());
            Diagnostics::new()
        }
    }
}

/// The directory of the run's staging that holds links to the development dylib's units, which
/// each image's build searches.
const UNITS: &str = "units";

/// The file of the run's staging an image's build through cargo records its compile in.
const COMPILE_RECORD: &str = "image-compile.json";

/// The environment variable that, set to `0`, runs the static build in place of images, with a
/// process restart on every edit: the run an image reload is timed against (ADR-0096 §2), and a
/// way to go on when an image does not serve.
pub(super) const IMAGES_VARIABLE: &str = "FLUI_RUN_IMAGES";

/// Whether `flui run` builds images on this host, where [`IMAGES_VARIABLE`] has `value`: on the
/// desktops, which meet ADR-0096 §2, unless the value is `0`; any other host maps no image.
pub(super) fn builds_images(value: Option<&std::ffi::OsStr>) -> bool {
    const DESKTOP: bool = cfg!(any(
        target_os = "linux",
        target_os = "macos",
        target_os = "windows"
    ));
    DESKTOP && value.is_none_or(|value| value != "0")
}

/// The project and plan of an image session for `selected`, the binary the run builds for
/// `host`: `None` when its package has no library another crate can link, or when the
/// development dylib cannot hold its dependencies, each said with why.
pub(super) fn image_project(
    selected: &crate::build::toolchain::cargo::CargoTarget,
    host: &str,
) -> CliResult<Option<(Project, Plan)>> {
    let metadata = cargo_metadata::MetadataCommand::new()
        .exec()
        .map_err(|error| CliError::RunFailed {
            details: format!("cargo metadata failed: {error}"),
        })?;
    image_project_of(&metadata, selected.package_id(), host)
}

/// [`image_project`] for the package `id` of `metadata`.
fn image_project_of(
    metadata: &cargo_metadata::Metadata,
    id: &cargo_metadata::PackageId,
    host: &str,
) -> CliResult<Option<(Project, Plan)>> {
    let package = &metadata[id];
    let Some(library) = super::dev_dylib::linkable_library(package) else {
        ui::warning(
            "The application has no library to reload as an image (its code is in a binary, or \
             its library builds only as a `cdylib` or `staticlib`): reloading by process restart",
        )?;
        return Ok(None);
    };
    let plan = match Plan::of(metadata, &package.id) {
        Ok(plan) => plan,
        Err(error) => {
            ui::warning(format!(
                "The application cannot reload as an image ({error}): reloading by process \
                 restart"
            ))?;
            return Ok(None);
        }
    };
    let library_root = library.src_path.parent().map_or_else(
        || PathBuf::from("."),
        |dir| canonical_or_given(dir.as_std_path()),
    );
    Ok(Some((
        Project {
            workspace_root: metadata.workspace_root.clone().into_std_path_buf(),
            library_manifest: package.manifest_path.clone().into_std_path_buf(),
            library_root,
            target_directory: metadata.target_directory.clone().into_std_path_buf(),
            host: host.to_owned(),
        },
        plan,
    )))
}

#[cfg(test)]
mod tests;
