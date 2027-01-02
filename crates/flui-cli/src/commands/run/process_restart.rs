//! The process restart: `flui run` of a desktop application rebuilds it beside the running
//! build on each change and replaces that build only with one that succeeded and changed,
//! showing each rebuild over the app's windows (`overlay.show_build_status`, ADR-0395).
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

use flui_protocol::overlay::{BuildState, Diagnostics};
use flui_protocol::reload::{ReloadReply, ReloadTier};

use super::launch::{self, BuiltExecutable};
use super::staged::{StagedExecutable, Staging};
use super::{
    AppAsks, AppChild, BuildOf, DesktopBuild, Reload, ReloadStrategy, announce_started, env,
    reap_exited, spawn_child, stop_and_report, timed_build_of, with_asset_root, with_build,
};
use crate::agent::Session;
use crate::agent::build_report::{self, BuildReporter};
use crate::error::{CliError, CliResult, ResultExt as _};
use crate::interrupt::Stop;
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
    /// What each start of the application asks of it.
    pub(super) asks: AppAsks,
    /// This run's staging directory, opened at its first build.
    pub(super) staging: Option<Staging>,
    /// The staged copy the running child was started from.
    pub(super) started: Option<StagedExecutable>,
    /// Where the toolchain keeps the target's own dynamic libraries, read once.
    pub(super) toolchain_libraries: OnceCell<Option<PathBuf>>,
}

/// A build that succeeded, with its executable staged.
pub(super) struct StagedBuild {
    executable: BuiltExecutable,
    staged: StagedExecutable,
    /// The project's platform floors the build compiled against, which the app starts with.
    floors: Vec<(&'static str, String)>,
}

impl StagedBuild {
    /// The copy a process runs.
    pub(super) fn program(&self) -> &Path {
        &self.staged.path
    }

    /// The command that starts it, with the libraries of `toolchain` and the platform floors it was
    /// compiled against.
    pub(super) fn command(&self, toolchain: Option<&Path>) -> Command {
        let mut cmd = launch::command(&self.staged.path, &self.executable, toolchain);
        cmd.envs(self.floors.iter().map(|(name, value)| (*name, value)));
        cmd
    }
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
            Ok(staged_build) => {
                self.spawn(&staged_build, child)?;
                Ok(Reload::from(ReloadReply::applied(
                    ReloadTier::ProcessRestart,
                )))
            }
            Err(errors) => Ok(Reload::from(ReloadReply::Failed(errors))),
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
        let staged_build = self.build();
        self.show(build_report::finished(&staged_build));
        // The app was not polled while the build ran.
        reap_exited(child);
        let errors = match staged_build {
            Ok(staged_build) => {
                if !always && self.runs(&staged_build, child.as_ref()) {
                    ui::info("The application already runs this build")?;
                    return Ok(Reload::from(ReloadReply::Unchanged));
                }
                stop_and_report(child);
                self.spawn(&staged_build, child)?;
                return Ok(Reload::from(ReloadReply::applied(
                    ReloadTier::ProcessRestart,
                )));
            }
            Err(errors) => errors,
        };
        if self.is_running(child.as_ref()) {
            ui::warning(
                "Build failed. The application keeps running its previous build... \
                 (fix errors and save to retry)",
            )?;
        } else {
            ui::warning("Build failed. Watching for changes... (fix errors and save to retry)")?;
        }
        Ok(Reload::from(ReloadReply::Failed(errors)))
    }

    /// Whether `child` runs the content `staged_build` staged: the same bytes, whichever build
    /// wrote them.
    fn runs(&self, staged_build: &StagedBuild, child: Option<&AppChild>) -> bool {
        child.is_some() && self.started.as_ref() == Some(&staged_build.staged)
    }

    /// `cargo build` of the application, reported as `run.build.*` once its executable is staged;
    /// a build that failed answers its compiler errors, and one whose executable could not be
    /// staged, or whose `flui.toml` names a floor FLUI cannot honour, answers none, having said
    /// why. The floors are read before each build, so an edit of `flui.toml` the run cannot honour
    /// leaves the running app in place.
    fn build(&mut self) -> Result<StagedBuild, Diagnostics> {
        let root = here()?;
        let staging = &mut self.staging;
        build_staged(
            &self.build,
            &root,
            self.profile.as_deref(),
            self.verbose,
            staging,
            &BuildOf::Run,
        )
    }

    /// Show `state` over the running app's windows, unless `--no-build-overlay`.
    fn show(&self, state: BuildState) {
        if let Some(reporter) = &self.build_report {
            reporter.report(state);
        }
    }

    /// Start the copy `staged_build` staged into `child`.
    fn spawn(&mut self, staged_build: &StagedBuild, child: &mut Option<AppChild>) -> CliResult<()> {
        let root = std::env::current_dir().context("failed to resolve application directory")?;
        let toolchain = self
            .toolchain_libraries
            .get_or_init(launch::toolchain_libraries)
            .as_deref();
        let mut cmd = staged_build.command(toolchain);
        if let Some(session) = &self.agent {
            session.next_run().apply(&mut cmd);
        }
        self.asks.hand_to(&mut cmd);
        with_asset_root(&mut cmd, &root);
        cmd.env(env::HOT_RELOAD, "1");
        let processes = self.agent.as_ref().and_then(Session::processes);
        let spawned = spawn_child(cmd, "Failed to start the application", processes)?;
        announce_started(&spawned, "Application started");
        *child = Some(spawned);
        // The app the copies before this one ran has stopped.
        if let Some(staging) = &self.staging {
            staging.remove_others(&[&staged_build.staged]);
        }
        self.started = Some(staged_build.staged.clone());
        Ok(())
    }
}

/// The current directory, a run's project; that it cannot be read is reported and answers no diagnostics.
fn here() -> Result<PathBuf, Diagnostics> {
    std::env::current_dir().map_err(|error| reported(&error.into()))
}

fn reported(error: &CliError) -> Diagnostics {
    let _ = ui::error(error.to_string());
    Diagnostics::new()
}

/// What `flui.toml` of the project at `root` says now of a build: its identifier and languages go
/// into the cargo configuration, and the answer is its host floors, as the environment the build
/// and the app take. One FLUI cannot honour is reported and answers no diagnostics.
fn read_project(root: &Path) -> Result<Vec<(&'static str, String)>, Diagnostics> {
    crate::config::sync_app_env_of_project_at(root)
        .and_then(|()| crate::config::project_floors(root))
        .map(|floors| floors.host_cargo_env())
        .map_err(|error| reported(&error))
}

/// Builds `build` in `root`, whose cargo configuration and `flui.toml` it follows, and stages what was built,
/// saying how long that took and whose build it is `of`, whose word ends it.
///
/// # Errors
///
/// As [`ProcessRestart::build`]; a build that was stopped answers the errors it had met by then.
pub(super) fn build_staged(
    build: &DesktopBuild,
    root: &Path,
    profile: Option<&str>,
    verbose: bool,
    staging: &mut Option<Staging>,
    of: &BuildOf,
) -> Result<StagedBuild, Diagnostics> {
    let mut outcome = Err(Diagnostics::new());
    timed_build_of(of, || {
        outcome = read_project(root).and_then(|floors| {
            run_cargo_build(build, root, &floors, profile, verbose, &of.stop())
                .and_then(|built| stage(staging, built, floors))
        });
        outcome.is_ok()
    });
    outcome
}

/// Runs `cargo build` of the application in `root` against the project's host `floors`, until the word `stop`.
fn run_cargo_build(
    build: &DesktopBuild,
    root: &Path,
    floors: &[(&'static str, String)],
    profile: Option<&str>,
    verbose: bool,
    stop: &Stop,
) -> Result<BuiltExecutable, Diagnostics> {
    let mut cmd = Command::new("cargo");
    cmd.arg("build").current_dir(root);
    // Relative to where this command runs, as every other cargo of its caller reads it, not to `root`; one
    // that begins with a part cargo fills in, `{workspace-root}`, is relative to nothing.
    for name in [
        "CARGO_TARGET_DIR",
        "CARGO_BUILD_TARGET_DIR",
        "CARGO_BUILD_BUILD_DIR",
    ] {
        if let Some(directory) = std::env::var_os(name)
            && !directory.as_encoded_bytes().starts_with(b"{")
            && let Ok(directory) = std::path::absolute(directory)
        {
            cmd.env(name, directory);
        }
    }

    if let Some(prof) = profile {
        cmd.args(["--profile", prof]);
    }

    if verbose {
        cmd.arg("--verbose");
    }

    cmd.envs(floors.iter().map(|(name, value)| (*name, value)));
    with_build(&mut cmd, build);
    launch::build(cmd, &build.binary, stop)?.ok_or_else(|| {
        let _ = ui::error("cargo build reported no executable to start");
        Diagnostics::new()
    })
}

/// Stages `built` in `staging`, which the first build opens under the profile's output; the run
/// keeps it, so the copy the app runs is never removed while the run lives.
fn stage(
    staging: &mut Option<Staging>,
    built: BuiltExecutable,
    floors: Vec<(&'static str, String)>,
) -> Result<StagedBuild, Diagnostics> {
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
        Ok(staged) => Ok(StagedBuild {
            executable: built,
            staged,
            floors,
        }),
        Err(error) => Err(refused(&built.path.display().to_string(), error)),
    }
}

#[cfg(test)]
mod tests {
    use super::read_project;

    /// A save after an edit of `flui.toml` builds with what it says now, as
    /// the package made beside it does.
    #[test]
    fn a_rebuild_is_compiled_with_the_languages_of_the_moment() {
        let project = tempfile::tempdir().expect("a temporary directory");
        for languages in ["[\"en\"]", "[\"en\", \"ar\"]"] {
            std::fs::write(
                project.path().join("flui.toml"),
                format!(
                    "[app]\nname = \"notes\"\nversion = \"0.1.0\"\nid = \"com.example.notes\"\n\
                     languages = {languages}\n\n[build]\ntarget_platforms = [\"linux\"]\n"
                ),
            )
            .expect("flui.toml");
            read_project(project.path()).expect("a project FLUI can honour");
        }
        let cargo = std::fs::read_to_string(project.path().join(".cargo/config.toml"))
            .expect("the cargo configuration");
        assert!(cargo.contains("FLUI_APP_LANGUAGES = \"en,ar\""), "{cargo}");
    }
}
