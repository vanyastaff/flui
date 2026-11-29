//! The process restart: `flui run` of a desktop application rebuilds it beside the running
//! build on each change and replaces that build only with one that succeeded and changed,
//! showing each rebuild over the app's windows (`build.report`, ADR-0395).
//!
//! The run starts the executable its build wrote, as `cargo run` would after the same build,
//! from a copy staged under its content in a directory of the run's own
//! ([`staged`](super::staged)): `cargo run` checks the sources once more as it starts, so an
//! edit saved while the app starts would run a build nobody reported, and the next build never
//! writes the file the app runs, which Windows refuses. A build of the content the app runs
//! leaves the app running.

use std::cell::OnceCell;
use std::path::{Path, PathBuf};
use std::process::Command;

use flui_protocol::build::{BuildState, Diagnostics};
use flui_protocol::reload::{ReloadReason, ReloadTier, Reloaded};

use super::launch::{self, BuiltExecutable};
use super::staged::{StagedExecutable, Staging};
use super::{
    AppChild, DesktopBuild, Reload, ReloadStrategy, announce_started, env, reap_exited,
    spawn_child, stop_and_report, timed_build, with_asset_root, with_build, with_registration,
};
use crate::agent::Session;
use crate::agent::build_report::BuildReporter;
use crate::error::{CliError, CliResult, ResultExt as _};
use crate::ui;

/// Rebuild the binary and restart the process on every change that rebuilt it.
pub(super) struct ProcessRestart {
    /// The binary and features each build names.
    pub(super) build: DesktopBuild,
    pub(super) profile: Option<String>,
    pub(super) verbose: bool,
    /// The session the app is started with (its endpoint and token): `--agent`'s, built with the
    /// `driver` feature for a profile without debug assertions, or the unlisted one the run opens
    /// only to report its builds.
    pub(super) agent: Option<Session>,
    /// Shows each rebuild over the running app's windows: the session's
    /// agent, as an observer. `None` with `--no-build-overlay`, or when it could not start.
    pub(super) build_report: Option<BuildReporter>,
    /// `--register-associations`: the app registers its URL schemes and file
    /// types with Windows.
    pub(super) register_associations: bool,
    /// This run's staging directory, opened at its first build.
    pub(super) staging: Option<Staging>,
    /// The staged copy the running child was started from.
    pub(super) started: Option<StagedExecutable>,
    /// Where the toolchain keeps the target's own dynamic libraries, read once.
    pub(super) toolchain_libraries: OnceCell<Option<PathBuf>>,
}

/// A build that succeeded, with its executable staged.
struct Built {
    built: BuiltExecutable,
    staged: StagedExecutable,
}

impl ReloadStrategy for ProcessRestart {
    fn watch_paths(&self) -> Vec<(PathBuf, bool)> {
        vec![
            (PathBuf::from("src"), true),
            (PathBuf::from("Cargo.toml"), false),
        ]
    }

    fn build_and_spawn(&mut self, child: &mut Option<AppChild>) -> CliResult<Reload> {
        match self.build() {
            Ok(built) => {
                self.spawn(&built, child)?;
                Ok(Reload::from(Reloaded::applied(ReloadTier::ProcessRestart)))
            }
            Err(errors) => Ok(Reload::from(Reloaded::Failed(errors))),
        }
    }

    /// Rebuild while the app keeps running, and replace it only with a build
    /// that succeeded: a compile error leaves the window up with the
    /// previous build while the author fixes it, and a good build replaces
    /// it without the app being gone for the length of the build. A build of
    /// the content the app was started from leaves the app as it runs: a save
    /// and a reload of one edit restart it once.
    ///
    /// The app that keeps running shows the build over its windows: that it
    /// runs, then where it failed. A build that succeeded is reported too
    /// before the app is replaced, so a report still on its way lands on a
    /// state that shows nothing, whichever app it reaches.
    fn on_change(&mut self, _paths: &[PathBuf], child: &mut Option<AppChild>) -> CliResult<Reload> {
        ui::step("Rebuilding...")?;
        self.replace(child, false)
    }

    /// `R`: build beside the running app, and replace it with the build, changed or not, once it
    /// succeeded; a build error leaves the app running.
    fn restart(&mut self, child: &mut Option<AppChild>) -> CliResult<Reload> {
        self.replace(child, true)
    }

    fn reload_label(&self) -> &'static str {
        "Rebuild, and restart if it changed"
    }
}

impl ProcessRestart {
    /// Builds beside the running app and replaces it with a build that succeeded: with any
    /// such build when `always`, otherwise only with one of other content than the app runs.
    fn replace(&mut self, child: &mut Option<AppChild>, always: bool) -> CliResult<Reload> {
        self.show(BuildState::Building);
        let built = self.build();
        // The app was not polled while the build ran.
        reap_exited(child);
        let errors = match built {
            Ok(built) => {
                self.show(BuildState::Succeeded);
                if !always && self.runs(&built, child.as_ref()) {
                    ui::info("The application already runs this build")?;
                    return Ok(Reload::from(Reloaded::Unchanged));
                }
                // An app that was not running is started whatever the edit was.
                let reason = child.is_none().then_some(ReloadReason::NotRunning);
                stop_and_report(child);
                self.spawn(&built, child)?;
                return Ok(Reload::placed(
                    Reloaded::applied(ReloadTier::ProcessRestart),
                    reason,
                ));
            }
            Err(errors) => errors,
        };
        self.show(BuildState::Failed(errors.clone()));
        if self.is_running(child.as_ref()) {
            ui::warning(
                "Build failed. The application keeps running its previous build... \
                 (fix errors and save to retry)",
            )?;
        } else {
            ui::warning("Build failed. Watching for changes... (fix errors and save to retry)")?;
        }
        Ok(Reload::from(Reloaded::Failed(errors)))
    }

    /// Whether `child` runs the content `built` staged: the same bytes, whichever build wrote them.
    fn runs(&self, built: &Built, child: Option<&AppChild>) -> bool {
        child.is_some() && self.started.as_ref() == Some(&built.staged)
    }

    /// `cargo build` of the application, reported as `run.build.*` once its executable is staged;
    /// a build that failed answers its compiler errors, and one whose executable could not be
    /// staged answers none, having said why.
    fn build(&mut self) -> Result<Built, Diagnostics> {
        let staging = &mut self.staging;
        let mut outcome = Err(Diagnostics::new());
        timed_build(|| {
            outcome = run_cargo_build(
                &self.build,
                self.profile.as_deref(),
                self.verbose,
                self.agent.as_ref(),
            )
            .and_then(|built| stage(staging, built));
            outcome.is_ok()
        });
        outcome
    }

    /// Show `state` over the running app's windows, unless `--no-build-overlay`.
    fn show(&self, state: BuildState) {
        if let Some(reporter) = &self.build_report {
            reporter.report(state);
        }
    }

    /// Start the copy `built` staged into `child`.
    fn spawn(&mut self, built: &Built, child: &mut Option<AppChild>) -> CliResult<()> {
        if let Some(session) = &self.agent {
            session.clear_endpoint();
        }
        let root = std::env::current_dir().context("failed to resolve application directory")?;
        let toolchain = self
            .toolchain_libraries
            .get_or_init(launch::toolchain_libraries)
            .as_deref();
        let mut cmd = launch::command(&built.staged.path, &built.built, toolchain);
        cmd.envs(crate::config::project_floors(&root)?.host_cargo_env());
        if let Some(session) = &self.agent {
            session.apply(&mut cmd);
        }
        with_registration(&mut cmd, self.register_associations);
        with_asset_root(&mut cmd, &root);
        cmd.env(env::HOT_RELOAD, "1");
        let spawned = spawn_child(cmd, "Failed to start the application")?;
        announce_started(&spawned, "Application started");
        *child = Some(spawned);
        // The app the copies before this one ran has stopped.
        if let Some(staging) = &self.staging {
            staging.remove_others(&[&built.staged]);
        }
        self.started = Some(built.staged.clone());
        Ok(())
    }
}

/// Runs `cargo build` of the application.
fn run_cargo_build(
    build: &DesktopBuild,
    profile: Option<&str>,
    verbose: bool,
    agent: Option<&Session>,
) -> Result<BuiltExecutable, Diagnostics> {
    let mut cmd = Command::new("cargo");
    cmd.arg("build");

    if let Some(prof) = profile {
        cmd.args(["--profile", prof]);
    }

    if verbose {
        cmd.arg("--verbose");
    }

    // The project's platform floors, which the build compiles against: a
    // refused `flui.toml` is reported as the app starts.
    if let Ok(floors) = std::env::current_dir()
        .map_err(CliError::from)
        .and_then(|root| crate::config::project_floors(&root))
    {
        cmd.envs(floors.host_cargo_env());
    }
    with_build(&mut cmd, build, agent);
    launch::build(cmd, launch::Executable::Selected)?.ok_or_else(|| {
        let _ = ui::error("cargo build reported no executable to start");
        Diagnostics::new()
    })
}

/// Stages `built` in `staging`, which the first build opens under the profile's output; the run
/// keeps it, so the copy the app runs is never removed while the run lives.
fn stage(staging: &mut Option<Staging>, built: BuiltExecutable) -> Result<Built, Diagnostics> {
    let refused = |what: &str, error: std::io::Error| {
        let _ = ui::error(format!(
            "failed to stage {what} for the app to run: {error}"
        ));
        Diagnostics::new()
    };
    if staging.is_none() {
        let output = launch::profile_output(&built.path).unwrap_or_else(|| Path::new("."));
        *staging = Some(Staging::open(output).map_err(|error| refused("the build", error))?);
    }
    let staging = staging
        .as_ref()
        .expect("BUG: the staging directory is opened above");
    match staging.stage(&built.path) {
        Ok(staged) => Ok(Built { built, staged }),
        Err(error) => Err(refused(&built.path.display().to_string(), error)),
    }
}
