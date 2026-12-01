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
use std::path::{Path, PathBuf};

use flui_protocol::build::{BuildState, Diagnostics};
use flui_protocol::reload::{ReloadReason, ReloadTier, Reloaded};

use super::dev_dylib::{Builds, DevDylib, DevDylibError, Plan};
use super::process_restart::ProcessRestart;
use super::staged::{StagedExecutable, Staging};
use super::{
    AppChild, DesktopBuild, Outcomes, Reload, ReloadStrategy, Settled, announce_started,
    canonical_or_given, env, kept_code, placed_reason, placement, read_by_build, reap_exited,
    reported_path, spawn_child, statics, stop_and_report, timed_build, with_asset_root,
    with_registration, write_build_manifest,
};
use crate::agent::Session;
use crate::agent::build_report::{self, BuildReporter};
use crate::error::{CliError, CliResult};
use crate::ui;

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
    /// `--register-associations`.
    register_associations: bool,
    /// Places each edit and mints the version of each staged image.
    placer: placement::Placer,
    /// The library's statics the run has warned of (ADR-0394 §5).
    statics: statics::Warned,
    /// The dylib and the launcher, built at the start and at each process restart.
    dev: Option<DevDylib>,
    /// Whether [`dev`](Self::dev) was built after the running process started, which keeps the
    /// dylib it started with.
    dylib_unstarted: bool,
    /// This run's staging directory, opened at its first image.
    staging: Option<Staging>,
    /// The images the running process may have mapped, kept while it lives.
    mapped: Vec<StagedExecutable>,
    /// How many images [`mapped`](Self::mapped) holds before an edit replaces the process.
    image_limit: usize,
    /// The image the last build wrote, whose dependency information names what it read.
    last_built: Option<PathBuf>,
    /// Where the toolchain keeps the target's own dynamic libraries, read once.
    toolchain_libraries: OnceCell<Option<PathBuf>>,
    /// The process restart the run goes on with once it found that the library writes no image
    /// entry.
    fallback: Option<ProcessRestart>,
}

/// An image built, staged and checked for its entry.
enum Image {
    Staged(StagedExecutable),
    /// No image can serve the run, which goes on by process restart.
    Unserved(Unserved),
}

/// Why no image can serve the run.
enum Unserved {
    /// The library writes no image entry.
    NoEntry,
    /// The development dylib cannot serve the project, though the application's code built
    /// (`DevDylibError::leaves_the_static_build`): what it says.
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
        register_associations: bool,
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
            register_associations,
            placer,
            statics: statics::Warned::default(),
            dev: None,
            dylib_unstarted: false,
            staging: None,
            mapped: Vec::new(),
            image_limit: IMAGES_PER_PROCESS,
            last_built: None,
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
        }
    }

    /// Builds the dylib and the launcher; a failure is reported as its compiler errors, or as
    /// none, having said why, and one no edit of the application fixes as why the run goes on
    /// without images. A failed build leaves no dylib, so the next edit builds it again whatever
    /// it changed.
    fn build_dev(&mut self) -> Result<Option<Unserved>, Diagnostics> {
        self.dev = None;
        let mut built = Err(Diagnostics::new());
        timed_build(|| {
            built = match self.builds().dev_dylib(&self.plan) {
                Ok(dev) => {
                    emit_exports(dev.exports);
                    Ok(Ok(dev))
                }
                Err(error) if error.leaves_the_static_build() => {
                    if let DevDylibError::Exports { count } = error {
                        emit_exports(count);
                    }
                    Ok(Err(Unserved::Dylib(error.to_string())))
                }
                Err(error) => Err(refused(error)),
            };
            built.is_ok()
        });
        match built? {
            Ok(dev) => {
                self.dev = Some(dev);
                self.dylib_unstarted = true;
                Ok(None)
            }
            Err(unserved) => Ok(Some(unserved)),
        }
    }

    /// Builds the image against the dylib and stages it.
    fn build_image(&mut self) -> Result<Image, Diagnostics> {
        let Some(dev) = &self.dev else {
            let _ = ui::error("the development dylib was not built");
            return Err(Diagnostics::new());
        };
        let mut built = Err(Diagnostics::new());
        timed_build(|| {
            built = self.builds().image(&self.plan, dev).map_err(refused);
            built.is_ok()
        });
        let built = built?;
        self.last_built = Some(built.clone());
        match exports_entry(&built) {
            Ok(true) => {}
            Ok(false) => return Ok(Image::Unserved(Unserved::NoEntry)),
            Err(error) => {
                let _ = ui::error(format!("could not read {}: {error}", built.display()));
                return Err(Diagnostics::new());
            }
        }
        let refused = |error: std::io::Error| {
            let _ = ui::error(format!("failed to stage the image for the app: {error}"));
            Diagnostics::new()
        };
        if self.staging.is_none() {
            let Some(output) = super::launch::profile_output(&dev.launcher.path) else {
                let _ = ui::error(format!(
                    "the launcher {} is outside a profile's output directory",
                    dev.launcher.path.display()
                ));
                return Err(Diagnostics::new());
            };
            self.staging = Some(Staging::open(output).map_err(refused)?);
        }
        let staging = self
            .staging
            .as_ref()
            .expect("BUG: the staging directory is opened above");
        staging.stage(&built).map(Image::Staged).map_err(refused)
    }

    /// [`build_image`](Self::build_image), after the dylib and the launcher when `dev`, shown over
    /// the running app's windows.
    fn build_shown(&mut self, dev: bool) -> Result<Image, Diagnostics> {
        self.show(BuildState::Building);
        let built = if dev {
            match self.build_dev() {
                Ok(None) => self.build_image(),
                Ok(Some(unserved)) => Ok(Image::Unserved(unserved)),
                Err(errors) => Err(errors),
            }
        } else {
            self.build_image()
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
        placement::Shapes::read(&self.project.library_root)
    }

    /// The files of `paths` that change what a build places: one outside the library's sources
    /// replaces the process, with the dylib built again, and another file of the sources that
    /// the last image's build read (an `include_str!`) takes a restart. A Rust source is placed
    /// by its shape, and a file no build read (an editor's scratch file) changes nothing.
    fn changes(&self, paths: &[PathBuf]) -> Vec<placement::Changed> {
        let read = self.last_built.as_deref().map_or_default(read_by_build);
        paths
            .iter()
            .map(|path| canonical_or_given(path))
            .filter_map(|path| {
                if !path.starts_with(&self.project.library_root) {
                    Some(placement::Changed::Dependency { path })
                } else if path.extension().is_some_and(|ext| ext == "rs") || !read.contains(&path) {
                    None
                } else {
                    Some(placement::Changed::Read { path })
                }
            })
            .collect()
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

    /// Stages `placed` with the image `staged` its build wrote: the manifest names the image and
    /// the version the placement mints, which it returns.
    fn publish(
        &mut self,
        placed: placement::Placed,
        staged: &StagedExecutable,
    ) -> CliResult<placement::Version> {
        let version = self
            .placer
            .stage(placed)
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
        let staging = self.staging.as_ref().ok_or_else(|| CliError::RunFailed {
            details: "no image was staged".to_owned(),
        })?;
        // The process runs copies of the launcher and the dylib, so the build that the next
        // change of dependencies runs beside it writes files no process maps (ADR-0096 §3).
        let launcher = staging
            .stage_with(&dev.launcher.path, &[&dev.dylib])
            .map_err(|error| CliError::RunFailed {
                details: format!("failed to stage the launcher and the development dylib: {error}"),
            })?;
        let toolchain = self
            .toolchain_libraries
            .get_or_init(super::launch::toolchain_libraries)
            .as_deref();
        let mut cmd = super::launch::command(&launcher.path, &dev.launcher, toolchain);
        cmd.arg(self.manifest()?);
        cmd.envs(self.floor_env.iter().map(|(name, value)| (*name, value)));
        if let Some(session) = &self.agent {
            session.clear_endpoint();
            session.apply(&mut cmd);
        }
        with_registration(&mut cmd, self.register_associations);
        with_asset_root(&mut cmd, &self.project.workspace_root);
        cmd.env(env::HOT_RELOAD, "1");
        let spawned = spawn_child(cmd, "Failed to start the application")?;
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

    /// Replaces the process with one on the image `staged`, placed as `placed`, for `reason`.
    fn replace_process(
        &mut self,
        placed: placement::Placed,
        staged: &StagedExecutable,
        reason: Option<ReloadReason>,
        child: &mut Option<AppChild>,
    ) -> CliResult<Reload> {
        stop_and_report(child);
        self.publish(placed, staged)?;
        self.spawn(staged, child)?;
        Ok(Reload::placed(
            Reloaded::applied(ReloadTier::ProcessRestart),
            reason,
        ))
    }

    /// Goes on by process restart, for the rest of the run, since no image can serve it: `why`.
    /// The build of the binary runs beside the app, which a build error leaves running.
    fn fall_back(&mut self, why: &Unserved, child: &mut Option<AppChild>) -> CliResult<Reload> {
        match why {
            Unserved::NoEntry => ui::warning(
                "The application's library has no `#[flui::main]` function, which an image \
                 needs: reloading by process restart",
            )?,
            Unserved::Dylib(why) => ui::warning(format!(
                "{why}: reloading by process restart, with the static build"
            ))?,
        }
        let fallback = self.fallback.insert(ProcessRestart {
            build: std::mem::take(&mut self.build),
            profile: self.profile.clone(),
            verbose: self.verbose,
            agent: self.agent.take(),
            build_report: self.build_report.take(),
            register_associations: self.register_associations,
            staging: None,
            started: None,
            toolchain_libraries: OnceCell::new(),
        });
        fallback.restart(child)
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
        let built = self.build_shown(dependency);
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
            Ok(Image::Unserved(why)) => return self.fall_back(&why, child),
            Err(errors) => {
                let placed = self.placer.place(sources, &changes, requested);
                let reason = placed_reason(&placed.placement, paths);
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
                return Ok(Reload::placed(Reloaded::Failed(errors), reason));
            }
        };
        self.warn_statics(&sources)?;
        let placed = self.placer.place(sources, &changes, requested);
        let reason = placed_reason(&placed.placement, paths);
        if placed.placement.tier == placement::Tier::ProcessRestart {
            return self.replace_process(placed, &staged, reason, child);
        }
        let alive = matches!(child.as_mut().map(|app| app.try_wait()), Some(Ok(None)));
        if !alive {
            return self.replace_process(placed, &staged, Some(ReloadReason::NotRunning), child);
        }
        if !self.mapped.contains(&staged) && self.mapped.len() >= self.image_limit {
            ui::step(format!(
                "The application mapped {} images, which it never unmaps: restarting its process",
                self.mapped.len()
            ))?;
            return self.replace_process(placed, &staged, reason, child);
        }
        // Subscribed before the image is published: a subscription hears only later outcomes.
        let watched = self.outcomes.watched();
        let tier = if placed.placement.tier == placement::Tier::Restart {
            ReloadTier::Restart
        } else {
            ReloadTier::Reassemble
        };
        let kept = kept_code::reported(&placed.kept, reported_path);
        let version = self.publish(placed, &staged)?;
        if !watched {
            ui::success("Image rebuilt — the running application is loading it")?;
            return Ok(Reload::placed(Reloaded::applied(tier).kept(kept), reason));
        }
        ui::step("Image rebuilt — waiting for the running application to load it")?;
        let reloaded = match self.outcomes.settle(version) {
            Settled::Applied(reloaded) => {
                ui::success("The running application loaded the image")?;
                reloaded
            }
            Settled::RestartProcess(why) => {
                ui::warning(format!(
                    "The application did not load the image: {why} — restarting it"
                ))?;
                stop_and_report(child);
                self.spawn(&staged, child)?;
                Reloaded::applied(ReloadTier::ProcessRestart)
            }
        };
        Ok(Reload::placed(reloaded.kept(kept), reason))
    }
}

impl ReloadStrategy for ImageSession {
    fn watch_paths(&self) -> Vec<(PathBuf, bool)> {
        if let Some(fallback) = &self.fallback {
            return fallback.watch_paths();
        }
        let manifest_dir = self
            .project
            .library_manifest
            .parent()
            .map_or_else(|| PathBuf::from("."), Path::to_path_buf);
        vec![
            (self.project.library_root.clone(), true),
            (manifest_dir.join("Cargo.toml"), false),
            (self.project.workspace_root.join("Cargo.lock"), false),
        ]
    }

    fn build_and_spawn(&mut self, child: &mut Option<AppChild>) -> CliResult<Reload> {
        if let Some(fallback) = &mut self.fallback {
            return fallback.build_and_spawn(child);
        }
        self.apply(&[], Some(placement::Tier::ProcessRestart), child)
    }

    fn on_change(&mut self, paths: &[PathBuf], child: &mut Option<AppChild>) -> CliResult<Reload> {
        if let Some(fallback) = &mut self.fallback {
            return fallback.on_change(paths, child);
        }
        ui::step("Rebuilding the image...")?;
        self.apply(paths, None, child)
    }

    /// `R`: build beside the running app, and replace the process with one on the build once it
    /// succeeded; a build error leaves the app running.
    fn restart(&mut self, child: &mut Option<AppChild>) -> CliResult<Reload> {
        if let Some(fallback) = &mut self.fallback {
            return fallback.restart(child);
        }
        self.apply(&[], Some(placement::Tier::ProcessRestart), child)
    }

    /// A client's restart in the process: the image built now, placed at least at a restart.
    fn restart_in_process(&mut self, child: &mut Option<AppChild>) -> CliResult<Reload> {
        if let Some(fallback) = &mut self.fallback {
            return fallback.restart(child);
        }
        self.apply(&[], Some(placement::Tier::Restart), child)
    }

    fn reload_label(&self) -> &'static str {
        if let Some(fallback) = &self.fallback {
            return fallback.reload_label();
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

/// The project and plan of an image session for `selected`, the binary the run builds for
/// `host`: `None` when its package has no library another crate can link, or when the
/// development dylib cannot hold its dependencies, each said with why.
pub(super) fn image_project(
    selected: &crate::build::util::cargo::CargoTarget,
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
